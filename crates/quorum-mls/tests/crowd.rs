// SPDX-License-Identifier: AGPL-3.0-only
//! Large group rules on real MLS groups with the post-quantum hybrid suite: what batches,
//! departures and a crowd of 300 cost and do. `quorum_core::group` decides who commits, as in a
//! client.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    reason = "a test reports failure by panicking; the workspace lints still bind the library"
)]

use openmls::prelude::tls_codec::Serialize as _;
use openmls::prelude::*;
use openmls_libcrux_crypto::Provider;
use openmls_traits::OpenMlsProvider;
use quorum_core::group::{self, Duties, Seat};
use quorum_invite::{Invitation, RANDOM_LEN};
use quorum_mls::Member;
use quorum_mls::admission::{self, Applied, Challenges, Error};
use quorum_proto::limits::MAX_BATCH_MEMBERS;

fn invitation() -> Invitation {
    Invitation::new(&[7; RANDOM_LEN])
}

struct Party {
    provider: Provider,
    member: Member,
    group: Option<MlsGroup>,
}

impl Party {
    fn new() -> Self {
        let provider = Provider::new().unwrap();
        let member = Member::new(&provider).unwrap();
        Self { provider, member, group: None }
    }

    fn founder(capable: bool) -> Self {
        let mut party = Self::new();
        let credential = party.member.credential();
        let group = admission::create_as(
            &party.provider,
            &party.member,
            credential,
            &invitation(),
            capable,
        );
        party.group = Some(group.unwrap());
        party
    }

    fn package(&self, capable: bool) -> KeyPackage {
        let credential = self.member.credential();
        admission::key_package(&self.provider, &self.member, credential, capable)
            .unwrap()
            .key_package()
            .clone()
    }

    fn group(&mut self) -> &mut MlsGroup {
        self.group.as_mut().unwrap()
    }

    /// Commits and merges a batch as after service acceptance; returns the commit and Welcome.
    fn add_batch(&mut self, packages: Vec<KeyPackage>) -> Result<(Vec<u8>, Vec<u8>), Error> {
        let group = self.group.as_mut().unwrap();
        let addition =
            admission::add_batch(&self.provider, &self.member, group, &invitation(), packages)?;
        group.merge_pending_commit(&self.provider).unwrap();
        Ok((addition.commit, addition.welcome))
    }

    fn join(&mut self, welcome: &[u8]) -> usize {
        let (group, place) = admission::join_batch(&self.provider, &invitation(), welcome).unwrap();
        self.group = Some(group);
        place
    }

    fn receive(&mut self, commit: &[u8]) -> Result<Applied, Error> {
        let group = self.group.as_mut().unwrap();
        admission::receive_commit(&self.provider, group, &invitation(), commit)
    }

    fn refresh(&mut self) -> Vec<u8> {
        let group = self.group.as_mut().unwrap();
        let change = admission::refresh(&self.provider, &self.member, group).unwrap();
        group.merge_pending_commit(&self.provider).unwrap();
        change.commit
    }

    fn clear(&mut self, who: &[LeafNodeIndex]) -> Result<Vec<u8>, Error> {
        let group = self.group.as_mut().unwrap();
        let change = admission::clear(&self.provider, &self.member, group, who)?;
        group.merge_pending_commit(&self.provider).unwrap();
        Ok(change.commit)
    }

    fn leaf(&mut self) -> LeafNodeIndex {
        self.group().own_leaf_index()
    }

    /// Secret shared by the current epoch.
    fn shared(&mut self) -> Vec<u8> {
        let group = self.group.as_ref().unwrap();
        let exported = group.export_secret(self.provider.crypto(), "test", &[], 32).unwrap();
        exported.as_slice().to_vec()
    }
}

#[test]
fn a_batch_is_one_commit_without_a_path_and_one_welcome_that_lets_all_of_it_in() {
    let mut founder = Party::founder(false);
    let mut early = Party::new();
    let (_, welcome) = founder.add_batch(vec![early.package(false)]).unwrap();
    assert_eq!(early.join(&welcome), 0);

    let mut batch: Vec<Party> = (0..5).map(|_| Party::new()).collect();
    // The third and fifth declare capable devices.
    let packages = batch.iter().zip(0..).map(|(p, i)| p.package(i == 2 || i == 4)).collect();
    let (commit, welcome) = founder.add_batch(packages).unwrap();
    let applied = early.receive(&commit).unwrap();
    assert_eq!(
        applied,
        Applied {
            by: founder.leaf(),
            added: true,
            renewed: false,
            excluded: false,
            removed_us: false
        }
    );
    // The same bytes admit each, and each learns its place, capable ones first.
    let places: Vec<usize> = batch.iter_mut().map(|party| party.join(&welcome)).collect();
    assert_eq!(places, [2, 3, 0, 4, 1]);
    let shared = founder.shared();
    assert!(batch.iter_mut().all(|party| party.shared() == shared) && early.shared() == shared);
    let capable: Vec<bool> = admission::seats(founder.group()).map(|(_, c)| c).collect();
    assert_eq!(capable, [false, false, true, true, false, false, false]);
}

