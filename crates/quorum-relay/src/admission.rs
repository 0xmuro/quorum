// SPDX-License-Identifier: AGPL-3.0-only
//! Admission to the relay.
//!
//! A participant brings a ticket and an offer. The ticket is checked first and the offer only after
//! it passes; the offer must show the certificate the ticket names on every certificate line. Only
//! a ticket that passes every check is marked used, so forged tickets cannot fill that memory.
//!
//! There are two steps because the relay has two places. [`Gate`] checks the ticket alone (record,
//! key, signature, relay, time) and keeps no state, so any thread can run it first. [`Used`] checks
//! the offer and remembers tickets in the thread that holds the ticket's room, so no memory is
//! shared and one room cannot fill another's. [`Admission`] combines both for one place and for
//! tests.

use std::collections::HashMap;

use base64ct::{Base64UrlUnpadded, Encoding};
use quorum_proto::RoomId;
use quorum_proto::ticket::{LEN, Moment, Ticket};

/// Maximum used tickets remembered per room. A participant uses one per join, and tickets live 120
/// seconds, so eight members rejoining stay far below it. At the limit the room admits nobody until
/// some expire.
pub const MAX_PER_ROOM: usize = 64;

/// Maximum rooms with remembered tickets: at most `MAX_ROOMS × MAX_PER_ROOM` entries of 24 bytes
/// (6.3 MB) per thread. Above it, tickets of new rooms are refused until others expire.
pub const MAX_ROOMS: usize = 4_096;

/// Length of a ticket in unpadded base64url.
pub const TEXT_LEN: usize = 214;

/// Maximum certificate lines in an offer. A real offer has one per media line, 16 for eight
/// participants.
const MAX_FINGERPRINT_LINES: usize = 64;

/// Why a participant was refused. A refusal carries nothing of the ticket or offer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    /// Wrong length, version, flags or term, or not base64url.
    #[error("not a ticket")]
    Malformed,
    /// The relay does not hold the signing key.
    #[error("unknown key")]
    UnknownKey,
    /// The signature does not verify.
    #[error("bad signature")]
    Signature,
    /// A ticket for another relay.
    #[error("a ticket for another relay")]
    WrongRelay,
    /// Not yet valid.
    #[error("not valid yet")]
    NotYetValid,
    /// Expired.
    #[error("expired")]
    Expired,
    /// The offer does not show exactly the ticket's certificate.
    #[error("the certificate is not the ticket's")]
    Fingerprint,
    /// The ticket was used before.
    #[error("used before")]
    Replayed,
    /// No room to remember another unexpired ticket.
    #[error("too many tickets in use")]
    Full,
}

/// What an admitted participant has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Admitted {
    /// Room named by the ticket.
    pub room: RoomId,
    /// Ticket id, which names the participant.
    pub id: [u8; 16],
    /// Second at which the ticket expires; the call may continue.
    pub expires_at: u64,
}

/// A ticket signed by the issuer, for this relay, within its term. Its certificate has not been
/// compared with an offer and it is not marked used; [`Used::admit`] does both.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Verified {
    /// Room named by the ticket, now authenticated.
    pub room: RoomId,
    /// SHA-256 of the participant's certificate (DER).
    pub fingerprint: [u8; 32],
    /// Ticket id.
    pub id: [u8; 16],
    /// Expiry second.
    pub expires_at: u64,
}

/// Accepted issuer keys by id; two during a rotation.
#[derive(Clone, Debug, Default)]
pub struct Keys(Vec<(u32, [u8; 32])>);

impl Keys {
    /// No keys, so nobody is admitted.
    #[must_use]
    pub const fn new() -> Self {
        Self(Vec::new())
    }

    /// Adds a key.
    #[must_use]
    pub fn with(mut self, key_id: u32, public: [u8; 32]) -> Self {
        self.0.retain(|(id, _)| *id != key_id);
        self.0.push((key_id, public));
        self
    }

    fn get(&self, key_id: u32) -> Option<&[u8; 32]> {
        self.0.iter().find(|(id, _)| *id == key_id).map(|(_, public)| public)
    }
}

/// First step: checks the ticket alone. Holds only the relay id and keys.
#[derive(Clone, Debug)]
pub struct Gate {
    relay: [u8; 16],
    keys: Keys,
}

impl Gate {
    /// A gate for relay `relay` trusting `keys`.
    #[must_use]
    pub const fn new(relay: [u8; 16], keys: Keys) -> Self {
        Self { relay, keys }
    }

