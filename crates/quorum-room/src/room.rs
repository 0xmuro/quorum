// SPDX-License-Identifier: AGPL-3.0-only
//! A member's stay in one room: joining or founding the group, admitting and removing others,
//! talking to the delivery service, and sealing and opening messages between members.
//!
//! The machine does no I/O and reads no clock. The host reports events with a reading of its
//! monotonic clock, then takes each [`Output`] and carries it out. All input comes from a server or
//! from someone who may not be a member; input that does not fit is ignored.
//!
//! In a room with an organizer, only the organizer founds the group, admits members and removes
//! them.
//!
//! A call has two members, or up to [`GROUP_MAX`] once the host calls [`Room::set_group`] for a
//! call through a relay. Each admitted member gets a leaf. The lowest remaining member clears away
//! the leaf of a member that left. The rules for very large groups (`quorum_core::group`) are not
//! applied.

use crate::wire::{Letter, Passed, WELCOME_ID_LEN, Words};
use openmls::prelude::{KeyPackage, LeafNodeIndex, MlsGroup};
use openmls_traits::OpenMlsProvider;
use openmls_traits::random::OpenMlsRand;
use quorum_core::{MemberId, Negotiation, Signal};
use quorum_e2ee::CipherSuite;
use quorum_e2ee::mls::Keyring;
use quorum_invite::Invitation;
use quorum_mls::admission::{self, Addition, Challenges, Change};
use quorum_mls::delivery::{DeliveryKey, PUBLIC_KEY_LEN, SIGNATURE_LEN, Submission};
use quorum_mls::{Member, install_current_epoch};
use std::collections::{BTreeSet, VecDeque};

/// Interval between a newcomer's join requests.
pub const ASK_EVERY_MS: u64 = 2_000;
/// Time a newcomer keeps asking before it gives up.
pub const ADMISSION_TIMEOUT_MS: u64 = 30_000;
/// Time to wait for a person's decision in a room that asks for approval.
pub const KNOCK_TIMEOUT_MS: u64 = 300_000;
pub use quorum_core::group::REKEY_AFTER_MS;
/// Keys are renewed only after this long without negotiation, because a signal sealed in the old
/// epoch would not open.
pub const QUIET_BEFORE_REKEY_MS: u64 = 30_000;
/// Maximum number of outgoing signals held while a commit is pending and the group cannot seal.
const MAX_WAITING_SIGNALS: usize = 64;
/// Maximum number of commits kept when they arrive before the Welcome. They are applied after it.
const MAX_EARLY_COMMITS: usize = 8;
const MAX_EARLY_BYTES: usize = 16 * 1024 * 1024;
/// Interval at which a group member tells the others that it holds the keys. This repairs a message
/// lost because its receiver had not reached the epoch.
pub const BEACON_MS: u64 = 5_000;
/// Group size of a call without a relay.
const TWO: usize = 2;
/// Maximum group size of a call through a relay: one connection has a slot for each other member.
pub const GROUP_MAX: usize = 8;

/// Why a stay ended without the user asking. The way on is to join again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// Nobody admitted the member within [`ADMISSION_TIMEOUT_MS`].
    NoAnswer,
    /// The join request did not open: the link is no longer current.
    Refused,
    /// A member removed this one from the room.
    Excluded,
    /// The group cleared this member away as disconnected.
    Replaced,
    /// A member declined the request.
    Declined,
    /// The delivery service holds the room with other keys.
    Taken,
    /// A change of the group was missed, or the service refused one.
    OutOfStep,
    /// The group cannot continue: a commit cannot be applied, or an internal error occurred.
    Broken,
}

/// Answer of the delivery service.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// Accepted.
    Accepted,
    /// The room is claimed by another key or already past the epoch of the commit.
    Behind,
    /// The room holds no key: it was freed or lost.
    Unclaimed,
    /// Refused for any other reason, or no answer came.
    Refused,
}

/// Something the host must do or show.
#[derive(Debug, PartialEq, Eq)]
pub enum Output {
    /// Send `data` to a member through the server.
    Send {
        /// Recipient.
        to: MemberId,
        /// Payload.
        data: Vec<u8>,
    },
    /// Claim the room at the delivery service.
    Claim {
        /// Epoch of the group.
        epoch: u64,
        /// Delivery key of that epoch.
        key: [u8; PUBLIC_KEY_LEN],
        /// Signature by that key.
        signature: [u8; SIGNATURE_LEN],
    },
    /// Give the delivery service a commit to order.
    Commit {
        /// Epoch the commit leaves.
        from_epoch: u64,
        /// The commit message.
        commit: Vec<u8>,
        /// Delivery key of the new epoch.
        next_key: [u8; PUBLIC_KEY_LEN],
        /// Signature by the key of the old epoch.
        signature: [u8; SIGNATURE_LEN],
    },
    /// Leave a Welcome at the delivery service.
    LeaveWelcome {
        /// Identifier of the Welcome.
        id: [u8; WELCOME_ID_LEN],
        /// The Welcome message.
        welcome: Vec<u8>,
        /// Signature by the delivery key of the current epoch.
        signature: [u8; SIGNATURE_LEN],
    },
    /// Fetch the Welcome left for this member.
    FetchWelcome {
        /// Identifier of the Welcome.
        id: [u8; WELCOME_ID_LEN],
    },
    /// The other member holds the keys of the current epoch: connect to it.
    Secured {
        /// The other member.
        member: MemberId,
        /// Whether this side makes the offer.
        offer: bool,
    },
    /// A secured member is no longer secured: close the connection to it.
    Unsecured {
        /// The other member.
        member: MemberId,
    },
    /// A signal from another member, sealed in the group.
    Heard {
        /// Sender.
        from: MemberId,
        /// Negotiation the signal belongs to.
        negotiation: Negotiation,
        /// The signal.
        signal: Signal,
    },
    /// The keys of the call changed: the group is at this epoch.
    Epoch(u64),
    /// Someone waits to be admitted: ask the user.
    Knock {
        /// Server's number of the newcomer.
        member: MemberId,
        /// Name the newcomer gave.
        name: String,
    },
    /// A newcomer that asked has left.
    KnockGone {
        /// Server's number of the newcomer.
        member: MemberId,
    },
    /// A member has to approve the request.
    Waiting,
    /// Members of the group at this epoch. A frame names its sender by leaf. Each member chose its
    /// own name.
    Roster(Vec<Seat>),
    /// Tell the delivery service to hold newcomers back until a member admits them.
    Gate {
        /// Epoch of the group.
        epoch: u64,
        /// Signature by its delivery key.
        signature: [u8; SIGNATURE_LEN],
    },
    /// Ask the delivery service to remove `member` from the room. The group has already removed it,
    /// but the server still holds its seat.
    PutOut {
        /// Epoch reached by the removal.
        epoch: u64,
        member: MemberId,
        /// Signature by the delivery key of that epoch, which the removed member does not have.
        signature: [u8; SIGNATURE_LEN],
    },
    /// Leaves that may speak, the organizer included, or `None` while everyone may. Sent on change.
    Talk(Option<Vec<u32>>),
    /// Leaves with a raised hand in talk mode. Sent on change.
    Hands(Vec<u32>),
    /// The stay is over.
    Failed(Failure),
}

/// One member of the group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seat {
    /// Leaf that a frame names as its sender.
    pub leaf: u32,
    /// Whether this is the local member.
    pub own: bool,
    /// Server's number of the member, if known.
    pub member: Option<MemberId>,
    /// Name the member gave.
    pub name: String,
    /// Whether it has shown that it holds the keys of this epoch.
    pub secured: bool,
    /// Signature key, used by the organizer to give it the word.
    pub key: Vec<u8>,
}

