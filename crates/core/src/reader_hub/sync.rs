//! Turning local reading-state changes into queued updates, and adopting the
//! server's reconciled manifest.

use super::state::{ClientState, DocState, LocalSnapshot, LocalStatus};
use super::wire::{parse_reply, Kind, Manifest, Position, ReplyError, SyncRequest, Update};
use std::collections::{BTreeMap, BTreeSet};

/// Plato's current view of a reader-hub document.
#[derive(Debug, Clone, PartialEq)]
pub struct LocalDoc {
    pub id: String,
    pub status: LocalStatus,
    pub position: Option<Position>,
    pub open: bool,
}

/// What Plato must do after a reply was adopted.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Plan {
    /// (document ID, file version)
    pub download: Vec<(String, String)>,
    pub delete: Vec<String>,
    pub apply_status: Vec<(String, LocalStatus)>,
    pub apply_position: Vec<(String, Position)>,
    /// Open documents whose position changed on the server: offer the jump.
    pub deferred: Vec<String>,
}

/// Queues the updates that bring the server to Plato's view of `docs`.
pub fn record_local(state: &mut ClientState, docs: &[LocalDoc]) {
    for l in docs {
        let Some(d) = state.docs.get_mut(&l.id) else {
            continue;
        };
        let old = d.local.status;
        if l.status == LocalStatus::Finished && old != LocalStatus::Finished {
            state.queue.push(update(d, &l.id, Kind::MarkRead, None));
        } else if (old == LocalStatus::Finished && l.status != LocalStatus::Finished)
            || (old == LocalStatus::Reading && l.status == LocalStatus::New)
        {
            let token = new_id();
            let mut u = update(d, &l.id, Kind::MarkUnread, None);
            u.new_cycle_token = Some(token.clone());
            // The server records the unread as the position's last write.
            d.last_write_id = u.id.clone();
            d.pending_cycle_token = Some(token);
            d.local.position = None;
            state.queue.push(u);
        }
        if l.status != LocalStatus::New && l.position.is_some() && l.position != d.local.position {
            let mut u = update(d, &l.id, Kind::SetPosition, l.position.clone());
            let unsent = state.queue.iter_mut().find(|q| {
                q.document_id == l.id
                    && q.kind == Kind::SetPosition
                    && q.cycle == u.cycle
                    && q.cycle_token == u.cycle_token
            });
            if let Some(q) = unsent {
                u.base_rev = q.base_rev;
                u.prev_write_id = q.prev_write_id.clone();
                *q = u.clone();
            } else {
                state.queue.push(u.clone());
            }
            d.last_write_id = u.id;
        }
        // A document marked New has no reading position, whatever offset Plato reports.
        d.local = LocalSnapshot {
            status: l.status,
            position: l.position.clone().filter(|_| l.status != LocalStatus::New),
        };
    }
}

pub fn take_batch(state: &ClientState, held: &BTreeMap<String, String>) -> SyncRequest {
    SyncRequest {
        updates: state.queue.clone(),
        held: held.clone(),
    }
}

