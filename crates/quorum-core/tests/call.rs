// SPDX-License-Identifier: AGPL-3.0-only
//! Two engines with a fake room server and browsers, delivering messages in a random scheduler's
//! order. Each direction of each connection keeps its order, as WebSocket and browser events do.
//!
//! The room's group is fake too (the real one is `quorum-room`): the second member is secured
//! first, as answerer, and the other learns once it has acted.
//!
//! Claim: however joins, leaves, lost control connections, broken connections and deliveries
//! interleave, once messages stop, two members are connected to each other and a lone member
//! holds no connection. After a break the clocks may need to run once: a side whose taken offer
//! went unanswered learns no other way.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::panic,
    reason = "a test reports failure by panicking; the workspace lints still bind the library"
)]

use proptest::prelude::*;
use quorum_core::{
    Candidate, Command, ConnectionId, Description, DescriptionKind, Effect, Engine, Event, Input,
    MemberId, Negotiation, Output, PeerState, Phase, Role, Signal, Timestamp,
};
use quorum_proto::RoomId;
use std::collections::{BTreeMap, VecDeque};

enum ToServer {
    Join,
    Leave,
    Signal { to: MemberId, negotiation: Negotiation, signal: Signal },
}

/// A fake browser connection.
struct Peer {
    connection: ConnectionId,
    own: Option<String>,
    remote: Option<String>,
    addresses: usize,
    reported: bool,
}

#[derive(Default)]
struct Client {
    engine: Engine,
    peer: Option<Peer>,
    member: Option<MemberId>,
    up: VecDeque<ToServer>,
    down: VecDeque<Input>,
    browser: VecDeque<Input>,
    gave_up: usize,
}

/// What the server carries from the admitted member to its admitter.
fn word_of(input: &Input) -> Option<MemberId> {
    match input {
        Input::PeerSecured { peer, offer: false } => Some(*peer),
        _ => None,
    }
}

#[derive(Default)]
struct World {
    clients: [Client; 2],
    members: BTreeMap<MemberId, usize>,
    numbered: u32,
    now: u64,
    broken: u8,
}

fn room() -> RoomId {
    RoomId::from_bytes([5; 16])
}

impl World {
    fn feed(&mut self, who: usize, input: Input) {
        let admitter = word_of(&input);
        let outputs = self.clients[who].engine.handle(Timestamp::from_millis(self.now), input);
        // The newcomer's arrival message reaches the admitter.
        if let (Some(admitter), Some(me)) = (admitter, self.clients[who].member)
            && let Some(&other) = self.members.get(&admitter)
        {
            self.clients[other].down.push_back(Input::PeerSecured { peer: me, offer: true });
        }
        for output in outputs {
            match output {
                Output::Effect(effect) => self.carry_out(who, effect),
                Output::Event(Event::PeerFailed(_)) => self.clients[who].gave_up += 1,
                Output::Event(_) => {}
            }
        }
    }

    fn carry_out(&mut self, who: usize, effect: Effect) {
        // What the other end's current connection described.
        let there = self.clients[1 - who].peer.as_ref().and_then(|peer| peer.own.clone());
        let client = &mut self.clients[who];
        match effect {
            Effect::OpenControl(_) => client.up.push_back(ToServer::Join),
            Effect::CloseControl => {
                // The old channel delivers nothing more.
                client.down.clear();
                client.up.push_back(ToServer::Leave);
            }
            Effect::ArmTimer(_) => {}
            Effect::OpenPeer { connection, role } => {
                assert!(client.peer.is_none(), "two connections at once");
                client.peer = Some(Peer {
                    connection,
                    own: None,
                    remote: None,
                    addresses: 0,
                    reported: false,
                });
                if role == Role::Offerer {
                    produce(client, who, DescriptionKind::Offer);
                }
            }
            Effect::ApplyDescription { connection, description } => {
                let peer = client.peer.as_mut().expect("a description without a connection");
                assert_eq!(peer.connection, connection);
                assert!(peer.remote.is_none());
                peer.remote = Some(description.sdp);
                if description.kind == DescriptionKind::Offer {
                    produce(client, who, DescriptionKind::Answer);
                }
                connects(client, there.as_ref());
            }
            Effect::AddCandidate { connection, .. } => {
                let peer = client.peer.as_mut().expect("an address without a connection");
                assert_eq!(peer.connection, connection);
                assert!(peer.remote.is_some(), "an address before its description");
                peer.addresses += 1;
                connects(client, there.as_ref());
            }
            Effect::ClosePeer(connection) => {
                let closed = client.peer.take().expect("closed what was not open");
                assert_eq!(closed.connection, connection);
                // A browser connected to what was closed notices.
                let other = &mut self.clients[1 - who];
                if let Some(peer) = &other.peer
                    && peer.reported
                    && peer.remote == closed.own
                {
                    other.browser.push_back(Input::MediaFailed(peer.connection));
                }
            }
            Effect::Send { to, negotiation, signal } => {
                client.up.push_back(ToServer::Signal { to, negotiation, signal });
            }
            Effect::OpenRelay { .. } => panic!("a call of two does not use a relay"),
        }
    }