#[derive(Clone, Copy, Debug)]
struct Peer {
    member: MemberId,
    leaf: LeafNodeIndex,
    /// Whether it has shown that it holds the keys of the current epoch.
    secured: bool,
}

/// A commit that the service has not answered yet.
enum Pending {
    Admit {
        member: MemberId,
        welcome: Vec<u8>,
        next: DeliveryKey,
        before: Vec<LeafNodeIndex>,
    },
    Exclude,
    Clear,
    Refresh,
    /// Speakers of a talk-mode commit, kept to repeat it if the commit loses.
    Word(Option<Vec<Vec<u8>>>),
}

struct Inside {
    group: MlsGroup,
    keys: Keyring,
    /// Whether the service holds the key of the current epoch.
    claimed: bool,
    /// Other members known by their server numbers.
    peers: Vec<Peer>,
    /// Leaves of members that left; the next commit removes them.
    stale: Vec<LeafNodeIndex>,
    /// Members already told that this one holds the keys.
    greeted: BTreeSet<MemberId>,
    /// Greetings to send once the group can seal.
    owed: BTreeSet<MemberId>,
    /// Time of the next beacon.
    beacon_at: u64,
    pending: Option<Pending>,
    /// Welcome on its way to the service, and its recipient.
    leaving_welcome: Option<(MemberId, [u8; WELCOME_ID_LEN])>,
    /// Member to remove once no commit is pending.
    excluding: Option<MemberId>,
    /// Newcomer waiting for the user's decision.
    knock: Option<(MemberId, KeyPackage)>,
    waiting: Vec<(MemberId, Negotiation, Signal)>,
    /// Time the own leaf key was made: on joining or at the last commit with a path.
    leaf_since: u64,
    talked_at: u64,
    /// Speakers the organizer is to commit once no commit is pending.
    giving: Option<Option<Vec<Vec<u8>>>>,
    /// Number of answers still due for commits that lost to another commit. Without this count such
    /// an answer would be taken for the answer to the next commit.
    stale_answers: u32,
    /// Signature keys of members with a raised hand.
    hands: BTreeSet<Vec<u8>>,
    /// Whether the own hand is raised.
    hand_up: bool,
    /// Members not yet told of the raised hand.
    hand_owed: BTreeSet<MemberId>,
    /// Speakers and raised hands last reported.
    told_talk: Option<Vec<u32>>,
    told_hands: Vec<u32>,
}

struct Seeking {
    /// Member being asked, or `None` while the room has named nobody.
    of: Option<MemberId>,
    until: u64,
    ask_at: u64,
    /// A Welcome is being fetched.
    fetching: bool,
    /// A person is deciding, so the request is not repeated.
    waiting: bool,
    /// Commits that arrived before the Welcome, as `(epoch, commit)`, oldest first. The service
    /// sends each commit only once.
    early: Vec<(u64, Vec<u8>)>,
}

enum State {
    Outside,
    Seeking(Seeking),
    Inside(Box<Inside>),
    Over,
}

/// The state machine. Owns the group, the member's signing key and the media keys.
pub struct Room<P: OpenMlsProvider> {
    provider: P,
    member: Member,
    invitation: Invitation,
    suite: CipherSuite,
    challenges: Challenges,
    me: Option<MemberId>,
    present: BTreeSet<MemberId>,
    /// Newcomers not yet decided. The user is asked about one at a time.
    knocking: BTreeSet<MemberId>,
    state: State,
    rekey_after: u64,
    /// Maximum group size: two, or [`GROUP_MAX`] with a relay.
    max_members: usize,
    out: VecDeque<Output>,
}

impl<P: OpenMlsProvider> core::fmt::Debug for Room<P> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Room")
            .field("me", &self.me)
            .field("epoch", &self.epoch())
            .finish_non_exhaustive()
    }
}

impl<P: OpenMlsProvider> Room<P> {
    /// Creates a stay in the room of `invitation`, with media protected by `suite`, as an unnamed
    /// member with a new key.
    ///
    /// # Errors
    ///
    /// [`admission::Error::Provider`].
    pub fn new(
        provider: P,
        invitation: Invitation,
        suite: CipherSuite,
    ) -> Result<Self, admission::Error> {
        let member = Member::new(&provider)?;
        Ok(Self::of(provider, member, invitation, suite))
    }

    /// Like [`new`](Self::new), but as `member`, whose key the host may keep to return with.
    #[must_use]
    pub fn of(provider: P, member: Member, invitation: Invitation, suite: CipherSuite) -> Self {
        Self {
            provider,
            member,
            invitation,
            suite,
            challenges: Challenges::new(),
            me: None,
            present: BTreeSet::new(),
            knocking: BTreeSet::new(),
            state: State::Outside,
            rekey_after: REKEY_AFTER_MS,
            max_members: TWO,
            out: VecDeque::new(),
        }
    }

    /// Sets the key renewal period in place of [`REKEY_AFTER_MS`], for tests of development builds.
    pub fn rekey_after(&mut self, after_ms: u64) {
        self.rekey_after = after_ms;
    }

    /// Allows up to [`GROUP_MAX`] members. Call before entering the room, when the server says that
    /// a relay carries the call.
    pub fn set_group(&mut self, on: bool) {
        self.max_members = if on { GROUP_MAX } else { TWO };
    }

    /// Whether the group may have more than two members.
    fn group_mode(&self) -> bool {
        self.max_members > TWO
    }

    /// Takes the oldest pending output.
    pub fn next_output(&mut self) -> Option<Output> {
        self.out.pop_front()
    }

    /// Returns the epoch of the group.
    #[must_use]
    pub fn epoch(&self) -> Option<u64> {
        match &self.state {
            State::Inside(inside) => Some(inside.group.epoch().as_u64()),
            _ => None,
        }
    }

    /// Returns the signature of a relay ticket request for the certificate `fingerprint`, with the
    /// epoch of the group. It proves membership to the control plane. `None` outside a group.
    #[must_use]
    pub fn relay_ticket(&self, fingerprint: &[u8; 32]) -> Option<(u64, [u8; SIGNATURE_LEN])> {
        let State::Inside(inside) = &self.state else { return None };
        let epoch = inside.group.epoch().as_u64();
        let key = DeliveryKey::current(self.provider.crypto(), &inside.group).ok()?;
        let signature = key.relay_ticket(self.invitation.room(), epoch, fingerprint).ok()?;
        Some((epoch, signature))
    }

    /// Returns the media keys while in a group.
    pub fn media(&mut self) -> Option<&mut Keyring> {
        match &mut self.state {
            State::Inside(inside) => Some(&mut inside.keys),
            _ => None,
        }
    }

    /// Returns when [`Self::tick`] is next needed.
    #[must_use]
    pub fn deadline(&self) -> Option<u64> {
        match &self.state {
            State::Seeking(seeking) if seeking.fetching || seeking.waiting => Some(seeking.until),
            State::Seeking(seeking) => Some(seeking.ask_at.min(seeking.until)),
            State::Inside(inside) => match (self.renewal_due(inside), self.beacon_due(inside)) {
                (Some(renew), Some(beacon)) => Some(renew.min(beacon)),
                (renew, beacon) => renew.or(beacon),
            },
            _ => None,
        }
    }

    /// Time at which the own keys are due for renewal, if they may be renewed.
    fn renewal_due(&self, inside: &Inside) -> Option<u64> {
        self.can_renew(inside).then(|| {
            (inside.leaf_since.saturating_add(self.rekey_after))
                .max(inside.talked_at.saturating_add(QUIET_BEFORE_REKEY_MS))
        })
    }

