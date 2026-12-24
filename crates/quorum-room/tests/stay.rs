// SPDX-License-Identifier: AGPL-3.0-only
//! Stays in a room against a model of the control plane: it numbers members, carries their bytes,
//! orders commits by their signatures and keeps Welcomes. MLS groups are real, with the
//! post-quantum hybrid suite. Each test chooses the order of the server's work, or draws it at
//! random.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    reason = "a test reports failure by panicking; the workspace lints still bind the library"
)]

use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use openmls_libcrux_crypto::Provider;
use proptest::prelude::*;
use quorum_core::{Candidate, Description, DescriptionKind, MemberId, Negotiation, Signal};
use quorum_e2ee::{CipherSuite, MAX_SEAL_OVERHEAD, MediaKind};
use quorum_invite::{Invitation, RANDOM_LEN};
use quorum_mls::Member;
use quorum_mls::{admission, delivery};
use quorum_room::wire::{Letter, Passed, Words};
use quorum_room::{
    ADMISSION_TIMEOUT_MS, ASK_EVERY_MS, Answer, BEACON_MS, Failure, GROUP_MAX as MAX_IN_A_GROUP,
    KNOCK_TIMEOUT_MS, Output, QUIET_BEFORE_REKEY_MS, REKEY_AFTER_MS, Room,
};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

fn invitation(room: u8) -> Invitation {
    let mut random = [0; RANDOM_LEN];
    random[..16].fill(room);
    random[16..].fill(room.wrapping_add(100));
    Invitation::new(&random)
}

/// A message from the server to a client.
#[derive(Debug)]
enum News {
    Joined(MemberId, Vec<MemberId>),
    PeerJoined(MemberId),
    PeerLeft(MemberId),
    Passed(MemberId, Vec<u8>),
    Claim(Answer),
    Commit(Answer),
    Heard(u64, Vec<u8>),
    WelcomeLeft(bool),
    Welcome(Option<Vec<u8>>),
    JoinedWaiting(MemberId),
    Knocked(MemberId),
    Opened(Vec<MemberId>),
}

/// A request of a client that the server has not served yet.
#[derive(Debug)]
enum Asked {
    Send(MemberId, Vec<u8>),
    Claim { epoch: u64, key: [u8; 32], signature: [u8; 64] },
    Commit { from_epoch: u64, commit: Vec<u8>, next_key: [u8; 32], signature: [u8; 64] },
    LeaveWelcome { id: [u8; 16], welcome: Vec<u8>, signature: [u8; 64] },
    FetchWelcome([u8; 16]),
    Gate { epoch: u64, signature: [u8; 64] },
    PutOut { epoch: u64, member: MemberId, signature: [u8; 64] },
}

struct Client {
    room: Room<Provider>,
    /// Requests over HTTP (Welcomes). As in a browser, either path may overtake the other.
    http: VecDeque<Asked>,
    /// Server number while in the room.
    number: Option<MemberId>,
    news: VecDeque<News>,
    asked: VecDeque<Asked>,
    secured: Option<(MemberId, bool)>,
    /// Members reported to hold the keys, in a group.
    holders: BTreeSet<MemberId>,
    /// Last roster received, in a group.
    roster: Vec<quorum_room::Seat>,
    /// A call through a relay, up to eight members.
    grouped: bool,
    heard: Vec<(MemberId, Negotiation, Signal)>,
    knocks: Vec<(MemberId, String)>,
    waiting: bool,
    failed: Option<Failure>,
    /// Has proved to the service that it is the organizer of a closed room.
    organizes: bool,
    /// Speakers last reported, by leaf; `None` for everyone.
    talk: Option<Vec<u32>>,
    /// Raised hands last reported, by leaf.
    hands: Vec<u32>,
}

#[derive(Default)]
struct Service {
    key: Option<[u8; 32]>,
    epoch: u64,
    /// Members that have signed with the key of the epoch; the room is freed when all have gone.
    holders: BTreeSet<MemberId>,
    welcomes: BTreeMap<[u8; 16], Vec<u8>>,
    /// The service holds newcomers back.
    gated: bool,
    unseen: BTreeSet<MemberId>,
    /// Members removed at a member's request.
    put_out: Vec<MemberId>,
}

struct World {
    invitation: Invitation,
    clients: Vec<Client>,
    /// number => client
    present: BTreeMap<MemberId, usize>,
    last_number: u32,
    service: Service,
    now: u64,
    /// Every byte the server was given.
    seen: Vec<u8>,
    /// Accepted commits per client.
    taken: BTreeMap<usize, u32>,
    /// Submitted commits per client.
    tried: BTreeMap<usize, u32>,
    /// Rooms of calls through a relay.
    grouped: bool,
}

fn signed(key: &[u8; 32], message: &[u8], signature: &[u8; 64]) -> bool {
    VerifyingKey::from_bytes(key)
        .is_ok_and(|key| key.verify(message, &Signature::from_bytes(signature)).is_ok())
}

impl World {
    fn new() -> Self {
        Self::at(&invitation(1))
    }

    /// A room of a call through a relay.
    fn group() -> Self {
        Self { grouped: true, ..Self::at(&invitation(1)) }
    }

    /// An empty room of this link.
    fn at(link: &Invitation) -> Self {
        Self {
            invitation: Invitation::parse(&link.fragment()).unwrap(),
            clients: Vec::new(),
            present: BTreeMap::new(),
            last_number: 0,
            service: Service::default(),
            now: 0,
            seen: Vec::new(),
            taken: BTreeMap::new(),
            tried: BTreeMap::new(),
            grouped: false,
        }
    }

    /// A browser that opened the link but has not entered.
    fn browser_with(&mut self, invitation: &Invitation) -> usize {
        let copy = Invitation::parse(&invitation.fragment()).unwrap();
        let room = Room::new(Provider::new().unwrap(), copy, CipherSuite::AesGcm128Sha256).unwrap();
        self.add(room)
    }

    /// A tab that keeps its key: the same `seed` is the same member.
    fn tab(&mut self, seed: u8, name: &str) -> usize {
        let copy = Invitation::parse(&self.invitation.fragment()).unwrap();
        let member = Member::from_seed(&[seed; 32], name);
        let provider = Provider::new().unwrap();
        let organizes = copy.organizer() == Some(member.public_key());
        let client = self.add(Room::of(provider, member, copy, CipherSuite::AesGcm128Sha256));
        self.clients[client].organizes = organizes;
        self.enter(client);
        client
    }

    fn add(&mut self, mut room: Room<Provider>) -> usize {
        room.set_group(self.grouped);
        self.clients.push(Client {
            room,
            number: None,
            news: VecDeque::new(),
            asked: VecDeque::new(),
            http: VecDeque::new(),
            secured: None,
            holders: BTreeSet::new(),
            roster: Vec::new(),
            grouped: self.grouped,
            heard: Vec::new(),
            knocks: Vec::new(),
            waiting: false,
            failed: None,
            organizes: false,
            talk: None,
            hands: Vec::new(),
        });
        self.clients.len() - 1
    }

    fn browser(&mut self) -> usize {
        let invitation = Invitation::parse(&self.invitation.fragment()).unwrap();
        self.browser_with(&invitation)
    }

    fn enter(&mut self, client: usize) {
        self.last_number += 1;
        let number = MemberId::new(self.last_number);
        let others: Vec<_> =
            self.present.keys().copied().filter(|m| !self.service.unseen.contains(m)).collect();
        let closed = self.invitation.organizer().is_some();
        let waits = if closed { !self.clients[client].organizes } else { self.service.gated };
        if waits {
            for member in &self.service.holders {
                let index = self.present[member];
                self.clients[index].news.push_back(News::Knocked(number));
            }
            self.service.unseen.insert(number);
            self.clients[client].news.push_back(News::JoinedWaiting(number));
        } else {
            for &index in self.present.values() {
                self.clients[index].news.push_back(News::PeerJoined(number));
            }
            self.clients[client].news.push_back(News::Joined(number, others));
        }
        self.present.insert(number, client);
        self.clients[client].number = Some(number);
    }

    /// A browser that enters at once.
    fn arrive(&mut self) -> usize {
        let client = self.browser();
        self.enter(client);
        client
    }

    /// Drops the client's connection and what was in flight.
    fn disconnect(&mut self, client: usize) {
        let Some(number) = self.clients[client].number.take() else { return };
        self.present.remove(&number);
        self.clients[client].news.clear();
        self.clients[client].asked.clear();
        self.clients[client].http.clear();
        // Hidden members are not told.
        for (member, &index) in &self.present {
            if !self.service.unseen.contains(member) {
                self.clients[index].news.push_back(News::PeerLeft(number));
            }
        }
        self.service.holders.remove(&number);
        self.service.unseen.remove(&number);
        if self.invitation.organizer().is_some() {
            if self.clients[client].organizes {
                // The room is forgotten and everyone else waits again.
                self.service = Service::default();
                for (member, &index) in &self.present {
                    self.service.unseen.insert(*member);
                    self.clients[index].news.push_back(News::JoinedWaiting(*member));
                }
            }
        } else if self.service.holders.is_empty() {
            self.service.key = None;
            self.service.gated = false;
            // No one is left to admit the knockers, so they see the room.
            let waiting = std::mem::take(&mut self.service.unseen);
            for member in &waiting {
                let others = self.present.keys().copied().filter(|m| m != member).collect();
                let index = self.present[member];
                self.clients[index].news.push_back(News::Opened(others));
            }
        }
    }

    fn number(&self, client: usize) -> MemberId {
        self.clients[client].number.unwrap()
    }

    /// Delivers one message to the client.
    fn tell(&mut self, client: usize) {
        let now = self.now;
        let this = &mut self.clients[client];
        let Some(news) = this.news.pop_front() else { return };
        match news {
            News::Joined(me, others) => this.room.joined(now, me, &others),
            News::PeerJoined(member) => this.room.peer_joined(member),
            News::PeerLeft(member) => this.room.peer_left(now, member),
            News::Passed(from, data) => this.room.received(now, from, &data),
            News::Claim(answer) => this.room.claim_answered(now, answer),
            News::Commit(answer) => this.room.commit_answered(now, answer),
            News::Heard(epoch, commit) => this.room.commit_heard(now, epoch, &commit),
            News::WelcomeLeft(accepted) => this.room.welcome_left(now, accepted),
            News::Welcome(welcome) => this.room.welcome_fetched(now, welcome.as_deref()),
            News::JoinedWaiting(me) => this.room.joined_waiting(now, me),
            News::Knocked(member) => this.room.knocked(now, member),
            News::Opened(others) => this.room.opened(now, &others),
        }
        self.collect(client);
    }

    fn collect(&mut self, client: usize) {
        let this = &mut self.clients[client];
        while let Some(output) = this.room.next_output() {
            match output {
                Output::Send { to, data } => this.asked.push_back(Asked::Send(to, data)),
                Output::Claim { epoch, key, signature } => {
                    this.asked.push_back(Asked::Claim { epoch, key, signature });
                }
                Output::Commit { from_epoch, commit, next_key, signature } => {
                    this.asked.push_back(Asked::Commit { from_epoch, commit, next_key, signature });
                }
                Output::LeaveWelcome { id, welcome, signature } => {
                    this.http.push_back(Asked::LeaveWelcome { id, welcome, signature });
                }
                Output::FetchWelcome { id } => this.http.push_back(Asked::FetchWelcome(id)),
                Output::Secured { member, .. } if this.grouped => {
                    assert!(this.holders.insert(member), "secured twice");
                }
                Output::Unsecured { member } if this.grouped => {
                    assert!(this.holders.remove(&member), "unsecured and not secured");
                }
                Output::Secured { member, offer } => {
                    assert_eq!(this.secured, None, "secured twice");
                    this.secured = Some((member, offer));
                }
                Output::Unsecured { member } => {
                    assert_eq!(this.secured.map(|(who, _)| who), Some(member));
                    this.secured = None;
                }
                Output::Heard { from, negotiation, signal } => {
                    assert_eq!(this.secured.map(|(who, _)| who), Some(from), "from a stranger");
                    this.heard.push((from, negotiation, signal));
                }
                Output::Epoch(_) => {}
                Output::Talk(leaves) => this.talk = leaves,
                Output::Hands(leaves) => this.hands = leaves,
                Output::Roster(seats) => this.roster = seats,
                Output::Knock { member, name } => this.knocks.push((member, name)),
                Output::KnockGone { member } => this.knocks.retain(|(who, _)| *who != member),
                Output::Waiting => this.waiting = true,
                Output::Gate { epoch, signature } => {
                    this.asked.push_back(Asked::Gate { epoch, signature });
                }
                Output::PutOut { epoch, member, signature } => {
                    this.asked.push_back(Asked::PutOut { epoch, member, signature });
                }
                Output::Failed(failure) => {
                    assert_eq!(this.secured, None, "failed while still secured");
                    assert!(this.holders.is_empty(), "failed while still secured to a group");
                    this.failed = Some(failure);
                }
            }
        }
    }

