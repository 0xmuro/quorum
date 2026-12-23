// SPDX-License-Identifier: AGPL-3.0-only
//! What two call members tell each other to connect their browsers.
//!
//! A session description holds addresses and a transport key fingerprint and is never printed;
//! `Debug` shows sizes only.

use core::fmt;
use quorum_proto::limits::{MAX_CANDIDATE_BYTES, MAX_MID_BYTES, MAX_SDP_BYTES};

/// A room member as numbered by the control server; numbers are not reused in a room.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MemberId(u32);

impl MemberId {
    /// Wraps the server's number.
    #[must_use]
    pub const fn new(number: u32) -> Self {
        Self(number)
    }

    /// The server's number.
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }
}

/// One connection attempt. Host reports about earlier attempts are ignored.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ConnectionId(u32);

impl ConnectionId {
    /// Wraps an engine number.
    #[must_use]
    pub const fn new(number: u32) -> Self {
        Self(number)
    }

    /// The number.
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }
}

/// Number of one negotiation, chosen by the offerer and repeated in its signals. Signals of other
/// negotiations, late or resent after reconnect, are ignored.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Negotiation(u32);

impl Negotiation {
    /// Wraps the number.
    #[must_use]
    pub const fn new(number: u32) -> Self {
        Self(number)
    }

    /// The number.
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }
}

/// Offer or answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DescriptionKind {
    /// Offer.
    Offer,
    /// Answer.
    Answer,
}

/// A session description (SDP). The engine only carries it.
#[derive(Clone, PartialEq, Eq)]
pub struct Description {
    /// Offer or answer.
    pub kind: DescriptionKind,
    /// SDP text.
    pub sdp: String,
}

impl Description {
    /// Whether present and within the server's relay limit.
    #[must_use]
    pub fn fits(&self) -> bool {
        !self.sdp.is_empty() && self.sdp.len() <= MAX_SDP_BYTES
    }
}

impl fmt::Debug for Description {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Description")
            .field("kind", &self.kind)
            .field("sdp_bytes", &self.sdp.len())
            .finish()
    }
}

/// An ICE candidate.
#[derive(Clone, PartialEq, Eq)]
pub struct Candidate {
    /// Candidate line; empty marks the end.
    pub candidate: String,
    /// Media id.
    pub mid: Option<String>,
    /// Media description index.
    pub line: Option<u16>,
}

impl Candidate {
    /// Whether within the server's relay limit.
    #[must_use]
    pub fn fits(&self) -> bool {
        self.candidate.len() <= MAX_CANDIDATE_BYTES
            && self.mid.as_ref().is_none_or(|mid| mid.len() <= MAX_MID_BYTES)
    }
}

impl fmt::Debug for Candidate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Candidate")
            .field("candidate_bytes", &self.candidate.len())
            .field("line", &self.line)
            .finish_non_exhaustive()
    }
}

/// What two members exchange through the control server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Signal {
    /// An offer or answer.
    Description(Description),
    /// An address.
    Candidate(Candidate),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_come_back_as_they_went_in() {
        for number in [0, 1, 7, u32::MAX] {
            assert_eq!(MemberId::new(number).get(), number);
            assert_eq!(ConnectionId::new(number).get(), number);
            assert_eq!(Negotiation::new(number).get(), number);
        }
    }
}