    /// The server takes a client's oldest message.
    fn serve(&mut self, who: usize) {
        let Some(message) = self.clients[who].up.pop_front() else { return };
        match message {
            ToServer::Join => {
                assert!(self.clients[who].member.is_none(), "joined twice");
                if self.members.len() >= 2 {
                    self.clients[who]
                        .down
                        .push_back(Input::ControlRefused { reason: "room_full".into() });
                    return;
                }
                self.numbered += 1;
                let new = MemberId::new(self.numbered);
                let there = self.members.keys().next().copied();
                self.members.insert(new, who);
                self.clients[who].member = Some(new);
                // The reply to an abandoned join is dropped, as the page drops events of a closed
                // channel.
                if self.clients[who].up.iter().any(|m| matches!(m, ToServer::Leave)) {
                    return;
                }
                self.clients[who].down.push_back(Input::ControlJoined);
                if let Some(peer) = there {
                    self.clients[who].down.push_back(Input::PeerSecured { peer, offer: false });
                }
            }
            ToServer::Leave => self.remove(who),
            ToServer::Signal { to, negotiation, signal } => {
                if let (Some(from), Some(&target)) =
                    (self.clients[who].member, self.members.get(&to))
                {
                    self.clients[target].down.push_back(Input::Remote {
                        from,
                        negotiation,
                        signal,
                    });
                }
            }
        }
    }

    fn remove(&mut self, who: usize) {
        if let Some(gone) = self.clients[who].member.take() {
            self.members.remove(&gone);
            for &other in self.members.values() {
                self.clients[other].down.push_back(Input::PeerUnsecured(gone));
            }
        }
    }

    fn step(&mut self, action: Action) {
        match action {
            Action::Join(who) => self.feed(who, Input::Command(Command::Join(room()))),
            Action::Leave(who) => self.feed(who, Input::Command(Command::Leave)),
            Action::Serve(who) => self.serve(who),
            Action::Receive(who) => {
                if let Some(input) = self.clients[who].down.pop_front() {
                    self.feed(who, input);
                }
            }
            Action::Browser(who) => {
                if let Some(input) = self.clients[who].browser.pop_front() {
                    self.feed(who, input);
                }
            }
            Action::DropControl(who) => {
                if self.clients[who].member.is_some() {
                    // The server forgets the member, in-flight messages are lost, and the transport
                    // rejoins if the engine still wants it. Messages sent meanwhile are delivered
                    // after, as a buffering client would.
                    self.remove(who);
                    self.clients[who].up.clear();
                    self.clients[who].down.clear();
                    let in_call = matches!(self.clients[who].engine.phase(), Phase::InCall { .. });
                    self.feed(who, Input::ControlFailed);
                    if in_call {
                        self.clients[who].up.push_back(ToServer::Join);
                    }
                }
            }
            // Once: more breaks with clock runs could exhaust retries, which the claim does not
            // cover.
            Action::Break(who) => {
                if self.broken < 1
                    && let Some(peer) = &self.clients[who].peer
                {
                    self.broken += 1;
                    let failed = Input::MediaFailed(peer.connection);
                    self.clients[who].browser.push_back(failed);
                }
            }
            Action::Interrupt(who) => {
                if let Some(peer) = &self.clients[who].peer
                    && peer.reported
                {
                    let connection = peer.connection;
                    self.clients[who].browser.push_back(Input::MediaInterrupted(connection));
                    self.clients[who].browser.push_back(Input::MediaConnected(connection));
                }
            }
            Action::Wait(millis) => {
                self.now += millis;
                for who in 0..2 {
                    self.feed(who, Input::Tick);
                }
            }
        }
    }

    /// Delivers everything in flight without advancing time.
    fn settle(&mut self) {
        for _ in 0..10_000 {
            let mut moved = false;
            for who in 0..2 {
                for action in [Action::Serve(who), Action::Receive(who), Action::Browser(who)] {
                    let client = &self.clients[who];
                    let waiting = match action {
                        Action::Serve(_) => !client.up.is_empty(),
                        Action::Receive(_) => !client.down.is_empty(),
                        _ => !client.browser.is_empty(),
                    };
                    if waiting {
                        self.step(action);
                        moved = true;
                    }
                }
            }
            if !moved {
                return;
            }
        }
        panic!("the messages never stop");
    }

    /// Delivers everything, and after a break runs the clocks once.
    fn calm(&mut self) {
        self.settle();
        if self.broken > 0 {
            self.step(Action::Wait(quorum_core::CONNECT_TIMEOUT_MS));
            self.settle();
        }
    }

