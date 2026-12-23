// SPDX-License-Identifier: AGPL-3.0-only
//! Interface of the room worker: one member's stay in a room (`quorum-room`) with its MLS
//! group, signing key and media keys, none of which leave this module. It only converts types at
//! the boundary.
//!
//! The worker reports events as method calls and drains outputs with [`RoomMember::next_output`].
//! Frames go through [`RoomMember::reserve`], [`RoomMember::seal`] and [`RoomMember::open`].

use openmls_libcrux_crypto::Provider;
use quorum_core::{Candidate, Description, DescriptionKind, MemberId, Negotiation, Signal};
use quorum_e2ee::{
    CipherSuite, Error as MediaError, MAX_MEDIA_FRAME_BYTES, MAX_SEAL_OVERHEAD, MediaKind,
};
use quorum_invite::Invitation;
use quorum_mls::Member;
use quorum_room::{Answer, Failure, Output, Room};
use wasm_bindgen::prelude::*;

/// Largest integer a page number holds exactly; epochs cross the boundary as numbers.
const MAX_EXACT: f64 = 9_007_199_254_740_991.0;

/// Codec of a frame.
#[wasm_bindgen]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Media {
    /// An Opus audio frame.
    Opus,
    /// A VP8 video frame.
    Vp8,
}

impl From<Media> for MediaKind {
    fn from(media: Media) -> Self {
        match media {
            Media::Opus => Self::Opus,
            Media::Vp8 => Self::Vp8,
        }
    }
}

/// Answer of the delivery service.
#[wasm_bindgen]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceAnswer {
    /// Accepted.
    Accepted,
    /// The room is at another epoch.
    Behind,
    /// The room has no key.
    Unclaimed,
    /// Refused for another reason, or no answer.
    Refused,
}

impl From<ServiceAnswer> for Answer {
    fn from(answer: ServiceAnswer) -> Self {
        match answer {
            ServiceAnswer::Accepted => Self::Accepted,
            ServiceAnswer::Behind => Self::Behind,
            ServiceAnswer::Unclaimed => Self::Unclaimed,
            ServiceAnswer::Refused => Self::Refused,
        }
    }
}

/// Why the stay ended.
#[wasm_bindgen]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RoomFailure {
    /// It has not ended.
    #[default]
    None,
    /// Nobody admitted this member.
    NoAnswer,
    /// The link is not the room's current one.
    Refused,
    /// Removed from the room.
    Excluded,
    /// Removed as a member that dropped out.
    Replaced,
    /// A member refused admission.
    Declined,
    /// The room is held with other keys.
    Taken,
    /// A change of the group was missed.
    OutOfStep,
    /// The group cannot continue.
    Broken,
}

impl From<Failure> for RoomFailure {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::NoAnswer => Self::NoAnswer,
            Failure::Refused => Self::Refused,
            Failure::Excluded => Self::Excluded,
            Failure::Replaced => Self::Replaced,
            Failure::Declined => Self::Declined,
            Failure::Taken => Self::Taken,
            Failure::OutOfStep => Self::OutOfStep,
            Failure::Broken => Self::Broken,
        }
    }
}