    /// Serves the client's oldest socket request.
    fn serve(&mut self, client: usize) {
        let Some(asked) = self.clients[client].asked.pop_front() else { return };
        self.handle(client, asked);
    }

    /// Serves the client's oldest HTTP request.
    fn serve_http(&mut self, client: usize) {
        let Some(asked) = self.clients[client].http.pop_front() else { return };
        self.handle(client, asked);
    }

    fn handle(&mut self, client: usize, asked: Asked) {
        let Some(from) = self.clients[client].number else { return };
        let room = self.invitation.room();
        match asked {
            Asked::Send(to, data) => {
                self.seen.extend_from_slice(&data);
                if let Some(&index) = self.present.get(&to) {
                    self.clients[index].news.push_back(News::Passed(from, data));
                }
            }
            Asked::Claim { epoch, key, signature } => {
                let good = signed(&key, &delivery::claim_message(room, epoch, &key), &signature);
                // Only the organizer takes a free closed room.
                let closed = self.invitation.organizer().is_some();
                let may = !closed || self.clients[client].organizes;
                let mut taken = false;
                let mut shown = false;
                let answer = match self.service.key {
                    _ if !good => Answer::Refused,
                    None if !may => Answer::Refused,
                    None => {
                        self.service.key = Some(key);
                        self.service.epoch = epoch;
                        self.service.holders = BTreeSet::from([from]);
                        taken = true;
                        Answer::Accepted
                    }
                    Some(held) if held == key && self.service.epoch == epoch => {
                        self.service.holders.insert(from);
                        shown = self.service.unseen.remove(&from);
                        Answer::Accepted
                    }
                    Some(_) => Answer::Behind,
                };
                self.clients[client].news.push_back(News::Claim(answer));
                // As the control plane does, a knocker that shows the key becomes visible.
                if shown {
                    let seen: Vec<MemberId> = self
                        .present
                        .keys()
                        .copied()
                        .filter(|m| *m != from && !self.service.unseen.contains(m))
                        .collect();
                    for other in &seen {
                        let index = self.present[other];
                        self.clients[index].news.push_back(News::PeerJoined(from));
                    }
                    self.clients[client].news.push_back(News::Opened(seen));
                }
                if closed && taken {
                    for &waiting in &self.service.unseen {
                        self.clients[client].news.push_back(News::Knocked(waiting));
                    }
                }
            }
            Asked::Commit { from_epoch, commit, next_key, signature } => {
                *self.tried.entry(client).or_default() += 1;
                self.seen.extend_from_slice(&commit);
                let answer = match self.service.key {
                    None => Answer::Unclaimed,
                    Some(_) if self.service.epoch != from_epoch => Answer::Behind,
                    Some(key) => {
                        let message =
                            delivery::commit_message(room, from_epoch, &next_key, &commit);
                        if signed(&key, &message, &signature) {
                            Answer::Accepted
                        } else {
                            Answer::Refused
                        }
                    }
                };
                self.clients[client].news.push_back(News::Commit(answer));
                if answer == Answer::Accepted {
                    *self.taken.entry(client).or_default() += 1;
                    self.service.key = Some(next_key);
                    self.service.epoch = from_epoch + 1;
                    self.service.holders = BTreeSet::from([from]);
                    for (_, &index) in self.present.iter().filter(|(number, _)| **number != from) {
                        let news = News::Heard(self.service.epoch, commit.clone());
                        self.clients[index].news.push_back(news);
                    }
                }
            }
            Asked::LeaveWelcome { id, welcome, signature } => {
                self.seen.extend_from_slice(&welcome);
                let good = self.service.key.is_some_and(|key| {
                    let message =
                        delivery::welcome_message(room, self.service.epoch, &id, &welcome);
                    signed(&key, &message, &signature)
                });
                if good {
                    self.service.welcomes.insert(id, welcome);
                }
                self.clients[client].news.push_back(News::WelcomeLeft(good));
            }
            Asked::Gate { epoch, signature } => {
                let message = delivery::gate_message(room, epoch);
                if self.service.key.is_some_and(|key| signed(&key, &message, &signature))
                    && epoch == self.service.epoch
                {
                    self.service.gated = true;
                }
            }
            // As the control plane does, the named member leaves the room on a request signed with
            // the current key.
            Asked::PutOut { epoch, member, signature } => {
                let message = delivery::put_out_message(room, epoch, member.get());
                let good = self.service.key.is_some_and(|key| signed(&key, &message, &signature))
                    && epoch == self.service.epoch;
                if let Some(&index) = self.present.get(&member).filter(|_| good && member != from) {
                    self.service.put_out.push(member);
                    // Messages sent before the close still arrive.
                    let sent = core::mem::take(&mut self.clients[index].news);
                    self.disconnect(index);
                    self.clients[index].news = sent;
                }
            }
            Asked::FetchWelcome(id) => {
                let welcome = self.service.welcomes.remove(&id);
                self.clients[client].news.push_back(News::Welcome(welcome));
            }
        }
    }

    /// Clients with pending work: a message (0), a socket request (1) or an HTTP request (2).
    fn busy(&self) -> Vec<(usize, u8)> {
        let mut busy = Vec::new();
        for (index, client) in self.clients.iter().enumerate() {
            if !client.news.is_empty() {
                busy.push((index, 0));
            }
            if !client.asked.is_empty() {
                busy.push((index, 1));
            }
            if !client.http.is_empty() {
                busy.push((index, 2));
            }
        }
        busy
    }

    /// Performs the `choice`th piece of pending work, if any.
    fn step(&mut self, choice: usize) -> bool {
        let busy = self.busy();
        if busy.is_empty() {
            return false;
        }
        match busy[choice % busy.len()] {
            (client, 0) => self.tell(client),
            (client, 1) => self.serve(client),
            (client, _) => self.serve_http(client),
        }
        true
    }

    /// Performs all pending work.
    fn settle(&mut self) {
        for _ in 0..1_000 {
            if !self.step(0) {
                return;
            }
        }
        panic!("the room never comes to rest");
    }

    /// Advances time and ticks the machines that asked.
    fn pass(&mut self, ms: u64) {
        self.now += ms;
        for client in 0..self.clients.len() {
            if self.clients[client].number.is_some() {
                self.clients[client].room.tick(self.now);
                self.collect(client);
            }
        }
        self.settle();
    }

    /// Asserts that both are secured, `offerer` offering, and hear each other's media.
    fn connected(&mut self, offerer: usize, answerer: usize) {
        let (first, second) = (self.number(offerer), self.number(answerer));
        assert_eq!(self.clients[offerer].secured, Some((second, true)));
        assert_eq!(self.clients[answerer].secured, Some((first, false)));
        self.hears(offerer, answerer);
        self.hears(answerer, offerer);
    }

    fn hears(&mut self, listener: usize, speaker: usize) {
        let mut frame = vec![0u8; 6 + MAX_SEAL_OVERHEAD];
        frame[..6].copy_from_slice(b"secret");
        let keys = self.clients[speaker].room.media().unwrap();
        // A one-frame 20 ms Opus packet; it arrives padded.
        frame[0] = 0xf8;
        let length = keys.seal_media(MediaKind::Opus, &mut frame, 6).unwrap();
        let keys = self.clients[listener].room.media().unwrap();
        let heard = keys.open_media(self.now, MediaKind::Opus, &mut frame[..length]);
        assert_eq!(heard, Ok(quorum_e2ee::AUDIO_PACKET_BYTES));
    }

    /// `from` sends a signal to its peer.
    fn passes(&mut self, from: usize, to: usize, signal: Signal) {
        let (sender, receiver) = (self.number(from), self.number(to));
        let now = self.now;
        self.clients[from].room.signal(now, receiver, Negotiation::new(7), signal.clone());
        self.collect(from);
        self.settle();
        let got = self.clients[to].heard.last().cloned();
        assert_eq!(got, Some((sender, Negotiation::new(7), signal)));
    }

    /// Two browsers that opened the link in turn.
    fn two() -> (Self, usize, usize) {
        let mut world = Self::new();
        let first = world.arrive();
        world.settle();
        let second = world.arrive();
        world.settle();
        (world, first, second)
    }
}

const SECRET_SDP: &str = "v=0 secret-session a=fingerprint:sha-256 AA:BB";
const SECRET_ADDRESS: &str = "candidate:1 1 udp 1 192.0.2.77 9 typ host";

fn offer() -> Signal {
    Signal::Description(Description { kind: DescriptionKind::Offer, sdp: SECRET_SDP.to_owned() })
}

fn address() -> Signal {
    let candidate = SECRET_ADDRESS.to_owned();
    Signal::Candidate(Candidate { candidate, mid: Some("0".to_owned()), line: Some(0) })
}

fn holds(bytes: &[u8], words: &str) -> bool {
    bytes.windows(words.len()).any(|window| window == words.as_bytes())
}

#[test]
fn two_who_hold_the_link_get_a_group_and_the_server_reads_none_of_what_they_say() {
    let (mut world, first, second) = World::two();
    world.connected(first, second);
    world.passes(first, second, offer());
    world.passes(second, first, address());
    assert!(!world.seen.is_empty());
    assert!(!holds(&world.seen, "secret-session") && !holds(&world.seen, "fingerprint"));
    assert!(!holds(&world.seen, "192.0.2.77"));
}

#[test]
fn nothing_is_connected_before_the_newcomer_has_shown_its_keys() {
    let mut world = World::new();
    let first = world.arrive();
    world.settle();
    let second = world.arrive();
    // The admitting member is never secured before the newcomer.
    for _ in 0..200 {
        if world.clients[first].secured.is_some() {
            assert!(world.clients[second].secured.is_some());
        }
        if !world.step(0) {
            break;
        }
    }
    world.connected(first, second);
}

#[test]
fn a_reload_of_either_side_does_not_lock_anyone_out() {
    let (mut world, first, second) = World::two();
    // The second reloads.
    world.disconnect(second);
    world.settle();
    assert_eq!(world.clients[first].secured, None);
    let again = world.arrive();
    world.settle();
    world.connected(first, again);
    assert_eq!(world.clients[first].room.epoch(), Some(2), "the old self left with the commit");
    assert!(!world.service.gated, "who dropped out turns nothing on");
    // The founder leaves.
    world.disconnect(first);
    world.settle();
    let anew = world.arrive();
    world.settle();
    world.connected(again, anew);
    world.passes(again, anew, offer());
}

#[test]
fn a_room_that_everyone_left_is_taken_again() {
    let (mut world, first, second) = World::two();
    world.disconnect(first);
    world.disconnect(second);
    let founder = world.arrive();
    world.settle();
    assert_eq!(world.clients[founder].failed, None);
    assert_eq!(world.clients[founder].room.epoch(), Some(0), "a new group");
    let joiner = world.arrive();
    world.settle();
    world.connected(founder, joiner);
}

/// A member present at the claim but not yet admitted holds no key, so the room is free for it.
#[test]
fn a_newcomer_let_down_by_the_founder_gets_the_room() {
    let mut world = World::new();
    let first = world.arrive();
    // Present before the claim but not in the group.
    let second = world.arrive();
    world.tell(first);
    world.serve(first);
    world.disconnect(first);
    world.settle();
    assert_eq!(world.clients[second].failed, None, "the room is free: it founds its own group");
    assert_eq!(world.clients[second].room.epoch(), Some(0));
    let third = world.arrive();
    world.settle();
    world.connected(second, third);
}

#[test]
fn a_lost_connection_to_the_server_comes_back() {
    // One side.
    let (mut world, first, second) = World::two();
    world.disconnect(second);
    world.settle();
    world.enter(second);
    world.settle();
    world.connected(first, second);
    // Both leave and the admitted one returns first: it claims the room with its group.
    world.disconnect(first);
    world.disconnect(second);
    world.enter(second);
    world.settle();
    let epoch = world.clients[second].room.epoch();
    assert!(epoch > Some(0), "the same group: {epoch:?}");
    world.enter(first);
    world.settle();
    world.connected(second, first);
    assert_eq!(world.clients[first].failed, None);
}

#[test]
fn when_whom_we_asked_leaves_unanswered_we_go_first() {
    let mut world = World::new();
    let first = world.arrive();
    world.settle();
    let second = world.arrive();
    // The first leaves before hearing of the second.
    world.disconnect(first);
    world.settle();
    assert_eq!(world.clients[second].failed, None);
    let third = world.arrive();
    world.settle();
    world.connected(second, third);
}

#[test]
fn two_newcomers_left_alone_do_not_wait_for_each_other() {
    let mut world = World::new();
    let first = world.arrive();
    world.settle();
    let second = world.arrive();
    world.disconnect(first);
    // A third enters before the second has heard anything.
    let third = world.arrive();
    world.settle();
    world.pass(2_000);
    world.pass(2_000);
    world.connected(second, third);
}

/// One of two excludes the other: the room and link stay, and newcomers then need approval.
fn one_put_out() -> (World, usize, usize) {
    let mut world = World::new();
    let first = world.tab(1, "ann");
    world.settle();
    let second = world.tab(2, "bob");
    world.settle();
    let who = world.number(second);
    world.clients[first].room.exclude(world.now, who);
    world.collect(first);
    world.settle();
    (world, first, second)
}

