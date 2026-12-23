// SPDX-License-Identifier: AGPL-3.0-only
//! Call engine for the page: inputs as methods, outputs drained one at a time.

use quorum_core::{
    Candidate, Command, ConnectionId, Description, DescriptionKind, Effect, Event, Input,
    JoinFailure, MemberId, Negotiation, Output, PeerFailure, PeerState, Phase, Rejection, Role,
    Signal, Timestamp,
};
use quorum_proto::RoomId;
use std::collections::VecDeque;
use wasm_bindgen::prelude::*;

/// Kind of an output. Each variant names the fields of [`CoreOutput`] it uses.
#[wasm_bindgen]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputKind {
    /// Open the control connection; `text` is the room id.
    OpenControl,
    /// Close the control connection.
    CloseControl,
    /// Call `tick` at or after `at`.
    ArmTimer,
    /// Create browser connection `connection`; `offer` says whether this side offers.
    OpenPeer,
    /// Create the relay connection.
    OpenRelay,
    /// Apply a description: `connection`, `offer`, `text`.
    ApplyDescription,
    /// Add a candidate: `connection`, `text`, `mid`, `line`.
    AddCandidate,
    /// Close browser connection `connection`.
    ClosePeer,
    /// Send a description to `member`: `negotiation`, `offer`, `text`.
    SendDescription,
    /// Send a candidate to `member`: `negotiation`, `text`, `mid`, `line`.
    SendCandidate,
    /// The phase is now `phase`.
    PhaseChanged,
    /// The peer state is now `peer`.
    PeerChanged,
    /// A join failed: `failure`.
    JoinFailed,
    /// The connection to the other member failed: `failure`.
    PeerFailed,
    /// A command was ignored: `failure`.
    Rejected,
    /// The control connection was lost during a call.
    ControlLost,
    /// Nobody has opened the room yet; the join continues.
    HostAwaited,
}

/// Phase of the engine.
#[wasm_bindgen]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CallPhase {
    /// Not in a room.
    #[default]
    Idle,
    /// Joining.
    Joining,
    /// In a room.
    InCall,
}

/// Connection to the other member.
#[wasm_bindgen]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PeerStatus {
    /// Nobody to talk to.
    #[default]
    Alone,
    /// Negotiating.
    Connecting,
    /// Media flows.
    Connected,
}

/// Reason of a failure.
#[wasm_bindgen]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Failure {
    /// No failure.
    #[default]
    None,
    /// The control server did not answer.
    JoinTimedOut,
    /// The control connection failed.
    ControlFailed,
    /// The room is full.
    RoomFull,
    /// The server is busy.
    ServerBusy,
    /// The server rejects the room id.
    InvalidRoom,
    /// The link's pass does not open the room.
    NotAdmitted,
    /// The browsers did not connect in time.
    PeerTimedOut,
    /// The browser connection cannot work.
    MediaFailed,
    /// A description was empty or too large.
    BadDescription,
    /// Already joining or in a call.
    Busy,
    /// Not in a room.
    NotInRoom,
}

/// One action or notification.
#[wasm_bindgen(getter_with_clone)]
#[derive(Clone, Debug)]
pub struct CoreOutput {
    /// Kind of the output.
    pub kind: OutputKind,
    /// Browser connection.
    pub connection: u32,
    /// Recipient member.
    pub member: u32,
    /// Negotiation of a signal.
    pub negotiation: u32,
    /// Offer rather than answer, or this side offers.
    pub offer: bool,
    /// Room id, description or candidate line.
    pub text: String,
    /// Media id of a candidate.
    pub mid: Option<String>,
    /// Media line of a candidate.
    pub line: Option<u16>,
    /// Time on the page's monotonic clock, in milliseconds.
    pub at: f64,
    /// New phase.
    pub phase: CallPhase,
    /// New peer state.
    pub peer: PeerStatus,
    /// Failure reason.
    pub failure: Failure,
}

impl CoreOutput {
    fn new(kind: OutputKind) -> Self {
        Self {
            kind,
            connection: 0,
            member: 0,
            negotiation: 0,
            offer: false,
            text: String::new(),
            mid: None,
            line: None,
            at: 0.0,
            phase: CallPhase::Idle,
            peer: PeerStatus::Alone,
            failure: Failure::None,
        }
    }

    fn on(kind: OutputKind, connection: ConnectionId) -> Self {
        Self { connection: connection.get(), ..Self::new(kind) }
    }

    fn with_candidate(self, candidate: Candidate) -> Self {
        Self { text: candidate.candidate, mid: candidate.mid, line: candidate.line, ..self }
    }

