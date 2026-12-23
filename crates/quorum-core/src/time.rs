// SPDX-License-Identifier: AGPL-3.0-only
//! Host-supplied time.

/// Milliseconds of a host monotonic clock; only differences matter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Timestamp(u64);

impl Timestamp {
    /// Wraps a clock reading in milliseconds.
    #[must_use]
    pub const fn from_millis(millis: u64) -> Self {
        Self(millis)
    }

    /// Milliseconds.
    #[must_use]
    pub const fn as_millis(self) -> u64 {
        self.0
    }

    /// Saturating addition of a span.
    #[must_use]
    pub const fn after_millis(self, span: u64) -> Self {
        Self(self.0.saturating_add(span))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reading_comes_back_as_it_went_in() {
        for millis in [0, 1, 999, u64::MAX] {
            assert_eq!(Timestamp::from_millis(millis).as_millis(), millis);
        }
    }

    #[test]
    fn a_span_is_added_and_saturates_at_the_end_of_time() {
        assert_eq!(Timestamp::from_millis(5).after_millis(7).as_millis(), 12);
        assert_eq!(Timestamp::from_millis(u64::MAX - 1).after_millis(10).as_millis(), u64::MAX);
    }
}