/// Kind of an output. Each variant names the fields of [`RoomOutput`] it uses.
#[wasm_bindgen]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoomOutputKind {
    /// Send `bytes` to `member` through the server.
    Send,
    /// Claim the room: `epoch`, `key`, `signature`.
    Claim,
    /// Submit a commit: `epoch` (the one it leaves), `bytes`, `key` (the next), `signature`.
    Commit,
    /// Store a Welcome: `id`, `bytes`, `signature`.
    LeaveWelcome,
    /// Fetch the Welcome `id`.
    FetchWelcome,
    /// `member` is secured; `offer` says whether this member makes the offer.
    Secured,
    /// `member` is no longer secured.
    Unsecured,
    /// `member` sent a description: `negotiation`, `offer`, `text`.
    HeardDescription,
    /// `member` sent a candidate: `negotiation`, `text`, `mid`, `line`.
    HeardCandidate,
    /// The keys changed: `epoch`.
    Epoch,
    /// `member`, calling itself `text`, waits for admission; ask the user.
    Knock,
    /// `member` no longer waits.
    KnockGone,
    /// A person is deciding on admission.
    Waiting,
    /// Ask the service to hold newcomers: `epoch`, `signature`.
    Gate,
    /// The stay ended: `failure`.
    Failed,
    /// Group roster. `seats`: four numbers each (leaf, own, server number or 0, has keys); `names`
    /// in the same order; `key` holds the signature keys back to back, `negotiation` the length of
    /// each.
    Roster,
    /// Ask the service to remove `member`: `epoch`, `signature`.
    PutOut,
    /// Talk mode: `offer` says whether it is on, `seats` the leaves of the speakers, organizer
    /// included (empty when off).
    Talk,
    /// Raised hands: `seats` are their leaves.
    Hands,
}

/// One action or notification.
#[wasm_bindgen(getter_with_clone)]
#[derive(Debug)]
pub struct RoomOutput {
    /// Kind of the output.
    pub kind: RoomOutputKind,
    /// The other member.
    pub member: u32,
    /// Negotiation of a signal.
    pub negotiation: u32,
    /// An offer rather than an answer, or this member makes the offer.
    pub offer: bool,
    /// Epoch.
    pub epoch: f64,
    /// Bytes to pass on.
    pub bytes: Vec<u8>,
    /// Public delivery key.
    pub key: Vec<u8>,
    /// Delivery signature.
    pub signature: Vec<u8>,
    /// Name of a Welcome.
    pub id: Vec<u8>,
    /// Description, candidate line or fragment.
    pub text: String,
    /// Media id of a candidate.
    pub mid: Option<String>,
    /// Media line of a candidate.
    pub line: Option<u16>,
    /// Why the stay ended.
    pub failure: RoomFailure,
    /// Seats of a roster, four numbers each.
    pub seats: Vec<u32>,
    /// Names of a roster.
    pub names: Vec<String>,
}

/// What the control plane must be shown for a relay ticket.
#[wasm_bindgen(getter_with_clone)]
#[derive(Debug)]
pub struct TicketRequest {
    /// Group epoch.
    pub epoch: f64,
    /// Delivery signature over room, epoch and certificate.
    pub signature: Vec<u8>,
}

impl RoomOutput {
    fn new(kind: RoomOutputKind) -> Self {
        Self {
            kind,
            member: 0,
            negotiation: 0,
            offer: false,
            epoch: 0.0,
            bytes: Vec::new(),
            key: Vec::new(),
            signature: Vec::new(),
            id: Vec::new(),
            text: String::new(),
            mid: None,
            line: None,
            failure: RoomFailure::None,
            seats: Vec::new(),
            names: Vec::new(),
        }
    }

    fn of(kind: RoomOutputKind, member: MemberId) -> Self {
        Self { member: member.get(), ..Self::new(kind) }
    }

