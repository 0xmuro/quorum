// SPDX-License-Identifier: AGPL-3.0-only
//! The relay admission ticket: record and layout, not the signature, which is made and checked over
//! [`Ticket::signed_message`].
//!
//! The record has a fixed length and no algorithm field: the version names the signing algorithm,
//! as in PASETO. Anything else is refused before reading. The Elixir control plane reads the same
//! bytes; both read `spec/test-vectors/ticket.json`.

use crate::RoomId;

/// Ticket length in bytes.
pub const LEN: usize = 160;
/// The only version.
pub const VERSION: u8 = 1;
/// Domain label signed before the body, so that signatures made for other uses of the same key
/// cannot pass as tickets.
pub const LABEL: &[u8; 22] = b"quorum relay ticket v1";
/// Length before the signature.
pub const BODY_LEN: usize = 96;
/// Ed25519 signature length.
pub const SIGNATURE_LEN: usize = 64;
/// Signed length: label and body.
pub const SIGNED_LEN: usize = LABEL.len() + BODY_LEN;
/// Maximum ticket term in seconds; longer is refused even if signed.
pub const MAX_LIFETIME_S: u16 = 120;
/// Seconds before issue at which a ticket is already accepted, for clock skew.
pub const SKEW_S: u64 = 10;

/// Contents of a ticket.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ticket {
    /// Issuer key that signed it.
    pub key_id: u32,
    /// Relay it is for.
    pub relay: [u8; 16],
    /// Room it opens; the relay takes the room only from here.
    pub room: RoomId,
    /// SHA-256 of the certificate of the participant's connection.
    pub fingerprint: [u8; 32],
    /// Issue time in Unix seconds.
    pub issued_at: u64,
    /// Term in seconds, 1 to [`MAX_LIFETIME_S`].
    pub lifetime: u16,
    /// Random id; a ticket is used once.
    pub id: [u8; 16],
}

/// Why bytes are not a ticket. Variants carry none of the untrusted bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TicketError {
    /// Not exactly [`LEN`] bytes.
    #[error("a ticket has {LEN} bytes")]
    Length,
    /// Unknown version.
    #[error("unknown ticket version")]
    Version,
    /// A reserved flag is set.
    #[error("a reserved flag is set")]
    Flags,
    /// Term zero or above the maximum.
    #[error("the term of a ticket is from 1 to {MAX_LIFETIME_S} seconds")]
    Lifetime,
}

/// Where a time stands relative to a ticket's life.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Moment {
    /// More than [`SKEW_S`] seconds before issue.
    NotYet,
    /// Within the term.
    Valid,
    /// Expired.
    Over,
}

/// `N` bytes at `at`, if present.
fn array<const N: usize>(bytes: &[u8], at: usize) -> Option<[u8; N]> {
    bytes.get(at..at + N)?.try_into().ok()
}

impl Ticket {
    /// Decodes a ticket and its signature. The signature is not checked.
    ///
    /// # Errors
    ///
    /// [`TicketError`] unless it is a version 1 ticket of the right length with a term in range.
    pub fn decode(bytes: &[u8]) -> Result<(Self, [u8; SIGNATURE_LEN]), TicketError> {
        if bytes.len() != LEN {
            return Err(TicketError::Length);
        }
        if bytes.first() != Some(&VERSION) {
            return Err(TicketError::Version);
        }
        if bytes.get(1) != Some(&0) {
            return Err(TicketError::Flags);
        }
        let read = || -> Option<(Self, [u8; SIGNATURE_LEN])> {
            let ticket = Self {
                key_id: u32::from_be_bytes(array(bytes, 2)?),
                relay: array(bytes, 6)?,
                room: RoomId::from_bytes(array(bytes, 22)?),
                fingerprint: array(bytes, 38)?,
                issued_at: u64::from_be_bytes(array(bytes, 70)?),
                lifetime: u16::from_be_bytes(array(bytes, 78)?),
                id: array(bytes, 80)?,
            };
            Some((ticket, array(bytes, BODY_LEN)?))
        };
        let (ticket, signature) = read().ok_or(TicketError::Length)?;
        if ticket.lifetime == 0 || ticket.lifetime > MAX_LIFETIME_S {
            return Err(TicketError::Lifetime);
        }
        Ok((ticket, signature))
    }

    /// The part before the signature.
    #[must_use]
    pub fn body(&self) -> [u8; BODY_LEN] {
        let mut out = [0u8; BODY_LEN];
        let mut at = 0;
        let mut put = |bytes: &[u8]| {
            if let Some(slot) = out.get_mut(at..at + bytes.len()) {
                slot.copy_from_slice(bytes);
            }
            at += bytes.len();
        };
        put(&[VERSION, 0]);
        put(&self.key_id.to_be_bytes());
        put(&self.relay);
        put(self.room.as_bytes());
        put(&self.fingerprint);
        put(&self.issued_at.to_be_bytes());
        put(&self.lifetime.to_be_bytes());
        put(&self.id);
        out
    }

