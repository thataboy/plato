// SPDX-License-Identifier: AGPL-3.0-or-later
//! powerd and HAL can both announce the same cable. Only a new host
//! connection should prompt, even if Plato just restarted after eject.
#[derive(Debug, PartialEq)]
pub(crate) enum Connection {
    Disconnected,
    PendingWake,
    Seen,
}

impl Connection {
    pub fn at_launch(attached: bool) -> Self {
        if attached {
            Self::Seen
        } else {
            Self::Disconnected
        }
    }

    pub fn host_connected(&mut self, asleep: bool, present: Option<bool>) -> bool {
        if *self != Self::Disconnected || present == Some(false) {
            return false;
        }
        *self = if asleep {
            Self::PendingWake
        } else {
            Self::Seen
        };
        !asleep
    }

    pub fn wake(&mut self, present: Option<bool>) -> bool {
        if *self != Self::PendingWake {
            return false;
        }
        *self = Self::Disconnected;
        self.host_connected(false, present)
    }
}

#[cfg(test)]
mod tests {
    use super::Connection;

    #[test]
    fn eject_and_cancel_are_quiet_until_replug() {
        let mut host = Connection::at_launch(true);
        assert!(!host.host_connected(false, Some(true)));
        host = Connection::Disconnected;
        assert!(host.host_connected(false, Some(true)));
        assert!(!host.host_connected(false, None));
        assert!(!host.wake(Some(true)));
    }

    #[test]
    fn sleeping_reader_prompts_once_on_wake() {
        let mut host = Connection::at_launch(false);
        assert!(!host.host_connected(true, Some(true)));
        assert!(!host.host_connected(true, None));
        assert!(host.wake(Some(true)));
        assert!(!host.wake(Some(true)));
    }

    #[test]
    fn unplug_discards_late_classification_and_pending_prompt() {
        let mut host = Connection::at_launch(false);
        assert!(!host.host_connected(true, Some(true)));
        assert!(!host.wake(Some(false)));
        assert!(!host.host_connected(false, Some(false)));
        assert!(host.host_connected(false, Some(true)));
    }
}