fn approve(world: &mut World, by: usize, who: usize) {
    let number = world.number(who);
    world.clients[by].room.approve(world.now, number);
    world.collect(by);
    world.settle();
}

#[test]
fn who_is_put_out_has_to_be_let_in_like_a_stranger_and_can_be_refused() {
    let (mut world, first, second) = one_put_out();
    assert_eq!(world.clients[second].failed, Some(Failure::Excluded));
    assert!(world.clients[second].room.media().is_none(), "its keys are gone");
    assert_eq!(world.clients[first].failed, None);
    assert!(world.clients[first].room.media().is_some(), "and the call goes on where it is");
    assert!(world.service.gated, "the service was told to keep newcomers waiting");

    // Back with the same key but no leaf: the user is asked.
    world.disconnect(second);
    let back = world.tab(2, "not bob");
    world.settle();
    assert!(world.clients[back].waiting);
    assert_eq!(world.clients[first].knocks, [(world.number(back), "not bob".to_owned())]);
    assert_eq!(world.clients[back].room.epoch(), None);
    world.pass(ADMISSION_TIMEOUT_MS);
    assert_eq!(world.clients[back].failed, None, "a person gets longer than a program");
    let number = world.number(back);
    world.clients[first].room.decline(world.now, number);
    world.collect(first);
    world.settle();
    assert_eq!(world.clients[back].failed, Some(Failure::Declined));
    assert_eq!(world.clients[first].room.epoch(), Some(2), "nothing was committed for it");
}

#[test]
fn a_newcomer_the_user_lets_in_hears_the_call() {
    let (mut world, first, second) = one_put_out();
    world.disconnect(second);
    let guest = world.tab(3, "carol");
    world.settle();
    // Only the number that knocked can be approved.
    world.clients[first].room.approve(world.now, MemberId::new(99));
    world.collect(first);
    world.settle();
    assert_eq!(world.clients[guest].room.epoch(), None);
    approve(&mut world, first, guest);
    world.connected(first, guest);
    assert!(!world.service.unseen.is_empty() || world.service.gated);
}

#[test]
fn one_who_was_in_the_room_comes_back_without_being_asked() {
    let (mut world, first, second) = one_put_out();
    world.disconnect(second);
    let guest = world.tab(3, "carol");
    world.settle();
    approve(&mut world, first, guest);
    let asked = world.clients[first].knocks.len();
    // The tab reloads with the same key, whose leaf is still in the group.
    world.disconnect(guest);
    world.settle();
    let again = world.tab(3, "carol");
    world.settle();
    assert_eq!(world.clients[first].knocks.len(), asked, "nobody was asked");
    world.connected(first, again);
}

#[test]
fn a_knock_of_one_who_left_is_taken_back() {
    let (mut world, first, second) = one_put_out();
    world.disconnect(second);
    let guest = world.tab(3, "carol");
    world.settle();
    assert_eq!(world.clients[first].knocks.len(), 1);
    world.disconnect(guest);
    world.settle();
    assert_eq!(world.clients[first].knocks, []);
}

/// A second knock does not replace the first: the user decides one at a time.
#[test]
fn two_who_knock_are_decided_one_after_the_other() {
    let (mut world, first, second) = one_put_out();
    world.disconnect(second);
    let early = world.tab(3, "carol");
    world.settle();
    let late = world.tab(4, "mallory");
    world.settle();
    assert_eq!(world.clients[first].knocks, [(world.number(early), "carol".to_owned())]);
    let number = world.number(early);
    world.clients[first].room.decline(world.now, number);
    world.collect(first);
    world.settle();
    assert_eq!(
        world.clients[first].knocks.last(),
        Some(&(world.number(late), "mallory".to_owned()))
    );
    approve(&mut world, first, late);
    world.connected(first, late);
}

#[test]
fn one_who_waits_when_everybody_leaves_has_the_room_to_itself() {
    let (mut world, first, second) = one_put_out();
    world.disconnect(second);
    let guest = world.tab(3, "carol");
    world.settle();
    assert!(world.clients[guest].waiting);
    world.disconnect(first);
    world.settle();
    assert_eq!(world.clients[guest].failed, None);
    assert_eq!(world.clients[guest].room.epoch(), Some(0), "a group of its own");
    // The service takes it as a holder.
    let next = world.arrive();
    world.settle();
    world.connected(guest, next);
}

/// After the service restarts, the group still asks for approval and the person still gets the
/// longer deadline.
#[test]
fn a_room_that_asks_asks_even_when_the_service_has_forgotten() {
    let (mut world, first, second) = one_put_out();
    world.disconnect(second);
    world.service.gated = false;
    let guest = world.tab(3, "carol");
    world.settle();
    assert!(world.clients[guest].waiting);
    world.pass(ADMISSION_TIMEOUT_MS);
    assert_eq!(world.clients[guest].failed, None);
    approve(&mut world, first, guest);
    world.connected(first, guest);
}

// ---- a closed room ----------------------------------------------------------------

/// The seed of the organizer's key.
const ORGANIZER: u8 = 9;

/// A world whose link names the organizer.
fn closed_world() -> World {
    let key = *Member::from_seed(&[ORGANIZER; 32], "").public_key();
    World::at(&Invitation::closed(&[1; RANDOM_LEN], key))
}

/// The organizer and one guest it let in.
fn hosted() -> (World, usize, usize) {
    let mut world = closed_world();
    let host = world.tab(ORGANIZER, "ann");
    world.settle();
    let guest = world.tab(2, "bob");
    world.settle();
    approve(&mut world, host, guest);
    world.connected(host, guest);
    (world, host, guest)
}

#[test]
fn a_guest_waits_for_the_organizer_who_lets_it_in() {
    let mut world = closed_world();
    let guest = world.tab(2, "bob");
    world.settle();
    assert!(world.clients[guest].waiting);
    assert_eq!(world.clients[guest].room.epoch(), None, "it founds nothing");
    assert_eq!(world.service.key, None);
    world.pass(ADMISSION_TIMEOUT_MS);
    assert_eq!(world.clients[guest].failed, None, "it waits for a person");

    let host = world.tab(ORGANIZER, "ann");
    world.settle();
    assert_eq!(world.clients[host].knocks, [(world.number(guest), "bob".to_owned())]);
    approve(&mut world, host, guest);
    world.connected(host, guest);
}

#[test]
fn without_the_organizer_there_is_no_call_however_many_hold_the_link() {
    let mut world = closed_world();
    let (one, two) = (world.tab(2, "bob"), world.tab(3, "carol"));
    world.settle();
    assert_eq!(world.service.key, None);
    world.pass(KNOCK_TIMEOUT_MS);
    assert_eq!(world.clients[one].failed, Some(Failure::NoAnswer));
    assert_eq!(world.clients[two].failed, Some(Failure::NoAnswer));
}

#[test]
fn the_others_wait_while_the_organizer_is_away_and_are_let_in_again() {
    let (mut world, host, guest) = hosted();
    world.disconnect(host);
    world.settle();
    assert_eq!(world.clients[guest].room.epoch(), None, "its group is gone");
    assert_eq!(world.clients[guest].secured, None);
    assert_eq!(world.clients[guest].failed, None);

    let back = world.tab(ORGANIZER, "ann");
    world.settle();
    approve(&mut world, back, guest);
    world.connected(back, guest);
}

/// The organizer reconnects with its group, where the guest has a leaf, so nothing is asked.
#[test]
fn an_organizer_that_only_lost_the_server_asks_nobody_again() {
    let (mut world, host, guest) = hosted();
    let asked = world.clients[host].knocks.len();
    world.disconnect(host);
    world.settle();
    world.enter(host);
    world.settle();
    assert_eq!(world.clients[host].knocks.len(), asked);
    world.connected(host, guest);
}

#[test]
fn a_guest_neither_puts_anybody_out_nor_answers_who_waits() {
    let (mut world, host, guest) = hosted();
    let epoch = world.clients[host].room.epoch();
    let organizer = world.number(host);
    world.clients[guest].room.exclude(world.now, organizer);
    world.collect(guest);
    assert!(world.clients[guest].asked.is_empty(), "{:?}", world.clients[guest].asked);
    assert_eq!(world.clients[host].room.epoch(), epoch);
    world.connected(host, guest);

    // The server has not yet said to wait, so the place looks free.
    world.clients[guest].room.peer_left(world.now, organizer);
    world.clients[guest].room.knocked(world.now, MemberId::new(50));
    world.collect(guest);
    assert!(world.clients[guest].asked.is_empty(), "{:?}", world.clients[guest].asked);
}

#[test]
fn one_the_organizer_put_out_has_to_ask_and_can_be_refused() {
    let (mut world, host, guest) = hosted();
    let number = world.number(guest);
    world.clients[host].room.exclude(world.now, number);
    world.collect(host);
    world.settle();
    assert_eq!(world.clients[guest].failed, Some(Failure::Excluded));
    world.disconnect(guest);
    let back = world.tab(2, "bob again");
    world.settle();
    let number = world.number(back);
    world.clients[host].room.decline(world.now, number);
    world.collect(host);
    world.settle();
    assert_eq!(world.clients[back].failed, Some(Failure::Declined));
}

/// A server that lies about who waits or is present moves no role.
#[test]
fn what_the_server_says_changes_neither_who_organizes_nor_who_waits() {
    let mut world = closed_world();
    let guest = world.browser();
    let (me, other) = (MemberId::new(2), MemberId::new(1));
    world.clients[guest].room.joined(0, me, &[other]);
    world.collect(guest);
    assert!(world.clients[guest].waiting);
    assert!(world.clients[guest].asked.is_empty(), "it asks nobody it is told of");
    world.clients[guest].room.opened(0, &[]);
    world.collect(guest);
    assert_eq!(world.clients[guest].room.epoch(), None);

    let host = world.tab(ORGANIZER, "ann");
    world.settle();
    let number = world.number(host);
    world.clients[host].room.joined_waiting(0, number);
    world.collect(host);
    assert!(!world.clients[host].waiting);
    assert!(world.clients[host].room.epoch().is_some());
    world.clients[host].asked.clear();
    world.clients[host].room.joined(0, number, &[MemberId::new(40)]);
    world.collect(host);
    assert!(world.clients[host].room.epoch().is_some(), "it keeps its group");
    let sent = world.clients[host].asked.iter().any(|asked| matches!(asked, Asked::Send(..)));
    assert!(!sent, "and asks nobody to be let in");
}

#[test]
fn when_who_is_being_decided_leaves_the_next_is_asked_about() {
    let mut world = closed_world();
    let host = world.tab(ORGANIZER, "ann");
    world.settle();
    let early = world.tab(2, "bob");
    world.settle();
    let late = world.tab(3, "carol");
    world.settle();
    world.disconnect(early);
    world.settle();
    assert_eq!(world.clients[host].knocks, [(world.number(late), "carol".to_owned())]);
}

#[test]
fn who_waits_while_the_call_is_on_is_asked_about_when_its_place_is_free() {
    // The guest leaves.
    let (mut world, host, guest) = hosted();
    let third = world.tab(3, "carol");
    world.settle();
    let waiting = (world.number(third), "carol".to_owned());
    assert!(!world.clients[host].knocks.contains(&waiting), "no place yet");
    world.disconnect(guest);
    world.settle();
    assert_eq!(world.clients[host].knocks.last(), Some(&waiting));

    // The guest is put out: nothing more is said to it.
    let (mut world, host, guest) = hosted();
    let third = world.tab(3, "carol");
    world.settle();
    let gone = world.number(guest);
    world.clients[host].room.exclude(world.now, gone);
    world.collect(host);
    for _ in 0..2 {
        world.serve(host);
        world.tell(host);
    }
    let to_gone = |asked: &Asked| matches!(asked, Asked::Send(to, _) if *to == gone);
    assert!(!world.clients[host].asked.iter().any(to_gone));
    world.settle();
    let waiting = (world.number(third), "carol".to_owned());
    assert_eq!(world.clients[host].knocks.last(), Some(&waiting));
}

/// A knock that arrives before the claim is answered is kept.
#[test]
fn a_knock_that_comes_before_the_room_is_ours_is_asked_when_it_is() {
    let mut world = closed_world();
    let host = world.tab(ORGANIZER, "ann");
    world.tell(host);
    let early = MemberId::new(7);
    world.clients[host].room.knocked(0, early);
    world.collect(host);
    let sends = |client: &Client| {
        client.asked.iter().filter(|asked| matches!(asked, Asked::Send(..))).count()
    };
    assert_eq!(sends(&world.clients[host]), 0);
    world.clients[host].room.claim_answered(0, Answer::Accepted);
    world.collect(host);
    assert_eq!(sends(&world.clients[host]), 1);
}

/// A knock shown when the server was lost is dropped.
#[test]
fn a_knock_from_before_a_lost_connection_does_not_stand_in_the_way() {
    let mut world = closed_world();
    let host = world.tab(ORGANIZER, "ann");
    world.settle();
    let gone = world.tab(2, "bob");
    world.settle();
    world.disconnect(host);
    world.settle();
    world.disconnect(gone);
    world.enter(host);
    world.settle();
    assert_eq!(world.clients[host].knocks, []);
    let next = world.tab(3, "carol");
    world.settle();
    assert_eq!(world.clients[host].knocks, [(world.number(next), "carol".to_owned())]);
}