    fn with_description(self, description: Description) -> Self {
        let offer = description.kind == DescriptionKind::Offer;
        Self { offer, text: description.sdp, ..self }
    }

    fn failed(kind: OutputKind, failure: Failure) -> Self {
        Self { failure, ..Self::new(kind) }
    }

    fn from_effect(effect: Effect) -> Self {
        match effect {
            Effect::OpenControl(room) => {
                Self { text: room.to_string(), ..Self::new(OutputKind::OpenControl) }
            }
            Effect::CloseControl => Self::new(OutputKind::CloseControl),
            Effect::ArmTimer(at) => Self { at: reading(at), ..Self::new(OutputKind::ArmTimer) },
            Effect::OpenPeer { connection, role } => {
                Self { offer: role == Role::Offerer, ..Self::on(OutputKind::OpenPeer, connection) }
            }
            Effect::ApplyDescription { connection, description } => {
                Self::on(OutputKind::ApplyDescription, connection).with_description(description)
            }
            Effect::AddCandidate { connection, candidate } => {
                Self::on(OutputKind::AddCandidate, connection).with_candidate(candidate)
            }
            Effect::ClosePeer(connection) => Self::on(OutputKind::ClosePeer, connection),
            Effect::OpenRelay { connection } => Self::on(OutputKind::OpenRelay, connection),
            Effect::Send { to, negotiation, signal } => {
                let addressed = |kind| Self {
                    member: to.get(),
                    negotiation: negotiation.get(),
                    ..Self::new(kind)
                };
                match signal {
                    Signal::Description(description) => {
                        addressed(OutputKind::SendDescription).with_description(description)
                    }
                    Signal::Candidate(candidate) => {
                        addressed(OutputKind::SendCandidate).with_candidate(candidate)
                    }
                }
            }
        }
    }

    fn from_event(event: Event) -> Self {
        match event {
            Event::PhaseChanged(phase) => Self {
                phase: match phase {
                    Phase::Idle => CallPhase::Idle,
                    Phase::Joining { .. } => CallPhase::Joining,
                    Phase::InCall { .. } => CallPhase::InCall,
                },
                ..Self::new(OutputKind::PhaseChanged)
            },
            Event::PeerChanged(peer) => Self {
                peer: match peer {
                    PeerState::Alone => PeerStatus::Alone,
                    PeerState::Connecting => PeerStatus::Connecting,
                    PeerState::Connected => PeerStatus::Connected,
                },
                ..Self::new(OutputKind::PeerChanged)
            },
            Event::JoinFailed(failure) => Self::failed(
                OutputKind::JoinFailed,
                match failure {
                    JoinFailure::TimedOut => Failure::JoinTimedOut,
                    JoinFailure::ControlFailed => Failure::ControlFailed,
                    JoinFailure::RoomFull => Failure::RoomFull,
                    JoinFailure::ServerBusy => Failure::ServerBusy,
                    JoinFailure::InvalidRoom => Failure::InvalidRoom,
                    JoinFailure::NotAdmitted => Failure::NotAdmitted,
                },
            ),
            Event::PeerFailed(failure) => Self::failed(
                OutputKind::PeerFailed,
                match failure {
                    PeerFailure::TimedOut => Failure::PeerTimedOut,
                    PeerFailure::Media => Failure::MediaFailed,
                    PeerFailure::BadDescription => Failure::BadDescription,
                },
            ),
            Event::Rejected(rejection) => Self::failed(
                OutputKind::Rejected,
                match rejection {
                    Rejection::Busy => Failure::Busy,
                    Rejection::NotInRoom => Failure::NotInRoom,
                },
            ),
            Event::ControlLost => Self::new(OutputKind::ControlLost),
            Event::HostAwaited => Self::new(OutputKind::HostAwaited),
        }
    }
}

/// The page's clock is fractional milliseconds; the engine counts whole ones.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a float cast to an integer saturates, and NaN becomes zero: no reading can wrap"
)]
fn moment(now: f64) -> Timestamp {
    Timestamp::from_millis(now as u64)
}

#[allow(
    clippy::cast_precision_loss,
    reason = "readings of a page's monotonic clock stay far below 2^52 milliseconds"
)]
fn reading(at: Timestamp) -> f64 {
    at.as_millis() as f64
}

fn description(offer: bool, sdp: String) -> Signal {
    let kind = if offer { DescriptionKind::Offer } else { DescriptionKind::Answer };
    Signal::Description(Description { kind, sdp })
}

fn candidate(candidate: String, mid: Option<String>, line: Option<u16>) -> Signal {
    Signal::Candidate(Candidate { candidate, mid, line })
}

/// Call engine of one page. Time is `performance.now()`.
#[wasm_bindgen]
#[derive(Debug, Default)]
pub struct Engine {
    core: quorum_core::Engine,
    outputs: VecDeque<CoreOutput>,
}