    fn from_output(output: Output) -> Self {
        use RoomOutputKind as Kind;
        match output {
            Output::Send { to, data } => Self { bytes: data, ..Self::of(Kind::Send, to) },
            Output::Claim { epoch, key, signature } => Self {
                epoch: number(epoch),
                key: key.to_vec(),
                signature: signature.to_vec(),
                ..Self::new(Kind::Claim)
            },
            Output::Commit { from_epoch, commit, next_key, signature } => Self {
                epoch: number(from_epoch),
                bytes: commit,
                key: next_key.to_vec(),
                signature: signature.to_vec(),
                ..Self::new(Kind::Commit)
            },
            Output::LeaveWelcome { id, welcome, signature } => Self {
                id: id.to_vec(),
                bytes: welcome,
                signature: signature.to_vec(),
                ..Self::new(Kind::LeaveWelcome)
            },
            Output::FetchWelcome { id } => {
                Self { id: id.to_vec(), ..Self::new(Kind::FetchWelcome) }
            }
            Output::Secured { member, offer } => Self { offer, ..Self::of(Kind::Secured, member) },
            Output::Unsecured { member } => Self::of(Kind::Unsecured, member),
            Output::Heard { from, negotiation, signal } => {
                let said = |kind| Self { negotiation: negotiation.get(), ..Self::of(kind, from) };
                match signal {
                    Signal::Description(description) => Self {
                        offer: description.kind == DescriptionKind::Offer,
                        text: description.sdp,
                        ..said(Kind::HeardDescription)
                    },
                    Signal::Candidate(candidate) => Self {
                        text: candidate.candidate,
                        mid: candidate.mid,
                        line: candidate.line,
                        ..said(Kind::HeardCandidate)
                    },
                }
            }
            Output::Epoch(epoch) => Self { epoch: number(epoch), ..Self::new(Kind::Epoch) },
            Output::Knock { member, name } => Self { text: name, ..Self::of(Kind::Knock, member) },
            Output::KnockGone { member } => Self::of(Kind::KnockGone, member),
            Output::Waiting => Self::new(Kind::Waiting),
            Output::Gate { epoch, signature } => Self {
                epoch: number(epoch),
                signature: signature.to_vec(),
                ..Self::new(Kind::Gate)
            },
            Output::PutOut { epoch, member, signature } => Self {
                epoch: number(epoch),
                signature: signature.to_vec(),
                ..Self::of(Kind::PutOut, member)
            },
            Output::Failed(failure) => Self { failure: failure.into(), ..Self::new(Kind::Failed) },
            Output::Talk(leaves) => Self {
                offer: leaves.is_some(),
                seats: leaves.unwrap_or_default(),
                ..Self::new(Kind::Talk)
            },
            Output::Hands(leaves) => Self { seats: leaves, ..Self::new(Kind::Hands) },
            Output::Roster(seats) => Self {
                negotiation: seats
                    .first()
                    .map_or(0, |seat| u32::try_from(seat.key.len()).unwrap_or(0)),
                key: seats.iter().flat_map(|seat| seat.key.iter().copied()).collect(),
                seats: seats
                    .iter()
                    .flat_map(|seat| {
                        [
                            seat.leaf,
                            u32::from(seat.own),
                            seat.member.map_or(0, MemberId::get),
                            u32::from(seat.secured),
                        ]
                    })
                    .collect(),
                names: seats.into_iter().map(|seat| seat.name).collect(),
                ..Self::new(Kind::Roster)
            },
        }
    }
}

/// One member's stay in a room, with the single buffer that frames pass through.
///
/// For each frame the worker calls [`RoomMember::reserve`], writes the frame through a view of the
/// module's memory, calls [`RoomMember::seal`] or [`RoomMember::open`], and reads the result
/// through a new view: a call may grow the memory and detach older views.
#[wasm_bindgen]
#[derive(Debug)]
pub struct RoomMember {
    room: Room<Provider>,
    buffer: Vec<u8>,
    lacked_key: bool,
    last_sender: u32,
    /// Speakers while talk mode is on; audio of others is not played.
    talk: Option<Vec<u32>>,
}

#[wasm_bindgen]
impl RoomMember {
    /// Starts a stay in the room of the given link fragment, with the key derived from `seed` (32
    /// random bytes the page keeps per tab) and the display `name`.
    ///
    /// # Errors
    ///
    /// A fragment without an invitation, an unimplemented suite, a seed of the wrong length or no
    /// provider.
    #[wasm_bindgen(constructor)]
    pub fn new(fragment: &str, suite: u16, seed: &[u8], name: &str) -> Result<RoomMember, JsError> {
        let invitation = Invitation::parse(fragment).map_err(refusal)?;
        let suite = CipherSuite::from_code(suite).map_err(refusal)?;
        let seed: [u8; 32] = seed.try_into().map_err(|_| JsError::new("a seed is 32 bytes"))?;
        let member = Member::from_seed(&seed, name);
        let provider = Provider::new().map_err(|_| JsError::new("no cryptographic provider"))?;
        let room = Room::of(provider, member, invitation, suite);
        Ok(Self { room, buffer: Vec::new(), lacked_key: false, last_sender: 0, talk: None })
    }