    /// Time of the next beacon in a group.
    fn beacon_due(&self, inside: &Inside) -> Option<u64> {
        (self.group_mode() && self.present.iter().any(|member| !self.knocking.contains(member)))
            .then_some(inside.beacon_at)
    }

    /// The server admitted this member to the room as `me`, with `others` already there.
    pub fn joined(&mut self, now: u64, me: MemberId, others: &[MemberId]) {
        if matches!(self.state, State::Over) {
            return;
        }
        // An organizer's room is entered only through the organizer.
        if self.guest() {
            return self.joined_waiting(now, me);
        }
        self.me = Some(me);
        self.present = others.iter().copied().filter(|other| *other != me).collect();
        self.challenges = Challenges::new();
        self.knocking.clear();
        match self.present.first().copied() {
            // Ask to be admitted.
            Some(of) if !self.organizes() => {
                self.leave_group();
                if !matches!(self.state, State::Over) {
                    self.seek(now, of);
                }
            }
            _ => self.alone(now),
        }
    }

    /// The server holds this member back: the room asks for approval or its organizer left. No one
    /// is named; a member asks for the request later.
    pub fn joined_waiting(&mut self, now: u64, me: MemberId) {
        if matches!(self.state, State::Over) {
            return;
        }
        // The organizer is never held back.
        if self.organizes() {
            return self.joined(now, me, &[]);
        }
        self.me = Some(me);
        self.present.clear();
        self.knocking.clear();
        self.challenges = Challenges::new();
        self.leave_group();
        if matches!(self.state, State::Over) {
            return;
        }
        let until = now.saturating_add(KNOCK_TIMEOUT_MS);
        self.state = State::Seeking(Seeking {
            of: None,
            until,
            ask_at: until,
            fetching: false,
            waiting: true,
            early: Vec::new(),
        });
        self.out.push_back(Output::Waiting);
    }

    /// The room is open again with `others` in it. A member already in the group is unaffected.
    pub fn opened(&mut self, now: u64, others: &[MemberId]) {
        let waits = matches!(&self.state, State::Seeking(s) if s.waiting && !s.fetching);
        if let (true, Some(me)) = (waits, self.me) {
            return self.joined(now, me, others);
        }
        // A member admitted unseen learns the server numbers of the others here and greets them.
        if self.group_mode() && matches!(self.state, State::Inside(_)) {
            let me = self.me;
            for &other in others.iter().filter(|other| Some(**other) != me) {
                self.present.insert(other);
                self.greet(now, other);
            }
        }
    }

    /// The server reports a newcomer waiting to be let in.
    pub fn knocked(&mut self, now: u64, member: MemberId) {
        self.peer_joined(member);
        self.knocking.insert(member);
        self.asked(now, member);
    }

    /// The user admits the newcomer.
    pub fn approve(&mut self, now: u64, member: MemberId) {
        let State::Inside(inside) = &self.state else { return };
        if !self.may_admit(inside, member) {
            return;
        }
        let State::Inside(inside) = &mut self.state else { return };
        let Some((_, package)) = inside.knock.take_if(|(who, _)| *who == member) else { return };
        self.admit(now, member, package);
    }

    /// The user declines the newcomer.
    pub fn decline(&mut self, now: u64, member: MemberId) {
        let State::Inside(inside) = &mut self.state else { return };
        if inside.knock.take_if(|(who, _)| *who == member).is_some() {
            self.knocking.remove(&member);
            self.send(member, &Passed::Declined);
            self.ask_those_who_wait(now);
        }
    }

    /// Another member entered the room.
    pub fn peer_joined(&mut self, member: MemberId) {
        if self.me != Some(member) {
            self.present.insert(member);
            // The member is visible to the room, so it no longer waits.
            self.knocking.remove(&member);
        }
    }

    /// Another member left the room.
    pub fn peer_left(&mut self, now: u64, member: MemberId) {
        self.present.remove(&member);
        self.knocking.remove(&member);
        let guest = self.guest();
        match &mut self.state {
            State::Inside(inside) => {
                if let Some(at) = inside.peers.iter().position(|peer| peer.member == member) {
                    // The leaf stays until a commit removes it.
                    let peer = inside.peers.remove(at);
                    inside.stale.push(peer.leaf);
                    inside.waiting.retain(|(to, _, _)| *to != member);
                    if peer.secured {
                        self.out.push_back(Output::Unsecured { member });
                    }
                }
                inside.greeted.remove(&member);
                inside.leaving_welcome = inside.leaving_welcome.filter(|(of, _)| *of != member);
                inside.excluding = inside.excluding.filter(|of| *of != member);
                if inside.knock.take_if(|(who, _)| *who == member).is_some() {
                    self.out.push_back(Output::KnockGone { member });
                }
                // The departure may free a place for someone who waits.
                self.ask_those_who_wait(now);
                self.commit_exclusion(now);
                self.roster();
            }
            State::Seeking(seeking) if seeking.of == Some(member) => {
                // The member being asked has left; ask the one with the lowest number.
                match (self.present.first().copied(), self.me) {
                    (_, Some(me)) if guest => self.joined_waiting(now, me),
                    (Some(other), Some(me)) if other < me => self.seek(now, other),
                    _ => self.found(now),
                }
            }
            _ => {}
        }
    }

    /// Another member sent `data` through the server.
    pub fn received(&mut self, now: u64, from: MemberId, data: &[u8]) {
        // In a room that holds newcomers back, the member that asks is the first one heard of.
        let unnamed = matches!(&self.state, State::Seeking(seeking) if seeking.of.is_none());
        if unnamed && matches!(Passed::decode(data), Ok(Passed::Challenge(_))) {
            self.present.insert(from);
        }
        if !self.present.contains(&from) {
            return;
        }
        match Passed::decode(data) {
            Ok(Passed::Ask) => self.asked(now, from),
            Ok(Passed::Challenge(challenge)) => self.challenged(from, &challenge),
            Ok(Passed::Request(request)) => self.requested(now, from, request),
            Ok(Passed::Welcome(id)) => {
                if let State::Seeking(seeking) = &mut self.state
                    && seeking.of == Some(from)
                    && !seeking.fetching
                {
                    seeking.fetching = true;
                    self.out.push_back(Output::FetchWelcome { id });
                }
            }
            Ok(Passed::Refused) => {
                if matches!(&self.state, State::Seeking(seeking) if seeking.of == Some(from)) {
                    self.fail(Failure::Refused);
                }
            }
            Ok(Passed::Waiting) => {
                if let State::Seeking(seeking) = &mut self.state
                    && seeking.of == Some(from)
                {
                    seeking.until = now.saturating_add(KNOCK_TIMEOUT_MS);
                    if !core::mem::replace(&mut seeking.waiting, true) {
                        self.out.push_back(Output::Waiting);
                    }
                }
            }
            Ok(Passed::Declined) => {
                if matches!(&self.state, State::Seeking(seeking) if seeking.of == Some(from)) {
                    self.fail(Failure::Declined);
                }
            }
            Ok(Passed::Group(message)) => self.told(now, from, message),
            Err(_) => {}
        }
    }

    /// The delivery service answered a claim.
    pub fn claim_answered(&mut self, now: u64, answer: Answer) {
        let State::Inside(inside) = &mut self.state else { return };
        if inside.claimed {
            return;
        }
        match answer {
            Answer::Accepted => {
                inside.claimed = true;
                self.commit_exclusion(now);
                self.ask_those_who_wait(now);
            }
            Answer::Behind => self.fail(Failure::Taken),
            Answer::Unclaimed | Answer::Refused => self.fail(Failure::OutOfStep),
        }
    }

