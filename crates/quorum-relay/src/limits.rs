// SPDX-License-Identifier: AGPL-3.0-only
//! What the relay refuses to examine.
//!
//! Parsing a 200 KB offer can cost 0.4 s of a core and a signature check 26 µs. So the order is:
//! the attempt rate per address (here, before reading), size and shape (here), the signature
//! (`admission`), then the library. No clock: the host passes the time.

use std::collections::HashMap;
use std::net::IpAddr;

/// Maximum offer size; a real offer of eight participants is 55 KB.
pub const OFFER_MAX_BYTES: usize = 96 * 1024;

/// Maximum `m=` lines: one sending audio and video each, a pair per slot, the data channel, and the
/// sent and received screen.
pub const OFFER_MAX_MEDIA: usize = 2 + 2 * crate::router::SLOTS + 1 + 2;

/// Maximum request size: offer, ticket and headers.
pub const REQUEST_MAX_BYTES: usize = OFFER_MAX_BYTES + 2 * 1024;

/// Why an offer is not examined.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TooBig {
    /// Longer than [`OFFER_MAX_BYTES`].
    #[error("the offer is too long")]
    Long,
    /// More `m=` lines than [`OFFER_MAX_MEDIA`].
    #[error("the offer has too many media lines")]
    Media,
}

/// Whether an offer is small enough to parse, in one pass bounded by the limit.
///
/// # Errors
///
/// The first limit exceeded.
pub fn check_offer(offer: &str) -> Result<(), TooBig> {
    if offer.len() > OFFER_MAX_BYTES {
        return Err(TooBig::Long);
    }
    let media = offer.split('\n').filter(|line| line.starts_with("m=")).count();
    if media > OFFER_MAX_MEDIA { Err(TooBig::Media) } else { Ok(()) }
}

/// Attempts an address has at once, a room of eight behind one address; then one per refill.
pub const BURST: u32 = 8;

/// Time for one attempt to return.
pub const REFILL_MS: u64 = 1_000;

/// Maximum remembered addresses. If all tried within `BURST × REFILL_MS`, unknown addresses are
/// refused for up to 8 seconds.
pub const MAX_SOURCES: usize = 16_384;

/// One source: an IPv4 address, or the /64 of IPv6 that a subscriber gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Source(u128);

impl From<IpAddr> for Source {
    fn from(address: IpAddr) -> Self {
        Self(match address {
            // Bit 32 is set in every IPv6 source and in no IPv4 one.
            IpAddr::V4(v4) => u128::from(u32::from(v4)),
            IpAddr::V6(v6) => (u128::from(v6) >> 64) << 64 | (1u128 << 32),
        })
    }
}

#[derive(Clone, Copy, Debug)]
struct Bucket {
    /// Attempts left in thousandths, for exact refill.
    left: u64,
    at_ms: u64,
}

/// Attempt rate per source, checked before reading input.
#[derive(Debug)]
pub struct Attempts {
    sources: HashMap<Source, Bucket>,
    /// Burst size; [`BURST`] unless the host sets another (tests with many joins).
    burst: u32,
}

impl Default for Attempts {
    fn default() -> Self {
        Self::new()
    }
}

impl Attempts {
    /// An empty table with [`BURST`] attempts.
    #[must_use]
    pub fn new() -> Self {
        Self::with_burst(BURST)
    }

    /// An empty table with `burst` attempts.
    #[must_use]
    pub fn with_burst(burst: u32) -> Self {
        Self { sources: HashMap::new(), burst: burst.max(1) }
    }

    /// Number of remembered sources.
    #[must_use]
    pub fn len(&self) -> usize {
        self.sources.len()
    }

