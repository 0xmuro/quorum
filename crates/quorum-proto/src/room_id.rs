// SPDX-License-Identifier: AGPL-3.0-only
//! Room identifier.

use std::fmt;
use std::str::FromStr;

/// Length in bytes.
const BYTES: usize = 16;
/// Length of the lowercase hex text.
const TEXT_LEN: usize = BYTES * 2;

/// A 128-bit room id written as 32 lowercase hex digits.
///
/// Only one spelling is accepted, so policies, log filters and rate limits never see one room as
/// two.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RoomId([u8; BYTES]);

/// Why a text is not a [`RoomId`]. Variants never carry the untrusted text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ParseRoomIdError {
    /// Not exactly 32 bytes.
    #[error("a room id has {TEXT_LEN} characters")]
    Length,
    /// A character other than `0-9a-f`.
    #[error("a room id has only the characters 0-9 and a-f")]
    Character,
}

impl RoomId {
    /// An id from caller-supplied random bytes.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; BYTES]) -> Self {
        Self(bytes)
    }

    /// Raw bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; BYTES] {
        &self.0
    }
}

/// Value of a lowercase hex digit.
const fn digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}

impl FromStr for RoomId {
    type Err = ParseRoomIdError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let bytes = text.as_bytes();
        if bytes.len() != TEXT_LEN {
            return Err(ParseRoomIdError::Length);
        }
        let (pairs, rest) = bytes.as_chunks::<2>();
        if !rest.is_empty() {
            return Err(ParseRoomIdError::Length);
        }
        let mut out = [0u8; BYTES];
        for (slot, [high, low]) in out.iter_mut().zip(pairs) {
            let (Some(high), Some(low)) = (digit(*high), digit(*low)) else {
                return Err(ParseRoomIdError::Character);
            };
            *slot = (high << 4) | low;
        }
        Ok(Self(out))
    }
}

impl fmt::Display for RoomId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl fmt::Debug for RoomId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RoomId({self})")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const SAMPLE: &str = "00112233445566778899aabbccddeeff";

    #[test]
    fn parses_and_prints_the_same_text() {
        let id: RoomId = SAMPLE.parse().unwrap();
        assert_eq!(id.to_string(), SAMPLE);
        assert_eq!(id.as_bytes()[0], 0x00);
        assert_eq!(id.as_bytes()[15], 0xff);
    }

    #[test]
    fn refuses_a_wrong_length() {
        assert_eq!("".parse::<RoomId>(), Err(ParseRoomIdError::Length));
        assert_eq!(SAMPLE.get(..31).unwrap().parse::<RoomId>(), Err(ParseRoomIdError::Length));
        assert_eq!(format!("{SAMPLE}0").parse::<RoomId>(), Err(ParseRoomIdError::Length));
    }

    #[test]
    fn refuses_uppercase_so_that_one_room_has_one_spelling() {
        let upper = SAMPLE.to_uppercase();
        assert_eq!(upper.parse::<RoomId>(), Err(ParseRoomIdError::Character));
    }

    #[test]
    fn refuses_signs_and_spaces_that_from_str_radix_would_take() {
        let plus = format!("+f{}", SAMPLE.get(2..).unwrap());
        assert_eq!(plus.parse::<RoomId>(), Err(ParseRoomIdError::Character));
        let space = format!(" f{}", SAMPLE.get(2..).unwrap());
        assert_eq!(space.parse::<RoomId>(), Err(ParseRoomIdError::Character));
    }

    #[test]
    fn refuses_text_with_multibyte_characters_of_the_right_byte_length() {
        // 16 two-byte characters: 32 bytes, no digits.
        let text = "é".repeat(16);
        assert_eq!(text.len(), TEXT_LEN);
        assert_eq!(text.parse::<RoomId>(), Err(ParseRoomIdError::Character));
    }

    #[test]
    fn debug_shows_the_canonical_text() {
        let id: RoomId = SAMPLE.parse().unwrap();
        assert_eq!(format!("{id:?}"), format!("RoomId({SAMPLE})"));
    }

    #[test]
    fn the_error_does_not_quote_the_input() {
        let secret = "SECRET-MARKER-NOT-A-ROOM-ID-XXXXXXXXXXXX";
        let message = secret.parse::<RoomId>().unwrap_err().to_string();
        assert!(!message.contains("SECRET"));
    }

    proptest! {
        #[test]
        fn text_round_trips(bytes in any::<[u8; 16]>()) {
            let id = RoomId::from_bytes(bytes);
            prop_assert_eq!(id.to_string().parse::<RoomId>(), Ok(id));
        }

        /// The parser never panics and accepts only canonical text.
        #[test]
        fn what_is_accepted_is_the_canonical_spelling(
            // Also near-miss texts, which random input rarely gives.
            text in prop_oneof![".*", "[0-9a-fA-F]{32}", "[0-9a-f+ -]{32}", "[0-9a-f]{30,34}"],
        ) {
            if let Ok(id) = text.parse::<RoomId>() {
                prop_assert_eq!(id.to_string(), text);
            }
        }
    }
}