    fn check(&self) -> Result<(), TestCaseError> {
        let inside: Vec<usize> = (0..2)
            .filter(|&w| matches!(self.clients[w].engine.phase(), Phase::InCall { .. }))
            .collect();
        for (who, client) in self.clients.iter().enumerate() {
            prop_assert!(
                !matches!(client.engine.phase(), Phase::Joining { .. }),
                "{who} still joining"
            );
            prop_assert_eq!(
                client.member.is_some(),
                inside.contains(&who),
                "{} and the server disagree",
                who
            );
        }
        if inside.len() < 2 {
            for client in &self.clients {
                prop_assert!(client.peer.is_none(), "a connection to nobody");
                prop_assert_eq!(client.engine.peer_state(), PeerState::Alone);
            }
            return Ok(());
        }
        for (who, client) in self.clients.iter().enumerate() {
            prop_assert_eq!(client.engine.peer_state(), PeerState::Connected, "{}", who);
        }
        let [a, b] = [0, 1].map(|w| self.clients[w].peer.as_ref().expect("connected"));
        prop_assert_eq!(&a.own, &b.remote, "they talk about the same connection");
        prop_assert_eq!(&b.own, &a.remote);
        Ok(())
    }
}

/// The browser produces its description and two candidates, in order.
fn produce(client: &mut Client, who: usize, kind: DescriptionKind) {
    let peer = client.peer.as_mut().expect("a connection");
    let connection = peer.connection;
    let sdp = format!("{kind:?} of {who} for {}", connection.get());
    peer.own = Some(sdp.clone());
    client.browser.push_back(Input::Local {
        connection,
        signal: Signal::Description(Description { kind, sdp }),
    });
    for n in 0..2 {
        let candidate = Candidate { candidate: format!("{who}:{n}"), mid: None, line: Some(0) };
        client.browser.push_back(Input::Local { connection, signal: Signal::Candidate(candidate) });
    }
}

/// Connected once both descriptions and a remote candidate exist and the describing connection
/// still does.
fn connects(client: &mut Client, there: Option<&String>) {
    let Some(peer) = client.peer.as_mut() else { return };
    if peer.own.is_some()
        && peer.remote.is_some()
        && peer.remote.as_ref() == there
        && peer.addresses > 0
        && !peer.reported
    {
        peer.reported = true;
        client.browser.push_back(Input::MediaConnected(peer.connection));
    }
}

#[derive(Clone, Copy, Debug)]
enum Action {
    Join(usize),
    Leave(usize),
    Serve(usize),
    Receive(usize),
    Browser(usize),
    DropControl(usize),
    Break(usize),
    Interrupt(usize),
    Wait(u64),
}

fn any_action() -> impl Strategy<Value = Action> {
    let who = 0usize..2;
    prop_oneof![
        4 => who.clone().prop_map(Action::Join),
        1 => who.clone().prop_map(Action::Leave),
        8 => who.clone().prop_map(Action::Serve),
        8 => who.clone().prop_map(Action::Receive),
        8 => who.clone().prop_map(Action::Browser),
        1 => who.clone().prop_map(Action::DropControl),
        2 => who.clone().prop_map(Action::Break),
        1 => who.prop_map(Action::Interrupt),
        2 => (0u64..60).prop_map(Action::Wait),
    ]
}

#[test]
fn two_members_who_join_get_connected() {
    let mut world = World::default();
    world.step(Action::Join(0));
    world.settle();
    world.step(Action::Join(1));
    world.settle();
    world.check().unwrap();
    assert_eq!(world.clients[1].engine.peer_state(), PeerState::Connected);
    assert!(world.clients.iter().all(|c| c.gave_up == 0));
}

/// A connection broken at either end is replaced by another between the same two.
#[test]
fn a_broken_connection_is_made_again_whichever_side_notices() {
    for who in 0..2 {
        let mut world = World::default();
        world.step(Action::Join(0));
        world.settle();
        world.step(Action::Join(1));
        world.settle();
        world.step(Action::Break(who));
        // Both had connected, so the other side learns without a timer.
        world.settle();
        world.check().unwrap();
        assert!(world.clients.iter().all(|c| c.gave_up == 0), "{who}");
    }
}

#[test]
fn both_joining_at_once_connect_as_well() {
    let mut world = World::default();
    for action in [Action::Join(0), Action::Join(1), Action::Serve(1), Action::Serve(0)] {
        world.step(action);
    }
    world.settle();
    world.check().unwrap();
    assert_eq!(world.clients[0].engine.peer_state(), PeerState::Connected);
}

#[test]
fn messages_that_never_arrive_end_in_giving_up_not_in_waiting() {
    let mut world = World::default();
    world.step(Action::Join(0));
    world.settle();
    world.step(Action::Join(1));
    world.step(Action::Serve(1));
    // The join is answered and both secured, then nothing more happens.
    world.step(Action::Receive(1));
    world.step(Action::Receive(1));
    world.step(Action::Receive(0));
    for _ in 0..quorum_core::MAX_ATTEMPTS {
        world.step(Action::Wait(quorum_core::CONNECT_TIMEOUT_MS));
    }
    for client in &world.clients {
        assert_eq!(client.engine.peer_state(), PeerState::Alone);
        assert_eq!(client.gave_up, 1);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(3_000))]

    /// At most 120 waits under 60 ms reach no deadline, so every unbroken attempt must succeed.
    #[test]
    fn whatever_the_order_the_room_ends_up_connected(
        actions in proptest::collection::vec(any_action(), 0..120),
    ) {
        let mut world = World::default();
        for action in actions {
            world.step(action);
        }
        world.calm();
        world.check()?;
    }
}
