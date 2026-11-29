//! Adopting the server's reconciled reply.

use super::queue::update;
use super::types::{ClientState, DocState, Kind, LocalSnapshot, LocalStatus, Plan, Reply};
use std::collections::{BTreeMap, BTreeSet};

/// The files to download for `reply`: missing or held in an older version, except the open
/// document's, replaced once it is closed.
pub fn downloads(
    reply: &Reply,
    held: &BTreeMap<String, String>,
    open: Option<&str>,
) -> Vec<(String, String)> {
    reply
        .documents
        .iter()
        .filter(|d| held.get(&d.id) != Some(&d.file) && Some(d.id.as_str()) != open)
        .map(|d| (d.id.clone(), d.file.clone()))
        .collect()
}

/// Adopts the reconciled manifest the server answered the batch `sent` with. `held`: the
/// files on disk once the downloads are done.
///
/// Only what Plato will apply is adopted: a document whose current file is not held, or
/// that is open (the reader would overwrite its state on close), keeps its adopted state, so
/// that its status and position are planned once it is held and closed.
pub fn adopt(
    state: &mut ClientState,
    sent: &[String],
    reply: Reply,
    held: &BTreeMap<String, String>,
    open: Option<&str>,
) -> Plan {
    let mut plan = Plan::default();
    state.queue.retain(|u| !sent.contains(&u.id));
    state.tokens.extend(reply.tokens.clone());
    for u in &mut state.queue {
        if let Some(&n) = u.cycle_token.as_ref().and_then(|t| state.tokens.get(t)) {
            u.cycle = Some(n);
            u.cycle_token = None;
        }
    }

    for doc in &reply.documents {
        let id = &doc.id;
        let s = &doc.state;
        let queued = |position: bool| {
            state
                .queue
                .iter()
                .any(|u| &u.document_id == id && (u.kind == Kind::SetPosition) == position)
        };
        let (status_queued, position_queued) = (queued(false), queued(true));
        let d = state.docs.entry(id.clone()).or_insert_with(|| DocState {
            adopted: None,
            last_write_id: String::new(),
            local: LocalSnapshot {
                status: LocalStatus::New,
                position: None,
            },
            pending_cycle_token: None,
        });
        // Our own unread: its cycle is ours, not a newer one.
        if let Some(&n) = d
            .pending_cycle_token
            .as_ref()
            .and_then(|t| state.tokens.get(t))
        {
            d.pending_cycle_token = None;
            if let Some(a) = &mut d.adopted {
                a.cycle = n;
            }
        }
        let prev = d.adopted.clone();
        let mut next = s.clone();
        let deferred = held.get(id) != Some(&doc.file) || open == Some(id.as_str());
        if deferred && prev.is_none() {
            continue;
        }

        match &prev {
            Some(p) if status_queued || deferred => {
                next.cycle = p.cycle;
                next.status = p.status.clone();
            }
            _ => {
                let status = local_status(&s.status);
                if prev.as_ref().is_some_and(|p| s.cycle > p.cycle) {
                    d.local = LocalSnapshot {
                        status,
                        position: None,
                    };
                    plan.apply_status.push((id.clone(), status));
                } else if status > d.local.status {
                    // Within a cycle the server's status only moves forward; a
                    // lagging "unread" is a "reading" not sent yet.
                    d.local.status = status;
                    plan.apply_status.push((id.clone(), status));
                }
            }
        }

        let restored = prev
            .as_ref()
            .is_some_and(|p| s.position_rev < p.position_rev);
        let adopt_position = if restored
            || (!d.last_write_id.is_empty() && s.position_write_id == d.last_write_id)
        {
            true
        } else if position_queued {
            false
        } else if prev
            .as_ref()
            .is_some_and(|p| p.position_rev == s.position_rev)
        {
            true
        } else if deferred {
            false
        } else {
            plan.apply_position.push((id.clone(), s.position.clone()));
            d.local.position = Some(s.position.clone());
            true
        };
        if let (false, Some(p)) = (adopt_position, &prev) {
            next.position = p.position.clone();
            next.position_rev = p.position_rev;
            next.position_write_id = p.position_write_id.clone();
        }
        d.adopted = Some(next);

        // Server restored from a backup: resend our position as a current update.
        if restored {
            if position_queued {
                for u in &mut state.queue {
                    if &u.document_id == id && u.kind == Kind::SetPosition {
                        u.base_rev = s.position_rev;
                    }
                }
            } else if d.local.position.is_some() {
                let u = update(d, id, Kind::SetPosition, d.local.position.clone());
                d.last_write_id = u.id.clone();
                state.queue.push(u);
            }
        }
    }

    let listed: BTreeSet<&str> = reply.documents.iter().map(|d| d.id.as_str()).collect();
    plan.delete = held
        .keys()
        .filter(|id| !listed.contains(id.as_str()) && Some(id.as_str()) != open)
        .cloned()
        .collect();
    state
        .docs
        .retain(|id, _| listed.contains(id.as_str()) || Some(id.as_str()) == open);
    state.manifest = Some(reply);
    plan
}

