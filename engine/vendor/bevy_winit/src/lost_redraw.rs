//! NVForever: a visible window whose redraw never comes is drawn all the same (#10813).
//!
//! In the continuous mode every frame ends with a redraw request and a wait for it. The wait
//! had no limit: a request that was lost left the app asleep until the next key or mouse
//! message. Now the wait ends after [`REDRAW_WAIT`]: the first time the redraw is asked for
//! again, and if that does not come either, the app is updated without it.
//!
//! Only on Windows, where the wait depends on a paint message, and never for a minimized
//! window: that one gets no paint messages and sleeps as before.

#![cfg_attr(not(target_os = "windows"), allow(dead_code))]

use core::sync::atomic::{AtomicU32, Ordering};
use core::time::Duration;

/// How long a requested redraw may take, counted from the end of the frame that asked for it.
pub(crate) const REDRAW_WAIT: Duration = Duration::from_millis(250);

static LOSE: AtomicU32 = AtomicU32::new(0);

/// Test aid: the next `count` redraw requests are dropped, as if their messages were lost.
pub fn lose_redraws(count: u32) {
    LOSE.store(count, Ordering::Relaxed);
}

/// Whether this redraw request is one to drop.
pub(crate) fn take_lost() -> bool {
    LOSE.load(Ordering::Relaxed) > 0 && LOSE.fetch_sub(1, Ordering::Relaxed) > 0
}

/// What to do about a redraw that has not come within [`REDRAW_WAIT`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Rescue {
    /// Ask for it again.
    Ask,
    /// Update the app without it.
    Update,
}

/// Counts the waits that ended without a redraw.
#[derive(Default)]
pub(crate) struct LostRedraws {
    in_a_row: u32,
    total: u32,
}

impl LostRedraws {
    /// A redraw came.
    pub(crate) fn came(&mut self) {
        self.in_a_row = 0;
    }

    /// A wait ended without a redraw: what to do, and the count so far where it is to be
    /// logged (the 1st, 2nd, 4th, 8th and so on, so a window that gets none fills no log).
    pub(crate) fn missed(&mut self) -> (Rescue, Option<u32>) {
        self.in_a_row = self.in_a_row.saturating_add(1);
        self.total = self.total.saturating_add(1);
        let rescue = if self.in_a_row == 1 { Rescue::Ask } else { Rescue::Update };
        (rescue, self.total.is_power_of_two().then_some(self.total))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_missed_redraw_is_asked_for_again_and_the_next_ones_are_done_without() {
        let mut lost = LostRedraws::default();
        assert_eq!(lost.missed(), (Rescue::Ask, Some(1)));
        assert_eq!(lost.missed(), (Rescue::Update, Some(2)));
        assert_eq!(lost.missed(), (Rescue::Update, None));
        lost.came();
        assert_eq!(lost.missed(), (Rescue::Ask, Some(4)));
    }

    #[test]
    fn as_many_requests_are_dropped_as_asked() {
        assert!(!take_lost());
        lose_redraws(2);
        assert!(take_lost() && take_lost());
        assert!(!take_lost());
    }
}