    /// The server holds this member as `me` and names nobody.
    #[wasm_bindgen(js_name = joinedWaiting)]
    pub fn joined_waiting(&mut self, now: f64, me: u32) {
        self.room.joined_waiting(millis(now), MemberId::new(me));
    }

    /// The server admitted this member to the room with `others`.
    pub fn opened(&mut self, now: f64, others: &[u32]) {
        let others: Vec<_> = others.iter().copied().map(MemberId::new).collect();
        self.room.opened(millis(now), &others);
    }

    /// Somebody knocks.
    pub fn knocked(&mut self, now: f64, member: u32) {
        self.room.knocked(millis(now), MemberId::new(member));
    }

    /// The user admits `member`.
    pub fn approve(&mut self, now: f64, member: u32) {
        self.room.approve(millis(now), MemberId::new(member));
    }

    /// The user refuses `member`.
    pub fn decline(&mut self, now: f64, member: u32) {
        self.room.decline(millis(now), MemberId::new(member));
    }

    /// For development builds: renews keys after `ms` instead of ten minutes.
    #[wasm_bindgen(js_name = rekeyAfter)]
    pub fn rekey_after(&mut self, ms: f64) {
        self.room.rekey_after(millis(ms));
    }

    /// Marks the room as relayed, for up to eight members. Call before joining.
    #[wasm_bindgen(js_name = setGroup)]
    pub fn set_group(&mut self, on: bool) {
        self.room.set_group(on);
    }

    /// Builds the request for a relay ticket for a connection with certificate `fingerprint`
    /// (SHA-256 of its DER, 32 bytes).
    ///
    /// # Errors
    ///
    /// A fingerprint of another length, or no group.
    #[wasm_bindgen(js_name = relayTicket)]
    pub fn relay_ticket(&mut self, fingerprint: &[u8]) -> Result<TicketRequest, JsError> {
        let fingerprint: [u8; 32] =
            fingerprint.try_into().map_err(|_| JsError::new("a certificate is 32 bytes"))?;
        let (epoch, signature) =
            self.room.relay_ticket(&fingerprint).ok_or_else(|| JsError::new("not in a group"))?;
        Ok(TicketRequest { epoch: number(epoch), signature: signature.to_vec() })
    }

    /// The server admitted this member as `me`, with `others` present.
    pub fn joined(&mut self, now: f64, me: u32, others: &[u32]) {
        let others: Vec<_> = others.iter().copied().map(MemberId::new).collect();
        self.room.joined(millis(now), MemberId::new(me), &others);
    }

    /// A member entered the room.
    #[wasm_bindgen(js_name = peerJoined)]
    pub fn peer_joined(&mut self, member: u32) {
        self.room.peer_joined(MemberId::new(member));
    }

    /// A member left the room.
    #[wasm_bindgen(js_name = peerLeft)]
    pub fn peer_left(&mut self, now: f64, member: u32) {
        self.room.peer_left(millis(now), MemberId::new(member));
    }

    /// A member passed bytes.
    pub fn received(&mut self, now: f64, from: u32, data: &[u8]) {
        self.room.received(millis(now), MemberId::new(from), data);
    }

    /// Answer to the claim.
    #[wasm_bindgen(js_name = claimAnswered)]
    pub fn claim_answered(&mut self, now: f64, answer: ServiceAnswer) {
        self.room.claim_answered(millis(now), answer.into());
    }

    /// Answer to the commit.
    #[wasm_bindgen(js_name = commitAnswered)]
    pub fn commit_answered(&mut self, now: f64, answer: ServiceAnswer) {
        self.room.commit_answered(millis(now), answer.into());
    }