fn local_status(status: &str) -> LocalStatus {
    match status {
        "read" => LocalStatus::Finished,
        "reading" => LocalStatus::Reading,
        _ => LocalStatus::New,
    }
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::*;
    use super::super::queue::{record_local, take_batch};
    use super::super::types::ClientState;
    use super::*;

    #[test]
    fn ack_drops_only_sent_updates() {
        let mut s = reading();
        record_local(&mut s, &local(LocalStatus::Finished, Some(0.1)));
        record_local(&mut s, &local(LocalStatus::Finished, Some(0.3)));
        let all = ids(&s);
        let m = manifest(vec![doc("d", server_state(1, "read", 0.1, 3, "w0"))]);
        adopt(&mut s, &all[..1], m, &held(), None);
        assert_eq!(ids(&s), all[1..].to_vec());
    }

    #[test]
    fn updates_queued_during_flight_survive_ack() {
        let mut s = reading();
        record_local(&mut s, &local(LocalStatus::Finished, Some(0.1)));
        let batch = take_batch(&s, &held());
        assert_eq!(batch.held, held());
        let sent: Vec<String> = batch.updates.iter().map(|u| u.id.clone()).collect();
        record_local(&mut s, &local(LocalStatus::Finished, Some(0.3)));
        let b = s.queue[1].id.clone();
        let m = manifest(vec![doc("d", server_state(1, "read", 0.1, 3, "w0"))]);
        adopt(&mut s, &sent, m, &held(), None);
        assert_eq!(ids(&s), vec![b]);
    }

    #[test]
    fn tokens_rewrite_pending_updates() {
        let mut s = reading();
        s.docs.get_mut("d").unwrap().pending_cycle_token = Some("tok".into());
        record_local(&mut s, &local(LocalStatus::Reading, Some(0.3)));
        assert_eq!(s.queue[0].cycle_token.as_deref(), Some("tok"));
        let mut m = manifest(vec![doc("d", server_state(4, "unread", 0.0, 4, "u"))]);
        m.tokens.insert("tok".into(), 4);
        adopt(&mut s, &[], m, &held(), None);
        assert_eq!(s.queue[0].cycle, Some(4));
        assert_eq!(s.queue[0].cycle_token, None);
        assert_eq!(s.docs["d"].pending_cycle_token, None);
        assert_eq!(s.tokens["tok"], 4);
    }

    #[test]
    fn queued_field_is_not_adopted() {
        let mut s = reading();
        record_local(&mut s, &local(LocalStatus::Finished, Some(0.1)));
        let m = manifest(vec![doc("d", server_state(1, "unread", 0.1, 3, "w0"))]);
        let plan = adopt(&mut s, &[], m, &held(), None);
        assert!(plan.apply_status.is_empty());
        assert_eq!(s.docs["d"].adopted.as_ref().unwrap().status, "reading");
        assert_eq!(s.docs["d"].local.status, LocalStatus::Finished);
    }

    #[test]
    fn own_write_is_adopted_silently() {
        let mut s = reading();
        record_local(&mut s, &local(LocalStatus::Reading, Some(0.4)));
        let sent = ids(&s);
        let m = manifest(vec![doc("d", server_state(1, "reading", 0.4, 4, &sent[0]))]);
        let plan = adopt(&mut s, &sent, m, &held(), None);
        assert!(plan.apply_position.is_empty());
        assert_eq!(s.docs["d"].adopted.as_ref().unwrap().position_rev, 4);
    }

    #[test]
    fn foreign_position_is_applied() {
        let mut s = reading();
        let m = manifest(vec![doc("d", server_state(1, "reading", 0.7, 4, "other"))]);
        let plan = adopt(&mut s, &[], m, &held(), None);
        assert_eq!(plan.apply_position, vec![("d".to_string(), pos(0.7))]);
        assert_eq!(s.docs["d"].adopted.as_ref().unwrap().position_rev, 4);
        assert_eq!(s.docs["d"].local.position, Some(pos(0.7)));
    }

    #[test]
    fn open_document_is_planned_once_closed() {
        let mut s = reading();
        let m = manifest(vec![doc("d", server_state(2, "read", 0.7, 4, "other"))]);
        let plan = adopt(&mut s, &[], m.clone(), &held(), Some("d"));
        assert_eq!(plan, Plan::default());
        assert_eq!(s.docs["d"].adopted, reading().docs["d"].adopted);
        assert_eq!(s.docs["d"].local, reading().docs["d"].local);

        let plan = adopt(&mut s, &[], m, &held(), None);
        assert_eq!(plan.apply_status, vec![("d".to_string(), LocalStatus::Finished)]);
        assert_eq!(plan.apply_position, vec![("d".to_string(), pos(0.7))]);
        assert_eq!(s.docs["d"].adopted.as_ref().unwrap().cycle, 2);
    }

    #[test]
    fn newer_cycle_resets_local() {
        let mut s = reading();
        let m = manifest(vec![doc("d", server_state(2, "unread", 0.0, 4, "other"))]);
        let plan = adopt(&mut s, &[], m, &held(), None);
        assert_eq!(plan.apply_status, vec![("d".to_string(), LocalStatus::New)]);
        assert_eq!(s.docs["d"].local.status, LocalStatus::New);
        assert_eq!(s.docs["d"].adopted.as_ref().unwrap().cycle, 2);
        // The next local change cites the new cycle.
        record_local(&mut s, &local(LocalStatus::Finished, Some(0.0)));
        assert_eq!(s.queue[0].cycle, Some(2));
    }

    #[test]
    fn own_unread_is_not_a_newer_cycle() {
        let mut s = reading();
        record_local(&mut s, &local(LocalStatus::New, None));
        record_local(&mut s, &local(LocalStatus::Reading, Some(0.2)));
        let unread = s.queue[0].clone();
        let mut m = manifest(vec![doc(
            "d",
            server_state(2, "unread", 0.0, 4, &unread.id),
        )]);
        m.tokens.insert(unread.new_cycle_token.clone().unwrap(), 2);
        let plan = adopt(&mut s, &[unread.id], m, &held(), None);
        assert!(plan.apply_status.is_empty());
        assert!(plan.apply_position.is_empty());
        assert_eq!(s.docs["d"].local.position, Some(pos(0.2)));
        assert_eq!(s.queue[0].cycle, Some(2));
    }

    #[test]
    fn restore_after_foreign_position_resends_approximate() {
        let mut s = reading();
        let mut foreign = server_state(1, "reading", 0.7, 4, "other");
        foreign.position.approximate = false;
        foreign.position.format = 2;
        adopt(
            &mut s,
            &[],
            manifest(vec![doc("d", foreign)]),
            &held(),
            None,
        );
        let m = manifest(vec![doc("d", server_state(1, "reading", 0.05, 1, "old"))]);
        adopt(&mut s, &[], m, &held(), None);
        let p = s.queue[0].position.as_ref().unwrap();
        assert_eq!((p.format, p.approximate, p.fraction), (1, true, 0.7));
    }

    #[test]
    fn own_unread_adopted_silently() {
        let mut s = reading();
        record_local(&mut s, &local(LocalStatus::New, None));
        let unread = s.queue[0].clone();
        let mut m = manifest(vec![doc(
            "d",
            server_state(2, "unread", 0.0, 4, &unread.id),
        )]);
        m.tokens.insert(unread.new_cycle_token.clone().unwrap(), 2);
        let plan = adopt(&mut s, &[unread.id], m, &held(), None);
        assert!(plan.apply_position.is_empty());
        assert!(plan.apply_status.is_empty());
        assert_eq!(s.docs["d"].adopted.as_ref().unwrap().position_rev, 4);
    }

    #[test]
    fn server_restore_resends_position() {
        let mut s = reading();
        s.docs.get_mut("d").unwrap().last_write_id = "w0".into();
        let m = manifest(vec![doc("d", server_state(1, "reading", 0.05, 1, "old"))]);
        let plan = adopt(&mut s, &[], m, &held(), None);
        assert!(plan.apply_position.is_empty());
        assert_eq!(s.queue.len(), 1);
        let u = &s.queue[0];
        assert_eq!(u.kind, Kind::SetPosition);
        assert_eq!(u.position, Some(pos(0.1)));
        assert_eq!((u.base_rev, u.prev_write_id.as_str()), (1, "w0"));
        assert_eq!(s.docs["d"].last_write_id, u.id);
        assert_eq!(s.docs["d"].adopted.as_ref().unwrap().position_rev, 1);
    }

    #[test]
    fn document_not_held_is_planned_once_it_is() {
        let mut s = ClientState::default();
        let m = manifest(vec![doc("d", server_state(1, "reading", 0.6, 4, "other"))]);
        let none = BTreeMap::new();
        let plan = adopt(&mut s, &[], m.clone(), &none, None);
        assert_eq!(plan, Plan::default());
        assert_eq!(s.docs["d"].adopted, None);

        let plan = adopt(&mut s, &[], m, &held(), None);
        assert_eq!(plan.apply_status, vec![("d".to_string(), LocalStatus::Reading)]);
        assert_eq!(plan.apply_position, vec![("d".to_string(), pos(0.6))]);
        // Plato now holds what was planned: nothing to send back.
        record_local(&mut s, &local(LocalStatus::Reading, Some(0.6)));
        assert!(s.queue.is_empty(), "{:?}", s.queue);
    }

    #[test]
    fn new_version_not_held_keeps_adopted_state() {
        let mut s = reading();
        let mut d = doc("d", server_state(1, "read", 0.7, 4, "other"));
        d.file = "v2".into();
        let plan = adopt(&mut s, &[], manifest(vec![d.clone()]), &held(), None);
        assert_eq!(plan, Plan::default());
        assert_eq!(s.docs["d"].adopted, reading().docs["d"].adopted);
        assert_eq!(s.docs["d"].local, reading().docs["d"].local);

        let held = BTreeMap::from([("d".to_string(), "v2".to_string())]);
        let plan = adopt(&mut s, &[], manifest(vec![d]), &held, None);
        assert_eq!(plan.apply_status, vec![("d".to_string(), LocalStatus::Finished)]);
        assert_eq!(plan.apply_position, vec![("d".to_string(), pos(0.7))]);
    }

    #[test]
    fn downloads_and_deletes_skip_open_document() {
        let held = BTreeMap::from([
            ("old".to_string(), "v0".to_string()),
            ("gone".to_string(), "v0".to_string()),
            ("same".to_string(), "v1".to_string()),
        ]);
        let st = || server_state(1, "unread", 0.0, 0, "");
        let m = manifest(vec![doc("old", st()), doc("same", st()), doc("new", st())]);

        assert_eq!(
            downloads(&m, &held, None),
            vec![("old".into(), "v1".into()), ("new".into(), "v1".into())]
        );
        assert_eq!(downloads(&m, &held, Some("old")), vec![("new".into(), "v1".into())]);

        let mut s = ClientState::default();
        let plan = adopt(&mut s, &[], m.clone(), &held, None);
        assert_eq!(plan.delete, vec!["gone".to_string()]);
        assert_eq!(s.manifest, Some(m.clone()));
        assert!(s.docs.contains_key("new"));

        let plan = adopt(&mut s, &[], m, &held, Some("gone"));
        assert!(plan.delete.is_empty());
    }
}
