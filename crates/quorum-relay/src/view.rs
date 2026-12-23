// SPDX-License-Identifier: AGPL-3.0-only
//! Data channel messages between a participant and the relay, of fixed binary shapes. The page says
//! how much of each slot it wants (tile size, visibility); the relay says what each slot carries,
//! which are paused for bandwidth and which own layers are wanted, so the page can stop the others.
//! Since version 2 the page also names whose screen it wants on its screen line, and the relay says
//! what it carries.
//!
//! The channel is inside DTLS and outside frame encryption: the relay learns nothing it could not
//! infer from forwarding, and nothing it sends can open a frame.

use crate::router::{LAYERS, SLOTS};

/// Channel label; others are ignored.
pub const LABEL: &str = "quorum-view";

/// Layer rids, lowest first, as in `sendEncodings`.
pub const RIDS: [&str; LAYERS] = ["l", "m", "h"];

/// Version byte of every message. Version 1, without screens, was never released and is not read.
pub const VERSION: u8 = 2;

/// First byte of a ticket renewal: a connection lives while its page brings tickets, which only
/// members of the current epoch can get. No version uses this byte.
pub const RENEW: u8 = b'R';

/// A renewal message: `RENEW` then the ticket bytes.
#[must_use]
pub fn read_renewal(message: &[u8]) -> Option<&[u8; quorum_proto::ticket::LEN]> {
    let (&kind, ticket) = message.split_first()?;
    if kind != RENEW {
        return None;
    }
    ticket.try_into().ok()
}

/// "No screen" byte for the wanted slot.
pub const NO_SCREEN: u8 = 0xff;

/// What a slot carries, in [`Told`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Carried {
    /// No sender, or no picture wanted.
    Nothing,
    /// A layer, lowest 0.
    Layer(u8),
    /// Wanted, but bandwidth is insufficient for the lowest layer.
    Paused,
}

impl Carried {
    const fn byte(self) -> u8 {
        match self {
            Self::Nothing => 0,
            // The lowest layer is 1.
            Self::Layer(layer) => layer.saturating_add(1),
            Self::Paused => 0xff,
        }
    }
}

/// The page's wishes: per slot the highest layer from 1 (0 for none), and the screen slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wants {
    pub caps: [u8; SLOTS],
    pub screen: Option<u8>,
}

/// Parses `VERSION, n, cap * n, screen` with `n` at most [`SLOTS`], caps at most [`LAYERS`] and
/// `screen` a slot below [`SLOTS`] or [`NO_SCREEN`]; slots beyond `n` want everything.
#[must_use]
pub fn read_wants(message: &[u8]) -> Option<Wants> {
    let (&version, rest) = message.split_first()?;
    let (&count, rest) = rest.split_first()?;
    let (&screen, caps) = rest.split_last()?;
    if version != VERSION || usize::from(count) != caps.len() || caps.len() > SLOTS {
        return None;
    }
    let screen = match screen {
        NO_SCREEN => None,
        slot if usize::from(slot) < SLOTS => Some(slot),
        _ => return None,
    };
    let most = u8::try_from(LAYERS).ok()?;
    let mut wants = [most; SLOTS];
    for (want, &cap) in wants.iter_mut().zip(caps) {
        if cap > most {
            return None;
        }
        *want = cap;
    }
    Some(Wants { caps: wants, screen })
}

/// Message to a page: `VERSION, wanted, n, carried * n, screen`. Bit `i` of `wanted`: somebody
/// needs own layer `i`. `screen`: nothing, the screen or paused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Told {
    pub wanted: u8,
    pub count: u8,
    pub carried: [Carried; SLOTS],
    pub screen: Carried,
}

impl Told {
    /// The message bytes.
    #[must_use]
    pub fn bytes(&self) -> ([u8; 4 + SLOTS], usize) {
        let count = usize::from(self.count).min(SLOTS);
        let head = [VERSION, self.wanted, u8::try_from(count).unwrap_or(0)];
        let body = self.carried.iter().take(count).map(|c| c.byte());
        let tail = std::iter::once(self.screen.byte());
        let mut out = [0u8; 4 + SLOTS];
        for (byte, value) in out.iter_mut().zip(head.into_iter().chain(body).chain(tail)) {
            *byte = value;
        }
        (out, 4 + count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_says_what_it_wants_of_each_slot_and_the_rest_want_all() {
        let wants = read_wants(&[2, 3, 0, 1, 3, NO_SCREEN]).unwrap();
        assert_eq!(wants.caps, [0, 1, 3, 3, 3, 3, 3]);
        assert_eq!(wants.screen, None);
        assert_eq!(read_wants(&[2, 0, NO_SCREEN]).map(|w| w.caps), Some([3; SLOTS]));
        // Every slot given.
        assert_eq!(read_wants(&[2, 7, 1, 1, 1, 1, 1, 1, 1, 0]).map(|w| w.caps), Some([1; SLOTS]));
    }

    #[test]
    fn a_page_names_the_slot_whose_screen_it_wants() {
        assert_eq!(read_wants(&[2, 1, 2, 0]).map(|w| w.screen), Some(Some(0)));
        assert_eq!(read_wants(&[2, 0, 6]).map(|w| w.screen), Some(Some(6)));
    }

    #[test]
    fn anything_of_another_shape_is_not_a_message() {
        for bad in [
            &[][..],
            &[2],
            &[2, 0],
            &[1, 0, NO_SCREEN],
            &[2, 1, 1],
            &[2, 2, 1, NO_SCREEN],
            &[2, 1, 1, 1, NO_SCREEN],
            &[2, 1, 4, NO_SCREEN],
            &[2, 0, 7],
            &[2, 0, 0xfe],
            &[2, 8, 1, 1, 1, 1, 1, 1, 1, 1, NO_SCREEN],
        ] {
            assert_eq!(read_wants(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn the_relay_says_what_each_slot_and_the_screen_line_carry() {
        let mut carried = [Carried::Nothing; SLOTS];
        carried[0] = Carried::Layer(2);
        carried[1] = Carried::Paused;
        let told = Told { wanted: 0b011, count: 3, carried, screen: Carried::Layer(0) };
        let (bytes, len) = told.bytes();
        assert_eq!(&bytes[..len], &[2, 0b011, 3, 3, 0xff, 0, 1]);
        let told = Told { screen: Carried::Paused, count: 0, ..told };
        let (bytes, len) = told.bytes();
        assert_eq!(&bytes[..len], &[2, 0b011, 0, 0xff]);
    }

    proptest::proptest! {
        #[test]
        fn reading_never_panics_and_keeps_to_the_layers_and_the_slots(message in proptest::collection::vec(0u8..=255, 0..20)) {
            if let Some(wants) = read_wants(&message) {
                proptest::prop_assert!(wants.caps.iter().all(|w| usize::from(*w) <= LAYERS));
                proptest::prop_assert!(wants.screen.is_none_or(|s| usize::from(s) < SLOTS));
            }
        }
    }
}