    /// Verifies a ticket in text form (unpadded base64url, the `Authorization` header) at `now`, in
    /// Unix seconds.
    ///
    /// # Errors
    ///
    /// The first failed check, see [`Gate::verify`].
    pub fn verify_text(&self, text: &str, now: u64) -> Result<Verified, Refusal> {
        if text.len() != TEXT_LEN {
            return Err(Refusal::Malformed);
        }
        let mut bytes = [0u8; LEN];
        let decoded =
            Base64UrlUnpadded::decode(text, &mut bytes).map_err(|_| Refusal::Malformed)?;
        self.verify(decoded, now)
    }

    /// Verifies a ticket: record (length, version, flags, term), key, signature, relay, time.
    ///
    /// # Errors
    ///
    /// The first failed check.
    pub fn verify(&self, ticket: &[u8], now: u64) -> Result<Verified, Refusal> {
        let (record, signature) = Ticket::decode(ticket).map_err(|_| Refusal::Malformed)?;
        let public = self.keys.get(record.key_id).ok_or(Refusal::UnknownKey)?;
        libcrux_ed25519::verify(&record.signed_message(), public, &signature)
            .map_err(|_| Refusal::Signature)?;
        if record.relay != self.relay {
            return Err(Refusal::WrongRelay);
        }
        match record.moment(now) {
            Moment::NotYet => return Err(Refusal::NotYetValid),
            Moment::Over => return Err(Refusal::Expired),
            Moment::Valid => {}
        }
        Ok(Verified {
            room: record.room,
            fingerprint: record.fingerprint,
            id: record.id,
            expires_at: record.expires_at(),
        })
    }
}

/// Second step: the offer and used tickets. One per relay thread, which sees only its own rooms.
#[derive(Debug, Default)]
pub struct Used {
    /// Unexpired used tickets per room, as (id, expiry second).
    rooms: HashMap<RoomId, Vec<([u8; 16], u64)>>,
}

impl Used {
    /// Nothing used.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of remembered tickets.
    #[must_use]
    pub fn len(&self) -> usize {
        self.rooms.values().map(Vec::len).sum()
    }

    /// Whether none is remembered.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rooms.is_empty()
    }

    /// Checks that the offer of a ticket passed by [`Gate::verify`] shows its certificate on every
    /// certificate line and that the ticket is unused. Marks nothing: the host calls [`Used::mark`]
    /// after its last check, so that only an admitted participant spends the ticket.
    ///
    /// # Errors
    ///
    /// [`Refusal::Fingerprint`], [`Refusal::Replayed`].
    pub fn check(&self, ticket: &Verified, offer: &str, now: u64) -> Result<(), Refusal> {
        if fingerprint_of_offer(offer) != Some(ticket.fingerprint) {
            return Err(Refusal::Fingerprint);
        }
        let used = self
            .rooms
            .get(&ticket.room)
            .is_some_and(|t| t.iter().any(|(id, until)| *id == ticket.id && *until > now));
        if used { Err(Refusal::Replayed) } else { Ok(()) }
    }

    /// [`Used::check`], then [`Used::mark`].
    ///
    /// # Errors
    ///
    /// [`Refusal::Fingerprint`], [`Refusal::Replayed`], [`Refusal::Full`].
    pub fn admit(&mut self, ticket: &Verified, offer: &str, now: u64) -> Result<Admitted, Refusal> {
        self.check(ticket, offer, now)?;
        self.mark(ticket, now)?;
        Ok(Admitted { room: ticket.room, id: ticket.id, expires_at: ticket.expires_at })
    }

    /// Forgets expired tickets and empty rooms. Called periodically, off the packet path.
    pub fn sweep(&mut self, now: u64) {
        self.rooms.retain(|_, tickets| {
            tickets.retain(|(_, until)| *until > now);
            !tickets.is_empty()
        });
    }

    /// Marks a ticket used.
    ///
    /// # Errors
    ///
    /// [`Refusal::Replayed`] if already used, [`Refusal::Full`] if the room or thread is at its
    /// limit.
    pub fn mark(&mut self, ticket: &Verified, now: u64) -> Result<(), Refusal> {
        if !self.rooms.contains_key(&ticket.room) && self.rooms.len() >= MAX_ROOMS {
            self.sweep(now);
            if self.rooms.len() >= MAX_ROOMS {
                return Err(Refusal::Full);
            }
        }
        let tickets = self.rooms.entry(ticket.room).or_default();
        tickets.retain(|(_, until)| *until > now);
        if tickets.iter().any(|(id, _)| *id == ticket.id) {
            return Err(Refusal::Replayed);
        }
        if tickets.len() >= MAX_PER_ROOM {
            return Err(Refusal::Full);
        }
        tickets.push((ticket.id, ticket.expires_at));
        Ok(())
    }
}