#[test]
fn a_founder_can_say_its_device_is_capable() {
    let mut founder = Party::founder(true);
    assert_eq!(admission::seats(founder.group()).collect::<Vec<_>>(), [(founder.leaf(), true)]);
}

#[test]
fn a_package_that_would_spoil_the_batch_is_left_out() {
    let mut founder = Party::founder(false);
    let member = Party::new();
    let (_, welcome) = founder.add_batch(vec![member.package(false)]).unwrap();
    let (one, two) = (Party::new(), Party::new());
    let packages = vec![
        one.package(false),
        // A repeated member and one already in the group.
        one.package(false),
        member.package(false),
        two.package(false),
    ];
    founder.add_batch(packages).unwrap();
    assert_eq!(founder.group().members().count(), 4);
    // With nothing to add there is no commit.
    assert_eq!(founder.add_batch(vec![two.package(false)]).unwrap_err(), Error::NotAccepted);
    assert!(!welcome.is_empty());
}

#[test]
fn a_batch_has_an_end_and_a_member_can_challenge_all_of_it() {
    let mut founder = Party::founder(false);
    let package = Party::new().package(false);
    let too_many = vec![package.clone(); MAX_BATCH_MEMBERS + 1];
    assert_eq!(founder.add_batch(too_many).unwrap_err(), Error::TooLarge);
    // A full batch is accepted; the same package repeated is added once.
    founder.add_batch(vec![package; MAX_BATCH_MEMBERS]).unwrap();
    assert_eq!(founder.group().members().count(), 2);
    // Challenges of two batches stay open at once.
    let mut challenges = Challenges::new();
    let first = challenges.give(&founder.provider, 0).unwrap();
    for _ in 1..2 * MAX_BATCH_MEMBERS {
        challenges.give(&founder.provider, 0).unwrap();
    }
    let newcomer = Party::new();
    let package = newcomer.package(false);
    let request = admission::seal_request(
        &newcomer.provider,
        &newcomer.member,
        &invitation(),
        &first,
        &package,
    )
    .unwrap();
    let opened =
        admission::open_request(&founder.provider, &invitation(), &mut challenges, 0, &request);
    assert!(opened.is_ok(), "{opened:?}");
}

#[test]
fn clearing_away_one_who_left_is_not_an_exclusion_and_cannot_be_dressed_up() {
    let mut founder = Party::founder(false);
    let (mut stays, mut goes) = (Party::new(), Party::new());
    let (_, welcome) = founder.add_batch(vec![stays.package(false), goes.package(false)]).unwrap();
    stays.join(&welcome);
    goes.join(&welcome);
    let gone = goes.leaf();
    assert_eq!(
        founder.clear(&[founder.group.as_ref().unwrap().own_leaf_index()]).unwrap_err(),
        Error::NotAccepted
    );

    let commit = founder.clear(&[gone]).unwrap();
    let seen = stays.receive(&commit).unwrap();
    assert!(seen.renewed && !seen.excluded && !seen.added && !seen.removed_us);
    let theirs = goes.receive(&commit).unwrap();
    assert!(theirs.removed_us && !theirs.excluded);
    assert_eq!(founder.clear(&[gone]).unwrap_err(), Error::Rejected, "nobody is there");

    // A mark on a commit that does something else, or another mark, is refused.
    for (aad, remove) in [(&b"quorum departed v1"[..], false), (b"quorum departed v2", true)] {
        let who = stays.leaf();
        let group = founder.group.as_mut().unwrap();
        let bundle = group
            .commit_builder()
            .propose_removals(remove.then_some(who))
            .force_self_update(true)
            .with_aad(aad.to_vec())
            .load_psks(founder.provider.storage())
            .unwrap()
            .build(founder.provider.rand(), founder.provider.crypto(), &founder.member, |_| true)
            .unwrap()
            .stage_commit(&founder.provider)
            .unwrap();
        let commit = bundle.into_commit().tls_serialize_detached().unwrap();
        group.clear_pending_commit(founder.provider.storage()).unwrap();
        assert_eq!(stays.receive(&commit).unwrap_err(), Error::NotAccepted, "{aad:?}");
    }
    // An unmarked removal of the same member is an exclusion.
    let who = stays.leaf();
    let group = founder.group.as_mut().unwrap();
    let excluded = admission::exclude(&founder.provider, &founder.member, group, who).unwrap();
    assert!(stays.receive(&excluded.commit).unwrap().excluded);
}