    /// Whether none is remembered.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.sources.is_empty()
    }

    /// Whether `source` may try at `now_ms` (monotonic). Only allowed attempts are counted, so
    /// refusals do not prolong the wait.
    pub fn allow(&mut self, source: Source, now_ms: u64) -> bool {
        let full = u64::from(self.burst) * 1_000;
        if !self.sources.contains_key(&source) && self.sources.len() >= MAX_SOURCES {
            self.sweep(now_ms);
            if self.sources.len() >= MAX_SOURCES {
                return false;
            }
        }
        let bucket = self.sources.entry(source).or_insert(Bucket { left: full, at_ms: now_ms });
        if now_ms < bucket.at_ms {
            // Penalized: nothing returns until the penalty ends.
            return false;
        }
        let gained = now_ms.saturating_sub(bucket.at_ms).saturating_mul(1_000) / REFILL_MS;
        bucket.left = bucket.left.saturating_add(gained).min(full);
        bucket.at_ms = now_ms;
        if bucket.left >= 1_000 {
            bucket.left -= 1_000;
            true
        } else {
            false
        }
    }

    /// Blocks `source` for `ms`, after its input panicked the library.
    pub fn penalize(&mut self, source: Source, now_ms: u64, ms: u64) {
        if !self.sources.contains_key(&source) && self.sources.len() >= MAX_SOURCES {
            self.sweep(now_ms);
            if self.sources.len() >= MAX_SOURCES {
                return;
            }
        }
        self.sources.insert(source, Bucket { left: 0, at_ms: now_ms.saturating_add(ms) });
    }

    /// Forgets sources whose attempts have all returned.
    pub fn sweep(&mut self, now_ms: u64) {
        let full = u64::from(self.burst) * 1_000;
        self.sources.retain(|_, bucket| {
            if now_ms < bucket.at_ms {
                return true;
            }
            let gained = now_ms.saturating_sub(bucket.at_ms).saturating_mul(1_000) / REFILL_MS;
            bucket.left.saturating_add(gained) < full
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};

    fn v4(last: u8) -> Source {
        Source::from(IpAddr::V4(Ipv4Addr::new(192, 0, 2, last)))
    }

    #[test]
    fn an_offer_at_the_limit_is_looked_at_and_one_over_it_is_not() {
        let line = "m=audio 9 UDP/TLS/RTP/SAVPF 111\r\n";
        assert_eq!(check_offer(&line.repeat(OFFER_MAX_MEDIA)), Ok(()));
        assert_eq!(check_offer(&line.repeat(OFFER_MAX_MEDIA + 1)), Err(TooBig::Media));
        assert_eq!(check_offer(&"a".repeat(OFFER_MAX_BYTES)), Ok(()));
        assert_eq!(check_offer(&"a".repeat(OFFER_MAX_BYTES + 1)), Err(TooBig::Long));
        assert_eq!(check_offer(""), Ok(()));
    }

    #[test]
    fn a_line_that_only_contains_m_equals_is_not_a_media_line() {
        let text = "a=x:m=audio\r\n".repeat(100);
        assert_eq!(check_offer(&text), Ok(()));
    }

    #[test]
    fn an_address_has_a_burst_and_then_one_a_second() {
        let mut attempts = Attempts::new();
        for _ in 0..BURST {
            assert!(attempts.allow(v4(1), 0));
        }
        assert!(!attempts.allow(v4(1), 0));
        assert!(!attempts.allow(v4(1), 900), "a refused try does not shorten the wait");
        assert!(attempts.allow(v4(1), 1_000));
        assert!(!attempts.allow(v4(1), 1_500));
        assert!(attempts.allow(v4(1), 2_000));
        // Another address is unaffected.
        assert!(attempts.allow(v4(2), 0));
    }

    #[test]
    fn a_penalty_keeps_an_address_away_and_then_it_starts_again_with_nothing_banked() {
        let mut attempts = Attempts::new();
        assert!(attempts.allow(v4(1), 0));
        attempts.penalize(v4(1), 10, 60_000);
        assert!(!attempts.allow(v4(1), 20));
        assert!(!attempts.allow(v4(1), 59_999));
        // After a minute attempts return one per second.
        assert!(!attempts.allow(v4(1), 60_010));
        assert!(attempts.allow(v4(1), 61_100));
        // Another address is unaffected, and an unknown one can be penalized.
        assert!(attempts.allow(v4(2), 0));
        attempts.penalize(v4(3), 0, 1_000);
        assert!(!attempts.allow(v4(3), 500));
    }

    #[test]
    fn the_refill_never_passes_the_burst() {
        let mut attempts = Attempts::new();
        assert!(attempts.allow(v4(1), 0));
        for _ in 0..BURST {
            assert!(attempts.allow(v4(1), 10_000_000));
        }
        assert!(!attempts.allow(v4(1), 10_000_000));
    }

    #[test]
    fn the_memory_is_bounded_and_an_unknown_address_waits_while_all_are_busy() {
        let mut attempts = Attempts::new();
        for at in 0..MAX_SOURCES {
            let at = u32::try_from(at).expect("fits");
            assert!(attempts.allow(Source::from(IpAddr::V4(Ipv4Addr::from(at + 1))), 0));
        }
        assert_eq!(attempts.len(), MAX_SOURCES);
        let stranger = Source::from(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 9)));
        assert!(!attempts.allow(stranger, 1));
        // Once attempts return they are forgotten and the stranger is admitted.
        assert!(attempts.allow(stranger, u64::from(BURST) * 1_000 + 10_000));
        assert_eq!(attempts.len(), 1);
    }

    #[test]
    fn one_subscriber_with_a_whole_64_is_one_source_and_v4_is_not_a_v6_prefix() {
        let a = Source::from(IpAddr::V6(Ipv6Addr::new(0x2001, 0xdb8, 1, 2, 3, 4, 5, 6)));
        let b = Source::from(IpAddr::V6(Ipv6Addr::new(0x2001, 0xdb8, 1, 2, 9, 9, 9, 9)));
        let c = Source::from(IpAddr::V6(Ipv6Addr::new(0x2001, 0xdb8, 1, 3, 3, 4, 5, 6)));
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_ne!(v4(1), Source::from(IpAddr::V6(Ipv6Addr::UNSPECIFIED)));
    }
}