/// If the member a guest asked leaves, the guest waits and does not take the room.
#[test]
fn a_guest_whose_member_leaves_goes_back_to_waiting() {
    let mut world = closed_world();
    let guest = world.browser();
    let (me, other) = (MemberId::new(2), MemberId::new(1));
    world.clients[guest].room.joined_waiting(0, me);
    world.clients[guest].room.received(0, other, &Passed::Challenge([1; 16]).encode());
    world.clients[guest].room.peer_left(0, other);
    world.collect(guest);
    assert_eq!(world.clients[guest].room.epoch(), None);
    world.clients[guest].room.received(0, MemberId::new(3), &Passed::Challenge([2; 16]).encode());
    world.collect(guest);
    let to: Vec<_> = world.clients[guest]
        .asked
        .iter()
        .filter_map(|asked| match asked {
            Asked::Send(to, _) => Some(*to),
            _ => None,
        })
        .collect();
    assert_eq!(to, [other, MemberId::new(3)], "it answers the next one");
}

#[test]
fn our_request_goes_only_to_the_member_we_asked() {
    let mut world = World::new();
    let newcomer = world.browser();
    let (one, two) = (MemberId::new(1), MemberId::new(2));
    world.clients[newcomer].room.joined(0, MemberId::new(3), &[one, two]);
    world.collect(newcomer);
    world.clients[newcomer].asked.clear();
    let challenge = Passed::Challenge([1; 16]).encode();
    world.clients[newcomer].room.received(0, two, &challenge);
    world.collect(newcomer);
    assert!(world.clients[newcomer].asked.is_empty());
    world.clients[newcomer].room.received(0, one, &challenge);
    world.collect(newcomer);
    let sent: Vec<_> = world.clients[newcomer].asked.iter().collect();
    assert!(matches!(sent.as_slice(), [Asked::Send(to, _)] if *to == one), "{sent:?}");
}

/// Only a member the server named is heard; an unnamed one gets only a challenge.
#[test]
fn a_number_the_server_never_named_cannot_make_itself_known() {
    let mut world = World::new();
    let first = world.arrive();
    world.settle();
    let stranger = MemberId::new(77);
    for message in [Passed::Challenge([1; 16]), Passed::Ask] {
        world.clients[first].room.received(world.now, stranger, &message.encode());
    }
    world.collect(first);
    assert!(world.clients[first].asked.is_empty(), "{:?}", world.clients[first].asked);
}

#[test]
fn a_person_who_never_answers_ends_the_wait_in_the_end() {
    let (mut world, _, second) = one_put_out();
    world.disconnect(second);
    let guest = world.tab(3, "carol");
    world.settle();
    world.pass(KNOCK_TIMEOUT_MS);
    assert_eq!(world.clients[guest].failed, Some(Failure::NoAnswer));
}

#[test]
fn a_stranger_to_the_link_is_refused_and_nobody_waits_for_ever() {
    let mut world = World::new();
    let first = world.arrive();
    world.settle();
    let other = world.invitation.replaced([9; 32].into());
    let stranger = world.browser_with(&other);
    world.enter(stranger);
    world.settle();
    assert_eq!(world.clients[stranger].failed, Some(Failure::Refused));
    assert_eq!(world.clients[first].secured, None);
    assert_eq!(world.clients[first].room.epoch(), Some(0), "nobody was added");
    world.disconnect(stranger);

    // The admitting member never answers.
    let mut world = World::new();
    let _silent = world.arrive();
    world.settle();
    let waiting = world.arrive();
    world.tell(waiting);
    world.clients[waiting].asked.clear();
    world.clients[waiting].room.tick(ADMISSION_TIMEOUT_MS - 1);
    world.collect(waiting);
    assert_eq!(world.clients[waiting].failed, None);
    world.clients[waiting].room.tick(ADMISSION_TIMEOUT_MS);
    world.collect(waiting);
    assert_eq!(world.clients[waiting].failed, Some(Failure::NoAnswer));
}

#[test]
fn keys_are_renewed_by_one_side_after_a_while_and_the_call_goes_on() {
    let (mut world, first, second) = World::two();
    let epoch = world.clients[first].room.epoch().unwrap();
    world.pass(REKEY_AFTER_MS - 1);
    assert_eq!(world.clients[first].room.epoch(), Some(epoch));
    // Both renewals are due: the service takes one and the other waits.
    world.pass(1);
    assert_eq!(world.clients[first].room.epoch(), Some(epoch + 1));
    assert_eq!(world.clients[second].room.epoch(), Some(epoch + 1));
    world.connected(first, second);
    assert!(!world.service.gated);
    // Not during a negotiation.
    world.now += REKEY_AFTER_MS - 10_000;
    world.passes(first, second, offer());
    world.pass(10_000);
    assert_eq!(world.clients[first].room.epoch(), Some(epoch + 1), "too soon after talking");
    world.pass(20_000);
    assert_eq!(world.clients[first].room.epoch(), Some(epoch + 2));
}

/// A signal produced while a commit is pending is sealed after the answer.
#[test]
fn what_is_said_while_a_commit_is_under_way_waits_for_it() {
    let (mut world, first, second) = World::two();
    world.now += REKEY_AFTER_MS;
    world.clients[first].room.tick(world.now);
    world.collect(first);
    let to = world.number(second);
    world.clients[first].room.signal(world.now, to, Negotiation::new(7), address());
    world.collect(first);
    assert_eq!(world.clients[first].asked.len(), 1, "only the commit");
    world.settle();
    assert_eq!(world.clients[second].heard.len(), 1);
}

/// Replayed or misused bytes from the server have no effect.
#[test]
fn what_the_server_repeats_or_misdirects_changes_nothing() {
    let mut world = World::new();
    let first = world.arrive();
    world.settle();
    let second = world.arrive();
    let mut carried = Vec::new();
    let mut commits = Vec::new();
    for _ in 0..200 {
        for client in [first, second] {
            for asked in &world.clients[client].asked {
                match asked {
                    Asked::Send(to, data) => carried.push((client, *to, data.clone())),
                    Asked::Commit { commit, .. } => commits.push(commit.clone()),
                    _ => {}
                }
            }
        }
        if !world.step(0) {
            break;
        }
    }
    world.connected(first, second);
    let epoch = world.clients[first].room.epoch();
    carried.dedup();
    assert!(carried.len() >= 4 && !commits.is_empty());
    for (client, _, data) in &carried {
        let other = if *client == first { second } else { first };
        let from = world.number(*client);
        world.clients[other].room.received(world.now, from, data);
        world.collect(other);
        // Relabelled with another sender, and sent back to its own.
        let own = world.number(*client);
        world.clients[*client].room.received(world.now, own, data);
        world.collect(*client);
        // Delivered as a commit of the service.
        world.clients[other].room.commit_heard(world.now, epoch.unwrap(), &data[2..]);
        world.collect(other);
    }
    for commit in &commits {
        for client in [first, second] {
            world.clients[client].room.commit_heard(world.now, epoch.unwrap(), commit);
            world.collect(client);
            let from = world.number(if client == first { second } else { first });
            let as_said = [&[1, 6][..], commit].concat();
            world.clients[client].room.received(world.now, from, &as_said);
            world.collect(client);
        }
    }
    // Repeated requests and challenges change nothing settled.
    for client in [first, second] {
        assert_eq!(world.clients[client].failed, None);
        assert_eq!(world.clients[client].heard, []);
        world.clients[client].asked.clear();
    }
    assert_eq!(
        (world.clients[first].room.epoch(), world.clients[second].room.epoch()),
        (epoch, epoch)
    );
    world.connected(first, second);
}

#[test]
fn a_commit_of_a_member_that_the_group_cannot_apply_ends_the_stay_without_keys() {
    let (mut world, first, second) = World::two();
    let epoch = world.clients[second].room.epoch().unwrap();
    world.clients[second].room.commit_heard(world.now, epoch + 1, &[0, 1, 2, 3]);
    world.collect(second);
    assert_eq!(world.clients[second].failed, Some(Failure::Broken));
    assert!(world.clients[second].room.media().is_none());
    // A missed commit means out of step.
    world.clients[first].room.commit_heard(world.now, epoch + 2, &[]);
    world.collect(first);
    assert_eq!(world.clients[first].failed, Some(Failure::OutOfStep));
}

/// After a Welcome that does not open, the newcomer asks again only at the next interval, so a
/// server cannot make both sides commit continuously.
#[test]
fn a_spoilt_welcome_is_asked_for_anew_only_after_a_while() {
    let mut world = World::new();
    let first = world.arrive();
    world.settle();
    let second = world.arrive();
    while world.service.welcomes.is_empty() {
        assert!(world.step(0));
    }
    for welcome in world.service.welcomes.values_mut() {
        welcome[40] ^= 1;
    }
    world.settle();
    assert_eq!(world.clients[second].secured, None);
    assert_eq!(world.clients[first].room.epoch(), Some(1), "one commit, and then it rests");
    world.pass(ASK_EVERY_MS - 1);
    assert_eq!(world.clients[first].room.epoch(), Some(1));
    world.pass(1);
    world.connected(first, second);
}

/// A third cannot take a place in a call of two while both are connected.
#[test]
fn nobody_displaces_a_member_who_is_still_there() {
    let (mut world, first, second) = World::two();
    let epoch = world.clients[first].room.epoch();
    let third = world.arrive();
    world.settle();
    // Even with a valid answer to a challenge.
    let (from, now) = (world.number(third), world.now);
    world.clients[first].room.received(now, from, &[1, 1]);
    world.collect(first);
    world.settle();
    for _ in 0..3 {
        world.pass(2_000);
    }
    assert_eq!(world.clients[first].room.epoch(), epoch);
    assert_eq!(world.clients[third].secured, None);
    world.connected(first, second);
    // After the second leaves, the third is admitted.
    world.disconnect(second);
    world.settle();
    world.pass(2_000);
    world.connected(first, third);
}

/// Whether the client has a commit to submit.
fn commits(client: &Client) -> usize {
    client.asked.iter().filter(|asked| matches!(asked, Asked::Commit { .. })).count()
}

/// The request a member sends to be admitted.
const ASKING: [u8; 2] = [1, 1];

#[test]
fn the_machine_says_when_it_needs_the_clock() {
    let mut world = World::new();
    let first = world.arrive();
    world.tell(first);
    assert_eq!(world.clients[first].room.deadline(), None);
    world.settle();
    assert_eq!(world.clients[first].room.deadline(), None, "alone: nothing is due");
    let second = world.arrive();
    world.tell(second);
    assert_eq!(world.clients[second].room.deadline(), Some(ASK_EVERY_MS), "to ask again");
    let welcome = Passed::Welcome([1; 16]).encode();
    let from = world.number(first);
    world.clients[second].room.received(0, from, &welcome);
    assert_eq!(world.clients[second].room.deadline(), Some(ADMISSION_TIMEOUT_MS), "fetching");

    let (mut world, first, second) = World::two();
    assert_eq!(world.clients[first].room.deadline(), Some(REKEY_AFTER_MS));
    assert_eq!(world.clients[second].room.deadline(), Some(REKEY_AFTER_MS), "its own, as old");
    world.now = 100_000;
    world.passes(first, second, offer());
    world.clients[first].room.rekey_after(1_000);
    let quiet = 100_000 + QUIET_BEFORE_REKEY_MS;
    assert_eq!(world.clients[first].room.deadline(), Some(quiet));
    let printed = format!("{:?}", world.clients[first].room);
    assert!(printed.starts_with("Room") && printed.contains("epoch"), "{printed}");
    assert!(!printed.contains('['), "no bytes of any key: {printed}");
}

/// Each member renews its own key, so a leaked leaf key stops working once its owner commits (RFC
/// 9420, section 16.6).
#[test]
fn each_member_renews_its_own_keys_and_none_renews_them_in_a_storm() {
    let (mut world, first, second) = World::two();
    let before = world.taken.clone();
    let made = |world: &World, client: usize| {
        world.taken.get(&client).copied().unwrap_or(0) - before.get(&client).copied().unwrap_or(0)
    };
    // Both renewals are due: one wins and the loser retries alone.
    world.pass(REKEY_AFTER_MS);
    world.pass(QUIET_BEFORE_REKEY_MS);
    assert!(made(&world, first) >= 1, "the first renews its key");
    assert!(made(&world, second) >= 1, "the second renews its key too");
    // Each renews once more after another period.
    world.pass(REKEY_AFTER_MS);
    world.pass(QUIET_BEFORE_REKEY_MS);
    for client in [first, second] {
        assert!((2..=3).contains(&made(&world, client)), "{}", made(&world, client));
    }
    world.connected(first, second);
}

