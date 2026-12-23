// SPDX-License-Identifier: AGPL-3.0-only
//! Protocol versions and negotiation.

use std::fmt;

/// A protocol version. `0` is pre-release with no compatibility promise; peers must run the
/// same commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProtocolVersion(u16);

impl ProtocolVersion {
    /// Version of this build.
    pub const CURRENT: Self = Self(0);

    /// Wraps a number.
    #[must_use]
    pub const fn new(value: u16) -> Self {
        Self(value)
    }

    /// Wire number.
    #[must_use]
    pub const fn get(self) -> u16 {
        self.0
    }
}

impl fmt::Display for ProtocolVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "v{}", self.0)
    }
}

/// Inclusive version range of a peer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VersionRange {
    min: ProtocolVersion,
    max: ProtocolVersion,
}

impl VersionRange {
    /// An announced range; `None` if `min > max`, a malformed message.
    #[must_use]
    pub const fn new(min: ProtocolVersion, max: ProtocolVersion) -> Option<Self> {
        if min.0 > max.0 { None } else { Some(Self { min, max }) }
    }

    /// Range of this build: only [`ProtocolVersion::CURRENT`].
    #[must_use]
    pub const fn current() -> Self {
        Self { min: ProtocolVersion::CURRENT, max: ProtocolVersion::CURRENT }
    }

    /// Lowest version.
    #[must_use]
    pub const fn min(self) -> ProtocolVersion {
        self.min
    }

    /// Highest version.
    #[must_use]
    pub const fn max(self) -> ProtocolVersion {
        self.max
    }

    /// Highest common version. On `None` the caller refuses, never using a version outside both
    /// ranges.
    #[must_use]
    pub fn negotiate(self, other: Self) -> Option<ProtocolVersion> {
        let low = self.min.max(other.min);
        let high = self.max.min(other.max);
        (low <= high).then_some(high)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn range(min: u16, max: u16) -> VersionRange {
        VersionRange::new(ProtocolVersion::new(min), ProtocolVersion::new(max)).unwrap()
    }

    #[test]
    fn picks_the_highest_common_version() {
        assert_eq!(range(1, 5).negotiate(range(3, 9)), Some(ProtocolVersion::new(5)));
        assert_eq!(range(3, 9).negotiate(range(1, 5)), Some(ProtocolVersion::new(5)));
    }

    #[test]
    fn disjoint_ranges_do_not_connect() {
        assert_eq!(range(1, 2).negotiate(range(3, 4)), None);
    }

    #[test]
    fn touching_ranges_agree_on_the_shared_version() {
        assert_eq!(range(1, 3).negotiate(range(3, 4)), Some(ProtocolVersion::new(3)));
    }

    #[test]
    fn an_inverted_range_is_refused() {
        assert!(VersionRange::new(ProtocolVersion::new(2), ProtocolVersion::new(1)).is_none());
    }

    #[test]
    fn the_number_on_the_wire_is_the_one_that_was_given() {
        for value in [0u16, 1, 7, 255, u16::MAX] {
            assert_eq!(ProtocolVersion::new(value).get(), value);
        }
        assert_eq!(ProtocolVersion::CURRENT.get(), 0);
    }

    #[test]
    fn displays_with_a_prefix() {
        assert_eq!(ProtocolVersion::new(7).to_string(), "v7");
    }

    proptest! {
        #[test]
        fn the_result_lies_in_both_ranges_and_is_symmetric(
            a in 0u16..50, b in 0u16..50, c in 0u16..50, d in 0u16..50,
        ) {
            let (a_min, a_max) = (a.min(b), a.max(b));
            let (b_min, b_max) = (c.min(d), c.max(d));
            let left = range(a_min, a_max);
            let right = range(b_min, b_max);
            prop_assert_eq!(left.negotiate(right), right.negotiate(left));
            if let Some(version) = left.negotiate(right) {
                prop_assert!(left.min() <= version && version <= left.max());
                prop_assert!(right.min() <= version && version <= right.max());
            }
        }
    }
}