/// Both steps in one place.
#[derive(Debug)]
pub struct Admission {
    gate: Gate,
    used: Used,
}

impl Admission {
    /// Admission for relay `relay` trusting `keys`.
    #[must_use]
    pub fn new(relay: [u8; 16], keys: Keys) -> Self {
        Self { gate: Gate::new(relay, keys), used: Used::new() }
    }

    /// Number of remembered tickets.
    #[must_use]
    pub fn used(&self) -> usize {
        self.used.len()
    }

    /// [`Admission::admit`] for a ticket in text form (unpadded base64url).
    ///
    /// # Errors
    ///
    /// The first failed check.
    pub fn admit_text(&mut self, text: &str, offer: &str, now: u64) -> Result<Admitted, Refusal> {
        let verified = self.gate.verify_text(text, now)?;
        self.used.admit(&verified, offer, now)
    }

    /// Checks a ticket against an offer: record, key, signature, relay, time, certificate, then
    /// reuse. Only a ticket that passes all is marked used.
    ///
    /// # Errors
    ///
    /// The first failed check.
    pub fn admit(&mut self, ticket: &[u8], offer: &str, now: u64) -> Result<Admitted, Refusal> {
        let verified = self.gate.verify(ticket, now)?;
        self.used.admit(&verified, offer, now)
    }
}

/// Certificate of an offer: the SHA-256 on every `a=fingerprint:` line, all equal and at least
/// one. `None` for no line, a malformed or non-SHA-256 line, two different values or too many
/// lines.
#[must_use]
pub fn fingerprint_of_offer(offer: &str) -> Option<[u8; 32]> {
    let mut found: Option<[u8; 32]> = None;
    let mut lines = 0usize;
    for line in offer.split('\n') {
        let Some(rest) = line.trim_end_matches('\r').strip_prefix("a=fingerprint:") else {
            continue;
        };
        lines += 1;
        if lines > MAX_FINGERPRINT_LINES {
            return None;
        }
        let (algorithm, hex) = rest.split_once(' ')?;
        if !algorithm.eq_ignore_ascii_case("sha-256") {
            return None;
        }
        let this = colon_hex(hex)?;
        if found.is_some_and(|before| before != this) {
            return None;
        }
        found = Some(this);
    }
    found
}

/// Exactly 32 pairs `AA:BB:..`, in either case.
fn colon_hex(text: &str) -> Option<[u8; 32]> {
    let mut out = [0u8; 32];
    let mut pairs = text.split(':');
    for slot in &mut out {
        let pair = pairs.next()?.as_bytes();
        if pair.len() != 2 {
            return None;
        }
        let (high, low) = (digit(*pair.first()?)?, digit(*pair.get(1)?)?);
        *slot = high << 4 | low;
    }
    pairs.next().is_none().then_some(out)
}