/// The service takes as key holders only those that showed the key: the committer at once, the
/// other once it has the commit.
#[test]
fn whoever_is_let_in_or_hears_a_commit_shows_the_service_that_it_holds_the_key() {
    let (mut world, first, second) = World::two();
    let (a, b) = (world.number(first), world.number(second));
    assert_eq!(world.service.holders, BTreeSet::from([a, b]), "let in: shown at once");

    world.now = REKEY_AFTER_MS;
    world.clients[first].room.tick(world.now);
    world.collect(first);
    world.serve(first);
    assert_eq!(world.service.holders, BTreeSet::from([a]), "a new epoch: its author");
    world.settle();
    assert_eq!(world.service.holders, BTreeSet::from([a, b]), "and the other, hearing it");
}

/// A member told it is behind before receiving the winning commit waits for it instead of retrying.
#[test]
fn who_loses_a_race_for_new_keys_waits_for_the_winner_before_it_tries_again() {
    let (mut world, first, second) = World::two();
    world.now = REKEY_AFTER_MS;
    for client in [first, second] {
        world.clients[client].room.tick(world.now);
        world.collect(client);
    }
    world.serve(first);
    world.serve(second);
    // The loser's answer arrives before the winning commit.
    world.clients[second].news.swap(0, 1);
    world.tell(second);
    assert_eq!(
        world.clients[second].room.deadline(),
        Some(world.now + QUIET_BEFORE_REKEY_MS),
        "not at once"
    );
    world.settle();
    assert_eq!(world.clients[second].room.epoch(), Some(2), "it has the winner's commit");
    assert_eq!(world.clients[first].failed, None);
    assert_eq!(world.clients[second].failed, None);
    world.connected(first, second);
}

#[test]
fn renewal_waits_for_a_call_and_a_room_of_ours_and_each_makes_its_own() {
    // A lone member renews nothing.
    let mut world = World::new();
    let first = world.arrive();
    world.settle();
    world.now = REKEY_AFTER_MS;
    world.clients[first].room.tick(world.now);
    world.collect(first);
    assert_eq!(commits(&world.clients[first]), 0);

    let (mut world, first, second) = World::two();
    world.now = REKEY_AFTER_MS;
    for client in [second, first, first] {
        world.clients[client].room.tick(world.now);
        world.collect(client);
    }
    assert_eq!(commits(&world.clients[second]), 1, "each makes its own");
    assert_eq!(commits(&world.clients[first]), 1, "one at a time");

    // With a period as short as asked.
    let (mut world, first, _) = World::two();
    world.clients[first].room.rekey_after(60_000);
    world.pass(60_000);
    assert_eq!(world.clients[first].room.epoch(), Some(2));
}

#[test]
fn nobody_is_let_in_before_the_room_is_ours_nor_while_a_commit_is_out() {
    let mut world = World::new();
    let first = world.arrive();
    world.tell(first);
    let guest = MemberId::new(77);
    world.clients[first].room.peer_joined(guest);
    world.clients[first].room.received(0, guest, &ASKING);
    world.collect(first);
    assert_eq!(world.clients[first].asked.len(), 1, "only the claim: no challenge yet");

    let mut world = World::new();
    let first = world.arrive();
    world.settle();
    let _second = world.arrive();
    while commits(&world.clients[first]) == 0 {
        assert!(world.step(0));
    }
    let before = world.clients[first].asked.len();
    world.clients[first].room.peer_joined(guest);
    world.clients[first].room.received(0, guest, &ASKING);
    world.collect(first);
    assert_eq!(world.clients[first].asked.len(), before);
}

#[test]
fn somebody_elses_leaving_changes_nothing_we_wait_for() {
    let stranger = MemberId::new(99);
    // While waiting for admission the deadline stands.
    let mut world = World::new();
    let _first = world.arrive();
    world.settle();
    let second = world.arrive();
    world.tell(second);
    world.clients[second].asked.clear();
    world.clients[second].room.peer_left(ADMISSION_TIMEOUT_MS - 1, stranger);
    world.clients[second].room.tick(ADMISSION_TIMEOUT_MS);
    world.collect(second);
    assert_eq!(world.clients[second].failed, Some(Failure::NoAnswer));
    assert_eq!(world.clients[second].room.epoch(), None, "it founded nothing");

    // A Welcome is on its way.
    let mut world = World::new();
    let first = world.arrive();
    world.settle();
    let second = world.arrive();
    while !world.clients[first].http.iter().any(|a| matches!(a, Asked::LeaveWelcome { .. })) {
        assert!(world.step(0));
    }
    world.clients[first].room.peer_left(0, stranger);
    world.settle();
    world.connected(first, second);

    // A removal waits for the pending commit.
    world.now = REKEY_AFTER_MS;
    world.clients[first].room.tick(world.now);
    let who = world.number(second);
    world.clients[first].room.exclude(world.now, who);
    world.clients[first].room.peer_left(world.now, stranger);
    world.collect(first);
    assert_eq!(commits(&world.clients[first]), 1, "the second waits for the first");
    world.settle();
    assert_eq!(world.clients[second].failed, Some(Failure::Excluded));
}

#[test]
fn of_those_left_without_a_member_the_lowest_goes_first() {
    let mut world = World::new();
    let first = world.arrive();
    world.settle();
    let second = world.arrive();
    let third = world.arrive();
    world.tell(second);
    world.tell(third);
    world.clients[second].asked.clear();
    world.clients[third].asked.clear();
    world.disconnect(first);
    world.settle();
    for _ in 0..3 {
        world.pass(2_000);
    }
    assert_eq!(world.clients[third].failed, None);
    world.connected(second, third);
}

#[test]
fn an_exclusion_that_loses_the_race_is_made_again() {
    let (mut world, first, second) = World::two();
    world.now = REKEY_AFTER_MS;
    world.clients[first].room.tick(world.now);
    world.collect(first);
    let who = world.number(first);
    world.clients[second].room.exclude(world.now, who);
    world.collect(second);
    world.serve(first);
    world.serve(second);
    // The refusal arrives before the winning commit.
    assert!(matches!(
        world.clients[second].news.make_contiguous(),
        [News::Heard(..), News::Commit(Answer::Behind)]
    ));
    world.clients[second].news.swap(0, 1);
    world.tell(second);
    world.clients[second].room.signal(world.now, who, Negotiation::new(7), address());
    world.collect(second);
    world.settle();
    assert_eq!(world.clients[second].failed, None);
    assert_eq!(world.clients[first].failed, Some(Failure::Excluded));
    assert!(world.service.gated);
}

#[test]
fn a_welcome_the_service_refused_is_not_announced() {
    let mut world = World::new();
    let first = world.arrive();
    world.settle();
    let _second = world.arrive();
    while !world.clients[first].http.iter().any(|a| matches!(a, Asked::LeaveWelcome { .. })) {
        assert!(world.step(0));
    }
    world.clients[first].asked.clear();
    world.clients[first].news.clear();
    world.clients[first].room.welcome_left(world.now, false);
    world.collect(first);
    assert!(world.clients[first].asked.is_empty(), "{:?}", world.clients[first].asked);
}

#[test]
fn signals_go_only_to_a_secured_peer_and_only_so_many_wait() {
    // Nothing is sealed for a member not yet heard from.
    let mut world = World::new();
    let first = world.arrive();
    world.settle();
    let second = world.arrive();
    while !world.clients[first].http.iter().any(|a| matches!(a, Asked::LeaveWelcome { .. })) {
        assert!(world.step(0));
    }
    let to = world.number(second);
    let before = world.clients[first].asked.len();
    world.clients[first].room.signal(0, to, Negotiation::new(7), offer());
    world.collect(first);
    assert_eq!(world.clients[first].asked.len(), before);
    world.settle();
    world.clients[first].room.signal(0, MemberId::new(99), Negotiation::new(7), offer());
    world.collect(first);
    assert!(world.clients[first].asked.is_empty(), "not our peer");

    // Only a bounded number of messages waits for a pending commit.
    world.now = REKEY_AFTER_MS;
    world.clients[first].room.tick(world.now);
    for _ in 0..70 {
        world.clients[first].room.signal(world.now, to, Negotiation::new(7), address());
    }
    world.collect(first);
    world.settle();
    assert_eq!(world.clients[second].heard.len(), 64);
}

/// If the service loses the room while a commit is pending, the commit is dropped, the room claimed
/// again and the group goes on.
#[test]
fn a_room_the_service_forgot_is_claimed_again_and_goes_on() {
    let (mut world, first, second) = World::two();
    // Only the first is due.
    world.clients[second].room.rekey_after(REKEY_AFTER_MS * 100);
    world.service.key = None;
    world.pass(REKEY_AFTER_MS);
    assert_eq!(world.clients[first].failed, None);
    assert_eq!(world.service.epoch, 1, "claimed anew, at the epoch of the group");
    world.pass(REKEY_AFTER_MS);
    assert_eq!(world.clients[first].failed, None);
    assert_eq!(world.clients[first].room.epoch(), Some(2));
    world.connected(first, second);
}

/// After losing the server with a commit pending and no one left, the commit is forgotten and the
/// next newcomer admitted.
#[test]
fn a_connection_lost_while_a_commit_was_out_is_made_good() {
    let (mut world, first, second) = World::two();
    world.now = REKEY_AFTER_MS;
    world.clients[first].room.tick(world.now);
    world.collect(first);
    assert_eq!(commits(&world.clients[first]), 1);
    world.disconnect(first);
    world.disconnect(second);
    world.enter(first);
    world.settle();
    let guest = world.arrive();
    world.settle();
    world.connected(first, guest);
}

#[test]
fn a_room_held_by_others_is_not_taken_over() {
    let mut world = World::new();
    world.service.key = Some([7; 32]);
    world.service.holders.insert(MemberId::new(99));
    let alone = world.arrive();
    world.settle();
    assert_eq!(world.clients[alone].failed, Some(Failure::Taken));
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 48, max_shrink_iters: 64, ..ProptestConfig::default() })]

    /// Whatever the order of joins, reloads, server losses and server work, two remaining members
    /// end up secured to each other.
    #[test]
    fn whatever_the_order_two_who_stay_end_up_together(
        moves in proptest::collection::vec((0u8..8, 0usize..64), 0..40),
    ) {
        let mut world = World::new();
        let a = world.arrive();
        let b = world.arrive();
        let mut browsers = [a, b];
        for (what, choice) in moves {
            match what {
                // Reload: same seat, empty memory.
                0 => {
                    let seat = choice % 2;
                    if world.clients[browsers[seat]].number.is_some() {
                        world.disconnect(browsers[seat]);
                    }
                    browsers[seat] = world.arrive();
                }
                // The server is lost and found.
                1 => {
                    let seat = choice % 2;
                    if world.clients[browsers[seat]].number.is_some() {
                        world.disconnect(browsers[seat]);
                    }
                    world.enter(browsers[seat]);
                }
                _ => {
                    world.step(choice);
                }
            }
        }
        // Quiet period: finish all work, let time pass, reload those that gave up.
        world.settle();
        for _ in 0..3 {
            world.pass(2_000);
        }
        for seat in 0..2 {
            if world.clients[browsers[seat]].failed.is_some() {
                world.disconnect(browsers[seat]);
                world.settle();
                browsers[seat] = world.arrive();
                world.settle();
            }
        }
        for _ in 0..3 {
            world.pass(2_000);
        }
        let [x, y] = browsers;
        prop_assert_eq!(world.clients[x].failed, None);
        prop_assert_eq!(world.clients[y].failed, None);
        let offers = world.clients[x].secured.map(|(_, offer)| offer);
        match offers {
            Some(true) => world.connected(x, y),
            Some(false) => world.connected(y, x),
            None => prop_assert!(false, "not connected"),
        }
    }
}

//
// ------------------------------------------------------------------------------------------ groups
// A call through a relay holds up to eight.

impl World {
    /// `n` browsers join in turn.
    fn gather(n: usize) -> (Self, Vec<usize>) {
        let mut world = Self::group();
        let mut members = Vec::new();
        for _ in 0..n {
            members.push(world.arrive());
            world.settle();
        }
        (world, members)
    }

    /// Asserts that every member holds the keys, hears the others and knows them.
    fn all_hear_each_other(&mut self, members: &[usize]) {
        for &listener in members {
            let others: BTreeSet<MemberId> =
                members.iter().filter(|m| **m != listener).map(|m| self.number(*m)).collect();
            assert_eq!(self.clients[listener].holders, others, "holders of {listener}");
            for &speaker in members.iter().filter(|m| **m != listener) {
                self.hears(listener, speaker);
            }
        }
    }
}

#[test]
fn a_group_of_eight_comes_together_and_each_hears_each_of_the_others() {
    let (mut world, members) = World::gather(MAX_IN_A_GROUP);
    world.all_hear_each_other(&members);
    // Each roster lists all eight by leaf, with the others secured.
    for &member in &members {
        let roster = &world.clients[member].roster;
        assert_eq!(roster.len(), MAX_IN_A_GROUP);
        assert_eq!(roster.iter().filter(|seat| seat.own).count(), 1);
        assert!(roster.iter().all(|seat| seat.secured), "{roster:?}");
    }
}

