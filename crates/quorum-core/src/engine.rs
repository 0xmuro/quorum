// SPDX-License-Identifier: AGPL-3.0-only
//! The call lifecycle: idle, joining, in a room, and the connection to the other member or, when a
//! relay carries the call, to the relay.
//!
//! While the group says whom to connect with, a failed connection is replaced. After
//! [`MAX_ATTEMPTS`] in a row the failure is reported, and the offerer retries every
//! [`RETRY_LATER_MS`].

use std::collections::BTreeSet;

use crate::link::{Link, Role, is_offer};
use crate::signal::{Candidate, ConnectionId, Description, MemberId, Negotiation, Signal};
use crate::time::Timestamp;
use quorum_proto::RoomId;

/// Time the control server has to answer a join.
pub const JOIN_TIMEOUT_MS: u64 = 10_000;
/// Time a join that waits for the host waits for the next server answer. The host asks again within
/// ten seconds; a hidden page may throttle that to a minute.
pub const HOST_SILENCE_MS: u64 = 120_000;

/// Time two browsers have to connect.
pub const CONNECT_TIMEOUT_MS: u64 = 20_000;

/// Connections tried in a row before the failure is reported.
pub const MAX_ATTEMPTS: u8 = 3;

/// Retry interval after a reported failure, while the other member holds the room keys.
pub const RETRY_LATER_MS: u64 = 30_000;

/// Time an interrupted connection is given before the offerer replaces it. The answerer waits as
/// for a first connection.
pub const RECOVERY_MS: u64 = 5_000;

/// A user action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// Enter a room.
    Join(RoomId),
    /// Leave the room, or cancel a join in progress.
    Leave,
}

/// Input from the host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    /// A user action.
    Command(Command),
    /// A relay carries this room's calls: the engine makes one connection to it instead of one per
    /// member. Sent before [`Input::ControlJoined`]; it holds until the next leave.
    UseRelay,
    /// The control server admitted the join, the first time or after a reconnect.
    ControlJoined,
    /// The control server refused the join.
    ControlRefused {
        /// Refusal reason as sent.
        reason: String,
    },
    /// The control connection failed.
    ControlFailed,
    /// A member holds the keys of the group: connect to it. Presence in the room alone connects
    /// nothing.
    PeerSecured {
        /// The member.
        peer: MemberId,
        /// Whether this side makes the offer.
        offer: bool,
    },
    /// The member left or no longer holds the keys.
    PeerUnsecured(MemberId),
    /// A signal from another member, relayed by the server.
    Remote {
        /// Sender.
        from: MemberId,
        /// Which negotiation it belongs to.
        negotiation: Negotiation,
        /// What.
        signal: Signal,
    },
    /// The browser produced a signal for a connection.
    Local {
        /// The connection it belongs to.
        connection: ConnectionId,
        /// What.
        signal: Signal,
    },
    /// The browsers are connected.
    MediaConnected(ConnectionId),
    /// The connection is interrupted and may recover.
    MediaInterrupted(ConnectionId),
    /// The browsers cannot connect, or the connection is lost.
    MediaFailed(ConnectionId),
    /// Time passed. The host sends it when an armed timer fires.
    Tick,
}

/// State of the engine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Not in a room.
    Idle,
    /// Waiting for the control server until `deadline`.
    Joining {
        /// The room being joined.
        room: RoomId,
        /// When the join is abandoned.
        deadline: Timestamp,
    },
    /// In a room.
    InCall {
        /// The room.
        room: RoomId,
    },
}

/// The connection to the other member of the call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeerState {
    /// Nobody to talk to.
    Alone,
    /// The browsers are negotiating.
    Connecting,
    /// Media flows.
    Connected,
}

/// Something the host must do. Effects of one connection are carried out in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    /// Open the control connection for this room.
    OpenControl(RoomId),
    /// Close the control connection.
    CloseControl,
    /// Call the engine with [`Input::Tick`] at or after this moment.
    ArmTimer(Timestamp),
    /// Create a peer connection; the offerer also makes the offer.
    OpenPeer {
        /// Its number.
        connection: ConnectionId,
        /// Offerer or answerer.
        role: Role,
    },
    /// Create the connection to the relay: get a ticket, make and post the offer.
    OpenRelay {
        /// Its number: [`Effect::ClosePeer`] closes it.
        connection: ConnectionId,
    },
    /// Apply the peer's description and, for an offer, make the answer.
    ApplyDescription {
        /// The connection.
        connection: ConnectionId,
        /// The description.
        description: Description,
    },
    /// Add a candidate address of the peer.
    AddCandidate {
        /// The connection.
        connection: ConnectionId,
        /// The address.
        candidate: Candidate,
    },
    /// Close a browser connection.
    ClosePeer(ConnectionId),
    /// Send a signal to a member through the control server.
    Send {
        /// To whom.
        to: MemberId,
        /// Which negotiation it belongs to.
        negotiation: Negotiation,
        /// What.
        signal: Signal,
    },
}

/// Why a join did not complete.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JoinFailure {
    /// The control server did not answer in time.
    TimedOut,
    /// The control connection failed, or refused for a reason this build does not know.
    ControlFailed,
    /// The room already holds as many members as a call can.
    RoomFull,
    /// The server has no room for another room just now.
    ServerBusy,
    /// The server does not accept this room id.
    InvalidRoom,
    /// The pass of the link does not open this room.
    NotAdmitted,
}

impl JoinFailure {
    /// Parses the server's refusal reason, only here. `None` means nothing ends: the room is not
    /// open yet.
    #[must_use]
    pub fn from_refusal(reason: &str) -> Option<Self> {
        Some(match reason {
            "not_founded" => return None,
            "room_full" => Self::RoomFull,
            "busy" => Self::ServerBusy,
            "invalid_room" => Self::InvalidRoom,
            "not_admitted" => Self::NotAdmitted,
            _ => Self::ControlFailed,
        })
    }
}

/// Why a connection to a peer ended without being asked to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeerFailure {
    /// The browsers did not connect in time.
    TimedOut,
    /// The browser reported that the connection cannot work.
    Media,
    /// A description was empty or too large for the server.
    BadDescription,
}

/// Why a command was ignored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rejection {
    /// A join was asked for while already joining or in a call.
    Busy,
    /// A leave was asked for while idle.
    NotInRoom,
}

/// Something the interface should show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// The phase changed.
    PhaseChanged(Phase),
    /// A join ended without a call.
    JoinFailed(JoinFailure),
    /// A command was ignored.
    Rejected(Rejection),
    /// No one who may open the room has done so; the join goes on and the host asks again.
    HostAwaited,
    /// The connection to the other member changed.
    PeerChanged(PeerState),
    /// The connection to the other member failed.
    PeerFailed(PeerFailure),
    /// The control connection was lost during a call; media may go on.
    ControlLost,
}

/// One item of the engine's answer: do this, or show that.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Output {
    /// For the host.
    Effect(Effect),
    /// For the interface.
    Event(Event),
}

/// The member the group says to connect with.
#[derive(Clone, Copy, Debug)]
struct Secured {
    peer: MemberId,
    role: Role,
    /// Failed connections since one worked.
    failures: u8,
    /// Time of the retry after a reported failure.
    again: Option<Timestamp>,
}

/// The engine.
#[derive(Debug)]
pub struct Engine {
    phase: Phase,
    secured: Option<Secured>,
    link: Option<Link>,
    last_connection: u32,
    /// A relay carries the call.
    relay_mode: bool,
    /// Members holding the group keys, when a relay carries the call.
    holders: BTreeSet<MemberId>,
    relay: Option<RelayLink>,
    /// The join is waiting for someone to open the room.
    awaits_host: bool,
    /// Failed relay connections since one worked.
    relay_failures: u8,
    /// When to try the relay again after the failure was told.
    relay_again: Option<Timestamp>,
}