const fn digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    use quorum_proto::ticket::LABEL;

    pub(super) const RELAY: [u8; 16] = [0x11; 16];
    pub(super) const NOW: u64 = 1_800_000_000;

    pub(super) fn key() -> SigningKey {
        SigningKey::from_bytes(&[5; 32])
    }

    pub(super) fn ticket(fingerprint: [u8; 32], id: u8) -> Ticket {
        Ticket {
            key_id: 1,
            relay: RELAY,
            room: RoomId::from_bytes([7; 16]),
            fingerprint,
            issued_at: NOW,
            lifetime: 30,
            id: [id; 16],
        }
    }

    /// Signed with `ed25519-dalek`, a second implementation; the relay verifies with `libcrux`.
    pub(super) fn signed(ticket: &Ticket) -> [u8; LEN] {
        assert_eq!(&ticket.signed_message()[..22], LABEL);
        let signature = key().sign(&ticket.signed_message()).to_bytes();
        ticket.encode(&signature)
    }

    pub(super) fn offer(fingerprint: &[[u8; 32]]) -> String {
        let mut text = String::from("v=0\r\n");
        for each in fingerprint {
            let hex: Vec<String> = each.iter().map(|byte| format!("{byte:02X}")).collect();
            text += &format!(
                "m=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=fingerprint:sha-256 {}\r\n",
                hex.join(":")
            );
        }
        text
    }

    fn admission() -> Admission {
        Admission::new(RELAY, Keys::new().with(1, key().verifying_key().to_bytes()))
    }

    #[test]
    fn a_good_ticket_with_the_right_certificate_lets_in_once() {
        let certificate = [9; 32];
        let bytes = signed(&ticket(certificate, 1));
        let mut relay = admission();
        let admitted = relay.admit(&bytes, &offer(&[certificate; 16]), NOW).expect("admitted");
        assert_eq!(admitted.room, RoomId::from_bytes([7; 16]));
        assert_eq!(admitted.expires_at, NOW + 30);
        assert_eq!(relay.admit(&bytes, &offer(&[certificate]), NOW + 1), Err(Refusal::Replayed));
    }

    #[test]
    fn the_text_form_is_the_same_ticket() {
        let certificate = [9; 32];
        let bytes = signed(&ticket(certificate, 2));
        let mut text = [0u8; TEXT_LEN];
        let text = Base64UrlUnpadded::encode(&bytes, &mut text).expect("fits");
        assert_eq!(text.len(), TEXT_LEN);
        assert!(admission().admit_text(text, &offer(&[certificate]), NOW).is_ok());
        assert_eq!(
            admission().admit_text(text.get(1..).unwrap(), &offer(&[certificate]), NOW),
            Err(Refusal::Malformed)
        );
        assert_eq!(
            admission().admit_text(&format!("{text}A"), &offer(&[certificate]), NOW),
            Err(Refusal::Malformed)
        );
        assert_eq!(
            admission().admit_text(&text.replace('A', "+"), &offer(&[certificate]), NOW),
            Err(Refusal::Malformed)
        );
    }

    #[test]
    fn a_refused_ticket_is_not_marked_as_used() {
        // A ticket refused for its certificate is not spent and can be retried.
        let bytes = signed(&ticket([9; 32], 3));
        let mut relay = admission();
        assert_eq!(relay.admit(&bytes, &offer(&[[8; 32]]), NOW), Err(Refusal::Fingerprint));
        assert_eq!(relay.used(), 0);
        assert!(relay.admit(&bytes, &offer(&[[9; 32]]), NOW).is_ok());
        assert_eq!(relay.used(), 1);
    }

    #[test]
    fn a_thief_cannot_put_his_own_certificate_beside_the_one_the_ticket_names() {
        // The ticket names the victim's certificate and the thief keeps its own key. str0m 0.26
        // checks DTLS against the first fingerprint line, RFC 8122 §5.1 allows any, so neither
        // order may admit the thief.
        let victim = [9; 32];
        let thief = [8; 32];
        let bytes = signed(&ticket(victim, 4));
        for lines in [[thief, victim], [victim, thief]] {
            let mut relay = admission();
            assert_eq!(
                relay.admit(&bytes, &offer(&lines), NOW),
                Err(Refusal::Fingerprint),
                "{lines:?}"
            );
            assert_eq!(relay.used(), 0);
        }
    }

    #[test]
    fn forged_tickets_do_not_fill_the_memory() {
        let mut relay = admission();
        for id in 0..=255u8 {
            let mut bytes = signed(&ticket([9; 32], id));
            bytes[159] ^= 1;
            assert_eq!(relay.admit(&bytes, &offer(&[[9; 32]]), NOW), Err(Refusal::Signature));
        }
        assert_eq!(relay.used(), 0);
    }

    fn verified(room: u8, id: u8) -> Verified {
        Verified {
            room: RoomId::from_bytes([room; 16]),
            fingerprint: [9; 32],
            id: [id; 16],
            expires_at: NOW + 30,
        }
    }

    #[test]
    fn the_memory_of_a_room_is_bounded_and_fails_closed_for_that_room_only() {
        let mut used = Used::new();
        for id in 0..MAX_PER_ROOM {
            let mut ticket = verified(1, 0);
            ticket.id[..8].copy_from_slice(&u64::try_from(id).expect("fits").to_be_bytes());
            assert!(used.admit(&ticket, &offer(&[[9; 32]]), NOW).is_ok());
        }
        assert_eq!(used.len(), MAX_PER_ROOM);
        let mut more = verified(1, 200);
        more.expires_at = NOW + 61;
        assert_eq!(used.admit(&more, &offer(&[[9; 32]]), NOW), Err(Refusal::Full));
        // Another room is unaffected.
        assert!(used.admit(&verified(2, 200), &offer(&[[9; 32]]), NOW).is_ok());
        // Expired tickets are forgotten and free room.
        assert!(used.admit(&more, &offer(&[[9; 32]]), NOW + 31).is_ok());
        used.sweep(NOW + 31);
        assert_eq!(used.len(), 1);
    }

    #[test]
    fn the_rooms_are_bounded_too_and_a_sweep_frees_them() {
        let mut used = Used::new();
        for at in 0..MAX_ROOMS {
            let mut ticket = verified(0, 1);
            ticket.room = RoomId::from_bytes({
                let mut bytes = [0u8; 16];
                bytes[..8].copy_from_slice(&u64::try_from(at).expect("fits").to_be_bytes());
                bytes[15] = 1;
                bytes
            });
            assert!(used.admit(&ticket, &offer(&[[9; 32]]), NOW).is_ok());
        }
        assert_eq!(used.len(), MAX_ROOMS);
        assert_eq!(used.admit(&verified(250, 1), &offer(&[[9; 32]]), NOW), Err(Refusal::Full));
        used.sweep(NOW + 31);
        assert!(used.is_empty());
        assert!(used.admit(&verified(250, 1), &offer(&[[9; 32]]), NOW + 31).is_ok());
    }

    #[test]
    fn the_gate_alone_keeps_nothing_and_lets_the_same_ticket_through_twice() {
        let certificate = [9; 32];
        let bytes = signed(&ticket(certificate, 6));
        let gate = Gate::new(RELAY, Keys::new().with(1, key().verifying_key().to_bytes()));
        let first = gate.verify(&bytes, NOW).expect("verified");
        assert_eq!(gate.verify(&bytes, NOW), Ok(first));
        assert_eq!(first.fingerprint, certificate);
        assert_eq!(first.room, RoomId::from_bytes([7; 16]));
    }

    #[test]
    fn the_certificate_is_every_line_or_nothing() {
        let a = [1; 32];
        let b = [2; 32];
        assert_eq!(fingerprint_of_offer(&offer(&[a, a, a])), Some(a));
        assert_eq!(fingerprint_of_offer(&offer(&[])), None);
        assert_eq!(fingerprint_of_offer(&offer(&[a, b])), None, "two certificates");
        assert_eq!(fingerprint_of_offer(&offer(&vec![a; MAX_FINGERPRINT_LINES])), Some(a));
        assert_eq!(
            fingerprint_of_offer(&offer(&vec![a; MAX_FINGERPRINT_LINES + 1])),
            None,
            "too many lines"
        );
        let hex = |upper: bool| -> String {
            a.iter()
                .map(|byte| if upper { format!("{byte:02X}") } else { format!("{byte:02x}") })
                .collect::<Vec<_>>()
                .join(":")
        };
        assert_eq!(
            fingerprint_of_offer(&format!("a=fingerprint:sha-256 {}\r\n", hex(false))),
            Some(a)
        );
        assert_eq!(
            fingerprint_of_offer(&format!("a=fingerprint:SHA-256 {}\n", hex(true))),
            Some(a)
        );
        for bad in [
            format!("a=fingerprint:sha-1 {}", hex(true)),
            format!("a=fingerprint:sha-256 {}:00", hex(true)),
            format!("a=fingerprint:sha-256 {}", hex(true).get(3..).unwrap()),
            format!("a=fingerprint:sha-256 {}", hex(true).replace(':', "")),
            "a=fingerprint:sha-256".to_string(),
            format!("a=fingerprint:sha-256  {}", hex(true)),
            format!("a=fingerprint:sha-256 {}", hex(true).replace("01", "0g")),
        ] {
            assert_eq!(fingerprint_of_offer(&bad), None, "{bad}");
        }
        // A lookalike line does not count.
        assert_eq!(fingerprint_of_offer(&format!("x=a=fingerprint:sha-256 {}", hex(true))), None);
    }

    #[test]
    fn nothing_panics_on_text_that_is_not_an_offer() {
        for text in [
            "",
            "\n\n\n",
            "a=fingerprint:",
            "a=fingerprint: ",
            "a=fingerprint:sha-256 :::::",
            "\u{0}\u{1}a=fingerprint:sha-256 \u{ff}",
        ] {
            std::hint::black_box(fingerprint_of_offer(text));
        }
    }
}