    /// Signed bytes: [`LABEL`] and the body.
    #[must_use]
    pub fn signed_message(&self) -> [u8; SIGNED_LEN] {
        let mut out = [0u8; SIGNED_LEN];
        let (label, body) = out.split_at_mut(LABEL.len());
        label.copy_from_slice(LABEL);
        body.copy_from_slice(&self.body());
        out
    }

    /// The ticket with a signature over [`Ticket::signed_message`].
    #[must_use]
    pub fn encode(&self, signature: &[u8; SIGNATURE_LEN]) -> [u8; LEN] {
        let mut out = [0u8; LEN];
        let (body, tail) = out.split_at_mut(BODY_LEN);
        body.copy_from_slice(&self.body());
        tail.copy_from_slice(signature);
        out
    }

    /// Second at which it expires.
    #[must_use]
    pub fn expires_at(&self) -> u64 {
        self.issued_at.saturating_add(u64::from(self.lifetime))
    }

    /// Status at `now` (Unix seconds): valid from [`SKEW_S`] before issue to the end of the term.
    #[must_use]
    pub fn moment(&self, now: u64) -> Moment {
        if now.saturating_add(SKEW_S) < self.issued_at {
            Moment::NotYet
        } else if now >= self.expires_at() {
            Moment::Over
        } else {
            Moment::Valid
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn some() -> Ticket {
        Ticket {
            key_id: 7,
            relay: [1; 16],
            room: RoomId::from_bytes([2; 16]),
            fingerprint: [3; 32],
            issued_at: 1_800_000_000,
            lifetime: 30,
            id: [4; 16],
        }
    }

    #[test]
    fn a_ticket_is_written_in_the_layout_the_decision_names() {
        let bytes = some().encode(&[9; SIGNATURE_LEN]);
        assert_eq!(bytes.len(), LEN);
        assert_eq!(&bytes[..2], &[1, 0]);
        assert_eq!(&bytes[2..6], &7u32.to_be_bytes());
        assert_eq!(&bytes[6..22], &[1; 16]);
        assert_eq!(&bytes[22..38], &[2; 16]);
        assert_eq!(&bytes[38..70], &[3; 32]);
        assert_eq!(&bytes[70..78], &1_800_000_000u64.to_be_bytes());
        assert_eq!(&bytes[78..80], &30u16.to_be_bytes());
        assert_eq!(&bytes[80..96], &[4; 16]);
        assert_eq!(&bytes[96..], &[9; 64]);
    }

    #[test]
    fn what_is_signed_names_its_use_before_the_body() {
        let message = some().signed_message();
        assert_eq!(&message[..22], b"quorum relay ticket v1");
        assert_eq!(&message[22..], &some().body());
    }

    #[test]
    fn the_edges_of_the_term() {
        let ticket = some();
        assert_eq!(ticket.moment(ticket.issued_at - 11), Moment::NotYet);
        assert_eq!(ticket.moment(ticket.issued_at - 10), Moment::Valid);
        assert_eq!(ticket.moment(ticket.issued_at + 29), Moment::Valid);
        assert_eq!(ticket.moment(ticket.issued_at + 30), Moment::Over);
        // No overflow at extreme times.
        let late = Ticket { issued_at: u64::MAX, ..ticket };
        assert_eq!(late.expires_at(), u64::MAX);
        assert_eq!(late.moment(0), Moment::NotYet);
    }

    #[test]
    fn every_length_but_one_is_refused() {
        let bytes = some().encode(&[0; SIGNATURE_LEN]);
        for length in (0..LEN).chain(LEN + 1..LEN + 3) {
            let candidate: Vec<u8> = bytes.iter().copied().cycle().take(length).collect();
            assert_eq!(Ticket::decode(&candidate), Err(TicketError::Length), "length {length}");
        }
    }

    proptest! {
        #[test]
        fn what_is_written_is_read_back(
            key_id: u32, relay: [u8; 16], room: [u8; 16], fingerprint: [u8; 32],
            issued_at: u64, lifetime in 1..=MAX_LIFETIME_S, id: [u8; 16], signature: [u8; 64],
        ) {
            let ticket = Ticket { key_id, relay, room: RoomId::from_bytes(room), fingerprint, issued_at, lifetime, id };
            prop_assert_eq!(Ticket::decode(&ticket.encode(&signature)), Ok((ticket, signature)));
        }

        #[test]
        fn nothing_panics_on_any_bytes(bytes in proptest::collection::vec(any::<u8>(), 0..400)) {
            // Any bytes: no panic, and a successful read encodes back identically.
            if let Ok((ticket, signature)) = Ticket::decode(&bytes) {
                let written = ticket.encode(&signature);
                prop_assert_eq!(written.as_slice(), bytes.as_slice());
            }
        }
    }
}