#[test]
fn a_ninth_is_not_let_in_and_gives_up_in_the_end() {
    let (mut world, members) = World::gather(MAX_IN_A_GROUP);
    let epoch = world.clients[members[0]].room.epoch().unwrap();
    let ninth = world.arrive();
    for _ in 0..(ADMISSION_TIMEOUT_MS / ASK_EVERY_MS + 2) {
        world.pass(ASK_EVERY_MS);
    }
    assert_eq!(world.clients[ninth].failed, Some(Failure::NoAnswer));
    // No commit was made for a ninth.
    for &member in &members {
        assert_eq!(world.clients[member].room.epoch(), Some(epoch), "{member}");
    }
    world.all_hear_each_other(&members);
}

#[test]
fn who_leaves_is_cleared_away_by_the_lowest_of_those_who_stay_and_cannot_read_on() {
    let (mut world, members) = World::gather(4);
    let epoch = world.clients[members[1]].room.epoch().unwrap();
    let tried_before: Vec<u32> =
        members.iter().map(|m| world.tried.get(m).copied().unwrap_or(0)).collect();
    let taken_before: Vec<u32> =
        members.iter().map(|m| world.taken.get(m).copied().unwrap_or(0)).collect();
    // The lowest leaves; the next lowest alone removes its leaf.
    world.disconnect(members[0]);
    world.settle();
    let left = members[1..].to_vec();
    let tried = |at: usize| world.tried.get(&members[at]).copied().unwrap_or(0) - tried_before[at];
    let taken = |at: usize| world.taken.get(&members[at]).copied().unwrap_or(0) - taken_before[at];
    assert_eq!(taken(1), 1, "the lowest of those who stay cleared the leaver away");
    assert_eq!((tried(1), tried(2), tried(3)), (1, 0, 0), "and nobody else even tried to");
    for &stay in &left {
        assert_eq!(
            world.clients[stay].room.epoch(),
            Some(epoch + 1),
            "one commit for the clearing"
        );
    }
    world.all_hear_each_other(&left);
    // The departed member cannot open later frames.
    let mut frame = vec![0u8; 6 + MAX_SEAL_OVERHEAD];
    frame[0] = 0xf8;
    let length = world.clients[members[1]]
        .room
        .media()
        .unwrap()
        .seal_media(MediaKind::Opus, &mut frame, 6)
        .unwrap();
    let keys = world.clients[members[0]].room.media().unwrap();
    assert!(keys.open_media(world.now, MediaKind::Opus, &mut frame[..length]).is_err());
}

#[test]
fn a_newcomer_takes_the_place_of_one_who_left_in_the_same_commit_as_the_clearing() {
    let (mut world, members) = World::gather(MAX_IN_A_GROUP);
    // After one of eight leaves, a ninth is admitted at once.
    world.disconnect(members[3]);
    let newcomer = world.arrive();
    world.settle();
    let mut now_in: Vec<usize> = members.iter().copied().filter(|m| *m != members[3]).collect();
    now_in.push(newcomer);
    assert_eq!(world.clients[newcomer].failed, None);
    world.all_hear_each_other(&now_in);
    for &member in &now_in {
        assert_eq!(world.clients[member].roster.len(), MAX_IN_A_GROUP, "{member}");
    }
}

#[test]
fn the_last_of_a_group_that_stays_clears_the_rest_away_and_a_newcomer_starts_from_it() {
    let (mut world, members) = World::gather(3);
    world.disconnect(members[0]);
    world.disconnect(members[1]);
    world.settle();
    // The third alone holds a group of its own.
    assert!(world.clients[members[2]].room.epoch().is_some());
    let again = world.arrive();
    world.settle();
    world.all_hear_each_other(&[members[2], again]);
}

#[test]
fn the_exclusion_of_one_member_of_a_group_leaves_the_others_secured() {
    let mut world = World::group();
    let a = world.arrive();
    world.settle();
    let b = world.arrive();
    world.settle();
    let c = world.arrive();
    world.settle();
    let (number_c, now) = (world.number(c), world.now);
    // `a` was first, so it may remove anyone.
    world.clients[a].room.exclude(now, number_c);
    world.collect(a);
    world.settle();
    assert_eq!(world.clients[c].failed, Some(Failure::Excluded));
    world.all_hear_each_other(&[a, b]);
    // The service removes it on a request of the new epoch.
    assert_eq!(world.service.put_out, [number_c]);
    assert!(!world.present.contains_key(&number_c));
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 32, max_shrink_iters: 64, ..ProptestConfig::default() })]

    /// Whatever the order of events for four browsers, the remaining members end up holding each
    /// other's keys.
    #[test]
    fn whatever_the_order_those_who_stay_in_a_group_end_up_together(
        moves in proptest::collection::vec((0u8..8, 0usize..64), 0..48),
    ) {
        let mut world = World::group();
        let mut browsers: Vec<usize> = (0..4).map(|_| world.arrive()).collect();
        for (what, choice) in moves {
            match what {
                0 => {
                    let seat = choice % 4;
                    if world.clients[browsers[seat]].number.is_some() {
                        world.disconnect(browsers[seat]);
                    }
                    browsers[seat] = world.arrive();
                }
                1 => {
                    let seat = choice % 4;
                    if world.clients[browsers[seat]].number.is_some() {
                        world.disconnect(browsers[seat]);
                    }
                    world.enter(browsers[seat]);
                }
                _ => {
                    world.step(choice);
                }
            }
        }
        world.settle();
        for _ in 0..4 {
            world.pass(2_000);
        }
        for seat in 0..4 {
            if world.clients[browsers[seat]].failed.is_some() {
                world.disconnect(browsers[seat]);
                world.settle();
                browsers[seat] = world.arrive();
                world.settle();
            }
        }
        for _ in 0..4 {
            world.pass(2_000);
        }
        for &browser in &browsers {
            prop_assert_eq!(world.clients[browser].failed, None);
        }
        world.all_hear_each_other(&browsers);
    }
}

#[test]
fn the_keys_of_a_group_are_renewed_member_by_member_and_everybody_goes_on_hearing() {
    let (mut world, members) = World::gather(4);
    let epoch = world.clients[members[0]].room.epoch().unwrap();
    // Each member renews once per quiet period; the service settles the races and no one drops out.
    for _ in 0..(REKEY_AFTER_MS / 30_000 + 4) {
        world.pass(30_000);
    }
    let after = world.clients[members[0]].room.epoch().unwrap();
    assert!(after >= epoch + 4, "every one of the four renewed its key: {epoch} -> {after}");
    for &member in &members {
        assert_eq!(world.clients[member].failed, None, "{member}");
        assert_eq!(world.clients[member].room.epoch(), Some(after));
    }
    world.all_hear_each_other(&members);
}

#[test]
fn in_a_closed_room_of_a_group_only_the_organizer_lets_in_and_puts_out() {
    let mut world = World { grouped: true, ..closed_world() };
    let host = world.tab(ORGANIZER, "ann");
    world.settle();
    let mut guests: Vec<usize> = Vec::new();
    for (seed, name) in [(2u8, "bob"), (3, "cid"), (4, "dan")] {
        let guest = world.tab(seed, name);
        world.settle();
        // A guest does not answer one who waits: the organizer is asked.
        for &other in &guests {
            assert!(world.clients[other].knocks.is_empty(), "a guest was asked about a newcomer");
        }
        approve(&mut world, host, guest);
        guests.push(guest);
    }
    let mut everybody = vec![host];
    everybody.extend(&guests);
    world.all_hear_each_other(&everybody);
    // Only the organizer can remove anyone.
    let (number, now) = (world.number(guests[1]), world.now);
    world.clients[guests[0]].room.exclude(now, number);
    world.collect(guests[0]);
    world.settle();
    assert_eq!(world.clients[guests[1]].failed, None, "a guest put somebody out");
    world.clients[host].room.exclude(now, number);
    world.collect(host);
    world.settle();
    assert_eq!(world.clients[guests[1]].failed, Some(Failure::Excluded));
    world.all_hear_each_other(&[host, guests[0], guests[2]]);
}

#[test]
fn in_a_closed_room_of_a_group_only_the_organizer_clears_away_one_who_left() {
    // Guests may arrive before the organizer and get lower numbers.
    let mut world = World { grouped: true, ..closed_world() };
    let guests: Vec<usize> = [(2u8, "bob"), (3, "cid"), (4, "dan")]
        .into_iter()
        .map(|(seed, name)| {
            let guest = world.tab(seed, name);
            world.settle();
            guest
        })
        .collect();
    let host = world.tab(ORGANIZER, "ann");
    world.settle();
    for &guest in &guests {
        approve(&mut world, host, guest);
    }
    world.pass(BEACON_MS + 1);
    let epoch = world.clients[host].room.epoch().unwrap();
    let tried_before: Vec<u32> =
        guests.iter().map(|g| world.tried.get(g).copied().unwrap_or(0)).collect();
    world.disconnect(guests[2]);
    world.settle();
    world.pass(BEACON_MS + 1);
    for (at, &guest) in guests.iter().take(2).enumerate() {
        assert_eq!(world.clients[guest].failed, None, "guest {at}");
        let tried = world.tried.get(&guest).copied().unwrap_or(0) - tried_before[at];
        assert_eq!(tried, 0, "a guest of a closed room tried to change the group");
    }
    assert_eq!(
        world.clients[host].room.epoch(),
        Some(epoch + 1),
        "the organizer cleared the one who left"
    );
    world.all_hear_each_other(&[host, guests[0], guests[1]]);
}

#[test]
fn after_an_exclusion_a_group_asks_and_one_it_lets_in_knows_everybody() {
    let mut world = World::group();
    let members: Vec<usize> = (0..3)
        .map(|_| {
            let one = world.arrive();
            world.settle();
            one
        })
        .collect();
    let (number, now) = (world.number(members[2]), world.now);
    world.clients[members[0]].room.exclude(now, number);
    world.collect(members[0]);
    world.settle();
    assert!(world.service.gated, "an open room asks after an exclusion");
    // A knocker admitted by a member learns the others and they learn it, so that departed leaves
    // can be removed.
    let stranger = world.arrive();
    world.settle();
    let asked =
        members[..2].iter().copied().find(|m| !world.clients[*m].knocks.is_empty()).unwrap();
    approve(&mut world, asked, stranger);
    world.pass(BEACON_MS + 1);
    world.all_hear_each_other(&[members[0], members[1], stranger]);
    let epoch = world.clients[members[0]].room.epoch().unwrap();
    world.disconnect(members[1]);
    world.settle();
    assert_eq!(world.clients[members[0]].room.epoch(), Some(epoch + 1), "who left is cleared away");
    world.all_hear_each_other(&[members[0], stranger]);
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 64, max_shrink_iters: 64, ..ProptestConfig::default() })]

    /// Two members lose their connections and return at once as new members. All end up in one
    /// group at one epoch: a commit that reaches a newcomer before its Welcome is not lost.
    #[test]
    fn two_who_went_with_a_node_and_came_back_at_once_are_let_in_again(
        first in proptest::collection::vec(0usize..64, 0..60),
        then in proptest::collection::vec(0usize..64, 0..400),
    ) {
        let (mut world, members) = World::gather(4);
        world.disconnect(members[0]);
        world.disconnect(members[3]);
        // One returns, and the other while the first is being admitted.
        let one = world.arrive();
        for choice in first {
            world.step(choice);
        }
        let other = world.arrive();
        for choice in then {
            if !world.step(choice) {
                break;
            }
        }
        let back = [one, other];
        world.settle();
        for _ in 0..(ADMISSION_TIMEOUT_MS / ASK_EVERY_MS + 2) {
            world.pass(ASK_EVERY_MS);
        }
        let now_in = [members[1], members[2], back[0], back[1]];
        for &member in &now_in {
            prop_assert_eq!(world.clients[member].failed, None, "{}", member);
        }
        let epoch = world.clients[members[1]].room.epoch();
        for &member in &now_in {
            prop_assert_eq!(world.clients[member].room.epoch(), epoch, "{}", member);
        }
        prop_assert_eq!(epoch, Some(world.service.epoch));
        world.all_hear_each_other(&now_in);
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 64, max_shrink_iters: 64, ..ProptestConfig::default() })]

    /// The same with pages that keep their memory.
    #[test]
    fn two_pages_that_lost_the_server_at_once_come_back_into_the_group(
        first in proptest::collection::vec(0usize..64, 0..60),
        then in proptest::collection::vec(0usize..64, 0..400),
    ) {
        let (mut world, members) = World::gather(4);
        world.disconnect(members[0]);
        world.disconnect(members[3]);
        world.enter(members[0]);
        for choice in first {
            world.step(choice);
        }
        world.enter(members[3]);
        for choice in then {
            if !world.step(choice) {
                break;
            }
        }
        world.settle();
        for _ in 0..(ADMISSION_TIMEOUT_MS / ASK_EVERY_MS + 2) {
            world.pass(ASK_EVERY_MS);
        }
        for &member in &members {
            prop_assert_eq!(world.clients[member].failed, None, "{}", member);
        }
        let epoch = world.clients[members[1]].room.epoch();
        for &member in &members {
            prop_assert_eq!(world.clients[member].room.epoch(), epoch, "{}", member);
        }
        prop_assert_eq!(epoch, Some(world.service.epoch));
        world.all_hear_each_other(&members);
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 32, max_shrink_iters: 64, ..ProptestConfig::default() })]

    /// Four of six lose the server and return one by one while others are being admitted, with HTTP
    /// and socket overtaking each other. All six end up in one group.
    #[test]
    fn four_pages_that_lost_the_server_at_once_all_come_back(
        moves in proptest::collection::vec(proptest::collection::vec(0usize..64, 0..30), 4),
        then in proptest::collection::vec(0usize..64, 0..400),
    ) {
        let (mut world, members) = World::gather(6);
        let gone = [members[0], members[1], members[3], members[4]];
        for &page in &gone {
            world.disconnect(page);
        }
        for (page, choices) in gone.iter().zip(moves) {
            world.enter(*page);
            for choice in choices {
                world.step(choice);
            }
        }
        for choice in then {
            if !world.step(choice) {
                break;
            }
        }
        world.settle();
        for _ in 0..(ADMISSION_TIMEOUT_MS / ASK_EVERY_MS + 2) {
            world.pass(ASK_EVERY_MS);
        }
        for &member in &members {
            prop_assert_eq!(world.clients[member].failed, None, "{}", member);
        }
        let epoch = world.clients[members[2]].room.epoch();
        for &member in &members {
            prop_assert_eq!(world.clients[member].room.epoch(), epoch, "{}", member);
        }
        world.all_hear_each_other(&members);
    }
}