#[wasm_bindgen]
impl Engine {
    /// A new idle engine.
    #[wasm_bindgen(constructor)]
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether the engine is outside any room.
    #[must_use]
    #[wasm_bindgen(js_name = isIdle)]
    pub fn is_idle(&self) -> bool {
        matches!(self.core.phase(), Phase::Idle)
    }

    /// Oldest pending output.
    #[wasm_bindgen(js_name = nextOutput)]
    pub fn next_output(&mut self) -> Option<CoreOutput> {
        self.outputs.pop_front()
    }

    /// The user asks to enter a room.
    ///
    /// # Errors
    ///
    /// Text that is not a room id.
    pub fn join(&mut self, now: f64, room: &str) -> Result<(), JsError> {
        let room: RoomId = room.parse().map_err(|_| JsError::new("not a room id"))?;
        self.feed(now, Input::Command(Command::Join(room)));
        Ok(())
    }

    /// The user leaves.
    pub fn leave(&mut self, now: f64) {
        self.feed(now, Input::Command(Command::Leave));
    }

    /// Marks the room's calls as relayed. Call before [`Self::control_joined`].
    #[wasm_bindgen(js_name = useRelay)]
    pub fn use_relay(&mut self, now: f64) {
        self.feed(now, Input::UseRelay);
    }

    /// The control server admitted this member.
    #[wasm_bindgen(js_name = controlJoined)]
    pub fn control_joined(&mut self, now: f64) {
        self.feed(now, Input::ControlJoined);
    }

    /// The control server refused, with its reason.
    #[wasm_bindgen(js_name = controlRefused)]
    pub fn control_refused(&mut self, now: f64, reason: String) {
        self.feed(now, Input::ControlRefused { reason });
    }

    /// The control connection failed.
    #[wasm_bindgen(js_name = controlFailed)]
    pub fn control_failed(&mut self, now: f64) {
        self.feed(now, Input::ControlFailed);
    }

    /// The room worker holds `member` secured; `offer` says whether this side offers.
    #[wasm_bindgen(js_name = peerSecured)]
    pub fn peer_secured(&mut self, now: f64, member: u32, offer: bool) {
        self.feed(now, Input::PeerSecured { peer: MemberId::new(member), offer });
    }

    /// The room worker no longer holds `member` secured.
    #[wasm_bindgen(js_name = peerUnsecured)]
    pub fn peer_unsecured(&mut self, now: f64, member: u32) {
        self.feed(now, Input::PeerUnsecured(MemberId::new(member)));
    }

    /// A description from another member.
    #[wasm_bindgen(js_name = remoteDescription)]
    pub fn remote_description(
        &mut self,
        now: f64,
        from: u32,
        negotiation: u32,
        offer: bool,
        sdp: String,
    ) {
        self.remote(now, from, negotiation, description(offer, sdp));
    }

    /// An address from another member.
    #[wasm_bindgen(js_name = remoteCandidate)]
    pub fn remote_candidate(
        &mut self,
        now: f64,
        from: u32,
        negotiation: u32,
        line_text: String,
        mid: Option<String>,
        line: Option<u16>,
    ) {
        self.remote(now, from, negotiation, candidate(line_text, mid, line));
    }

    /// A description the browser made for a connection.
    #[wasm_bindgen(js_name = localDescription)]
    pub fn local_description(&mut self, now: f64, connection: u32, offer: bool, sdp: String) {
        self.local(now, connection, description(offer, sdp));
    }

    /// A candidate the browser found for a connection.
    #[wasm_bindgen(js_name = localCandidate)]
    pub fn local_candidate(
        &mut self,
        now: f64,
        connection: u32,
        line_text: String,
        mid: Option<String>,
        line: Option<u16>,
    ) {
        self.local(now, connection, candidate(line_text, mid, line));
    }

    /// The browser connection is up.
    #[wasm_bindgen(js_name = mediaConnected)]
    pub fn media_connected(&mut self, now: f64, connection: u32) {
        self.feed(now, Input::MediaConnected(ConnectionId::new(connection)));
    }

    /// The path between the browsers is lost and may recover.
    #[wasm_bindgen(js_name = mediaInterrupted)]
    pub fn media_interrupted(&mut self, now: f64, connection: u32) {
        self.feed(now, Input::MediaInterrupted(ConnectionId::new(connection)));
    }

    /// The browser connection cannot work.
    #[wasm_bindgen(js_name = mediaFailed)]
    pub fn media_failed(&mut self, now: f64, connection: u32) {
        self.feed(now, Input::MediaFailed(ConnectionId::new(connection)));
    }