    /// The delivery service answered a commit.
    pub fn commit_answered(&mut self, now: u64, answer: Answer) {
        let State::Inside(inside) = &mut self.state else { return };
        // An answer to a commit that another commit overtook.
        if inside.stale_answers > 0 {
            inside.stale_answers -= 1;
            self.say_waiting(now);
            self.ask_those_who_wait(now);
            return;
        }
        let Some(pending) = inside.pending.take() else { return };
        match answer {
            Answer::Accepted => self.accepted(now, pending),
            // Another commit won. Pending actions wait until it arrives, so that two members do not
            // keep racing.
            Answer::Behind => {
                self.abandon_commit();
                if let State::Inside(inside) = &mut self.state {
                    inside.talked_at = now;
                    // The word is given again after the winning commit.
                    if let Pending::Word(speakers) = pending {
                        inside.giving = Some(speakers);
                    }
                }
            }
            Answer::Unclaimed => {
                self.abandon_commit();
                if let State::Inside(inside) = &mut self.state
                    && let Pending::Word(speakers) = pending
                {
                    inside.giving = Some(speakers);
                }
                self.claim();
            }
            Answer::Refused => self.fail(Failure::OutOfStep),
        }
        self.say_waiting(now);
        // A removal or a lost commit may leave someone to admit.
        self.ask_those_who_wait(now);
    }

    /// The delivery service passed on another member's commit, which moved the room to `epoch`.
    pub fn commit_heard(&mut self, now: u64, epoch: u64, commit: &[u8]) {
        if let State::Seeking(seeking) = &mut self.state {
            return keep_early(&mut seeking.early, epoch, commit);
        }
        let State::Inside(inside) = &mut self.state else { return };
        let ours = inside.group.epoch().as_u64();
        if epoch <= ours {
            return;
        }
        if epoch != ours.saturating_add(1) {
            return self.fail(Failure::OutOfStep);
        }
        let applied =
            admission::receive_commit(&self.provider, &mut inside.group, &self.invitation, commit);
        let Ok(applied) = applied else { return self.fail(Failure::Broken) };
        // The own pending commit lost. Its answer is still due, and the word it carried is given
        // again.
        if let Some(lost) = inside.pending.take() {
            inside.stale_answers = inside.stale_answers.saturating_add(1);
            if let Pending::Word(speakers) = lost {
                inside.giving.get_or_insert(speakers);
            }
        }
        if applied.removed_us {
            let why = if applied.excluded { Failure::Excluded } else { Failure::Replaced };
            return self.fail(why);
        }
        self.forget_gone_peers();
        if !self.new_keys(now) {
            return;
        }
        // Show the service that this member holds the key of the new epoch.
        self.attest();
        self.commit_exclusion(now);
        self.say_waiting(now);
    }

    /// Reports whether the service took the Welcome. No commit is sent before this is known: the
    /// Welcome goes over HTTP and could be overtaken by a commit, whose epoch key does not match
    /// its signature.
    pub fn welcome_left(&mut self, now: u64, accepted: bool) {
        let State::Inside(inside) = &mut self.state else { return };
        let Some((to, id)) = inside.leaving_welcome.take() else { return };
        // If it was not taken, the newcomer asks again.
        if accepted && self.present.contains(&to) {
            self.send(to, &Passed::Welcome(id));
        }
        // Run what waited for the Welcome.
        self.commit_exclusion(now);
        self.ask_those_who_wait(now);
    }

    /// The service returned the requested Welcome, or `None`.
    pub fn welcome_fetched(&mut self, now: u64, welcome: Option<&[u8]>) {
        let group_mode = self.group_mode();
        let State::Seeking(seeking) = &mut self.state else { return };
        if !seeking.fetching {
            return;
        }
        let Some(of) = seeking.of else { return };
        let group = welcome.and_then(|welcome| {
            admission::join_from(&self.provider, &self.invitation, welcome).ok()
        });
        // In a call of two the other leaf admitted this member; in a group the Welcome names the
        // sender.
        let peer = group.as_ref().and_then(|(group, sender)| {
            if group_mode {
                (group.members().count() <= GROUP_MAX).then_some(*sender)
            } else {
                other_leaf(group)
            }
        });
        let (Some((group, _)), Some(leaf)) = (group, peer) else {
            // Ask again later: every accepted request costs the group a commit.
            seeking.fetching = false;
            seeking.ask_at = now.saturating_add(ASK_EVERY_MS);
            return;
        };
        let early = core::mem::take(&mut seeking.early);
        // The member that admitted this one has the keys.
        let peer = Peer { member: of, leaf, secured: true };
        self.state = State::Inside(Box::new(self.inside(now, group, true, vec![peer])));
        if !self.new_keys(now) {
            return;
        }
        // Apply in order the commits that arrived before the Welcome. Each also shows the service
        // the next key; without them this member would stay behind and the service would refuse its
        // signatures.
        let before = self.epoch();
        for (epoch, commit) in early {
            self.commit_heard(now, epoch, &commit);
        }
        if !matches!(self.state, State::Inside(_)) {
            return;
        }
        // The service knows only the admitting member as a key holder.
        if self.epoch() == before {
            self.attest();
        }
        // Connect first, so that the connection exists when the offer arrives.
        self.out.push_back(Output::Secured { member: of, offer: false });
        self.say(now, of, Words::Joined);
        if self.group_mode() {
            // Greet the other members; non-members cannot read it.
            if let State::Inside(inside) = &mut self.state {
                inside.greeted.insert(of);
            }
            for other in self.present.clone().into_iter().filter(|other| *other != of) {
                self.greet(now, other);
            }
        }
        self.roster();
    }

    /// The browser produced a signal for another member.
    pub fn signal(&mut self, now: u64, to: MemberId, negotiation: Negotiation, signal: Signal) {
        let State::Inside(inside) = &mut self.state else { return };
        if !inside.peers.iter().any(|peer| peer.member == to && peer.secured) {
            return;
        }
        if inside.waiting.len() < MAX_WAITING_SIGNALS {
            inside.waiting.push((to, negotiation, signal));
        }
        self.say_waiting(now);
    }

    /// The user removes `member` from the room.
    pub fn exclude(&mut self, now: u64, member: MemberId) {
        if self.guest() {
            return;
        }
        let State::Inside(inside) = &mut self.state else { return };
        if inside.peers.iter().any(|peer| peer.member == member) {
            inside.excluding = Some(member);
            self.commit_exclusion(now);
        }
    }

    /// Advances time.
    pub fn tick(&mut self, now: u64) {
        match &mut self.state {
            State::Seeking(seeking) => {
                if now >= seeking.until {
                    return self.fail(Failure::NoAnswer);
                }
                if !seeking.fetching && !seeking.waiting && now >= seeking.ask_at {
                    seeking.ask_at = now.saturating_add(ASK_EVERY_MS);
                    if let Some(of) = seeking.of {
                        self.send(of, &Passed::Ask);
                    }
                }
            }
            State::Inside(_) => {
                let renewal = match &self.state {
                    State::Inside(inside) => self.renewal_due(inside),
                    _ => None,
                };
                if renewal.is_some_and(|due| now >= due) {
                    self.commit_refresh();
                }
                self.beacon(now);
            }
            State::Outside | State::Over => {}
        }
    }

    fn send(&mut self, to: MemberId, passed: &Passed<'_>) {
        self.out.push_back(Output::Send { to, data: passed.encode() });
    }

