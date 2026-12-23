// SPDX-License-Identifier: AGPL-3.0-only
//! Opaque messages members pass through the server (vectors in
//! `spec/test-vectors/room-messages.json`).
//!
//! Outer layer: version, kind, body. Inside an MLS group message: sender and recipient by server
//! number, and the content. Big endian. Parsing is strict: each message has one encoding.

use quorum_core::{Candidate, Description, DescriptionKind, MemberId, Negotiation, Signal};
use quorum_mls::admission::CHALLENGE_LEN;
use quorum_proto::limits::{
    MAX_CANDIDATE_BYTES, MAX_JOIN_REQUEST_BYTES, MAX_MID_BYTES, MAX_SDP_BYTES, MAX_SIGNAL_BYTES,
};

/// Version of both layers.
pub const VERSION: u8 = 1;
/// Length of a Welcome name at the delivery service.
pub const WELCOME_ID_LEN: usize = 16;

const ASK: u8 = 1;
const CHALLENGE: u8 = 2;
const REQUEST: u8 = 3;
const WELCOME: u8 = 4;
const REFUSED: u8 = 5;
const GROUP: u8 = 6;
const WAITING: u8 = 7;
const DECLINED: u8 = 8;

const JOINED: u8 = 1;
const HAND: u8 = 5;
const OFFER: u8 = 2;
const ANSWER: u8 = 3;
const CANDIDATE: u8 = 4;

/// The bytes are not a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the bytes are not a message between members")]
pub struct Malformed;

/// A message between members outside group encryption.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Passed<'a> {
    /// Asks for admission.
    Ask,
    /// Challenge a request must answer.
    Challenge([u8; CHALLENGE_LEN]),
    /// A join request sealed under the invitation.
    Request(&'a [u8]),
    /// Name under which a Welcome is stored.
    Welcome([u8; WELCOME_ID_LEN]),
    /// The request did not open: the link is not current.
    Refused,
    /// An MLS group message.
    Group(&'a [u8]),
    /// The request is valid and a person is deciding.
    Waiting,
    /// The person refused.
    Declined,
}

impl<'a> Passed<'a> {
    /// Encoded bytes.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let (kind, body): (u8, &[u8]) = match self {
            Self::Ask => (ASK, &[]),
            Self::Challenge(challenge) => (CHALLENGE, challenge),
            Self::Request(request) => (REQUEST, request),
            Self::Welcome(id) => (WELCOME, id),
            Self::Refused => (REFUSED, &[]),
            Self::Group(message) => (GROUP, message),
            Self::Waiting => (WAITING, &[]),
            Self::Declined => (DECLINED, &[]),
        };
        [&[VERSION, kind][..], body].concat()
    }

    /// Decodes a message from another member.
    ///
    /// # Errors
    ///
    /// [`Malformed`].
    pub fn decode(data: &'a [u8]) -> Result<Self, Malformed> {
        let [VERSION, kind, body @ ..] = data else { return Err(Malformed) };
        let empty = |passed| if body.is_empty() { Ok(passed) } else { Err(Malformed) };
        let some = |limit: usize| !body.is_empty() && body.len() <= limit;
        match *kind {
            ASK => empty(Self::Ask),
            WAITING => empty(Self::Waiting),
            DECLINED => empty(Self::Declined),
            CHALLENGE => body.try_into().map(Self::Challenge).map_err(|_| Malformed),
            REQUEST if some(MAX_JOIN_REQUEST_BYTES) => Ok(Self::Request(body)),
            WELCOME => body.try_into().map(Self::Welcome).map_err(|_| Malformed),
            REFUSED => empty(Self::Refused),
            GROUP if some(MAX_SIGNAL_BYTES) => Ok(Self::Group(body)),
            _ => Err(Malformed),
        }
    }
}

/// Content inside the group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Words {
    /// The newcomer holds the epoch keys.
    Joined,
    /// A signal of one negotiation.
    Signal(Negotiation, Signal),
    /// Hand raised (`true`) or lowered, in talk mode.
    Hand(bool),
}

/// A message inside the group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Letter {
    /// Sender, by server number.
    pub from: MemberId,
    /// Recipient.
    pub to: MemberId,
    /// Content.
    pub words: Words,
}