/// A group filling in batches. A member is brought up to date only when it must act, which gives
/// the same state much faster.
struct Crowd {
    parties: Vec<Party>,
    /// Per party: its Welcome and the number of commits applied.
    welcomes: Vec<Option<(std::rc::Rc<Vec<u8>>, usize)>>,
    applied: Vec<usize>,
    log: Vec<Vec<u8>>,
    /// Per party: leaf and key age.
    leaves: Vec<u32>,
    since: Vec<u64>,
    seats: Vec<Seat>,
    epoch: u64,
    delivered: u64,
}

impl Crowd {
    fn new() -> Self {
        let founder = Party::founder(true);
        Self {
            parties: vec![founder],
            welcomes: vec![None],
            applied: vec![0],
            log: Vec::new(),
            leaves: vec![0],
            since: vec![0],
            seats: vec![Seat { leaf: 0, capable: true }],
            epoch: 0,
            delivered: 0,
        }
    }

    /// Joins party `who` and brings it to the current epoch.
    fn up_to_date(&mut self, who: usize) -> &mut Party {
        if self.parties[who].group.is_none() {
            let (welcome, at) = self.welcomes[who].clone().unwrap();
            self.parties[who].join(&welcome);
            self.applied[who] = at;
        }
        while self.applied[who] < self.log.len() {
            let commit = self.log[self.applied[who]].clone();
            self.parties[who].receive(&commit).unwrap();
            self.applied[who] += 1;
        }
        &mut self.parties[who]
    }

    fn publish(&mut self, by: usize, commit: Vec<u8>) -> usize {
        let size = commit.len();
        self.delivered += size as u64 * self.seats.len() as u64;
        self.log.push(commit);
        self.applied[by] = self.log.len();
        self.epoch += 1;
        size
    }

    fn party_at(&self, leaf: u32) -> usize {
        self.leaves.iter().position(|l| *l == leaf).unwrap()
    }

    /// Party whose turn the rules give.
    fn on_turn(&self, away: &[u32]) -> usize {
        let first = self
            .seats
            .iter()
            .find(|s| group::turn(&self.seats, s.leaf, self.epoch, away) == Some(0))
            .unwrap();
        self.party_at(first.leaf)
    }

    /// A batch of `count` newcomers, one in ten capable.
    fn batch(&mut self, now: u64, count: usize, heal: bool) {
        let first = self.parties.len();
        let newcomers: Vec<Party> = (0..count).map(|_| Party::new()).collect();
        let capable = |i: usize| i % 10 == 3;
        let packages =
            newcomers.iter().enumerate().map(|(i, p)| p.package(capable(i))).collect::<Vec<_>>();
        let by = self.on_turn(&[]);
        let (commit, welcome) = self.up_to_date(by).add_batch(packages).unwrap();
        // Without a path the commit grows with the batch, not the group.
        assert!(commit.len() <= (count + 2) * 3 * 1024, "{count} added: {}", commit.len());
        let members: Vec<_> = self.parties[by].group().members().collect();
        self.seats = admission::seats(self.parties[by].group())
            .map(|(leaf, capable)| Seat { leaf: leaf.u32(), capable })
            .collect();
        self.publish(by, commit);
        let welcome = std::rc::Rc::new(welcome);
        for party in newcomers {
            let key = party.member.credential().signature_key;
            let leaf = members.iter().find(|m| m.signature_key == key.as_slice()).unwrap();
            self.leaves.push(leaf.index.u32());
            self.parties.push(party);
            self.welcomes.push(Some((welcome.clone(), self.log.len())));
            self.applied.push(self.log.len());
            self.since.push(now);
        }
        // The first capable newcomer of the batch heals it.
        let healer = first + (0..count).find(|i| capable(*i)).unwrap_or(0);
        let place = {
            let (welcome, at) = self.welcomes[healer].clone().unwrap();
            self.applied[healer] = at;
            self.parties[healer].join(&welcome)
        };
        assert_eq!(place, 0, "the first capable newcomer is first");
        let mut duties = Duties::new(now, self.leaves[healer], self.epoch, self.seats.clone());
        duties.came_in_batch(now, place);
        let wants = duties.due(now) == Some(group::Duty::Heal);
        assert_eq!(wants, self.seats.len() > group::SMALL_GROUP);
        if heal && wants {
            let commit = self.up_to_date(healer).refresh();
            self.publish(healer, commit);
            self.since[healer] = now;
        }
    }