/// Adopts the reconciled manifest the server answered the batch `sent` with.
pub fn adopt(
    state: &mut ClientState,
    sent: &[String],
    reply: Manifest,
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

        match &prev {
            Some(p) if status_queued => {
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
        } else if open == Some(id.as_str()) {
            plan.deferred.push(id.clone());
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
    plan.download = reply
        .documents
        .iter()
        .filter(|d| held.get(&d.id) != Some(&d.file) && Some(d.id.as_str()) != open)
        .map(|d| (d.id.clone(), d.file.clone()))
        .collect();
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

/// Parses then adopts a reply; a reply that does not parse changes nothing.
pub fn apply_reply(
    state: &mut ClientState,
    sent: &[String],
    body: &[u8],
    held: &BTreeMap<String, String>,
    open: Option<&str>,
) -> Result<Plan, ReplyError> {
    let reply = parse_reply(body)?;
    Ok(adopt(state, sent, reply, held, open))
}

fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn local_status(status: &str) -> LocalStatus {
    match status {
        "read" => LocalStatus::Finished,
        "reading" => LocalStatus::Reading,
        _ => LocalStatus::New,
    }
}

/// A new update for `d`, citing its current cycle, base revision and last write.
fn update(d: &DocState, id: &str, kind: Kind, position: Option<Position>) -> Update {
    let (cycle, cycle_token) = match &d.pending_cycle_token {
        Some(t) => (None, Some(t.clone())),
        None => (Some(d.adopted.as_ref().map_or(0, |a| a.cycle)), None),
    };
    Update {
        id: new_id(),
        document_id: id.to_string(),
        cycle,
        cycle_token,
        kind,
        // Every position the client sends is a format-1 approximation,
        // whatever it was copied from.
        position: position.map(|p| Position {
            format: 1,
            approximate: true,
            ..p
        }),
        new_cycle_token: None,
        base_rev: d.adopted.as_ref().map_or(0, |a| a.position_rev),
        prev_write_id: d.last_write_id.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::super::wire::{Document, State};
    use super::*;

    fn pos(fraction: f64) -> Position {
        Position {
            format: 1,
            file: "v1".into(),
            spine: 0,
            fraction,
            approximate: true,
        }
    }

    fn server_state(cycle: i64, status: &str, fraction: f64, rev: i64, write: &str) -> State {
        State {
            cycle,
            status: status.into(),
            position: pos(fraction),
            position_rev: rev,
            position_write_id: write.into(),
        }
    }

    fn doc(id: &str, state: State) -> Document {
        Document {
            id: id.into(),
            source: "readeck".into(),
            title: id.into(),
            site: String::new(),
            lang: "en".into(),
            description: String::new(),
            authors: vec![],
            labels: vec![],
            added_at: "2026-11-01T10:00:00Z".into(),
            file: "v1".into(),
            file_size: 1,
            state,
            ranks: BTreeMap::new(),
        }
    }

    fn manifest(docs: Vec<Document>) -> Manifest {
        Manifest {
            libraries: vec![],
            count: docs.len(),
            documents: docs,
            tokens: BTreeMap::new(),
            complete: true,
        }
    }

    /// A client that adopted `adopted` for doc "d", reading at 10 %.
    fn client(adopted: State) -> ClientState {
        let mut s = ClientState::default();
        s.docs.insert(
            "d".into(),
            DocState {
                adopted: Some(adopted),
                last_write_id: String::new(),
                local: LocalSnapshot {
                    status: LocalStatus::Reading,
                    position: Some(pos(0.1)),
                },
                pending_cycle_token: None,
            },
        );
        s
    }

    fn reading() -> ClientState {
        client(server_state(1, "reading", 0.1, 3, "w0"))
    }

    fn local(status: LocalStatus, fraction: Option<f64>) -> Vec<LocalDoc> {
        vec![LocalDoc {
            id: "d".into(),
            status,
            position: fraction.map(pos),
            open: false,
        }]
    }

    fn held() -> BTreeMap<String, String> {
        BTreeMap::from([("d".to_string(), "v1".to_string())])
    }

    fn ids(s: &ClientState) -> Vec<String> {
        s.queue.iter().map(|u| u.id.clone()).collect()
    }

    #[test]
    fn finishing_queues_mark_read() {
        let mut s = reading();
        record_local(&mut s, &local(LocalStatus::Finished, Some(0.1)));
        assert_eq!(s.queue.len(), 1);
        assert_eq!(s.queue[0].kind, Kind::MarkRead);
        assert_eq!(s.queue[0].cycle, Some(1));
        assert_eq!(s.docs["d"].local.status, LocalStatus::Finished);
    }

    #[test]
    fn marking_new_queues_unread_with_token() {
        let mut s = reading();
        record_local(&mut s, &local(LocalStatus::New, None));
        let unread = s.queue[0].clone();
        assert_eq!(unread.kind, Kind::MarkUnread);
        assert_eq!(unread.cycle, Some(1));
        let token = unread.new_cycle_token.clone().unwrap();
        assert_eq!(s.docs["d"].pending_cycle_token.as_ref(), Some(&token));
        assert_eq!(s.docs["d"].local.position, None);

        record_local(&mut s, &local(LocalStatus::Reading, Some(0.2)));
        let set = &s.queue[1];
        assert_eq!(set.kind, Kind::SetPosition);
        assert_eq!(set.cycle, None);
        assert_eq!(set.cycle_token.as_ref(), Some(&token));
    }

    #[test]
    fn position_change_queues_set_position_with_base_and_prev() {
        let mut s = reading();
        s.docs.get_mut("d").unwrap().last_write_id = "w0".into();
        record_local(&mut s, &local(LocalStatus::Reading, Some(0.4)));
        let u = &s.queue[0];
        assert_eq!(u.kind, Kind::SetPosition);
        assert_eq!(u.position, Some(pos(0.4)));
        assert_eq!(u.base_rev, 3);
        assert_eq!(u.prev_write_id, "w0");
        assert_eq!(u.cycle, Some(1));
        assert_eq!(s.docs["d"].last_write_id, u.id);
        assert_eq!(s.docs["d"].local.position, Some(pos(0.4)));

        record_local(&mut s, &local(LocalStatus::Reading, Some(0.4)));
        assert_eq!(s.queue.len(), 1, "unchanged position queues nothing");
    }

    #[test]
    fn unsent_positions_coalesce() {
        let mut s = reading();
        s.docs.get_mut("d").unwrap().last_write_id = "w0".into();
        record_local(&mut s, &local(LocalStatus::Reading, Some(0.4)));
        let first = s.queue[0].clone();
        record_local(&mut s, &local(LocalStatus::Reading, Some(0.5)));
        assert_eq!(s.queue.len(), 1);
        let u = &s.queue[0];
        assert_ne!(u.id, first.id);
        assert_eq!(u.position, Some(pos(0.5)));
        assert_eq!((u.base_rev, u.prev_write_id.as_str()), (3, "w0"));
        assert_eq!(s.docs["d"].last_write_id, u.id);
    }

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
    fn position_for_open_document_is_deferred() {
        let mut s = reading();
        let m = manifest(vec![doc("d", server_state(1, "reading", 0.7, 4, "other"))]);
        let plan = adopt(&mut s, &[], m.clone(), &held(), Some("d"));
        assert!(plan.apply_position.is_empty());
        assert_eq!(plan.deferred, vec!["d".to_string()]);
        assert_eq!(s.docs["d"].adopted.as_ref().unwrap().position_rev, 3);

        let plan = adopt(&mut s, &[], m, &held(), None);
        assert_eq!(plan.apply_position, vec![("d".to_string(), pos(0.7))]);
        assert!(plan.deferred.is_empty());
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
    fn new_document_offset_is_not_a_position() {
        let mut s = reading();
        record_local(&mut s, &local(LocalStatus::New, Some(0.3)));
        assert_eq!(s.docs["d"].local.position, None);
        record_local(&mut s, &local(LocalStatus::Reading, Some(0.3)));
        let last = s.queue.last().unwrap();
        assert_eq!(last.kind, Kind::SetPosition);
        assert_eq!(last.position, Some(pos(0.3)));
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
    fn downloads_and_deletes_skip_open_document() {
        let held = BTreeMap::from([
            ("old".to_string(), "v0".to_string()),
            ("gone".to_string(), "v0".to_string()),
            ("same".to_string(), "v1".to_string()),
        ]);
        let st = || server_state(1, "unread", 0.0, 0, "");
        let m = manifest(vec![doc("old", st()), doc("same", st()), doc("new", st())]);

        let mut s = ClientState::default();
        let plan = adopt(&mut s, &[], m.clone(), &held, None);
        assert_eq!(
            plan.download,
            vec![("old".into(), "v1".into()), ("new".into(), "v1".into())]
        );
        assert_eq!(plan.delete, vec!["gone".to_string()]);
        assert_eq!(s.manifest, Some(m.clone()));
        assert!(s.docs.contains_key("new"));

        let plan = adopt(&mut s, &[], m.clone(), &held, Some("old"));
        assert_eq!(plan.download, vec![("new".into(), "v1".into())]);
        let plan = adopt(&mut s, &[], m, &held, Some("gone"));
        assert!(plan.delete.is_empty());
    }

    #[test]
    fn truncated_reply_changes_nothing() {
        let mut s = reading();
        record_local(&mut s, &local(LocalStatus::Finished, Some(0.1)));
        let before = s.clone();
        let sent = ids(&s);
        let body = include_str!("../../tests/fixtures/reader_hub/manifest.json");
        let half = &body.as_bytes()[..body.len() / 2];
        assert_eq!(
            apply_reply(&mut s, &sent, half, &held(), None),
            Err(ReplyError::Malformed)
        );
        assert_eq!(s, before);
        assert!(apply_reply(&mut s, &sent, body.as_bytes(), &held(), None).is_ok());
        assert!(s.queue.is_empty());
    }
}
