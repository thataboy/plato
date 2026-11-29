//! Turning local reading-state changes into queued updates.

use super::types::{
    Batch, ClientState, DocState, Kind, LocalDoc, LocalSnapshot, LocalStatus, Position, Update,
};
use std::collections::BTreeMap;

/// Queues the updates that bring the server to Plato's view of `docs`.
pub fn record_local(state: &mut ClientState, docs: &[LocalDoc]) {
    for l in docs {
        let Some(d) = state.docs.get_mut(&l.id) else {
            continue;
        };
        let old = d.local.status;
        let mut unread = false;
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
            state.queue.push(u);
            unread = true;
        }
        // The unread restarts the server's position from the start, where Plato restarts too
        // (`plato::rewind_if_finished`): Plato's offset is the cycle's start, not a move.
        if !unread
            && l.status != LocalStatus::New
            && l.position.is_some()
            && l.position != d.local.position
        {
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

pub fn take_batch(state: &ClientState, held: &BTreeMap<String, String>) -> Batch {
    Batch {
        updates: state.queue.clone(),
        held: held.clone(),
    }
}

fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// A new update for `d`, citing its current cycle, base revision and last write.
pub(super) fn update(d: &DocState, id: &str, kind: Kind, position: Option<Position>) -> Update {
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
    use super::super::fixtures::*;
    use super::*;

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
    fn reading_a_finished_document_restarts_without_a_stale_position() {
        let mut s = reading();
        record_local(&mut s, &local(LocalStatus::Finished, None));
        record_local(&mut s, &local(LocalStatus::Reading, Some(0.0)));
        let kinds: Vec<Kind> = s.queue.iter().map(|u| u.kind.clone()).collect();
        assert_eq!(kinds, vec![Kind::MarkRead, Kind::MarkUnread]);
        assert_eq!(s.docs["d"].local.position, Some(pos(0.0)));
        record_local(&mut s, &local(LocalStatus::Reading, Some(0.0)));
        assert_eq!(s.queue.len(), 2);
        record_local(&mut s, &local(LocalStatus::Reading, Some(0.2)));
        assert_eq!(s.queue[2].kind, Kind::SetPosition);
        assert!(s.queue[2].cycle_token.is_some());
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
    fn new_document_offset_is_not_a_position() {
        let mut s = reading();
        record_local(&mut s, &local(LocalStatus::New, Some(0.3)));
        assert_eq!(s.docs["d"].local.position, None);
        record_local(&mut s, &local(LocalStatus::Reading, Some(0.3)));
        let last = s.queue.last().unwrap();
        assert_eq!(last.kind, Kind::SetPosition);
        assert_eq!(last.position, Some(pos(0.3)));
    }
}