    fn fail(&mut self, failure: Failure) {
        self.end(Output::Failed(failure));
    }

    /// Ends the stay with `last` as the final output.
    fn end(&mut self, last: Output) {
        if let State::Inside(inside) = &mut self.state {
            // No frame may be sealed or opened with these keys again.
            inside.keys.forget();
            for peer in inside.peers.iter().filter(|peer| peer.secured) {
                self.out.push_back(Output::Unsecured { member: peer.member });
            }
        }
        self.state = State::Over;
        self.out.push_back(last);
    }

    /// Drops the group from memory and storage. A Welcome to a group of the same id is refused
    /// while the old group exists.
    fn leave_group(&mut self) {
        let State::Inside(mut inside) = core::mem::replace(&mut self.state, State::Outside) else {
            return;
        };
        for peer in inside.peers.iter().filter(|peer| peer.secured) {
            self.out.push_back(Output::Unsecured { member: peer.member });
        }
        if inside.group.delete(self.provider.storage()).is_err() {
            self.fail(Failure::Broken);
        }
    }

    fn seek(&mut self, now: u64, of: MemberId) {
        let until = now.saturating_add(ADMISSION_TIMEOUT_MS);
        self.state = State::Seeking(Seeking {
            of: Some(of),
            until,
            ask_at: now,
            fetching: false,
            waiting: false,
            early: Vec::new(),
        });
        self.tick(now);
    }

    /// No one else is there: keep or found a group, and claim the room.
    fn alone(&mut self, now: u64) {
        let State::Inside(inside) = &mut self.state else { return self.found(now) };
        let peers = std::mem::take(&mut inside.peers);
        inside.greeted.clear();
        // Other leaves belong to connections that are gone; they are removed once the room is
        // claimed.
        let own = inside.group.own_leaf_index();
        inside.stale =
            inside.group.members().map(|member| member.index).filter(|leaf| *leaf != own).collect();
        inside.claimed = false;
        inside.leaving_welcome = None;
        inside.excluding = None;
        inside.waiting.clear();
        // The number belonged to the old connection.
        if let Some((member, _)) = inside.knock.take() {
            self.out.push_back(Output::KnockGone { member });
        }
        for peer in peers.iter().filter(|peer| peer.secured) {
            self.out.push_back(Output::Unsecured { member: peer.member });
        }
        self.abandon_commit();
        self.claim();
    }

    fn inside(&self, now: u64, group: MlsGroup, claimed: bool, peers: Vec<Peer>) -> Inside {
        Inside {
            group,
            // A new key ring for each group; a ring is never reused.
            keys: Keyring::new(self.suite),
            claimed,
            peers,
            stale: Vec::new(),
            greeted: BTreeSet::new(),
            owed: BTreeSet::new(),
            beacon_at: now.saturating_add(BEACON_MS),
            pending: None,
            leaving_welcome: None,
            excluding: None,
            knock: None,
            waiting: Vec::new(),
            leaf_since: now,
            talked_at: now,
            giving: None,
            stale_answers: 0,
            hands: BTreeSet::new(),
            hand_up: false,
            hand_owed: BTreeSet::new(),
            told_talk: None,
            told_hands: Vec::new(),
        }
    }

    fn found(&mut self, now: u64) {
        let credential = self.member.credential();
        let group = admission::create(&self.provider, &self.member, credential, &self.invitation);
        let Ok(group) = group else { return self.fail(Failure::Broken) };
        self.state = State::Inside(Box::new(self.inside(now, group, false, Vec::new())));
        if self.new_keys(now) {
            self.claim();
        }
    }

    fn claim(&mut self) {
        let State::Inside(inside) = &mut self.state else { return };
        inside.claimed = false;
        // No answer to the old connection's commits will arrive.
        inside.stale_answers = 0;
        self.attest();
    }

    /// Claims the current epoch to show the service that this member holds its key. A freed room is
    /// taken back this way.
    fn attest(&mut self) {
        let State::Inside(inside) = &mut self.state else { return };
        let epoch = inside.group.epoch().as_u64();
        let claim = DeliveryKey::current(self.provider.crypto(), &inside.group)
            .and_then(|key| Ok((*key.public(), key.claim(self.invitation.room(), epoch)?)));
        let Ok((key, signature)) = claim else { return self.fail(Failure::Broken) };
        self.out.push_back(Output::Claim { epoch, key, signature });
        self.gate();
    }

    /// In a room that asks for approval, tells the service to hold newcomers back.
    fn gate(&mut self) {
        let State::Inside(inside) = &self.state else { return };
        if admission::asks_approval(&inside.group) != Ok(true) {
            return;
        }
        let epoch = inside.group.epoch().as_u64();
        let signed = DeliveryKey::current(self.provider.crypto(), &inside.group)
            .and_then(|key| key.gate(self.invitation.room(), epoch));
        let Ok(signature) = signed else { return self.fail(Failure::Broken) };
        self.out.push_back(Output::Gate { epoch, signature });
    }

    /// Asks the service to remove the member from the room.
    fn put_out(&mut self, member: MemberId) {
        let State::Inside(inside) = &self.state else { return };
        let epoch = inside.group.epoch().as_u64();
        let signed = DeliveryKey::current(self.provider.crypto(), &inside.group)
            .and_then(|key| key.put_out(self.invitation.room(), epoch, member.get()));
        let Ok(signature) = signed else { return self.fail(Failure::Broken) };
        self.out.push_back(Output::PutOut { epoch, member, signature });
    }

    /// Installs the keys of the current epoch. Returns `false` if the stay ended.
    fn new_keys(&mut self, now: u64) -> bool {
        let State::Inside(inside) = &mut self.state else { return false };
        let crypto = self.provider.crypto();
        if install_current_epoch(&mut inside.keys, &inside.group, crypto, now).is_err() {
            self.fail(Failure::Broken);
            return false;
        }
        let epoch = inside.group.epoch().as_u64();
        self.out.push_back(Output::Epoch(epoch));
        self.roster();
        true
    }

    /// Whether `from` may be admitted now.
    fn may_admit(&self, inside: &Inside, from: MemberId) -> bool {
        let taken = if self.group_mode() {
            // In a group, leaves about to be removed by the same commit count as free.
            let staying = inside.group.members().count().saturating_sub(inside.stale.len());
            staying >= self.max_members
        } else {
            // In a call of two the current peer keeps its place while it is present.
            inside.peers.iter().any(|peer| peer.member != from)
        };
        inside.claimed && free(inside) && !taken
    }

    /// Whether the link names an organizer other than this member.
    fn guest(&self) -> bool {
        self.invitation.organizer().is_some_and(|key| key != self.member.public_key())
    }

    /// Whether this member is the organizer named by the link.
    fn organizes(&self) -> bool {
        self.invitation.organizer() == Some(self.member.public_key())
    }

    /// Challenges a waiting newcomer while no other is being decided.
    fn ask_those_who_wait(&mut self, now: u64) {
        if !matches!(&self.state, State::Inside(inside) if inside.knock.is_none()) {
            return;
        }
        for member in self.knocking.clone() {
            self.asked(now, member);
        }
    }

    fn asked(&mut self, now: u64, from: MemberId) {
        if self.guest() {
            return;
        }
        let State::Inside(inside) = &self.state else { return };
        if !self.may_admit(inside, from) {
            return;
        }
        match self.challenges.give(&self.provider, now) {
            Ok(challenge) => self.send(from, &Passed::Challenge(challenge)),
            Err(_) => self.fail(Failure::Broken),
        }
    }