// ---- talk mode and the hand ----

/// Whether `needle` occurs in `hay`, fast enough for megabytes in a debug build.
fn contains(hay: &[u8], needle: &[u8]) -> bool {
    let first = needle[0];
    hay.iter()
        .enumerate()
        .any(|(at, byte)| *byte == first && hay.get(at..at + needle.len()) == Some(needle))
}

fn key_of(seed: u8) -> Vec<u8> {
    Member::from_seed(&[seed; 32], "").public_key().to_vec()
}

/// A closed room of a group: organizer ann and guests bob, cid and dan.
fn talk_room() -> (World, usize, Vec<usize>) {
    let mut world = World { grouped: true, ..closed_world() };
    let host = world.tab(ORGANIZER, "ann");
    world.settle();
    let mut guests = Vec::new();
    for (seed, name) in [(2u8, "bob"), (3, "cid"), (4, "dan")] {
        let guest = world.tab(seed, name);
        world.settle();
        approve(&mut world, host, guest);
        guests.push(guest);
    }
    let mut everybody = vec![host];
    everybody.extend(&guests);
    world.all_hear_each_other(&everybody);
    (world, host, guests)
}

impl World {
    /// Names at these leaves in `viewer`'s roster.
    fn names(&self, viewer: usize, leaves: &[u32]) -> Vec<String> {
        let mut names: Vec<String> = self.clients[viewer]
            .roster
            .iter()
            .filter(|seat| leaves.contains(&seat.leaf))
            .map(|seat| seat.name.clone())
            .collect();
        names.sort();
        names
    }

    fn give_word(&mut self, by: usize, speakers: Option<Vec<Vec<u8>>>) {
        let now = self.now;
        self.clients[by].room.give_word(now, speakers);
        self.collect(by);
        self.settle();
    }

    fn hand(&mut self, by: usize, up: bool) {
        let now = self.now;
        self.clients[by].room.raise_hand(now, up);
        self.collect(by);
        self.settle();
    }

    /// Speakers as told to `viewer`, by name; `None` for everyone.
    fn speakers(&self, viewer: usize) -> Option<Vec<String>> {
        self.clients[viewer].talk.as_ref().map(|leaves| self.names(viewer, leaves))
    }

    fn raised(&self, viewer: usize) -> Vec<String> {
        self.names(viewer, &self.clients[viewer].hands)
    }
}

#[test]
fn the_organizer_gives_the_word_and_everybody_is_told_who_speaks() {
    let (mut world, host, guests) = talk_room();
    for &member in std::iter::once(&host).chain(&guests) {
        assert_eq!(world.speakers(member), None, "everybody speaks at first");
    }
    world.give_word(host, Some(vec![key_of(2)]));
    for &member in std::iter::once(&host).chain(&guests) {
        assert_eq!(world.speakers(member), Some(vec!["ann".into(), "bob".into()]), "{member}");
    }
    assert!(!contains(&world.seen, &key_of(2)), "a key went to the server");
}

#[test]
fn a_guest_cannot_give_the_word() {
    let (mut world, host, guests) = talk_room();
    world.give_word(guests[0], Some(vec![key_of(3)]));
    for &member in std::iter::once(&host).chain(&guests) {
        assert_eq!(world.speakers(member), None, "{member}");
    }
    assert_eq!(world.clients[host].failed, None);
}

#[test]
fn a_hand_goes_up_only_in_talk_mode_and_everybody_sees_it() {
    let (mut world, host, guests) = talk_room();
    // No hands where everyone speaks.
    world.hand(guests[1], true);
    for &member in std::iter::once(&host).chain(&guests) {
        assert!(world.raised(member).is_empty(), "a hand in a room where all speak");
    }
    world.give_word(host, Some(vec![key_of(2)]));
    world.hand(guests[1], true);
    for &member in [host, guests[0], guests[2]].iter() {
        assert_eq!(world.raised(member), vec!["cid".to_string()], "{member}");
    }
    world.hand(guests[1], false);
    for &member in [host, guests[0], guests[2]].iter() {
        assert!(world.raised(member).is_empty(), "{member}");
    }
}

#[test]
fn the_hand_of_one_who_is_given_the_word_goes_down_and_so_do_all_when_talk_ends() {
    let (mut world, host, guests) = talk_room();
    world.give_word(host, Some(vec![]));
    world.hand(guests[0], true);
    world.hand(guests[1], true);
    assert_eq!(world.raised(host), vec!["bob".to_string(), "cid".to_string()]);
    world.give_word(host, Some(vec![key_of(3)]));
    for &member in std::iter::once(&host).chain(&guests) {
        assert_eq!(world.raised(member), vec!["bob".to_string()], "{member}: cid has the word");
        assert_eq!(world.speakers(member), Some(vec!["ann".into(), "cid".into()]));
    }
    world.give_word(host, None);
    for &member in std::iter::once(&host).chain(&guests) {
        assert_eq!(world.speakers(member), None);
        assert!(world.raised(member).is_empty(), "{member}");
    }
}

#[test]
fn a_member_who_comes_in_late_is_told_who_speaks_and_whose_hand_is_up() {
    let (mut world, host, guests) = talk_room();
    world.give_word(host, Some(vec![key_of(2)]));
    world.hand(guests[1], true);
    let erin = world.tab(5, "erin");
    world.settle();
    approve(&mut world, host, erin);
    world.settle();
    assert_eq!(world.speakers(erin), Some(vec!["ann".into(), "bob".into()]));
    assert_eq!(world.raised(erin), vec!["cid".to_string()], "she learns of the hand");
}

#[test]
fn the_hand_of_one_who_leaves_goes_down() {
    let (mut world, host, guests) = talk_room();
    world.give_word(host, Some(vec![]));
    world.hand(guests[1], true);
    assert_eq!(world.raised(host), vec!["cid".to_string()]);
    world.disconnect(guests[1]);
    world.settle();
    assert!(world.raised(host).is_empty());
}

#[test]
fn what_a_member_says_of_its_hand_is_not_taken_from_another_or_from_a_speaker() {
    let (mut world, host, guests) = talk_room();
    world.give_word(host, Some(vec![key_of(2)]));
    // A speaker cannot raise a hand.
    world.hand(guests[0], true);
    for &member in std::iter::once(&host).chain(&guests) {
        assert!(world.raised(member).is_empty(), "{member}");
    }
}

#[test]
fn the_word_is_given_again_when_another_commit_won_the_race() {
    let (mut world, host, guests) = talk_room();
    world.now += REKEY_AFTER_MS;
    let now = world.now;
    world.clients[guests[0]].room.tick(now);
    world.collect(guests[0]);
    world.clients[host].room.give_word(now, Some(vec![key_of(2)]));
    world.collect(host);
    // The guest's commit wins; the organizer repeats its word.
    world.serve(guests[0]);
    world.serve(host);
    world.settle();
    for &member in std::iter::once(&host).chain(&guests) {
        assert_eq!(world.speakers(member), Some(vec!["ann".into(), "bob".into()]), "{member}");
        assert_eq!(world.clients[member].failed, None);
    }
}

#[test]
fn the_word_is_given_again_also_when_the_answer_comes_before_the_winners_commit() {
    let (mut world, host, guests) = talk_room();
    world.now += REKEY_AFTER_MS;
    let now = world.now;
    world.clients[guests[0]].room.tick(now);
    world.collect(guests[0]);
    world.clients[host].room.give_word(now, Some(vec![key_of(2)]));
    world.collect(host);
    world.serve(guests[0]);
    world.serve(host);
    // The organizer's answer arrives before the winning commit.
    world.clients[host].news.swap(0, 1);
    world.settle();
    for &member in std::iter::once(&host).chain(&guests) {
        assert_eq!(world.speakers(member), Some(vec!["ann".into(), "bob".into()]), "{member}");
        assert_eq!(world.clients[member].failed, None);
    }
}

#[test]
fn a_hand_is_not_even_sent_where_everybody_speaks() {
    let (mut world, _host, guests) = talk_room();
    let now = world.now;
    world.clients[guests[1]].room.raise_hand(now, true);
    world.collect(guests[1]);
    assert!(world.clients[guests[1]].asked.is_empty(), "something was sent");
}

#[test]
fn one_who_leaves_and_comes_back_does_not_come_back_with_its_hand_up() {
    let (mut world, host, guests) = talk_room();
    world.give_word(host, Some(vec![]));
    world.hand(guests[1], true);
    world.disconnect(guests[1]);
    world.settle();
    assert!(world.raised(host).is_empty());
    let cid = world.tab(3, "cid");
    world.settle();
    approve(&mut world, host, cid);
    world.settle();
    assert!(world.raised(host).is_empty(), "its hand was up when it left, not when it came back");
    assert!(world.raised(cid).is_empty());
}

/// A hand sealed in an old epoch is lost and repaired by the periodic beacon.
#[test]
fn a_hand_that_crossed_a_new_epoch_on_the_way_is_shown_after_the_next_beacon() {
    let (mut world, host, guests) = talk_room();
    world.give_word(host, Some(vec![]));
    let now = world.now;
    world.clients[guests[1]].room.raise_hand(now, true);
    world.collect(guests[1]);
    // The organizer's commit merges before the hand arrives.
    world.clients[host].room.give_word(now, Some(vec![key_of(2)]));
    world.collect(host);
    world.serve(host);
    world.tell(host);
    world.serve(guests[1]);
    world.settle();
    assert!(
        world.raised(host).is_empty(),
        "the hand of the old epoch was not lost, nothing to repair"
    );
    world.pass(BEACON_MS);
    world.settle();
    eprintln!(
        "DBG {:?}",
        (0..4).map(|m| (m, world.raised(m), world.speakers(m))).collect::<Vec<_>>()
    );
    assert_eq!(world.raised(host), vec!["cid".to_string()], "the beacon did not repeat the hand");
    for &member in std::iter::once(&host).chain(&guests) {
        assert_eq!(world.raised(member), vec!["cid".to_string()], "{member}");
    }
}

#[test]
fn a_member_that_did_not_let_somebody_in_still_says_its_beacon_to_it() {
    let (mut world, _host, guests) = talk_room();
    let dan = world.number(guests[2]);
    world.now += BEACON_MS;
    let now = world.now;
    world.clients[guests[1]].room.tick(now);
    world.collect(guests[1]);
    let to_dan = world.clients[guests[1]]
        .asked
        .iter()
        .filter(|asked| matches!(asked, Asked::Send(to, _) if *to == dan))
        .count();
    assert_eq!(to_dan, 1, "cid, who did not let dan in, forgot him: it keeps him as one who waits");
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 16, max_shrink_iters: 32, ..ProptestConfig::default() })]

    /// Whatever the order of words, hands and key renewals, after the beacons everyone holds the
    /// same speakers and hands and no stay has ended.
    #[test]
    fn whatever_the_order_the_word_and_the_hands_end_up_the_same_everywhere(
        moves in proptest::collection::vec((0u8..7, 0usize..64), 0..40),
    ) {
        let (mut world, host, guests) = talk_room();
        let everybody: Vec<usize> = std::iter::once(host).chain(guests.iter().copied()).collect();
        for (what, choice) in moves {
            let now = world.now;
            match what {
                // The organizer gives or takes the word.
                0 | 1 => {
                    let seed = [2u8, 3, 4][choice % 3];
                    let keys = if what == 0 { vec![key_of(seed)] } else { vec![] };
                    world.clients[host].room.give_word(now, Some(keys));
                    world.collect(host);
                }
                // Talk mode off.
                2 => {
                    world.clients[host].room.give_word(now, None);
                    world.collect(host);
                }
                // A guest raises or lowers its hand.
                3 | 4 => {
                    let guest = guests[choice % 3];
                    world.clients[guest].room.raise_hand(now, what == 3);
                    world.collect(guest);
                }
                // A guest renews its key.
                5 => {
                    world.now += REKEY_AFTER_MS;
                    let guest = guests[choice % 3];
                    let now = world.now;
                    world.clients[guest].room.tick(now);
                    world.collect(guest);
                }
                _ => {
                    world.step(choice);
                }
            }
        }
        world.settle();
        for _ in 0..3 {
            world.pass(BEACON_MS);
            world.settle();
        }
        let first = world.speakers(host);
        let hands = world.raised(host);
        for &member in &everybody {
            prop_assert_eq!(world.clients[member].failed, None);
            prop_assert_eq!(world.speakers(member), first.clone(), "who speaks, seen by {}", member);
            prop_assert_eq!(world.raised(member), hands.clone(), "whose hand is up, seen by {}", member);
        }
        match &first {
            None => prop_assert!(hands.is_empty(), "hands where everybody speaks: {:?}", hands),
            Some(speaking) => {
                for name in &hands {
                    prop_assert!(!speaking.contains(name), "{name} speaks and has a hand up");
                }
            }
        }
    }
}

