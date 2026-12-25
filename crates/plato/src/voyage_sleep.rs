// SPDX-License-Identifier: AGPL-3.0-or-later
//! powerd can send multiple readyToSuspend, outOfScreenSaver and
//! exitingScreenSaver notifications for the same physical transition.
//! Keep input blocked until the panel is ready and reject stale timers.
#[derive(Default)]
pub(crate) struct SleepCycle {
    asleep: bool,
    generation: u32,
    waking: bool,
}

impl SleepCycle {
    pub fn asleep(&self) -> bool {
        self.asleep
    }

    pub fn enter(&mut self) -> bool {
        self.generation = self.generation.wrapping_add(1);
        self.waking = false;
        !std::mem::replace(&mut self.asleep, true)
    }

    pub fn request_wake(&mut self) -> Option<u32> {
        if !self.asleep {
            return None;
        }
        self.generation = self.generation.wrapping_add(1);
        self.waking = true;
        Some(self.generation)
    }

    pub fn settle(&mut self, generation: u32) -> bool {
        if !self.waking || generation != self.generation {
            return false;
        }
        self.waking = false;
        self.asleep = false;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_sleep_frame_and_one_redraw_per_cycle() {
        let mut cycle = SleepCycle::default();
        assert_eq!(cycle.request_wake(), None);
        assert!(cycle.enter());
        assert!(!cycle.enter());
        let first = cycle.request_wake().unwrap();
        let last = cycle.request_wake().unwrap();
        assert!(!cycle.settle(first));
        assert!(cycle.asleep());
        assert!(cycle.settle(last));
        assert!(!cycle.asleep());
        assert!(!cycle.settle(last));
        assert!(cycle.enter());
    }

    #[test]
    fn closing_cover_again_cancels_a_pending_wake() {
        let mut cycle = SleepCycle::default();
        cycle.enter();
        let stale = cycle.request_wake().unwrap();
        assert!(!cycle.enter());
        assert!(!cycle.settle(stale));
        assert!(cycle.asleep());
        let current = cycle.request_wake().unwrap();
        assert!(cycle.settle(current));
    }
}
