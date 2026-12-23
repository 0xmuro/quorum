// SPDX-License-Identifier: AGPL-3.0-only
//! Accepted frame counters, against replay.

use crate::Error;

/// How many counters below the highest are remembered.
const WINDOW: u64 = 128;

/// Sliding window of the last 128 accepted counters, without allocation.
///
/// Call [`ReplayWindow::check`] before decryption and [`ReplayWindow::accept`] only after
/// authentication, so a forged frame cannot move the window.
#[derive(Clone, Copy, Debug, Default)]
pub struct ReplayWindow {
    highest: Option<u64>,
    /// Bit `i`: counter `highest - i` was accepted.
    seen: u128,
}

impl ReplayWindow {
    /// An empty window.
    #[must_use]
    pub const fn new() -> Self {
        Self { highest: None, seen: 0 }
    }

    /// Whether `counter` may still be accepted.
    ///
    /// # Errors
    ///
    /// [`Error::Replay`] or [`Error::TooOld`].
    pub fn check(&self, counter: u64) -> Result<(), Error> {
        let Some(highest) = self.highest else { return Ok(()) };
        let Some(behind) = highest.checked_sub(counter) else { return Ok(()) };
        if behind >= WINDOW {
            return Err(Error::TooOld);
        }
        if self.seen >> behind & 1 == 1 { Err(Error::Replay) } else { Ok(()) }
    }

    /// Records an authenticated counter.
    pub fn accept(&mut self, counter: u64) {
        match self.highest {
            Some(highest) if counter <= highest => {
                let behind = highest - counter;
                if behind < WINDOW {
                    self.seen |= 1u128 << behind;
                }
            }
            Some(highest) => {
                let advance = counter - highest;
                self.seen = if advance >= WINDOW { 1 } else { (self.seen << advance) | 1 };
                self.highest = Some(counter);
            }
            None => {
                self.highest = Some(counter);
                self.seen = 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn take(window: &mut ReplayWindow, counter: u64) -> Result<(), Error> {
        window.check(counter)?;
        window.accept(counter);
        Ok(())
    }

    #[test]
    fn a_counter_is_accepted_once() {
        let mut window = ReplayWindow::new();
        assert_eq!(take(&mut window, 10), Ok(()));
        assert_eq!(take(&mut window, 10), Err(Error::Replay));
    }

    #[test]
    fn frames_may_arrive_out_of_order_inside_the_window() {
        let mut window = ReplayWindow::new();
        for counter in [5, 3, 4, 100, 99, 50] {
            assert_eq!(take(&mut window, counter), Ok(()), "{counter}");
        }
        assert_eq!(take(&mut window, 99), Err(Error::Replay));
        assert_eq!(take(&mut window, 3), Err(Error::Replay));
    }

    #[test]
    fn a_counter_that_fell_out_of_the_window_is_too_old() {
        let mut window = ReplayWindow::new();
        assert_eq!(take(&mut window, 1_000), Ok(()));
        assert_eq!(take(&mut window, 1_000 - 127), Ok(()));
        assert_eq!(take(&mut window, 1_000 - 128), Err(Error::TooOld));
    }

    #[test]
    fn a_big_jump_forgets_everything_behind_it() {
        let mut window = ReplayWindow::new();
        assert_eq!(take(&mut window, 1), Ok(()));
        assert_eq!(take(&mut window, 1_000_000), Ok(()));
        assert_eq!(take(&mut window, 1), Err(Error::TooOld));
    }

    #[test]
    fn checking_does_not_change_the_window() {
        let mut window = ReplayWindow::new();
        assert_eq!(window.check(7), Ok(()));
        assert_eq!(window.check(7), Ok(()));
        window.accept(7);
        assert_eq!(window.check(7), Err(Error::Replay));
    }

    #[test]
    fn the_extreme_counters_do_not_overflow() {
        let mut window = ReplayWindow::new();
        assert_eq!(take(&mut window, 0), Ok(()));
        assert_eq!(take(&mut window, u64::MAX), Ok(()));
        assert_eq!(take(&mut window, u64::MAX), Err(Error::Replay));
        assert_eq!(take(&mut window, u64::MAX - 1), Ok(()));
    }

    #[test]
    fn accepting_a_counter_beyond_the_window_changes_nothing_and_does_not_panic() {
        // `accept` must work without `check`: a shift of the full window width would overflow.
        let mut window = ReplayWindow::new();
        window.accept(1_000);
        window.accept(1_000 - WINDOW); // exactly one window behind: forgotten, not recorded
        window.accept(1_000 - WINDOW - 1);
        assert_eq!(window.check(1_000), Err(Error::Replay));
        assert_eq!(window.check(1_000 - WINDOW), Err(Error::TooOld));
        assert_eq!(window.check(1_000 - 1), Ok(()));
        assert_eq!(window.check(1_000 - WINDOW + 1), Ok(()));
    }

    #[test]
    fn the_oldest_counter_still_in_the_window_is_remembered() {
        let mut window = ReplayWindow::new();
        window.accept(1_000);
        window.accept(1_000 - (WINDOW - 1));
        assert_eq!(window.check(1_000 - (WINDOW - 1)), Err(Error::Replay));
    }

    proptest! {
        /// The window agrees with a set for counters in reach.
        #[test]
        fn matches_a_reference_set(counters in proptest::collection::vec(0u64..300, 0..120)) {
            let mut window = ReplayWindow::new();
            let mut seen = std::collections::BTreeSet::new();
            let mut highest: Option<u64> = None;
            for counter in counters {
                let expected = match highest {
                    Some(h) if h >= counter && h - counter >= WINDOW => Err(Error::TooOld),
                    _ if seen.contains(&counter) => Err(Error::Replay),
                    _ => Ok(()),
                };
                let actual = take(&mut window, counter);
                prop_assert_eq!(actual, expected, "counter {}", counter);
                if actual.is_ok() {
                    seen.insert(counter);
                    highest = Some(highest.map_or(counter, |h| h.max(counter)));
                }
            }
        }
    }
}