    /// A commit passed on by the service took the room to `epoch`.
    #[wasm_bindgen(js_name = commitHeard)]
    pub fn commit_heard(&mut self, now: f64, epoch: f64, commit: &[u8]) {
        // Not a valid epoch.
        if (0.0..=MAX_EXACT).contains(&epoch) && epoch.fract() == 0.0 {
            self.room.commit_heard(millis(now), millis(epoch), commit);
        }
    }

    /// Whether the service accepted the Welcome.
    #[wasm_bindgen(js_name = welcomeLeft)]
    pub fn welcome_left(&mut self, now: f64, accepted: bool) {
        self.room.welcome_left(millis(now), accepted);
    }

    /// The requested Welcome, if the service returned it.
    #[wasm_bindgen(js_name = welcomeFetched)]
    pub fn welcome_fetched(&mut self, now: f64, welcome: Option<Vec<u8>>) {
        self.room.welcome_fetched(millis(now), welcome.as_deref());
    }

    /// The browser created a description for `to`.
    pub fn description(&mut self, now: f64, to: u32, negotiation: u32, offer: bool, sdp: String) {
        let kind = if offer { DescriptionKind::Offer } else { DescriptionKind::Answer };
        let signal = Signal::Description(Description { kind, sdp });
        self.say(now, to, negotiation, signal);
    }

    /// The browser found a candidate for `to`.
    pub fn candidate(
        &mut self,
        now: f64,
        to: u32,
        negotiation: u32,
        candidate: String,
        mid: Option<String>,
        line: Option<u16>,
    ) {
        let signal = Signal::Candidate(Candidate { candidate, mid, line });
        self.say(now, to, negotiation, signal);
    }

    /// The user removes `member` from the room.
    pub fn exclude(&mut self, now: f64, member: u32) {
        self.room.exclude(millis(now), MemberId::new(member));
    }

    /// Sets who may speak (organizer of a closed room only). With `on`, `keys` holds the signature
    /// keys of the speakers, `key_length` bytes each; without it everybody speaks.
    #[wasm_bindgen(js_name = giveWord)]
    pub fn give_word(&mut self, now: f64, on: bool, keys: &[u8], key_length: u32) {
        let length = usize::try_from(key_length).unwrap_or(0);
        let speakers = if !on {
            None
        } else if length == 0 {
            Some(Vec::new())
        } else {
            Some(keys.chunks_exact(length).map(<[u8]>::to_vec).collect())
        };
        self.room.give_word(millis(now), speakers);
    }

    /// Raises or lowers this member's hand in talk mode.
    #[wasm_bindgen(js_name = raiseHand)]
    pub fn raise_hand(&mut self, now: f64, up: bool) {
        self.room.raise_hand(millis(now), up);
    }

    /// Advances the time.
    pub fn tick(&mut self, now: f64) {
        self.room.tick(millis(now));
    }

    /// Time of the next required [`Self::tick`].
    #[must_use]
    pub fn deadline(&self) -> Option<f64> {
        self.room.deadline().map(number)
    }

    /// Next output, oldest first.
    #[wasm_bindgen(js_name = nextOutput)]
    pub fn next_output(&mut self) -> Option<RoomOutput> {
        let output = self.room.next_output()?;
        if let Output::Talk(leaves) = &output {
            self.talk.clone_from(leaves);
        }
        Some(RoomOutput::from_output(output))
    }

    /// Reserves room for a frame of `len` bytes and returns its offset in module memory.
    ///
    /// # Errors
    ///
    /// A frame larger than a call frame may be.
    pub fn reserve(&mut self, len: usize) -> Result<usize, JsError> {
        if len > MAX_MEDIA_FRAME_BYTES + MAX_SEAL_OVERHEAD {
            return Err(refusal(MediaError::FrameTooLong));
        }
        let wanted = len + MAX_SEAL_OVERHEAD;
        if self.buffer.len() < wanted {
            self.buffer.resize(wanted, 0);
        }
        Ok(self.buffer.as_mut_ptr() as usize)
    }