/// The connection to the relay.
#[derive(Clone, Copy, Debug)]
struct RelayLink {
    connection: ConnectionId,
    connected: bool,
    deadline: Timestamp,
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

impl Engine {
    /// Creates an idle engine.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            phase: Phase::Idle,
            secured: None,
            link: None,
            last_connection: 0,
            relay_mode: false,
            holders: BTreeSet::new(),
            relay: None,
            awaits_host: false,
            relay_failures: 0,
            relay_again: None,
        }
    }

    /// Where the engine is now.
    #[must_use]
    pub const fn phase(&self) -> &Phase {
        &self.phase
    }

    /// The state of the connection to the other member.
    #[must_use]
    pub fn peer_state(&self) -> PeerState {
        if self.relay_mode {
            return match &self.relay {
                None => PeerState::Alone,
                Some(relay) if relay.connected => PeerState::Connected,
                Some(_) => PeerState::Connecting,
            };
        }
        match &self.link {
            None => PeerState::Alone,
            Some(link) if link.connected => PeerState::Connected,
            Some(_) => PeerState::Connecting,
        }
    }

    /// Handles one input. `now` must not go backwards.
    pub fn handle(&mut self, now: Timestamp, input: Input) -> Vec<Output> {
        let mut out = Vec::new();
        match input {
            Input::Command(Command::Join(room)) => self.join(now, room, &mut out),
            Input::Command(Command::Leave) => self.leave(&mut out),
            Input::UseRelay => self.relay_mode = true,
            Input::ControlJoined => self.control_joined(&mut out),
            Input::ControlRefused { reason } => match JoinFailure::from_refusal(&reason) {
                Some(failure) => self.fail_join(failure, &mut out),
                None => self.await_host(now, &mut out),
            },
            Input::ControlFailed => self.control_failed(&mut out),
            Input::PeerSecured { peer, .. } if self.relay_mode => {
                self.holder_secured(now, peer, &mut out);
            }
            Input::PeerSecured { peer, offer } => self.peer_secured(now, peer, offer, &mut out),
            Input::PeerUnsecured(peer) if self.relay_mode => {
                if self.holders.remove(&peer) && self.holders.is_empty() {
                    self.close_relay(&mut out);
                    self.relay_again = None;
                }
            }
            Input::PeerUnsecured(peer) => {
                if self.secured.is_some_and(|secured| secured.peer == peer) {
                    self.secured = None;
                    self.close_link(&mut out);
                }
            }
            Input::Remote { from, negotiation, signal } => {
                self.follow(now, from, negotiation, &signal, &mut out);
                self.on_link(
                    &mut out,
                    |link| link.peer == from,
                    |link, out| link.heard(negotiation, signal, out),
                );
            }
            Input::Local { connection, signal } => {
                self.on_link(
                    &mut out,
                    |link| link.connection == connection,
                    |link, out| link.produced(signal, out),
                );
            }
            Input::MediaConnected(connection) if self.relay_mode => {
                self.relay_connected(connection, &mut out);
            }
            Input::MediaInterrupted(connection) if self.relay_mode => {
                self.relay_interrupted(now, connection, &mut out);
            }
            Input::MediaFailed(connection) if self.relay_mode => {
                if self.relay.is_some_and(|relay| relay.connection == connection) {
                    self.relay_failed(now, PeerFailure::Media, &mut out);
                }
            }
            Input::MediaConnected(connection) => self.media_connected(connection, &mut out),
            Input::MediaInterrupted(connection) => {
                self.media_interrupted(now, connection, &mut out);
            }
            Input::MediaFailed(connection) => {
                if self.link.as_ref().is_some_and(|link| link.connection == connection) {
                    self.attempt_failed(now, PeerFailure::Media, &mut out);
                }
            }
            Input::Tick => self.tick(now, &mut out),
        }
        out
    }

    fn set_phase(&mut self, phase: Phase, out: &mut Vec<Output>) {
        self.phase = phase.clone();
        out.push(Output::Event(Event::PhaseChanged(phase)));
    }

    fn join(&mut self, now: Timestamp, room: RoomId, out: &mut Vec<Output>) {
        if self.phase != Phase::Idle {
            out.push(Output::Event(Event::Rejected(Rejection::Busy)));
            return;
        }
        let deadline = now.after_millis(JOIN_TIMEOUT_MS);
        self.awaits_host = false;
        out.push(Output::Effect(Effect::OpenControl(room)));
        out.push(Output::Effect(Effect::ArmTimer(deadline)));
        self.set_phase(Phase::Joining { room, deadline }, out);
    }

    fn leave(&mut self, out: &mut Vec<Output>) {
        if self.phase == Phase::Idle {
            out.push(Output::Event(Event::Rejected(Rejection::NotInRoom)));
            return;
        }
        self.secured = None;
        self.close_link(out);
        self.close_relay(out);
        self.holders.clear();
        self.relay_mode = false;
        self.relay_again = None;
        out.push(Output::Effect(Effect::CloseControl));
        self.set_phase(Phase::Idle, out);
    }

    fn control_joined(&mut self, out: &mut Vec<Output>) {
        match self.phase {
            Phase::Joining { room, .. } => self.set_phase(Phase::InCall { room }, out),
            // Reconnected with a new number: the group is joined again before connecting.
            Phase::InCall { .. } => {
                self.secured = None;
                self.close_link(out);
                self.close_relay(out);
                self.holders.clear();
                self.relay_again = None;
            }
            // A late answer after leave or timeout is ignored.
            Phase::Idle => {}
        }
    }

    fn control_failed(&mut self, out: &mut Vec<Output>) {
        match self.phase {
            // A join waiting for the host survives a lost connection; silence ends it.
            Phase::Joining { .. } if self.awaits_host => {}
            Phase::Joining { .. } => self.fail_join(JoinFailure::ControlFailed, out),
            Phase::InCall { .. } => out.push(Output::Event(Event::ControlLost)),
            Phase::Idle => {}
        }
    }

    /// Keeps the join with a new deadline counted from this answer. In a call the refusal is of a
    /// rejoin, which the host repeats itself.
    fn await_host(&mut self, now: Timestamp, out: &mut Vec<Output>) {
        if let Phase::Joining { room, .. } = self.phase {
            let deadline = now.after_millis(HOST_SILENCE_MS);
            self.phase = Phase::Joining { room, deadline };
            self.awaits_host = true;
            out.push(Output::Effect(Effect::ArmTimer(deadline)));
            out.push(Output::Event(Event::HostAwaited));
        }
    }

    fn fail_join(&mut self, failure: JoinFailure, out: &mut Vec<Output>) {
        if matches!(self.phase, Phase::Joining { .. }) {
            out.push(Output::Effect(Effect::CloseControl));
            out.push(Output::Event(Event::JoinFailed(failure)));
            self.set_phase(Phase::Idle, out);
        }
    }

    fn peer_secured(&mut self, now: Timestamp, peer: MemberId, offer: bool, out: &mut Vec<Output>) {
        if matches!(self.phase, Phase::InCall { .. }) {
            // New keys, and perhaps another browser behind the same number: close the old
            // connection.
            self.close_link(out);
            let role = if offer { Role::Offerer } else { Role::Answerer };
            self.secured = Some(Secured { peer, role, failures: 0, again: None });
            self.open_link(now, peer, role, out);
        }
    }

    /// Replaces the connection with a new one to the same peer, without reporting that no one is
    /// there.
    fn replace_link(&mut self, now: Timestamp, to: Secured, out: &mut Vec<Output>) {
        if let Some(link) = self.link.take() {
            out.push(Output::Effect(Effect::ClosePeer(link.connection)));
        }
        self.open_link(now, to.peer, to.role, out);
    }

    /// The answerer follows a newer offer, even after giving up.
    fn follow(
        &mut self,
        now: Timestamp,
        from: MemberId,
        negotiation: Negotiation,
        signal: &Signal,
        out: &mut Vec<Output>,
    ) {
        let Some(secured) = self.secured.filter(|secured| secured.peer == from) else { return };
        let newer = match &self.link {
            Some(link) => link.superseded_by(negotiation, signal),
            None => secured.role == Role::Answerer && is_offer(signal),
        };
        if newer {
            self.replace_link(now, secured, out);
        }
    }

    fn attempt_failed(&mut self, now: Timestamp, failure: PeerFailure, out: &mut Vec<Output>) {
        let Some(secured) = &mut self.secured else { return };
        secured.failures = secured.failures.saturating_add(1);
        if secured.failures < MAX_ATTEMPTS {
            let secured = *secured;
            return self.replace_link(now, secured, out);
        }
        // The answerer waits for the next offer.
        if secured.role == Role::Offerer {
            let at = now.after_millis(RETRY_LATER_MS);
            secured.again = Some(at);
            out.push(Output::Effect(Effect::ArmTimer(at)));
        }
        self.fail_link(failure, out);
    }

    /// Retries after the pause.
    fn try_again(&mut self, now: Timestamp, out: &mut Vec<Output>) {
        let Some(secured) = &mut self.secured else { return };
        if self.link.is_none() && secured.again.is_some_and(|at| now >= at) {
            secured.again = None;
            let secured = *secured;
            self.open_link(now, secured.peer, secured.role, out);
        }
    }

    fn media_interrupted(&mut self, now: Timestamp, of: ConnectionId, out: &mut Vec<Output>) {
        let Some(link) = self.link.as_mut().filter(|link| link.connection == of) else { return };
        if !link.connected {
            return;
        }
        link.connected = false;
        let patience = match link.role {
            Role::Offerer => RECOVERY_MS,
            Role::Answerer => CONNECT_TIMEOUT_MS,
        };
        link.deadline = now.after_millis(patience);
        out.push(Output::Effect(Effect::ArmTimer(link.deadline)));
        out.push(Output::Event(Event::PeerChanged(PeerState::Connecting)));
    }

    fn open_link(&mut self, now: Timestamp, peer: MemberId, role: Role, out: &mut Vec<Output>) {
        // Would take four billion attempts in one page.
        self.last_connection = self.last_connection.wrapping_add(1);
        let connection = ConnectionId::new(self.last_connection);
        let deadline = now.after_millis(CONNECT_TIMEOUT_MS);
        self.link = Some(Link::new(connection, peer, role, deadline));
        out.push(Output::Effect(Effect::OpenPeer { connection, role }));
        out.push(Output::Effect(Effect::ArmTimer(deadline)));
        out.push(Output::Event(Event::PeerChanged(PeerState::Connecting)));
    }

    fn close_link(&mut self, out: &mut Vec<Output>) {
        if let Some(link) = self.link.take() {
            out.push(Output::Effect(Effect::ClosePeer(link.connection)));
            out.push(Output::Event(Event::PeerChanged(PeerState::Alone)));
        }
    }

    fn fail_link(&mut self, failure: PeerFailure, out: &mut Vec<Output>) {
        if self.link.is_some() {
            out.push(Output::Event(Event::PeerFailed(failure)));
            self.close_link(out);
        }
    }

    fn on_link(
        &mut self,
        out: &mut Vec<Output>,
        mine: impl FnOnce(&Link) -> bool,
        act: impl FnOnce(&mut Link, &mut Vec<Output>) -> Result<(), PeerFailure>,
    ) {
        let Some(link) = self.link.as_mut().filter(|link| mine(link)) else { return };
        if let Err(failure) = act(link, out) {
            self.fail_link(failure, out);
        }
    }

    fn media_connected(&mut self, connection: ConnectionId, out: &mut Vec<Output>) {
        if let Some(link) = &mut self.link
            && link.connection == connection
            && !link.connected
        {
            link.connected = true;
            if let Some(secured) = &mut self.secured {
                secured.failures = 0;
            }
            out.push(Output::Event(Event::PeerChanged(PeerState::Connected)));
        }
    }

    fn tick(&mut self, now: Timestamp, out: &mut Vec<Output>) {
        if let Phase::Joining { deadline, .. } = self.phase
            && now >= deadline
        {
            self.fail_join(JoinFailure::TimedOut, out);
        }
        if self.link.as_ref().is_some_and(|link| !link.connected && now >= link.deadline) {
            self.attempt_failed(now, PeerFailure::TimedOut, out);
        }
        if self.relay.is_some_and(|relay| !relay.connected && now >= relay.deadline) {
            self.relay_failed(now, PeerFailure::TimedOut, out);
        }
        self.try_again(now, out);
        self.try_relay_again(now, out);
    }

    // ---------------------------------------------------------------- the relay

    /// The first member holding the keys opens the single connection to the relay.
    fn holder_secured(&mut self, now: Timestamp, peer: MemberId, out: &mut Vec<Output>) {
        if !matches!(self.phase, Phase::InCall { .. }) {
            return;
        }
        self.holders.insert(peer);
        if self.relay.is_none() && self.relay_again.is_none() {
            self.relay_failures = 0;
            self.open_relay(now, out);
        }
    }

    fn open_relay(&mut self, now: Timestamp, out: &mut Vec<Output>) {
        self.last_connection = self.last_connection.wrapping_add(1);
        let connection = ConnectionId::new(self.last_connection);
        let deadline = now.after_millis(CONNECT_TIMEOUT_MS);
        self.relay = Some(RelayLink { connection, connected: false, deadline });
        out.push(Output::Effect(Effect::OpenRelay { connection }));
        out.push(Output::Effect(Effect::ArmTimer(deadline)));
        out.push(Output::Event(Event::PeerChanged(PeerState::Connecting)));
    }

    fn close_relay(&mut self, out: &mut Vec<Output>) {
        if let Some(relay) = self.relay.take() {
            out.push(Output::Effect(Effect::ClosePeer(relay.connection)));
            out.push(Output::Event(Event::PeerChanged(PeerState::Alone)));
        }
    }

    fn relay_connected(&mut self, connection: ConnectionId, out: &mut Vec<Output>) {
        if let Some(relay) = &mut self.relay
            && relay.connection == connection
            && !relay.connected
        {
            relay.connected = true;
            self.relay_failures = 0;
            out.push(Output::Event(Event::PeerChanged(PeerState::Connected)));
        }
    }

    fn relay_interrupted(&mut self, now: Timestamp, of: ConnectionId, out: &mut Vec<Output>) {
        let Some(relay) = self.relay.as_mut().filter(|relay| relay.connection == of) else {
            return;
        };
        if !relay.connected {
            return;
        }
        relay.connected = false;
        relay.deadline = now.after_millis(RECOVERY_MS);
        out.push(Output::Effect(Effect::ArmTimer(relay.deadline)));
        out.push(Output::Event(Event::PeerChanged(PeerState::Connecting)));
    }

    /// Retries a failed relay connection a few times, then reports and retries after a pause while
    /// anyone is there.
    fn relay_failed(&mut self, now: Timestamp, failure: PeerFailure, out: &mut Vec<Output>) {
        self.relay_failures = self.relay_failures.saturating_add(1);
        if self.relay_failures < MAX_ATTEMPTS {
            if let Some(old) = self.relay.take() {
                out.push(Output::Effect(Effect::ClosePeer(old.connection)));
            }
            return self.open_relay(now, out);
        }
        if self.relay.is_some() {
            out.push(Output::Event(Event::PeerFailed(failure)));
            self.close_relay(out);
        }
        let at = now.after_millis(RETRY_LATER_MS);
        self.relay_again = Some(at);
        out.push(Output::Effect(Effect::ArmTimer(at)));
    }

    fn try_relay_again(&mut self, now: Timestamp, out: &mut Vec<Output>) {
        if self.relay.is_none()
            && !self.holders.is_empty()
            && self.relay_again.is_some_and(|at| now >= at)
        {
            self.relay_again = None;
            self.relay_failures = 0;
            self.open_relay(now, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DescriptionKind, MAX_CANDIDATES};
    use proptest::prelude::*;
    use quorum_proto::limits::{MAX_CANDIDATE_BYTES, MAX_MID_BYTES, MAX_SDP_BYTES};

    const PEER: MemberId = MemberId::new(7);
    const FIRST: ConnectionId = ConnectionId::new(1);

    fn room(n: u8) -> RoomId {
        RoomId::from_bytes([n; 16])
    }

    fn at(millis: u64) -> Timestamp {
        Timestamp::from_millis(millis)
    }

    fn join(engine: &mut Engine, now: u64, n: u8) -> Vec<Output> {
        engine.handle(at(now), Input::Command(Command::Join(room(n))))
    }

    const fn secured(peer: MemberId, offer: bool) -> Input {
        Input::PeerSecured { peer, offer }
    }

    fn description(kind: DescriptionKind, sdp: &str) -> Signal {
        Signal::Description(Description { kind, sdp: sdp.to_owned() })
    }

    fn offer() -> Signal {
        description(DescriptionKind::Offer, "offer")
    }

    fn answer() -> Signal {
        description(DescriptionKind::Answer, "answer")
    }

    fn address(n: usize) -> Candidate {
        Candidate { candidate: format!("candidate:{n}"), mid: Some("0".to_owned()), line: Some(0) }
    }

    fn candidate(n: usize) -> Signal {
        Signal::Candidate(address(n))
    }

    /// The offer negotiation carries the number of the offerer's first connection.
    const TALK: Negotiation = Negotiation::new(1);

    fn theirs(signal: Signal) -> Input {
        Input::Remote { from: PEER, negotiation: TALK, signal }
    }

    fn of_negotiation(number: u32, signal: Signal) -> Input {
        Input::Remote { from: PEER, negotiation: Negotiation::new(number), signal }
    }

    fn ours(signal: Signal) -> Input {
        Input::Local { connection: FIRST, signal }
    }

    fn effects(out: &[Output]) -> Vec<Effect> {
        out.iter()
            .filter_map(|o| match o {
                Output::Effect(effect) => Some(effect.clone()),
                Output::Event(_) => None,
            })
            .collect()
    }

    fn send(signal: Signal) -> Effect {
        Effect::Send { to: PEER, negotiation: TALK, signal }
    }

    fn add(n: usize) -> Effect {
        Effect::AddCandidate { connection: FIRST, candidate: address(n) }
    }

    fn apply(signal: Signal) -> Effect {
        let Signal::Description(description) = signal else { panic!("not a description") };
        Effect::ApplyDescription { connection: FIRST, description }
    }

    /// In room 1 with no one secured.
    fn alone() -> Engine {
        let mut engine = Engine::new();
        join(&mut engine, 0, 1);
        engine.handle(at(1), Input::ControlJoined);
        engine
    }

    /// In room 1, admitted by `PEER`: answerer.
    fn answering() -> Engine {
        let mut engine = alone();
        engine.handle(at(1), secured(PEER, false));
        engine
    }

    #[test]
    fn the_browser_gets_the_peers_description_without_what_would_tell_when_they_speak() {
        let theirs_says = "m=audio 9 X 111\r\na=extmap:1 urn:ietf:params:rtp-hdrext:ssrc-audio-level\r\na=rtpmap:111 opus/48000/2\r\n";
        let browser_gets = "m=audio 9 X 111\r\na=rtpmap:111 opus/48000/2\r\na=fmtp:111 cbr=1;usedtx=0;stereo=0;maxaveragebitrate=31999\r\n";
        let mut engine = answering();
        let out = engine.handle(at(2), theirs(description(DescriptionKind::Offer, theirs_says)));
        let applied = apply(description(DescriptionKind::Offer, browser_gets));
        assert!(effects(&out).contains(&applied), "{out:?}");
    }

    /// Admitted `PEER`: offerer.
    fn offering() -> Engine {
        let mut engine = alone();
        engine.handle(at(2), secured(PEER, true));
        engine
    }

    // ---------------------------------------------------------------- through a relay

    const THIRD: MemberId = MemberId::new(8);

    /// In room 1 with a relay.
    fn through_a_relay() -> Engine {
        let mut engine = Engine::new();
        join(&mut engine, 0, 1);
        engine.handle(at(0), Input::UseRelay);
        engine.handle(at(1), Input::ControlJoined);
        engine
    }

    #[test]
    fn the_first_who_holds_the_keys_opens_the_one_connection_to_the_relay_and_the_rest_add_nothing()
    {
        let mut engine = through_a_relay();
        assert_eq!(engine.peer_state(), PeerState::Alone);
        let out = engine.handle(at(2), secured(PEER, true));
        assert_eq!(
            out,
            vec![
                Output::Effect(Effect::OpenRelay { connection: FIRST }),
                Output::Effect(Effect::ArmTimer(at(2 + CONNECT_TIMEOUT_MS))),
                Output::Event(Event::PeerChanged(PeerState::Connecting)),
            ]
        );
        assert!(engine.handle(at(3), secured(THIRD, false)).is_empty());
        assert_eq!(engine.peer_state(), PeerState::Connecting);
        let out = engine.handle(at(4), Input::MediaConnected(FIRST));
        assert_eq!(out, vec![Output::Event(Event::PeerChanged(PeerState::Connected))]);
        assert_eq!(engine.peer_state(), PeerState::Connected);
    }

    #[test]
    fn the_relay_connection_stays_until_the_last_holder_is_gone() {
        let mut engine = through_a_relay();
        engine.handle(at(2), secured(PEER, true));
        engine.handle(at(3), secured(THIRD, true));
        engine.handle(at(4), Input::MediaConnected(FIRST));
        assert!(engine.handle(at(5), Input::PeerUnsecured(PEER)).is_empty());
        assert!(engine.handle(at(6), Input::PeerUnsecured(PEER)).is_empty(), "twice");
        let out = engine.handle(at(7), Input::PeerUnsecured(THIRD));
        assert_eq!(
            out,
            vec![
                Output::Effect(Effect::ClosePeer(FIRST)),
                Output::Event(Event::PeerChanged(PeerState::Alone)),
            ]
        );
        // A new connection number.
        let out = engine.handle(at(8), secured(PEER, true));
        assert_eq!(effects(&out)[0], Effect::OpenRelay { connection: ConnectionId::new(2) });
    }

    #[test]
    fn what_the_browsers_of_a_pair_tell_each_other_is_not_heard_through_a_relay() {
        let mut engine = through_a_relay();
        engine.handle(at(2), secured(PEER, true));
        assert!(engine.handle(at(3), theirs(offer())).is_empty());
        assert!(engine.handle(at(4), ours(offer())).is_empty());
    }

    #[test]
    fn a_relay_that_does_not_answer_is_tried_again_then_told_of_and_tried_after_a_pause() {
        let mut engine = through_a_relay();
        engine.handle(at(2), secured(PEER, true));
        let mut now = 2 + CONNECT_TIMEOUT_MS;
        let out = engine.handle(at(now), Input::Tick);
        assert_eq!(
            effects(&out)[..2],
            [Effect::ClosePeer(FIRST), Effect::OpenRelay { connection: ConnectionId::new(2) }]
        );
        now += CONNECT_TIMEOUT_MS;
        engine.handle(at(now), Input::Tick);
        now += CONNECT_TIMEOUT_MS;
        let out = engine.handle(at(now), Input::Tick);
        assert_eq!(out.first(), Some(&Output::Event(Event::PeerFailed(PeerFailure::TimedOut))));
        assert_eq!(engine.peer_state(), PeerState::Alone);
        assert_eq!(engine.phase(), &Phase::InCall { room: room(1) });
        // Retry after the pause while someone is there.
        assert!(engine.handle(at(now + RETRY_LATER_MS - 1), Input::Tick).is_empty());
        let out = engine.handle(at(now + RETRY_LATER_MS), Input::Tick);
        assert!(matches!(effects(&out)[0], Effect::OpenRelay { .. }));
    }

    #[test]
    fn a_relay_connection_that_is_up_outlives_the_time_allowed_to_connect() {
        let mut engine = through_a_relay();
        engine.handle(at(2), secured(PEER, true));
        assert!(engine.handle(at(3), Input::Tick).is_empty(), "before its time");
        engine.handle(at(4), Input::MediaConnected(FIRST));
        assert!(engine.handle(at(2 + CONNECT_TIMEOUT_MS), Input::Tick).is_empty());
    }

    #[test]
    fn a_relay_connection_that_was_up_is_made_again_when_it_does_not_come_back() {
        let mut engine = through_a_relay();
        engine.handle(at(2), secured(PEER, true));
        engine.handle(at(3), Input::MediaConnected(FIRST));
        let out = engine.handle(at(10), Input::MediaInterrupted(FIRST));
        assert_eq!(
            out,
            vec![
                Output::Effect(Effect::ArmTimer(at(10 + RECOVERY_MS))),
                Output::Event(Event::PeerChanged(PeerState::Connecting)),
            ]
        );
        assert!(engine.handle(at(11), Input::MediaInterrupted(FIRST)).is_empty(), "told once");
        let out = engine.handle(at(10 + RECOVERY_MS), Input::Tick);
        assert_eq!(
            effects(&out)[..2],
            [Effect::ClosePeer(FIRST), Effect::OpenRelay { connection: ConnectionId::new(2) }]
        );
    }

    #[test]
    fn a_broken_relay_connection_is_replaced_and_nothing_is_kept_after_a_leave() {
        let mut engine = through_a_relay();
        engine.handle(at(2), secured(PEER, true));
        let out = engine.handle(at(3), Input::MediaFailed(FIRST));
        assert!(matches!(effects(&out)[1], Effect::OpenRelay { .. }));
        let out = engine.handle(at(4), Input::Command(Command::Leave));
        assert!(effects(&out).contains(&Effect::ClosePeer(ConnectionId::new(2))));
        assert_eq!(engine.peer_state(), PeerState::Alone);
        // The next join has no relay unless the server says so.
        join(&mut engine, 5, 1);
        engine.handle(at(6), Input::ControlJoined);
        let out = engine.handle(at(7), secured(PEER, true));
        assert!(matches!(effects(&out)[0], Effect::OpenPeer { .. }));
    }

    #[test]
    fn a_control_connection_that_is_made_again_forgets_who_held_the_keys() {
        let mut engine = through_a_relay();
        engine.handle(at(2), secured(PEER, true));
        let out = engine.handle(at(3), Input::ControlJoined);
        assert!(effects(&out).contains(&Effect::ClosePeer(FIRST)));
        assert_eq!(engine.peer_state(), PeerState::Alone);
        // Holders of the old group keys no longer count.
        assert!(engine.handle(at(4), Input::PeerUnsecured(PEER)).is_empty());
    }

    #[test]
    fn a_join_opens_control_and_arms_the_timeout() {
        let mut engine = Engine::new();
        let out = join(&mut engine, 1_000, 1);
        let deadline = at(1_000 + JOIN_TIMEOUT_MS);
        assert_eq!(
            out,
            vec![
                Output::Effect(Effect::OpenControl(room(1))),
                Output::Effect(Effect::ArmTimer(deadline)),
                Output::Event(Event::PhaseChanged(Phase::Joining { room: room(1), deadline })),
            ]
        );
    }

    #[test]
    fn an_accepted_join_leaves_us_in_the_room_with_nobody_connected() {
        let mut engine = Engine::new();
        join(&mut engine, 0, 1);
        let out = engine.handle(at(50), Input::ControlJoined);
        assert_eq!(out, vec![Output::Event(Event::PhaseChanged(Phase::InCall { room: room(1) }))]);
        assert_eq!(engine.peer_state(), PeerState::Alone);
    }

    #[test]
    fn who_was_let_in_opens_a_connection_and_waits_for_the_offer() {
        let mut engine = alone();
        let out = engine.handle(at(50), secured(PEER, false));
        let deadline = at(50 + CONNECT_TIMEOUT_MS);
        assert_eq!(
            out,
            vec![
                Output::Effect(Effect::OpenPeer { connection: FIRST, role: Role::Answerer }),
                Output::Effect(Effect::ArmTimer(deadline)),
                Output::Event(Event::PeerChanged(PeerState::Connecting)),
            ]
        );
    }

    #[test]
    fn who_let_the_other_in_makes_the_offer() {
        let mut engine = alone();
        let out = engine.handle(at(2), secured(PEER, true));
        assert_eq!(
            effects(&out),
            vec![
                Effect::OpenPeer { connection: FIRST, role: Role::Offerer },
                Effect::ArmTimer(at(2 + CONNECT_TIMEOUT_MS)),
            ]
        );
    }

    /// Only the group's word connects, not presence in the room.
    #[test]
    fn nobody_is_connected_to_before_it_is_secured() {
        let mut engine = Engine::new();
        assert!(engine.handle(at(0), secured(PEER, true)).is_empty(), "not in a room");
        join(&mut engine, 0, 1);
        assert!(engine.handle(at(1), secured(PEER, true)).is_empty(), "not let in yet");
        engine.handle(at(2), Input::ControlJoined);
        assert!(engine.handle(at(3), theirs(offer())).is_empty());
        assert!(engine.handle(at(4), ours(offer())).is_empty());
        assert_eq!(engine.peer_state(), PeerState::Alone);
    }

    #[test]
    fn secured_anew_means_another_connection() {
        let mut engine = answering();
        let out = engine.handle(at(2), secured(PEER, true));
        assert_eq!(
            effects(&out),
            vec![
                Effect::ClosePeer(FIRST),
                Effect::OpenPeer { connection: ConnectionId::new(2), role: Role::Offerer },
                Effect::ArmTimer(at(2 + CONNECT_TIMEOUT_MS)),
            ]
        );
    }

    #[test]
    fn our_addresses_wait_until_our_offer_has_gone() {
        let mut engine = offering();
        assert!(engine.handle(at(3), ours(candidate(1))).is_empty());
        let out = engine.handle(at(4), ours(offer()));
        assert_eq!(effects(&out), vec![send(offer()), send(candidate(1))]);
        assert_eq!(effects(&engine.handle(at(5), ours(candidate(2)))), vec![send(candidate(2))]);
    }

    #[test]
    fn their_addresses_wait_until_their_description_is_in_place() {
        let mut engine = answering();
        assert!(engine.handle(at(3), theirs(candidate(1))).is_empty());
        let out = engine.handle(at(4), theirs(offer()));
        assert_eq!(effects(&out), vec![apply(offer()), add(1)]);
        assert_eq!(effects(&engine.handle(at(5), theirs(candidate(2)))), vec![add(2)]);
        assert_eq!(effects(&engine.handle(at(6), ours(answer()))), vec![send(answer())]);
    }

    #[test]
    fn a_description_out_of_turn_is_ignored() {
        // The answerer sends nothing before the offer.
        let mut engine = answering();
        assert!(engine.handle(at(2), ours(answer())).is_empty());
        assert!(engine.handle(at(3), ours(offer())).is_empty());
        assert!(engine.handle(at(4), theirs(answer())).is_empty());
        assert!(!engine.handle(at(5), theirs(offer())).is_empty());
        assert!(engine.handle(at(6), theirs(offer())).is_empty(), "a second offer");
        assert!(!engine.handle(at(7), ours(answer())).is_empty());
        assert!(engine.handle(at(8), ours(answer())).is_empty(), "a second answer");

        // The offerer accepts no offer.
        let mut engine = offering();
        assert!(engine.handle(at(3), theirs(answer())).is_empty());
        assert!(engine.handle(at(4), theirs(offer())).is_empty());
        assert!(engine.handle(at(5), ours(answer())).is_empty());
        engine.handle(at(6), ours(offer()));
        assert_eq!(effects(&engine.handle(at(7), theirs(answer()))), vec![apply(answer())]);
        assert!(engine.handle(at(8), theirs(answer())).is_empty());
    }

    #[test]
    fn signals_of_another_member_or_an_earlier_connection_are_ignored() {
        let mut engine = answering();
        let stranger =
            Input::Remote { from: MemberId::new(99), negotiation: TALK, signal: offer() };
        assert!(engine.handle(at(2), stranger).is_empty());
        engine.handle(at(3), theirs(offer()));
        let old = Input::Local { connection: ConnectionId::new(0), signal: answer() };
        assert!(engine.handle(at(4), old).is_empty());
        assert!(engine.handle(at(5), Input::MediaConnected(ConnectionId::new(0))).is_empty());
        assert!(engine.handle(at(6), Input::MediaFailed(ConnectionId::new(0))).is_empty());
        assert!(engine.handle(at(7), Input::PeerUnsecured(MemberId::new(99))).is_empty());
        assert_eq!(engine.peer_state(), PeerState::Connecting);
    }

    #[test]
    fn signals_of_another_negotiation_are_ignored() {
        // The offerer accepts only an answer with its number.
        let mut engine = offering();
        engine.handle(at(3), ours(offer()));
        assert!(engine.handle(at(4), of_negotiation(9, answer())).is_empty());
        assert!(engine.handle(at(5), of_negotiation(9, candidate(1))).is_empty());
        assert_eq!(effects(&engine.handle(at(6), theirs(answer()))), vec![apply(answer())]);

        // The answerer takes the offer's number, drops early candidates of other negotiations and
        // repeats the number.
        let mut engine = answering();
        engine.handle(at(2), of_negotiation(4, candidate(1)));
        engine.handle(at(3), of_negotiation(5, candidate(2)));
        let out = engine.handle(at(4), of_negotiation(5, offer()));
        assert_eq!(effects(&out), vec![apply(offer()), add(2)]);
        assert!(engine.handle(at(5), of_negotiation(4, candidate(3))).is_empty());
        let out = engine.handle(at(6), ours(answer()));
        let sent = Effect::Send { to: PEER, negotiation: Negotiation::new(5), signal: answer() };
        assert_eq!(effects(&out), vec![sent]);
    }

    #[test]
    fn a_connected_call_is_reported_once_and_outlives_the_deadline() {
        let mut engine = answering();
        let out = engine.handle(at(9), Input::MediaConnected(FIRST));
        assert_eq!(out, vec![Output::Event(Event::PeerChanged(PeerState::Connected))]);
        assert!(engine.handle(at(10), Input::MediaConnected(FIRST)).is_empty());
        assert!(engine.handle(at(u64::MAX), Input::Tick).is_empty());
        assert_eq!(engine.peer_state(), PeerState::Connected);
    }

    fn failed(failure: PeerFailure) -> Vec<Output> {
        vec![
            Output::Event(Event::PeerFailed(failure)),
            Output::Effect(Effect::ClosePeer(FIRST)),
            Output::Event(Event::PeerChanged(PeerState::Alone)),
        ]
    }

    #[test]
    fn browsers_that_do_not_connect_in_time_are_tried_again_then_given_up_and_we_stay() {
        let mut engine = answering();
        assert!(engine.handle(at(CONNECT_TIMEOUT_MS), Input::Tick).is_empty());
        let mut now = 1 + CONNECT_TIMEOUT_MS;
        let out = engine.handle(at(now), Input::Tick);
        assert_eq!(out, another(2, Role::Answerer, now));
        now += CONNECT_TIMEOUT_MS;
        engine.handle(at(now), Input::Tick);
        now += CONNECT_TIMEOUT_MS;
        let out = engine.handle(at(now), Input::Tick);
        assert_eq!(out.first(), Some(&Output::Event(Event::PeerFailed(PeerFailure::TimedOut))));
        assert_eq!(engine.peer_state(), PeerState::Alone);
        assert_eq!(engine.phase(), &Phase::InCall { room: room(1) });
    }

    #[test]
    fn a_broken_connection_is_closed_and_the_next_peer_gets_a_new_number() {
        let mut engine = answering();
        engine.handle(at(2), Input::MediaConnected(FIRST));
        assert_eq!(engine.handle(at(3), Input::MediaFailed(FIRST)), another(2, Role::Answerer, 3));
        let out = engine.handle(at(4), secured(MemberId::new(8), true));
        assert_eq!(
            effects(&out)[..2],
            [
                Effect::ClosePeer(ConnectionId::new(2)),
                Effect::OpenPeer { connection: ConnectionId::new(3), role: Role::Offerer },
            ]
        );
        // The count belonged to the earlier peer.
        let out = engine.handle(at(5), Input::MediaFailed(ConnectionId::new(3)));
        assert_eq!(out, another(4, Role::Offerer, 5));
    }

    #[test]
    fn an_interrupted_connection_has_a_while_to_come_back() {
        let mut engine = offering();
        assert!(engine.handle(at(3), Input::MediaInterrupted(FIRST)).is_empty(), "never up");
        engine.handle(at(4), Input::MediaConnected(FIRST));
        let out = engine.handle(at(10), Input::MediaInterrupted(FIRST));
        assert_eq!(
            out,
            vec![
                Output::Effect(Effect::ArmTimer(at(10 + RECOVERY_MS))),
                Output::Event(Event::PeerChanged(PeerState::Connecting)),
            ]
        );
        assert!(engine.handle(at(11), Input::MediaInterrupted(FIRST)).is_empty(), "told once");
        let out = engine.handle(at(12), Input::MediaConnected(FIRST));
        assert_eq!(out, vec![Output::Event(Event::PeerChanged(PeerState::Connected))]);
        assert!(engine.handle(at(10 + RECOVERY_MS), Input::Tick).is_empty(), "it came back");

        let now = 20 + RECOVERY_MS;
        engine.handle(at(20), Input::MediaInterrupted(FIRST));
        assert!(engine.handle(at(now - 1), Input::Tick).is_empty());
        assert_eq!(engine.handle(at(now), Input::Tick), another(2, Role::Offerer, now));
    }

    /// The answerer waits for the offerer's next connection as for the first.
    #[test]
    fn the_answerer_gives_the_offerer_time_to_act() {
        let mut engine = answering();
        engine.handle(at(4), Input::MediaConnected(FIRST));
        engine.handle(at(10), Input::MediaInterrupted(FIRST));
        assert!(engine.handle(at(10 + RECOVERY_MS), Input::Tick).is_empty());
        let now = 10 + CONNECT_TIMEOUT_MS;
        assert_eq!(engine.handle(at(now), Input::Tick), another(2, Role::Answerer, now));
    }

    /// The replacement connection, with no "nobody there" in between.
    fn another(number: u32, role: Role, now: u64) -> Vec<Output> {
        let connection = ConnectionId::new(number);
        vec![
            Output::Effect(Effect::ClosePeer(ConnectionId::new(number - 1))),
            Output::Effect(Effect::OpenPeer { connection, role }),
            Output::Effect(Effect::ArmTimer(at(now + CONNECT_TIMEOUT_MS))),
            Output::Event(Event::PeerChanged(PeerState::Connecting)),
        ]
    }

    #[test]
    fn a_failed_connection_is_tried_again_and_told_of_only_when_trying_is_over() {
        let mut engine = offering();
        assert_eq!(engine.handle(at(3), Input::MediaFailed(FIRST)), another(2, Role::Offerer, 3));
        let second = ConnectionId::new(2);
        assert_eq!(engine.handle(at(4), Input::MediaFailed(second)), another(3, Role::Offerer, 4));
        let third = ConnectionId::new(3);
        assert_eq!(
            engine.handle(at(5), Input::MediaFailed(third)),
            vec![
                Output::Effect(Effect::ArmTimer(at(5 + RETRY_LATER_MS))),
                Output::Event(Event::PeerFailed(PeerFailure::Media)),
                Output::Effect(Effect::ClosePeer(third)),
                Output::Event(Event::PeerChanged(PeerState::Alone)),
            ]
        );
    }

    /// After three failures the offerer keeps retrying while the member is there.
    #[test]
    fn the_offerer_keeps_trying_after_it_told_of_the_failure() {
        let mut engine = offering();
        for number in 1..=u32::from(MAX_ATTEMPTS) {
            engine.handle(at(10), Input::MediaFailed(ConnectionId::new(number)));
        }
        assert_eq!(engine.peer_state(), PeerState::Alone);
        let due = 10 + RETRY_LATER_MS;
        assert!(engine.handle(at(due - 1), Input::Tick).is_empty());
        let out = engine.handle(at(due), Input::Tick);
        let fourth = ConnectionId::new(4);
        assert_eq!(
            effects(&out),
            vec![
                Effect::OpenPeer { connection: fourth, role: Role::Offerer },
                Effect::ArmTimer(at(due + CONNECT_TIMEOUT_MS)),
            ]
        );
        assert!(engine.handle(at(due), Input::Tick).is_empty(), "one at a time");
        // Another failure: reported again and retried.
        let out = engine.handle(at(due + 5), Input::MediaFailed(fourth));
        assert!(out.contains(&Output::Event(Event::PeerFailed(PeerFailure::Media))), "{out:?}");
        assert!(out.contains(&Output::Effect(Effect::ArmTimer(at(due + 5 + RETRY_LATER_MS)))));
        let out = engine.handle(at(due + 5 + RETRY_LATER_MS), Input::Tick);
        assert!(matches!(effects(&out).first(), Some(Effect::OpenPeer { .. })), "{out:?}");
        // A working connection resets the count.
        engine.handle(at(due + 6 + RETRY_LATER_MS), Input::MediaConnected(ConnectionId::new(5)));
        let out =
            engine.handle(at(due + 7 + RETRY_LATER_MS), Input::MediaFailed(ConnectionId::new(5)));
        assert_eq!(out, another(6, Role::Offerer, due + 7 + RETRY_LATER_MS));
    }

    #[test]
    fn nothing_is_tried_for_one_who_is_gone_nor_by_the_answerer() {
        for (offer, gone) in [(true, true), (false, false)] {
            let mut engine = if offer { offering() } else { answering() };
            for number in 1..=u32::from(MAX_ATTEMPTS) {
                engine.handle(at(10), Input::MediaFailed(ConnectionId::new(number)));
            }
            if gone {
                engine.handle(at(11), Input::PeerUnsecured(PEER));
            }
            assert!(engine.handle(at(u64::MAX), Input::Tick).is_empty(), "{offer} {gone}");
        }
    }

    #[test]
    fn a_connection_that_worked_starts_the_count_anew() {
        let mut engine = offering();
        engine.handle(at(3), Input::MediaFailed(FIRST));
        engine.handle(at(4), Input::MediaFailed(ConnectionId::new(2)));
        engine.handle(at(5), Input::MediaConnected(ConnectionId::new(3)));
        let out = engine.handle(at(6), Input::MediaFailed(ConnectionId::new(3)));
        assert_eq!(out, another(4, Role::Offerer, 6));
    }

    #[test]
    fn the_answerer_follows_a_newer_offer_and_no_older_one() {
        let mut engine = answering();
        engine.handle(at(2), of_negotiation(5, offer()));
        engine.handle(at(3), Input::MediaConnected(FIRST));
        assert!(engine.handle(at(4), of_negotiation(4, offer())).is_empty(), "older");
        assert!(engine.handle(at(5), of_negotiation(5, offer())).is_empty(), "the same");
        assert!(engine.handle(at(6), of_negotiation(6, candidate(1))).is_empty(), "no offer");
        let out = engine.handle(at(7), of_negotiation(6, offer()));
        let second = ConnectionId::new(2);
        assert_eq!(
            effects(&out),
            vec![
                Effect::ClosePeer(FIRST),
                Effect::OpenPeer { connection: second, role: Role::Answerer },
                Effect::ArmTimer(at(7 + CONNECT_TIMEOUT_MS)),
                Effect::ApplyDescription {
                    connection: second,
                    description: Description { kind: DescriptionKind::Offer, sdp: "offer".into() },
                },
            ]
        );
        // The offerer follows no one's offer.
        let mut engine = offering();
        engine.handle(at(3), ours(offer()));
        assert!(engine.handle(at(4), of_negotiation(9, offer())).is_empty());
    }

    #[test]
    fn an_answerer_that_gave_up_takes_the_next_offer() {
        let mut engine = answering();
        for number in 1..=u32::from(MAX_ATTEMPTS) {
            engine.handle(at(u64::from(number)), Input::MediaFailed(ConnectionId::new(number)));
        }
        assert_eq!(engine.peer_state(), PeerState::Alone);
        assert!(engine.handle(at(49), of_negotiation(7, candidate(1))).is_empty(), "no offer");
        let out = engine.handle(at(50), of_negotiation(7, offer()));
        assert!(matches!(effects(&out).first(), Some(Effect::OpenPeer { .. })), "{out:?}");
        // Not after the member is unsecured.
        engine.handle(at(51), Input::PeerUnsecured(PEER));
        assert!(engine.handle(at(52), of_negotiation(8, offer())).is_empty());

        // An offerer that gave up follows no offer.
        let mut engine = offering();
        for number in 1..=u32::from(MAX_ATTEMPTS) {
            engine.handle(at(u64::from(number)), Input::MediaFailed(ConnectionId::new(number)));
        }
        assert!(engine.handle(at(60), of_negotiation(9, offer())).is_empty());
    }

    #[test]
    fn a_description_that_cannot_be_used_is_not_asked_for_again() {
        let mut engine = answering();
        let out = engine.handle(at(2), theirs(description(DescriptionKind::Offer, "")));
        assert_eq!(out, failed(PeerFailure::BadDescription));
        assert!(engine.handle(at(u64::MAX), Input::Tick).is_empty());
    }

    #[test]
    fn a_peer_that_is_not_secured_any_more_closes_the_connection() {
        let mut engine = answering();
        let out = engine.handle(at(2), Input::PeerUnsecured(PEER));
        assert_eq!(
            out,
            vec![
                Output::Effect(Effect::ClosePeer(FIRST)),
                Output::Event(Event::PeerChanged(PeerState::Alone)),
            ]
        );
        assert!(engine.handle(at(3), theirs(offer())).is_empty());
    }

    #[test]
    fn an_empty_or_oversized_description_ends_the_attempt() {
        for sdp in [String::new(), "x".repeat(MAX_SDP_BYTES + 1)] {
            let bad = description(DescriptionKind::Offer, &sdp);
            let mut engine = answering();
            assert_eq!(
                engine.handle(at(2), theirs(bad.clone())),
                failed(PeerFailure::BadDescription)
            );
            let mut engine = offering();
            assert_eq!(engine.handle(at(3), ours(bad)), failed(PeerFailure::BadDescription));
        }
        let largest = description(DescriptionKind::Offer, &"x".repeat(MAX_SDP_BYTES));
        assert_eq!(effects(&answering().handle(at(2), theirs(largest))).len(), 1);
    }

    #[test]
    fn addresses_are_bounded_in_size_and_number() {
        let sized = |candidate: usize, mid: usize| Candidate {
            candidate: "c".repeat(candidate),
            mid: Some("m".repeat(mid)),
            line: None,
        };
        for (candidate, mid, taken) in [
            (MAX_CANDIDATE_BYTES, MAX_MID_BYTES, 1),
            (MAX_CANDIDATE_BYTES + 1, 1, 0),
            (1, MAX_MID_BYTES + 1, 0),
        ] {
            let mut engine = answering();
            engine.handle(at(2), theirs(offer()));
            let out = engine.handle(at(3), theirs(Signal::Candidate(sized(candidate, mid))));
            assert_eq!(out.len(), taken, "{candidate} {mid}");
        }

        // Theirs, waiting and applied together.
        let mut engine = answering();
        for n in 0..MAX_CANDIDATES + 10 {
            assert!(engine.handle(at(2), theirs(candidate(n))).is_empty());
        }
        assert_eq!(effects(&engine.handle(at(3), theirs(offer()))).len(), 1 + MAX_CANDIDATES);
        assert!(engine.handle(at(4), theirs(candidate(999))).is_empty());

        // Ours.
        let mut engine = offering();
        engine.handle(at(3), ours(offer()));
        let sent: usize =
            (0..MAX_CANDIDATES + 10).map(|n| engine.handle(at(4), ours(candidate(n))).len()).sum();
        assert_eq!(sent, MAX_CANDIDATES);
    }

    #[test]
    fn a_description_is_never_printed() {
        let secret = "v=0 a=fingerprint:SECRET-LOOKING 192.0.2.1";
        let signal = description(DescriptionKind::Offer, secret);
        let line =
            Signal::Candidate(Candidate { candidate: secret.to_owned(), mid: None, line: None });
        for printed in [format!("{signal:?}"), format!("{line:?}")] {
            assert!(!printed.contains("SECRET") && !printed.contains("192.0.2.1"), "{printed}");
            assert!(printed.contains(&secret.len().to_string()), "{printed}");
        }
    }

    #[test]
    fn a_silent_server_times_out_and_the_control_connection_is_closed() {
        let mut engine = Engine::new();
        join(&mut engine, 0, 1);
        assert!(engine.handle(at(JOIN_TIMEOUT_MS - 1), Input::Tick).is_empty());
        let out = engine.handle(at(JOIN_TIMEOUT_MS), Input::Tick);
        assert_eq!(
            out,
            vec![
                Output::Effect(Effect::CloseControl),
                Output::Event(Event::JoinFailed(JoinFailure::TimedOut)),
                Output::Event(Event::PhaseChanged(Phase::Idle)),
            ]
        );
    }

    #[test]
    fn a_refusal_is_read_into_a_reason() {
        for (word, reason) in [
            ("room_full", JoinFailure::RoomFull),
            ("busy", JoinFailure::ServerBusy),
            ("invalid_room", JoinFailure::InvalidRoom),
            ("not_admitted", JoinFailure::NotAdmitted),
            ("ROOM_FULL", JoinFailure::ControlFailed),
            ("", JoinFailure::ControlFailed),
        ] {
            let mut engine = Engine::new();
            join(&mut engine, 0, 1);
            let out = engine.handle(at(1), Input::ControlRefused { reason: word.to_owned() });
            assert!(out.contains(&Output::Event(Event::JoinFailed(reason))), "{word}");
            assert_eq!(engine.phase(), &Phase::Idle);
        }
    }

    #[test]
    fn a_second_join_is_rejected_and_changes_nothing() {
        let mut engine = Engine::new();
        join(&mut engine, 0, 1);
        let before = engine.phase().clone();
        assert_eq!(join(&mut engine, 5, 2), vec![Output::Event(Event::Rejected(Rejection::Busy))]);
        assert_eq!(engine.phase(), &before);
    }

    #[test]
    fn leaving_when_idle_is_rejected() {
        let mut engine = Engine::new();
        let out = engine.handle(at(0), Input::Command(Command::Leave));
        assert_eq!(out, vec![Output::Event(Event::Rejected(Rejection::NotInRoom))]);
    }

    #[test]
    fn leaving_a_call_closes_the_peer_and_the_control_connection() {
        let mut engine = answering();
        let out = engine.handle(at(9), Input::Command(Command::Leave));
        assert_eq!(effects(&out), vec![Effect::ClosePeer(FIRST), Effect::CloseControl]);
        assert_eq!(engine.phase(), &Phase::Idle);
        assert_eq!(engine.peer_state(), PeerState::Alone);
    }

    #[test]
    fn leaving_cancels_a_join_and_a_late_answer_is_ignored() {
        let mut engine = Engine::new();
        join(&mut engine, 0, 1);
        engine.handle(at(10), Input::Command(Command::Leave));
        assert!(engine.handle(at(20), Input::ControlJoined).is_empty());
        assert_eq!(engine.phase(), &Phase::Idle);
    }

    #[test]
    fn a_lost_control_connection_does_not_end_the_call_and_rejoining_negotiates_afresh() {
        let mut engine = answering();
        engine.handle(at(2), Input::MediaConnected(FIRST));
        assert_eq!(
            engine.handle(at(3), Input::ControlFailed),
            vec![Output::Event(Event::ControlLost)]
        );
        assert_eq!(engine.peer_state(), PeerState::Connected);
        // After rejoining, the old connection is closed and nothing opens until the member is
        // secured again.
        let out = engine.handle(at(4), Input::ControlJoined);
        assert_eq!(effects(&out), vec![Effect::ClosePeer(FIRST)]);
        let out = engine.handle(at(5), secured(PEER, false));
        assert_eq!(
            effects(&out),
            vec![
                Effect::OpenPeer { connection: ConnectionId::new(2), role: Role::Answerer },
                Effect::ArmTimer(at(5 + CONNECT_TIMEOUT_MS)),
            ]
        );
    }

    #[test]
    fn the_deadline_saturates_instead_of_wrapping() {
        let mut engine = Engine::new();
        join(&mut engine, u64::MAX - 1, 1);
        assert_eq!(engine.phase(), &Phase::Joining { room: room(1), deadline: at(u64::MAX) });
    }

    fn refused(engine: &mut Engine, now: u64, word: &str) -> Vec<Output> {
        engine.handle(at(now), Input::ControlRefused { reason: word.to_owned() })
    }

    #[test]
    fn a_room_nobody_opened_is_waited_for() {
        let mut engine = Engine::new();
        join(&mut engine, 0, 1);
        let deadline = at(1 + HOST_SILENCE_MS);
        assert_eq!(
            refused(&mut engine, 1, "not_founded"),
            vec![Output::Effect(Effect::ArmTimer(deadline)), Output::Event(Event::HostAwaited),]
        );
        assert_eq!(engine.phase(), &Phase::Joining { room: room(1), deadline });
        // The wait outlasts the ordinary join deadline.
        assert!(engine.handle(at(JOIN_TIMEOUT_MS), Input::Tick).is_empty());
        engine.handle(at(JOIN_TIMEOUT_MS + 1), Input::ControlJoined);
        assert_eq!(engine.phase(), &Phase::InCall { room: room(1) });
    }

    #[test]
    fn a_wait_for_the_host_outlives_a_lost_connection_but_not_silence() {
        let mut engine = Engine::new();
        join(&mut engine, 0, 1);
        refused(&mut engine, 1, "not_founded");
        assert!(engine.handle(at(2), Input::ControlFailed).is_empty());
        refused(&mut engine, 5_000, "not_founded");
        assert!(engine.handle(at(4_999 + HOST_SILENCE_MS), Input::Tick).is_empty());
        let out = engine.handle(at(5_000 + HOST_SILENCE_MS), Input::Tick);
        assert!(out.contains(&Output::Event(Event::JoinFailed(JoinFailure::TimedOut))));
        // The next join is an ordinary one again.
        join(&mut engine, 200_000, 2);
        let out = engine.handle(at(200_001), Input::ControlFailed);
        assert!(out.contains(&Output::Event(Event::JoinFailed(JoinFailure::ControlFailed))));
    }

    #[test]
    fn a_wait_for_the_host_ends_when_left_or_refused_otherwise() {
        let mut engine = Engine::new();
        join(&mut engine, 0, 1);
        refused(&mut engine, 1, "not_founded");
        engine.handle(at(2), Input::Command(Command::Leave));
        assert_eq!(engine.phase(), &Phase::Idle);
        assert!(refused(&mut engine, 3, "not_founded").is_empty());
        join(&mut engine, 4, 1);
        let out = engine.handle(at(5), Input::ControlFailed);
        assert!(out.contains(&Output::Event(Event::JoinFailed(JoinFailure::ControlFailed))));

        join(&mut engine, 6, 1);
        refused(&mut engine, 7, "not_founded");
        let out = refused(&mut engine, 8, "room_full");
        assert!(out.contains(&Output::Event(Event::JoinFailed(JoinFailure::RoomFull))));
    }

    #[test]
    fn a_call_is_not_ended_by_its_room_being_gone_for_a_moment() {
        let mut engine = answering();
        assert!(refused(&mut engine, 3, "not_founded").is_empty());
        assert!(matches!(engine.phase(), Phase::InCall { .. }));
    }

    fn any_signal() -> impl Strategy<Value = Signal> {
        prop_oneof![Just(offer()), Just(answer()), (0usize..4).prop_map(candidate)]
    }

    fn any_input() -> impl Strategy<Value = Input> {
        let member = (0u32..3).prop_map(MemberId::new);
        let connection = (0u32..6).prop_map(ConnectionId::new);
        prop_oneof![
            1 => (0u8..3).prop_map(|n| Input::Command(Command::Join(room(n)))),
            1 => Just(Input::Command(Command::Leave)),
            3 => Just(Input::ControlJoined),
            1 => Just(Input::ControlFailed),
            1 => Just(Input::ControlRefused { reason: "not_founded".to_owned() }),
            3 => (member.clone(), any::<bool>())
                .prop_map(|(peer, offer)| Input::PeerSecured { peer, offer }),
            1 => member.clone().prop_map(Input::PeerUnsecured),
            6 => (member, 0u32..4, any_signal()).prop_map(|(from, number, signal)| Input::Remote {
                from,
                negotiation: Negotiation::new(number),
                signal,
            }),
            6 => (connection.clone(), any_signal())
                .prop_map(|(connection, signal)| Input::Local { connection, signal }),
            2 => connection.clone().prop_map(Input::MediaConnected),
            1 => connection.clone().prop_map(Input::MediaInterrupted),
            1 => connection.prop_map(Input::MediaFailed),
            1 => Just(Input::Tick),
        ]
    }

    /// Host state after applying the effects.
    #[derive(Default)]
    struct Host {
        open: Option<ConnectionId>,
        applied: bool,
        sent: bool,
    }

    impl Host {
        fn carry_out(&mut self, effect: &Effect) -> Result<(), TestCaseError> {
            match effect {
                Effect::OpenPeer { connection, .. } => {
                    prop_assert_eq!(self.open, None, "a second connection");
                    *self = Self { open: Some(*connection), ..Self::default() };
                }
                Effect::ClosePeer(connection) => {
                    prop_assert_eq!(self.open, Some(*connection));
                    self.open = None;
                }
                Effect::ApplyDescription { connection, .. } => {
                    prop_assert_eq!(self.open, Some(*connection));
                    prop_assert!(!self.applied, "two descriptions applied");
                    self.applied = true;
                }
                Effect::AddCandidate { connection, .. } => {
                    prop_assert_eq!(self.open, Some(*connection));
                    prop_assert!(self.applied, "an address before its description");
                }
                Effect::Send { signal: Signal::Description(_), .. } => {
                    prop_assert!(self.open.is_some());
                    prop_assert!(!self.sent, "two descriptions sent");
                    self.sent = true;
                }
                Effect::Send { signal: Signal::Candidate(_), .. } => {
                    prop_assert!(self.sent, "an address before our description");
                }
                Effect::OpenControl(_) | Effect::CloseControl | Effect::ArmTimer(_) => {}
                Effect::OpenRelay { .. } => {
                    prop_assert!(false, "a call of two does not use a relay")
                }
            }
            Ok(())
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(2_000))]

        /// Property: any inputs on a non-decreasing clock keep the host consistent: at most one
        /// connection, nothing for a closed one, candidates after descriptions, nothing open
        /// outside a room, and a tick at a deadline always makes progress.
        #[test]
        fn no_input_sequence_breaks_the_engine(
            steps in proptest::collection::vec((0u64..8_000, any_input()), 0..80),
        ) {
            let mut engine = Engine::new();
            let mut host = Host::default();
            let mut now = 0u64;
            for (advance, input) in steps {
                now = now.saturating_add(advance);
                let was_tick = input == Input::Tick;
                for output in engine.handle(at(now), input) {
                    if let Output::Effect(effect) = output {
                        host.carry_out(&effect)?;
                    }
                }
                prop_assert_eq!(host.open.is_some(), engine.peer_state() != PeerState::Alone);
                if !matches!(engine.phase(), Phase::InCall { .. }) {
                    prop_assert_eq!(host.open, None);
                }
                if was_tick {
                    if let Phase::Joining { deadline, .. } = engine.phase() {
                        prop_assert!(*deadline > at(now));
                    }
                    if let Some(link) = &engine.link {
                        prop_assert!(link.connected || link.deadline > at(now));
                    } else if let Some(due) = engine.secured.and_then(|secured| secured.again) {
                        prop_assert!(due > at(now), "a pause that is over and nothing begun");
                    }
                }
            }
        }
    }
}