    fn challenged(&mut self, from: MemberId, challenge: &[u8; admission::CHALLENGE_LEN]) {
        let State::Seeking(seeking) = &mut self.state else { return };
        if seeking.fetching || seeking.of.is_some_and(|of| of != from) {
            return;
        }
        seeking.of = Some(from);
        // A new key package for every request, since a refused one may be spent.
        let package =
            admission::key_package(&self.provider, &self.member, self.member.credential(), false);
        let request = package.ok().and_then(|bundle| {
            let package = bundle.key_package();
            let (provider, member) = (&self.provider, &self.member);
            admission::seal_request(provider, member, &self.invitation, challenge, package).ok()
        });
        match request {
            Some(request) => self.send(from, &Passed::Request(&request)),
            None => self.fail(Failure::Broken),
        }
    }

    fn requested(&mut self, now: u64, from: MemberId, request: &[u8]) {
        let State::Inside(inside) = &self.state else { return };
        if !self.may_admit(inside, from) {
            return;
        }
        let State::Inside(inside) = &mut self.state else { return };
        let opened = admission::open_request(
            &self.provider,
            &self.invitation,
            &mut self.challenges,
            now,
            request,
        );
        let package = match opened {
            Ok(package) => package,
            Err(admission::Error::NotInvited) => return self.send(from, &Passed::Refused),
            Err(_) => return,
        };
        // In a room that asks, only a member that still has a leaf returns without being asked.
        let asks = admission::asks_approval(&inside.group) != Ok(false);
        if asks && admission::returning(&inside.group, &package).is_none() {
            self.knocking.insert(from);
            // One decision at a time; others are asked again afterwards.
            if inside.knock.as_ref().is_some_and(|(who, _)| *who != from) {
                return self.send(from, &Passed::Waiting);
            }
            let name = admission::name_of(&package);
            inside.knock = Some((from, package));
            self.send(from, &Passed::Waiting);
            self.out.push_back(Output::Knock { member: from, name });
            return;
        }
        self.admit(now, from, package);
    }

    fn admit(&mut self, _now: u64, from: MemberId, package: KeyPackage) {
        let grouped = self.max_members > TWO;
        let State::Inside(inside) = &mut self.state else { return };
        let own = inside.group.own_leaf_index();
        let before: Vec<_> = inside.group.members().map(|member| member.index).collect();
        let leaving: Vec<_> = if grouped {
            // In a group only members that left are removed.
            inside.stale.clone()
        } else {
            // In a call of two every other leaf has dropped out and is removed by this commit.
            before.iter().copied().filter(|leaf| *leaf != own).collect()
        };
        let added = admission::add_replacing(
            &self.provider,
            &self.member,
            &mut inside.group,
            &self.invitation,
            package,
            &leaving,
        );
        // The group refused the package; the newcomer asks again.
        let Ok(Addition { commit, welcome, delivery }) = added else { return };
        let Submission { from_epoch, next_key, signature, next } = delivery;
        inside.pending = Some(Pending::Admit { member: from, welcome, next, before });
        self.out.push_back(Output::Commit { from_epoch, commit, next_key, signature });
    }

    fn accepted(&mut self, now: u64, pending: Pending) {
        let State::Inside(inside) = &mut self.state else { return };
        // Record whom the commit removes before the peer is forgotten.
        let excluded = if matches!(pending, Pending::Exclude) { inside.excluding } else { None };
        if inside.group.merge_pending_commit(&self.provider).is_err() {
            return self.fail(Failure::Broken);
        }
        // The remaining peers are out of the group or have not yet followed.
        self.forget_gone_peers();
        if !self.new_keys(now) {
            return;
        }
        match pending {
            Pending::Admit { member, welcome, next, before } => {
                self.leave_welcome(member, welcome, &next, &before);
            }
            Pending::Exclude => {
                if let State::Inside(inside) = &mut self.state {
                    inside.excluding = None;
                    inside.leaf_since = now;
                }
                // From now on the room asks for approval.
                self.gate();
                if let Some(member) = excluded {
                    self.put_out(member);
                }
            }
            Pending::Clear | Pending::Word(_) => {}
            Pending::Refresh => {
                if let State::Inside(inside) = &mut self.state {
                    inside.leaf_since = now;
                }
            }
        }
        self.commit_exclusion(now);
    }

    /// The organizer gives the word to the members with these signature keys, or to everyone with
    /// `None`, which ends talk mode. Ignored from anyone else.
    pub fn give_word(&mut self, now: u64, speakers: Option<Vec<Vec<u8>>>) {
        if !self.organizes() || !self.group_mode() {
            return;
        }
        let State::Inside(inside) = &mut self.state else { return };
        inside.giving = Some(speakers);
        self.commit_exclusion(now);
    }

    /// Raises or lowers the own hand, in talk mode only.
    pub fn raise_hand(&mut self, now: u64, up: bool) {
        if !self.group_mode() {
            return;
        }
        let organizes = self.organizes();
        let organizer = self.invitation.organizer();
        let State::Inside(inside) = &mut self.state else { return };
        let talk = admission::speakers(&inside.group).ok().flatten();
        let ours = inside.group.own_leaf_index();
        let speaks = talk.is_some_and(|keys| {
            let own = inside.group.member_at(ours).map(|member| member.signature_key);
            own.is_some_and(|key| keys.contains(&key))
        });
        // Nothing to ask for when everyone speaks or this member already has the word.
        if talk_leaves(inside, organizer).is_none() || speaks || organizes {
            return;
        }
        inside.hand_up = up;
        let secured: Vec<MemberId> =
            inside.peers.iter().filter(|peer| peer.secured).map(|peer| peer.member).collect();
        inside.hand_owed.extend(secured);
        self.say_owed(now);
        self.talk_changed();
    }

    /// Drops peers whose leaves left the group, with their queued messages, and reports the secured
    /// ones.
    fn forget_gone_peers(&mut self) {
        let State::Inside(inside) = &mut self.state else { return };
        let group = &inside.group;
        let (kept, gone): (Vec<Peer>, Vec<Peer>) =
            inside.peers.iter().copied().partition(|peer| group.member_at(peer.leaf).is_some());
        inside.stale.retain(|leaf| group.member_at(*leaf).is_some());
        if gone.is_empty() {
            return;
        }
        let names: Vec<MemberId> = kept.iter().map(|peer| peer.member).collect();
        inside.peers = kept;
        inside.waiting.retain(|(to, _, _)| names.contains(to));
        inside.excluding = inside.excluding.filter(|member| names.contains(member));
        for peer in &gone {
            inside.greeted.remove(&peer.member);
            if peer.secured {
                self.out.push_back(Output::Unsecured { member: peer.member });
            }
        }
        self.roster();
    }

    /// Tells `to`, once, that this member holds the keys.
    fn greet(&mut self, now: u64, to: MemberId) {
        if let State::Inside(inside) = &mut self.state {
            if !inside.greeted.insert(to) {
                return;
            }
            inside.owed.insert(to);
        }
        self.say_owed(now);
    }

    /// Periodically tells each member that this one holds the keys. Non-members cannot read it.
    fn beacon(&mut self, now: u64) {
        if !self.group_mode() {
            return;
        }
        let me = self.me;
        let addressed: Vec<MemberId> = self
            .present
            .iter()
            .copied()
            .filter(|member| Some(*member) != me && !self.knocking.contains(member))
            .collect();
        let State::Inside(inside) = &mut self.state else { return };
        if now < inside.beacon_at {
            return;
        }
        inside.beacon_at = now.saturating_add(BEACON_MS);
        // Repeat a raised hand: a message sealed in an old epoch is lost.
        if inside.hand_up {
            inside.hand_owed.extend(addressed.iter().copied());
        }
        inside.owed.extend(addressed);
        self.say_owed(now);
    }