    /// Time passed.
    pub fn tick(&mut self, now: f64) {
        self.feed(now, Input::Tick);
    }

    fn remote(&mut self, now: f64, from: u32, negotiation: u32, signal: Signal) {
        let (from, negotiation) = (MemberId::new(from), Negotiation::new(negotiation));
        self.feed(now, Input::Remote { from, negotiation, signal });
    }

    fn local(&mut self, now: f64, connection: u32, signal: Signal) {
        self.feed(now, Input::Local { connection: ConnectionId::new(connection), signal });
    }

    fn feed(&mut self, now: f64, input: Input) {
        let outputs = self.core.handle(moment(now), input);
        self.outputs.extend(outputs.into_iter().map(|output| match output {
            Output::Effect(effect) => CoreOutput::from_effect(effect),
            Output::Event(event) => CoreOutput::from_event(event),
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOM: &str = "00112233445566778899aabbccddeeff";

    fn drain(engine: &mut Engine) -> Vec<CoreOutput> {
        std::iter::from_fn(|| engine.next_output()).collect()
    }

    fn kinds(engine: &mut Engine) -> Vec<OutputKind> {
        drain(engine).iter().map(|o| o.kind).collect()
    }

    #[test]
    fn a_call_of_the_answering_side_through_the_boundary() {
        let mut engine = Engine::new();
        assert!(engine.join(0.0, ROOM).is_ok());
        let out = drain(&mut engine);
        assert_eq!(
            out.iter().map(|o| o.kind).collect::<Vec<_>>(),
            [OutputKind::OpenControl, OutputKind::ArmTimer, OutputKind::PhaseChanged]
        );
        assert_eq!(out[0].text, ROOM);
        assert!((out[1].at - 10_000.0).abs() < f64::EPSILON);
        assert_eq!(out[2].phase, CallPhase::Joining);

        engine.control_joined(1.5);
        let out = drain(&mut engine);
        assert_eq!((out.len(), out[0].phase), (1, CallPhase::InCall));
        engine.peer_secured(1.6, 4, false);
        let out = drain(&mut engine);
        assert_eq!((out[0].kind, out[0].offer), (OutputKind::OpenPeer, false));
        let connection = out[0].connection;
        assert_eq!(out[2].peer, PeerStatus::Connecting);

        engine.remote_candidate(2.0, 4, 8, "candidate:a".into(), Some("0".into()), Some(1));
        engine.remote_description(3.0, 4, 8, true, "v=0".into());
        let out = drain(&mut engine);
        assert_eq!(
            (out[0].kind, out[0].offer, out[0].text.as_str()),
            (OutputKind::ApplyDescription, true, "v=0")
        );
        assert_eq!((out[1].kind, out[1].line), (OutputKind::AddCandidate, Some(1)));
        assert_eq!(out[1].mid.as_deref(), Some("0"));

        engine.local_description(4.0, connection, false, "v=0 answer".into());
        engine.local_candidate(5.0, connection, "candidate:b".into(), None, None);
        let out = drain(&mut engine);
        assert_eq!(
            (out[0].kind, out[0].member, out[0].negotiation, out[0].offer),
            (OutputKind::SendDescription, 4, 8, false)
        );
        assert_eq!((out[1].kind, out[1].text.as_str()), (OutputKind::SendCandidate, "candidate:b"));

        engine.media_connected(6.0, connection);
        assert_eq!(drain(&mut engine)[0].peer, PeerStatus::Connected);
        engine.peer_unsecured(6.5, 4);
        assert_eq!(kinds(&mut engine), [OutputKind::ClosePeer, OutputKind::PeerChanged]);
        engine.peer_secured(6.6, 4, true);
        assert_eq!(drain(&mut engine)[0].kind, OutputKind::OpenPeer);
        engine.leave(7.0);
        assert_eq!(
            kinds(&mut engine),
            [
                OutputKind::ClosePeer,
                OutputKind::PeerChanged,
                OutputKind::CloseControl,
                OutputKind::PhaseChanged
            ]
        );
        assert!(engine.is_idle());
    }

    #[test]
    fn failures_carry_their_reason_and_odd_clocks_do_no_harm() {
        let mut engine = Engine::new();
        assert!(engine.join(f64::NAN, ROOM).is_ok());
        drain(&mut engine);
        engine.control_refused(-5.0, "room_full".into());
        let failed = drain(&mut engine);
        assert_eq!(
            (failed[1].kind, failed[1].failure),
            (OutputKind::JoinFailed, Failure::RoomFull)
        );
        engine.leave(f64::INFINITY);
        assert_eq!(drain(&mut engine)[0].failure, Failure::NotInRoom);
    }
}
