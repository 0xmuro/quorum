// SPDX-License-Identifier: AGPL-3.0-only
//! One connection to one peer: message order.
//!
//! A browser accepts a candidate only after its description. So own candidates wait until the own
//! description is sent, and remote ones until the remote description is applied.

use crate::description::quiet_description;
use crate::engine::{Effect, Output, PeerFailure};
use crate::signal::{
    Candidate, ConnectionId, Description, DescriptionKind, MemberId, Negotiation, Signal,
};
use crate::time::Timestamp;

/// Maximum candidates per direction; a browser offers a few per interface.
pub const MAX_CANDIDATES: usize = 64;

/// Side of the negotiation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// The earlier member, which offers.
    Offerer,
    /// The later member, which answers.
    Answerer,
}

impl Role {
    const fn ours(self) -> DescriptionKind {
        match self {
            Self::Offerer => DescriptionKind::Offer,
            Self::Answerer => DescriptionKind::Answer,
        }
    }

    const fn theirs(self) -> DescriptionKind {
        match self {
            Self::Offerer => DescriptionKind::Answer,
            Self::Answerer => DescriptionKind::Offer,
        }
    }
}

pub(crate) fn is_offer(signal: &Signal) -> bool {
    matches!(signal, Signal::Description(said) if said.kind == DescriptionKind::Offer)
}

#[derive(Clone, Debug)]
pub(crate) struct Link {
    pub(crate) connection: ConnectionId,
    pub(crate) peer: MemberId,
    pub(crate) role: Role,
    /// Known to the offerer at once, to the answerer with the offer.
    negotiation: Option<Negotiation>,
    sent_description: bool,
    got_description: bool,
    pub(crate) connected: bool,
    pub(crate) deadline: Timestamp,
    /// Own candidates waiting for the own description.
    unsent: Vec<Candidate>,
    /// Remote candidates waiting for their description.
    unapplied: Vec<(Negotiation, Candidate)>,
    ours_seen: usize,
    theirs_seen: usize,
}

impl Link {
    pub(crate) fn new(
        connection: ConnectionId,
        peer: MemberId,
        role: Role,
        deadline: Timestamp,
    ) -> Self {
        Self {
            connection,
            peer,
            role,
            negotiation: match role {
                Role::Offerer => Some(Negotiation::new(connection.get())),
                Role::Answerer => None,
            },
            sent_description: false,
            got_description: false,
            connected: false,
            deadline,
            unsent: Vec::new(),
            unapplied: Vec::new(),
            ours_seen: 0,
            theirs_seen: 0,
        }
    }

    /// Whether `signal` is a newer offer: the offerer abandoned this connection.
    pub(crate) fn superseded_by(&self, negotiation: Negotiation, signal: &Signal) -> bool {
        self.role == Role::Answerer
            && self.negotiation.is_some_and(|ours| negotiation.get() > ours.get())
            && is_offer(signal)
    }

    /// A signal from the peer.
    pub(crate) fn heard(
        &mut self,
        negotiation: Negotiation,
        signal: Signal,
        out: &mut Vec<Output>,
    ) -> Result<(), PeerFailure> {
        if self.negotiation.is_some_and(|ours| ours != negotiation) {
            return Ok(());
        }
        match signal {
            Signal::Description(description) => {
                self.their_description(negotiation, description, out)?;
            }
            Signal::Candidate(candidate) => {
                if self.theirs_seen < MAX_CANDIDATES && candidate.fits() {
                    self.theirs_seen += 1;
                    if self.got_description {
                        out.push(self.add(candidate));
                    } else {
                        self.unapplied.push((negotiation, candidate));
                    }
                }
            }
        }
        Ok(())
    }

    fn their_description(
        &mut self,
        negotiation: Negotiation,
        description: Description,
        out: &mut Vec<Output>,
    ) -> Result<(), PeerFailure> {
        // An answer before an offer, or a second description, is not part of the protocol.
        let expected = description.kind == self.role.theirs()
            && !self.got_description
            && (self.role == Role::Answerer || self.sent_description);
        if !expected {
            return Ok(());
        }
        if !description.fits() {
            return Err(PeerFailure::BadDescription);
        }
        self.got_description = true;
        self.negotiation = Some(negotiation);
        let sdp = quiet_description(&description.sdp);
        out.push(Output::Effect(Effect::ApplyDescription {
            connection: self.connection,
            description: Description { kind: description.kind, sdp },
        }));
        for (of, candidate) in std::mem::take(&mut self.unapplied) {
            if of == negotiation {
                out.push(self.add(candidate));
            }
        }
        Ok(())
    }

    fn add(&self, candidate: Candidate) -> Output {
        Output::Effect(Effect::AddCandidate { connection: self.connection, candidate })
    }

    /// Nothing is sent before the negotiation is numbered; the answerer sends nothing before the
    /// offer.
    fn send(&self, signal: Signal) -> Option<Output> {
        let negotiation = self.negotiation?;
        Some(Output::Effect(Effect::Send { to: self.peer, negotiation, signal }))
    }

    /// Output of the own browser.
    pub(crate) fn produced(
        &mut self,
        signal: Signal,
        out: &mut Vec<Output>,
    ) -> Result<(), PeerFailure> {
        match signal {
            Signal::Description(description) => {
                let expected = description.kind == self.role.ours()
                    && !self.sent_description
                    && (self.role == Role::Offerer || self.got_description);
                if !expected {
                    return Ok(());
                }
                if !description.fits() {
                    return Err(PeerFailure::BadDescription);
                }
                self.sent_description = true;
                out.extend(self.send(Signal::Description(description)));
                for candidate in std::mem::take(&mut self.unsent) {
                    out.extend(self.send(Signal::Candidate(candidate)));
                }
            }
            Signal::Candidate(candidate) => {
                if self.ours_seen < MAX_CANDIDATES && candidate.fits() {
                    self.ours_seen += 1;
                    if self.sent_description {
                        out.extend(self.send(Signal::Candidate(candidate)));
                    } else {
                        self.unsent.push(candidate);
                    }
                }
            }
        }
        Ok(())
    }
}