    /// Sends owed greetings once the group can seal.
    fn say_owed(&mut self, now: u64) {
        let State::Inside(inside) = &mut self.state else { return };
        if inside.pending.is_some() {
            return;
        }
        for to in std::mem::take(&mut inside.owed) {
            self.say(now, to, Words::Joined);
        }
        let State::Inside(inside) = &mut self.state else { return };
        let up = inside.hand_up;
        for to in std::mem::take(&mut inside.hand_owed) {
            self.say(now, to, Words::Hand(up));
        }
    }

    /// Reports the members of a group.
    fn roster(&mut self) {
        if !self.group_mode() {
            return;
        }
        let State::Inside(inside) = &self.state else { return };
        let own = inside.group.own_leaf_index();
        let seats = inside
            .group
            .members()
            .map(|member| {
                let mine = member.index == own;
                let peer = inside.peers.iter().find(|peer| peer.leaf == member.index);
                Seat {
                    leaf: member.index.u32(),
                    own: mine,
                    member: if mine { self.me } else { peer.map(|peer| peer.member) },
                    name: admission::name_in(&member.credential),
                    secured: mine || peer.is_some_and(|peer| peer.secured),
                    key: member.signature_key,
                }
            })
            .collect();
        self.out.push_back(Output::Roster(seats));
        self.talk_changed();
    }

    /// Reports changes of speakers and raised hands, by leaves of the current epoch.
    fn talk_changed(&mut self) {
        let organizer = self.invitation.organizer();
        let State::Inside(inside) = &mut self.state else { return };
        let talk = talk_leaves(inside, organizer);
        let keys_of_speakers: Vec<Vec<u8>> = if talk.is_some() {
            admission::speakers(&inside.group).ok().flatten().unwrap_or_default()
        } else {
            Vec::new()
        };
        // Lower the hands of members that left or have the word.
        let group = &inside.group;
        inside.hands.retain(|key| {
            talk.is_some()
                && !keys_of_speakers.contains(key)
                && group.members().any(|member| &member.signature_key == key)
        });
        if talk.is_none() {
            inside.hand_up = false;
        }
        let own_key = group.member_at(group.own_leaf_index()).map(|member| member.signature_key);
        if own_key.is_some_and(|key| keys_of_speakers.contains(&key)) {
            inside.hand_up = false;
        }
        let own = group.own_leaf_index();
        let mut hands: Vec<u32> = group
            .members()
            .filter(|member| {
                inside.hands.contains(&member.signature_key)
                    || (inside.hand_up && member.index == own)
            })
            .map(|member| member.index.u32())
            .collect();
        hands.sort_unstable();
        if talk != inside.told_talk {
            inside.told_talk.clone_from(&talk);
            self.out.push_back(Output::Talk(talk));
        }
        let State::Inside(inside) = &mut self.state else { return };
        if hands != inside.told_hands {
            inside.told_hands.clone_from(&hands);
            self.out.push_back(Output::Hands(hands));
        }
    }

    fn leave_welcome(
        &mut self,
        member: MemberId,
        welcome: Vec<u8>,
        next: &DeliveryKey,
        before: &[LeafNodeIndex],
    ) {
        let grouped = self.max_members > TWO;
        let present = self.present.contains(&member);
        let State::Inside(inside) = &mut self.state else { return };
        let leaf = if grouped {
            inside.group.members().map(|m| m.index).find(|leaf| !before.contains(leaf))
        } else {
            other_leaf(&inside.group)
        };
        let Some(leaf) = leaf else { return self.fail(Failure::Broken) };
        // Its leaf is removed by a later commit.
        if !present {
            if grouped {
                inside.stale.push(leaf);
            }
            return;
        }
        inside.peers.retain(|peer| peer.member != member);
        inside.peers.push(Peer { member, leaf, secured: false });
        self.knocking.remove(&member);
        let epoch = inside.group.epoch().as_u64();
        let signed = self.provider.rand().random_array().ok().and_then(|id| {
            let signature = next.welcome(self.invitation.room(), epoch, &id, &welcome).ok()?;
            Some((id, signature))
        });
        let Some((id, signature)) = signed else { return self.fail(Failure::Broken) };
        inside.leaving_welcome = Some((member, id));
        self.out.push_back(Output::LeaveWelcome { id, welcome, signature });
    }

    fn abandon_commit(&mut self) {
        let State::Inside(inside) = &mut self.state else { return };
        inside.pending = None;
        if inside.group.clear_pending_commit(self.provider.storage()).is_err() {
            self.fail(Failure::Broken);
        }
    }

    fn commit_change(&mut self, change: Result<Change, admission::Error>, what: Pending) {
        let State::Inside(inside) = &mut self.state else { return };
        let Ok(Change { commit, delivery }) = change else { return self.fail(Failure::Broken) };
        let Submission { from_epoch, next_key, signature, .. } = delivery;
        inside.pending = Some(what);
        self.out.push_back(Output::Commit { from_epoch, commit, next_key, signature });
    }

    fn commit_exclusion(&mut self, _now: u64) {
        let grouped = self.max_members > TWO;
        let me = self.me;
        // In an organizer's room only the organizer changes the membership.
        let closed = self.invitation.organizer().is_some();
        let organizes = self.organizes();
        let State::Inside(inside) = &mut self.state else { return };
        if !inside.claimed || !free(inside) {
            return;
        }
        let excluded =
            inside.peers.iter().copied().find(|peer| inside.excluding == Some(peer.member));
        if let Some(peer) = excluded {
            let change =
                admission::exclude(&self.provider, &self.member, &mut inside.group, peer.leaf);
            return self.commit_change(change, Pending::Exclude);
        }
        // The lowest remaining member removes those that left; a competing commit loses and has
        // nothing left to do.
        let group = &inside.group;
        inside.stale.retain(|leaf| group.member_at(*leaf).is_some());
        let lowest = me.is_some_and(|me| {
            inside.peers.iter().filter(|peer| peer.secured).all(|peer| peer.member > me)
        });
        let clears = if closed { organizes } else { lowest };
        if grouped && clears && !inside.stale.is_empty() {
            let stale = inside.stale.clone();
            let change = admission::clear(&self.provider, &self.member, &mut inside.group, &stale);
            return self.commit_change(change, Pending::Clear);
        }
        // The speakers change in a separate commit made by the organizer.
        if let Some(speakers) = inside.giving.take() {
            let change = admission::give_word(
                &self.provider,
                &self.member,
                &mut inside.group,
                speakers.as_deref(),
            );
            // A list the group refuses is dropped without ending the stay.
            if change.is_ok() {
                self.commit_change(change, Pending::Word(speakers));
            }
        }
    }

    /// Whether the own key may be renewed now.
    fn can_renew(&self, inside: &Inside) -> bool {
        inside.claimed && free(inside) && inside.peers.iter().any(|peer| peer.secured)
    }

    fn commit_refresh(&mut self) {
        let State::Inside(inside) = &mut self.state else { return };
        let change = admission::refresh(&self.provider, &self.member, &mut inside.group);
        self.commit_change(change, Pending::Refresh);
    }