#[test]
fn giving_the_same_word_again_breaks_nobodys_stay_and_makes_no_commit() {
    let (mut world, host, guests) = talk_room();
    world.give_word(host, Some(vec![]));
    let epoch = world.clients[host].room.epoch();
    // Repeated at once: no change.
    let now = world.now;
    world.clients[host].room.give_word(now, Some(vec![]));
    world.clients[host].room.give_word(now, Some(vec![]));
    world.collect(host);
    world.settle();
    for &member in std::iter::once(&host).chain(&guests) {
        assert_eq!(world.clients[member].failed, None, "{member}");
    }
    assert_eq!(world.clients[host].room.epoch(), epoch, "a commit that changed nothing was made");
}

/// Regression: the answer to an overtaken commit must not be taken for the answer to the next one.
/// Otherwise the organizer drops a commit the service accepted and falls out of step.
#[test]
fn an_answer_to_a_commit_that_another_overtook_is_not_taken_for_the_answer_to_the_next() {
    let moves = [
        (5u8, 54usize),
        (6, 41),
        (0, 36),
        (6, 10),
        (6, 14),
        (5, 46),
        (5, 10),
        (0, 41),
        (0, 38),
        (6, 5),
        (5, 18),
        (4, 24),
        (2, 58),
    ];
    let (mut world, host, guests) = talk_room();
    let everybody: Vec<usize> = std::iter::once(host).chain(guests.iter().copied()).collect();
    for (what, choice) in moves {
        let now = world.now;
        match what {
            0 => {
                let seed = [2u8, 3, 4][choice % 3];
                world.clients[host].room.give_word(now, Some(vec![key_of(seed)]));
                world.collect(host);
            }
            2 => {
                world.clients[host].room.give_word(now, None);
                world.collect(host);
            }
            4 => {
                let guest = guests[choice % 3];
                world.clients[guest].room.raise_hand(now, false);
                world.collect(guest);
            }
            5 => {
                world.now += REKEY_AFTER_MS;
                let guest = guests[choice % 3];
                let now = world.now;
                world.clients[guest].room.tick(now);
                world.collect(guest);
            }
            _ => {
                world.step(choice);
            }
        }
    }
    world.settle();
    let epochs: Vec<_> = everybody.iter().map(|m| world.clients[*m].room.epoch()).collect();
    assert!(epochs.windows(2).all(|pair| pair[0] == pair[1]), "an epoch behind: {epochs:?}");
    for _ in 0..3 {
        world.pass(BEACON_MS);
        world.settle();
    }
    for &member in &everybody {
        assert_eq!(world.clients[member].failed, None, "{member}");
    }
}

#[test]
fn a_relay_ticket_is_signed_with_the_key_of_the_epoch() {
    let mut world = World::new();
    let first = world.arrive();
    assert_eq!(world.clients[first].room.relay_ticket(&[7; 32]), None, "outside a group");
    world.settle();
    let (epoch, signature) = world.clients[first].room.relay_ticket(&[7; 32]).unwrap();
    assert_eq!(epoch, world.service.epoch);
    let message = delivery::ticket_request_message(world.invitation.room(), epoch, &[7; 32]);
    assert!(signed(&world.service.key.unwrap(), &message, &signature));
}

#[test]
fn a_room_open_again_greets_nobody_in_a_call_of_two() {
    let (mut world, first, second) = World::two();
    let others = [world.number(second)];
    world.clients[first].room.opened(0, &others);
    world.collect(first);
    assert!(world.clients[first].asked.is_empty());
}

#[test]
fn what_waits_for_a_commit_is_not_sent_to_a_peer_that_left() {
    let (mut world, first, second) = World::two();
    world.now = REKEY_AFTER_MS;
    world.clients[first].room.tick(world.now);
    world.collect(first);
    let to = world.number(second);
    world.clients[first].room.signal(world.now, to, Negotiation::new(7), offer());
    world.disconnect(second);
    world.tell(first);
    world.serve(first);
    world.tell(first);
    let sent = |asked: &Asked| matches!(asked, Asked::Send(number, _) if *number == to);
    assert!(!world.clients[first].asked.iter().any(sent));
}

#[test]
fn keys_are_not_renewed_a_moment_before_they_are_due() {
    let (mut world, first, _second) = World::two();
    world.clients[first].room.tick(REKEY_AFTER_MS - 1);
    world.collect(first);
    assert_eq!(commits(&world.clients[first]), 0);
}

#[test]
fn a_member_of_a_group_who_comes_back_alone_clears_the_others_away() {
    let (mut world, members) = World::gather(3);
    for &member in &members {
        world.disconnect(member);
    }
    world.enter(members[2]);
    world.settle();
    assert_eq!(world.clients[members[2]].failed, None);
    assert_eq!(world.clients[members[2]].roster.len(), 1);
}

#[test]
fn the_roster_names_each_member_by_its_number_in_the_room() {
    let (world, host, guests) = talk_room();
    let mut everybody = vec![(host, "ann")];
    everybody.extend(guests.iter().copied().zip(["bob", "cid", "dan"]));
    for &(viewer, _) in &everybody {
        for &(member, name) in &everybody {
            let roster = &world.clients[viewer].roster;
            let seat = roster.iter().find(|seat| seat.name == name).unwrap();
            assert_eq!(seat.member, Some(world.number(member)), "{name} seen by {viewer}");
        }
    }
}

#[test]
fn a_member_put_out_by_anothers_commit_is_no_longer_counted_as_a_holder() {
    let (mut world, members) = World::gather(3);
    let gone = world.number(members[2]);
    world.clients[members[0]].room.exclude(world.now, gone);
    world.collect(members[0]);
    world.serve(members[0]);
    // Before the service closes the connection of the excluded.
    for &stays in &members[..2] {
        world.tell(stays);
        assert!(!world.clients[stays].holders.contains(&gone), "{stays}");
    }
}

#[test]
fn a_group_needs_the_clock_for_its_next_beacon() {
    let (world, members) = World::gather(2);
    let due = world.clients[members[0]].room.deadline().unwrap();
    assert!(due <= world.now + BEACON_MS, "{due}");
}

#[test]
fn a_beacon_is_not_said_to_one_who_waits_to_be_let_in() {
    let mut world = World { grouped: true, ..closed_world() };
    let host = world.tab(ORGANIZER, "ann");
    world.settle();
    let guest = world.tab(2, "bob");
    world.settle();
    let waiting = world.number(guest);
    world.now += BEACON_MS;
    world.clients[host].room.tick(world.now);
    world.collect(host);
    let said = world.clients[host].asked.iter().any(|asked| {
        matches!(asked, Asked::Send(to, data)
            if *to == waiting && matches!(Passed::decode(data), Ok(Passed::Group(_))))
    });
    assert!(!said);
    assert_eq!(world.clients[host].room.deadline(), None, "nobody to say a beacon to");
}

#[test]
fn neither_a_speaker_nor_the_organizer_raises_a_hand() {
    let (mut world, host, guests) = talk_room();
    world.give_word(host, Some(vec![key_of(2)]));
    for member in [host, guests[0]] {
        let now = world.now;
        world.clients[member].room.raise_hand(now, true);
        world.collect(member);
        assert!(world.clients[member].asked.is_empty(), "{member}");
    }
}

/// The bytes of the client's next message to `to` that is sealed in the group, taken off its queue.
fn take_sealed(world: &mut World, client: usize, to: MemberId) -> Vec<u8> {
    let asked = &mut world.clients[client].asked;
    let at = asked
        .iter()
        .rposition(|asked| {
            matches!(asked, Asked::Send(number, data)
                if *number == to && matches!(Passed::decode(data), Ok(Passed::Group(_))))
        })
        .unwrap();
    let Some(Asked::Send(_, data)) = asked.remove(at) else { unreachable!() };
    data
}

fn deliver(world: &mut World, to: usize, from: MemberId, data: &[u8]) {
    let now = world.now;
    world.clients[to].room.received(now, from, data);
    world.collect(to);
}

#[test]
fn a_message_the_server_hands_to_another_member_is_not_taken() {
    let (mut world, host, guests) = talk_room();
    world.give_word(host, Some(vec![]));
    let now = world.now;
    world.clients[guests[1]].room.raise_hand(now, true);
    world.collect(guests[1]);
    let other = world.number(guests[2]);
    let meant_for_another = take_sealed(&mut world, guests[1], other);
    world.clients[guests[1]].asked.clear();
    let from = world.number(guests[1]);
    deliver(&mut world, host, from, &meant_for_another);
    assert!(world.raised(host).is_empty());
}

#[test]
fn nothing_a_newcomer_says_is_taken_before_it_has_greeted() {
    let mut world = World::new();
    let first = world.arrive();
    world.settle();
    let second = world.arrive();
    while world.clients[second].room.epoch().is_none() {
        assert!(world.step(0));
    }
    let (from, to) = (world.number(second), world.number(first));
    world.clients[second].room.signal(world.now, to, Negotiation::new(7), offer());
    world.collect(second);
    // The signal is the last message queued: it overtakes the greeting.
    let early = take_sealed(&mut world, second, to);
    deliver(&mut world, first, from, &early);
    assert!(world.clients[first].heard.is_empty());
}

#[test]
fn a_hand_that_overtakes_the_greeting_of_its_owner_is_not_taken() {
    let (mut world, host, _guests) = talk_room();
    world.give_word(host, Some(vec![]));
    let erin = world.tab(5, "erin");
    world.settle();
    let number = world.number(erin);
    world.clients[host].room.approve(world.now, number);
    world.collect(host);
    while world.clients[erin].room.epoch().is_none() {
        assert!(world.step(0));
    }
    let now = world.now;
    world.clients[erin].room.raise_hand(now, true);
    world.collect(erin);
    let to = world.number(host);
    let early = take_sealed(&mut world, erin, to);
    deliver(&mut world, host, number, &early);
    assert!(world.raised(host).is_empty());
}

/// A member with a modified client takes a second seat from the server and greets from it.
#[test]
fn a_member_of_a_call_of_two_cannot_greet_from_a_second_seat() {
    let mut world = World::new();
    let first = world.arrive();
    world.settle();
    let me = world.number(first);
    let provider = Provider::new().unwrap();
    let rogue = Member::from_seed(&[8; 32], "rogue");
    let link = Invitation::parse(&world.invitation.fragment()).unwrap();
    let (seat, second_seat) = (MemberId::new(50), MemberId::new(51));

    let now = world.now;
    world.clients[first].room.peer_joined(seat);
    deliver(&mut world, first, seat, &Passed::Ask.encode());
    let challenge = world.clients[first]
        .asked
        .iter()
        .find_map(|asked| match asked {
            Asked::Send(_, data) => match Passed::decode(data) {
                Ok(Passed::Challenge(challenge)) => Some(challenge),
                _ => None,
            },
            _ => None,
        })
        .unwrap();
    let bundle = admission::key_package(&provider, &rogue, rogue.credential(), false).unwrap();
    let package = bundle.key_package();
    let request = admission::seal_request(&provider, &rogue, &link, &challenge, package).unwrap();
    world.clients[first].room.received(now, seat, &Passed::Request(&request).encode());
    world.collect(first);
    world.settle();
    let welcome = world.service.welcomes.values().next().unwrap().clone();
    let (mut group, _) = admission::join_from(&provider, &link, &welcome).unwrap();

    world.clients[first].room.peer_joined(second_seat);
    for from in [seat, second_seat] {
        let letter = Letter { from, to: me, words: Words::Joined }.encode().unwrap();
        let sealed = admission::say(&provider, &rogue, &mut group, &letter).unwrap();
        deliver(&mut world, first, from, &Passed::Group(&sealed).encode());
    }
    assert_eq!(world.clients[first].secured, Some((seat, true)));
}