impl Letter {
    /// Bytes to seal, or `None` for an oversized signal.
    #[must_use]
    pub fn encode(&self) -> Option<Vec<u8>> {
        let mut out = vec![VERSION];
        out.extend_from_slice(&self.from.get().to_be_bytes());
        out.extend_from_slice(&self.to.get().to_be_bytes());
        let (negotiation, signal) = match &self.words {
            Words::Signal(negotiation, signal) => (negotiation, signal),
            Words::Joined => {
                out.push(JOINED);
                return Some(out);
            }
            Words::Hand(up) => {
                out.extend_from_slice(&[HAND, u8::from(*up)]);
                return Some(out);
            }
        };
        match signal {
            Signal::Description(description) => {
                if !description.fits() {
                    return None;
                }
                out.push(match description.kind {
                    DescriptionKind::Offer => OFFER,
                    DescriptionKind::Answer => ANSWER,
                });
                out.extend_from_slice(&negotiation.get().to_be_bytes());
                out.extend_from_slice(description.sdp.as_bytes());
            }
            Signal::Candidate(candidate) => {
                if !candidate.fits() {
                    return None;
                }
                out.push(CANDIDATE);
                out.extend_from_slice(&negotiation.get().to_be_bytes());
                match &candidate.mid {
                    Some(mid) => {
                        out.extend_from_slice(&[1, u8::try_from(mid.len()).ok()?]);
                        out.extend_from_slice(mid.as_bytes());
                    }
                    None => out.push(0),
                }
                match candidate.line {
                    Some(line) => {
                        out.push(1);
                        out.extend_from_slice(&line.to_be_bytes());
                    }
                    None => out.push(0),
                }
                out.extend_from_slice(candidate.candidate.as_bytes());
            }
        }
        Some(out)
    }

    /// Decodes an opened message.
    ///
    /// # Errors
    ///
    /// [`Malformed`].
    pub fn decode(bytes: &[u8]) -> Result<Self, Malformed> {
        let mut rest = bytes;
        if byte(&mut rest)? != VERSION {
            return Err(Malformed);
        }
        let from = member(&mut rest)?;
        let to = member(&mut rest)?;
        let kind = byte(&mut rest)?;
        let words = match kind {
            JOINED if rest.is_empty() => Words::Joined,
            HAND => match rest {
                [0] => Words::Hand(false),
                [1] => Words::Hand(true),
                _ => return Err(Malformed),
            },
            OFFER | ANSWER => {
                let negotiation = negotiation(&mut rest)?;
                if rest.is_empty() || rest.len() > MAX_SDP_BYTES {
                    return Err(Malformed);
                }
                let kind =
                    if kind == OFFER { DescriptionKind::Offer } else { DescriptionKind::Answer };
                let description = Description { kind, sdp: text(rest)? };
                Words::Signal(negotiation, Signal::Description(description))
            }
            CANDIDATE => {
                let negotiation = negotiation(&mut rest)?;
                let mid = match byte(&mut rest)? {
                    0 => None,
                    1 => {
                        let length = usize::from(byte(&mut rest)?);
                        if length > MAX_MID_BYTES {
                            return Err(Malformed);
                        }
                        Some(text(take(&mut rest, length)?)?)
                    }
                    _ => return Err(Malformed),
                };
                let line = match byte(&mut rest)? {
                    0 => None,
                    1 => Some(u16::from_be_bytes(array(&mut rest)?)),
                    _ => return Err(Malformed),
                };
                if rest.len() > MAX_CANDIDATE_BYTES {
                    return Err(Malformed);
                }
                let candidate = Candidate { candidate: text(rest)?, mid, line };
                Words::Signal(negotiation, Signal::Candidate(candidate))
            }
            _ => return Err(Malformed),
        };
        Ok(Self { from, to, words })
    }
}

fn take<'a>(rest: &mut &'a [u8], length: usize) -> Result<&'a [u8], Malformed> {
    let (taken, left) = rest.split_at_checked(length).ok_or(Malformed)?;
    *rest = left;
    Ok(taken)
}

fn array<const N: usize>(rest: &mut &[u8]) -> Result<[u8; N], Malformed> {
    take(rest, N)?.try_into().map_err(|_| Malformed)
}

fn byte(rest: &mut &[u8]) -> Result<u8, Malformed> {
    array::<1>(rest).map(|[byte]| byte)
}

/// Server member numbers start at one.
fn member(rest: &mut &[u8]) -> Result<MemberId, Malformed> {
    match u32::from_be_bytes(array(rest)?) {
        0 => Err(Malformed),
        number => Ok(MemberId::new(number)),
    }
}

fn negotiation(rest: &mut &[u8]) -> Result<Negotiation, Malformed> {
    Ok(Negotiation::new(u32::from_be_bytes(array(rest)?)))
}

fn text(bytes: &[u8]) -> Result<String, Malformed> {
    core::str::from_utf8(bytes).map(str::to_owned).map_err(|_| Malformed)
}