    /// Member whose key is renewed next, and when.
    fn next_renewal(&self) -> (u64, usize) {
        self.seats
            .iter()
            .map(|seat| {
                let who = self.party_at(seat.leaf);
                let duties =
                    Duties::new(self.since[who], seat.leaf, self.epoch, self.seats.clone());
                (duties.deadline().unwrap(), who)
            })
            .min()
            .unwrap()
    }
}

struct Cost {
    /// A member leaving once the group has filled.
    departure: usize,
    /// Sizes of the following key renewals.
    renewals: Vec<usize>,
    /// Bytes delivered while the group filled.
    ramp_bytes: u64,
    /// Including the departure and renewals.
    total_bytes: u64,
}

fn filled(members: usize, batch: usize, heal: bool) -> Crowd {
    let mut crowd = Crowd::new();
    let mut now = 0;
    while crowd.seats.len() < members {
        now += 10_000;
        let count = batch.min(members - crowd.seats.len());
        crowd.batch(now, count, heal);
    }
    crowd
}

/// Fills a group of `members` in batches of `batch`, then one leaves and `renewals` keys age.
fn crowd_of(members: usize, batch: usize, heal: bool, renewals: usize) -> Cost {
    let mut crowd = filled(members, batch, heal);
    let ramp_bytes = crowd.delivered;
    // The member whose turn it is removes one that never had to act.
    let gone = (1..crowd.parties.len()).find(|i| crowd.parties[*i].group.is_none()).unwrap();
    let leaf = crowd.leaves[gone];
    let by = crowd.on_turn(&[leaf]);
    let commit = crowd.up_to_date(by).clear(&[LeafNodeIndex::new(leaf)]).unwrap();
    crowd.seats.retain(|seat| seat.leaf != leaf);
    let departure = crowd.publish(by, commit);
    let sizes = (0..renewals)
        .map(|_| {
            let (due, who) = crowd.next_renewal();
            let commit = crowd.up_to_date(who).refresh();
            crowd.since[who] = due;
            crowd.publish(who, commit)
        })
        .collect();
    Cost { departure, renewals: sizes, ramp_bytes, total_bytes: crowd.delivered }
}

fn median(sizes: &[usize]) -> usize {
    let mut sorted = sizes.to_vec();
    sorted.sort_unstable();
    sorted[sorted.len() / 2]
}

/// Maximum commit size once a crowd of 300 filled: about 35 KiB with healing, over 200 KiB without.
const MOST: usize = 96 * 1024;

#[test]
fn in_a_crowd_of_300_the_commits_after_filling_stay_small() {
    let cost = crowd_of(300, 25, true, 3);
    assert!(cost.departure <= MOST, "{}", cost.departure);
    assert!(median(&cost.renewals) <= MOST, "{:?}", cost.renewals);
}

/// Control for the test above: healing keeps commits small.
#[test]
fn without_healing_the_batches_they_do_not() {
    let cost = crowd_of(300, 25, false, 3);
    assert!(cost.departure > MOST, "{}", cost.departure);
    assert!(median(&cost.renewals) > MOST, "{:?}", cost.renewals);
}

/// Crowd numbers for any size.
#[test]
#[ignore = "a measurement: CROWD=3000 BATCH=100 cargo test --release -p quorum-mls --test crowd -- --ignored --nocapture"]
fn measure() {
    let number =
        |name: &str, or| std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(or);
    let (members, batch) = (number("CROWD", 1000), number("BATCH", 50));
    for heal in [true, false] {
        if number("HEAL", 2) != 2 && heal != (number("HEAL", 2) == 1) {
            continue;
        }
        let cost = crowd_of(members, batch, heal, 40);
        let kib: Vec<_> = cost.renewals.iter().map(|size| size / 1024).collect();
        println!(
            "{members} in batches of {batch}, healed {heal}: filling {} MB, a departure then {} KiB, \
             40 renewals median {} KiB {kib:?}, all together {} MB",
            cost.ramp_bytes / 1_000_000,
            cost.departure / 1024,
            median(&cost.renewals) / 1024,
            cost.total_bytes / 1_000_000,
        );
    }
}