    /// Seals the frame of `len` bytes in the buffer and returns the sealed length.
    ///
    /// # Errors
    ///
    /// No group, or a frame that cannot be protected; it must not be sent.
    pub fn seal(&mut self, media: Media, len: usize) -> Result<usize, JsError> {
        let keys = self.room.media().ok_or_else(|| refusal(MediaError::NoEpoch))?;
        keys.seal_media(media.into(), &mut self.buffer, len).map_err(refusal)
    }

    /// Opens the sealed frame of `len` bytes in the buffer and returns the length of the frame.
    ///
    /// # Errors
    ///
    /// Anything that does not authenticate; it must not be played. [`Self::lacked_key`] says
    /// whether the key was merely missing.
    pub fn open(&mut self, now: f64, media: Media, len: usize) -> Result<usize, JsError> {
        self.lacked_key = false;
        let opened = self.room.media().ok_or(MediaError::NoEpoch).and_then(|keys| {
            let frame = self.buffer.get_mut(..len).ok_or(MediaError::BufferTooSmall)?;
            keys.open_media_from(millis(now), media.into(), frame)
        });
        match opened {
            // Opened but not delivered: audio of a member without the floor.
            Ok((_, sender)) if !plays(media.into(), self.talk.as_deref(), sender) => {
                Err(JsError::new("the sender was not given the word"))
            }
            Ok((length, sender)) => {
                self.last_sender = sender;
                Ok(length)
            }
            Err(error) => {
                self.lacked_key = matches!(error, MediaError::NoEpoch | MediaError::UnknownKey);
                Err(refusal(error))
            }
        }
    }

    /// Sender leaf named by the last frame [`Self::open`] opened. Not proof of the sender, but what
    /// a group receiver relies on.
    #[wasm_bindgen(js_name = lastSender)]
    #[must_use]
    pub fn last_sender(&self) -> u32 {
        self.last_sender
    }

    /// Whether [`Self::open`] last failed for a missing key, meaning the sender is at another
    /// epoch. Replays and forgeries do not count.
    #[wasm_bindgen(js_name = lackedKey)]
    #[must_use]
    pub fn lacked_key(&self) -> bool {
        self.lacked_key
    }
}

impl RoomMember {
    fn say(&mut self, now: f64, to: u32, negotiation: u32, signal: Signal) {
        self.room.signal(millis(now), MemberId::new(to), Negotiation::new(negotiation), signal);
    }
}

/// Whether a frame of `media` from leaf `sender` is played. In talk mode (`talk` lists the
/// speakers) audio of others is not; video always is.
fn plays(media: MediaKind, talk: Option<&[u32]>, sender: u32) -> bool {
    media != MediaKind::Opus || talk.is_none_or(|leaves| leaves.contains(&sender))
}

fn refusal(error: impl core::fmt::Display) -> JsError {
    JsError::new(&error.to_string())
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a float cast to an integer saturates, and NaN becomes zero: no reading can wrap"
)]
fn millis(now: f64) -> u64 {
    now as u64
}

#[allow(
    clippy::cast_precision_loss,
    reason = "epochs and clock readings stay far below 2^53, where a number is exact"
)]
fn number(value: u64) -> f64 {
    value as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_talk_mode_only_those_given_the_word_are_heard_and_everybody_is_seen() {
        let speakers = [0u32, 3];
        assert!(plays(MediaKind::Opus, None, 5), "everybody speaks");
        assert!(plays(MediaKind::Opus, Some(&speakers), 0), "the organizer");
        assert!(plays(MediaKind::Opus, Some(&speakers), 3), "one given the word");
        assert!(!plays(MediaKind::Opus, Some(&speakers), 5), "a listener");
        assert!(!plays(MediaKind::Opus, Some(&[]), 0), "nobody speaks: not even a leaf that was");
        assert!(plays(MediaKind::Vp8, Some(&speakers), 5), "pictures are not held back");
    }
}