    fn told(&mut self, now: u64, from: MemberId, message: &[u8]) {
        let grouped = self.max_members > TWO;
        let me = self.me;
        let present = self.present.contains(&from);
        let State::Inside(inside) = &mut self.state else { return };
        let Ok(said) = admission::hear(&self.provider, &mut inside.group, message) else { return };
        let Ok(letter) = Letter::decode(&said.bytes) else { return };
        // A message counts only if signer, server and sender agree and it is addressed here.
        if letter.from != from || me != Some(letter.to) {
            return;
        }
        let own = inside.group.own_leaf_index();
        let known = inside.peers.iter().position(|peer| peer.member == from);
        let mut changed = false;
        let mut greet = false;
        let mut shown = false;
        let organizer = self.invitation.organizer();
        match (letter.words, known) {
            (Words::Joined, Some(at)) => {
                if let Some(peer) = inside.peers.get_mut(at)
                    && peer.leaf == said.from
                    && !peer.secured
                {
                    peer.secured = true;
                    inside.talked_at = now;
                    self.out.push_back(Output::Secured { member: from, offer: true });
                    changed = true;
                }
            }
            // A group member not yet known shows the keys by greeting inside the group.
            (Words::Joined, None) if grouped && present && said.from != own => {
                inside.peers.push(Peer { member: from, leaf: said.from, secured: true });
                inside.talked_at = now;
                self.out.push_back(Output::Secured { member: from, offer: true });
                changed = true;
                greet = true;
            }
            (Words::Hand(up), Some(at))
                if inside
                    .peers
                    .get(at)
                    .is_some_and(|peer| peer.leaf == said.from && peer.secured) =>
            {
                let key = inside.group.member_at(said.from).map(|member| member.signature_key);
                let speakers = admission::speakers(&inside.group).ok().flatten();
                // Accepted only in talk mode and from a member without the word.
                if let (Some(key), Some(speakers)) = (key, speakers)
                    && !speakers.contains(&key)
                    && Some(key.as_slice()) != organizer.map(|k| k.as_slice())
                {
                    inside.talked_at = now;
                    let was = inside.hands.contains(&key);
                    if up {
                        inside.hands.insert(key);
                    } else {
                        inside.hands.remove(&key);
                    }
                    shown = was != up;
                }
            }
            (Words::Signal(negotiation, signal), Some(at))
                if inside
                    .peers
                    .get(at)
                    .is_some_and(|peer| peer.leaf == said.from && peer.secured) =>
            {
                inside.talked_at = now;
                self.out.push_back(Output::Heard { from, negotiation, signal });
            }
            _ => {}
        }
        if greet {
            self.greet(now, from);
        }
        if changed {
            // A newly secured member is told of the raised hand.
            if let State::Inside(inside) = &mut self.state
                && inside.hand_up
            {
                inside.hand_owed.insert(from);
            }
            self.say_owed(now);
            self.roster();
        } else if shown {
            self.talk_changed();
        }
    }

    fn say(&mut self, now: u64, to: MemberId, words: Words) {
        let (State::Inside(inside), Some(from)) = (&mut self.state, self.me) else { return };
        let Some(letter) = (Letter { from, to, words }).encode() else { return };
        match admission::say(&self.provider, &self.member, &mut inside.group, &letter) {
            Ok(sealed) => {
                inside.talked_at = now;
                self.send(to, &Passed::Group(&sealed));
            }
            // Too large to carry: dropped, and the negotiation times out.
            Err(admission::Error::TooLarge) => {}
            Err(_) => self.fail(Failure::Broken),
        }
    }

    /// Seals messages that waited for the group.
    fn say_waiting(&mut self, now: u64) {
        let State::Inside(inside) = &mut self.state else { return };
        if inside.pending.is_some() {
            return;
        }
        for (to, negotiation, signal) in std::mem::take(&mut inside.waiting) {
            self.say(now, to, Words::Signal(negotiation, signal));
        }
        self.say_owed(now);
    }
}

/// Leaves that may speak in talk mode, or `None` while everyone may.
fn talk_leaves(inside: &Inside, organizer: Option<&[u8; 32]>) -> Option<Vec<u32>> {
    let speakers = admission::speakers(&inside.group).ok().flatten()?;
    let mut leaves: Vec<u32> = inside
        .group
        .members()
        .filter(|member| {
            speakers.contains(&member.signature_key)
                || organizer.is_some_and(|key| member.signature_key == key.as_slice())
        })
        .map(|member| member.index.u32())
        .collect();
    leaves.sort_unstable();
    Some(leaves)
}

/// The other leaf in a group of two.
fn other_leaf(group: &MlsGroup) -> Option<LeafNodeIndex> {
    if group.members().count() != TWO {
        return None;
    }
    let own = group.own_leaf_index();
    group.members().map(|member| member.index).find(|leaf| *leaf != own)
}

/// Whether a commit may be sent: none is pending and no Welcome is on its way
/// ([`Room::welcome_left`]).
fn free(inside: &Inside) -> bool {
    inside.pending.is_none() && inside.leaving_welcome.is_none()
}

/// Keeps a commit that arrived before the Welcome, dropping the oldest beyond the limit.
fn keep_early(early: &mut Vec<(u64, Vec<u8>)>, epoch: u64, commit: &[u8]) {
    if commit.len() > MAX_EARLY_BYTES {
        return;
    }
    early.push((epoch, commit.to_vec()));
    let mut bytes: usize = early.iter().map(|(_, kept)| kept.len()).sum();
    while early.len() > MAX_EARLY_COMMITS || bytes > MAX_EARLY_BYTES {
        let (_, dropped) = early.remove(0);
        bytes -= dropped.len();
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_EARLY_BYTES, MAX_EARLY_COMMITS, keep_early};

    fn epochs(early: &[(u64, Vec<u8>)]) -> Vec<u64> {
        early.iter().map(|(epoch, _)| *epoch).collect()
    }

    #[test]
    fn a_commit_of_a_few_megabytes_is_kept_until_the_welcome() {
        let mut early = Vec::new();
        keep_early(&mut early, 1, &vec![0; 4 * 1024 * 1024]);
        assert_eq!(epochs(&early), [1]);
    }

    #[test]
    fn commits_heard_before_the_welcome_are_kept_newest_within_their_count() {
        let mut early = Vec::new();
        for epoch in 0..20 {
            keep_early(&mut early, epoch, &[7; 10]);
        }
        let newest: Vec<u64> = (12..20).collect();
        assert_eq!(MAX_EARLY_COMMITS, 8);
        assert_eq!(epochs(&early), newest);
    }

    #[test]
    fn commits_heard_before_the_welcome_are_kept_within_their_bytes() {
        // Two halves of the limit both fit; one more byte drops the oldest.
        let half = vec![0; MAX_EARLY_BYTES / 2];
        let mut early = Vec::new();
        keep_early(&mut early, 1, &half);
        keep_early(&mut early, 2, &half);
        assert_eq!(epochs(&early), [1, 2]);
        keep_early(&mut early, 3, &[1]);
        assert_eq!(epochs(&early), [2, 3]);
        // A commit that needs both removed remains alone.
        let mut early = Vec::new();
        keep_early(&mut early, 1, &half);
        keep_early(&mut early, 2, &half);
        keep_early(&mut early, 3, &vec![0; MAX_EARLY_BYTES / 2 + 1]);
        assert_eq!(epochs(&early), [3]);
        // A commit of exactly the limit is kept; a larger one is not.
        let mut early = Vec::new();
        keep_early(&mut early, 1, &vec![0; MAX_EARLY_BYTES + 1]);
        assert!(early.is_empty());
        keep_early(&mut early, 2, &vec![0; MAX_EARLY_BYTES]);
        assert_eq!(epochs(&early), [2]);
    }
}
