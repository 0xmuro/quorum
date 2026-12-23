// SPDX-License-Identifier: AGPL-3.0-only
#![allow(
    clippy::indexing_slicing,
    clippy::unwrap_used,
    clippy::cast_precision_loss,
    reason = "a test reports failure by panicking; counts here are small"
)]

use super::*;
use proptest::prelude::*;
use std::collections::BTreeSet;

/// Widest gap of `0..count` (cyclic) without any of `taken`, in even shares.
fn widest(mut taken: Vec<usize>, count: usize) -> f64 {
    taken.sort_unstable();
    let share = count as f64 / taken.len() as f64;
    let wrap = taken[0] + count - taken[taken.len() - 1];
    let inner = taken.windows(2).map(|pair| pair[1] - pair[0]).max().unwrap_or(0);
    inner.max(wrap) as f64 / share
}

fn seats(count: u32) -> Vec<Seat> {
    (0..count).map(|leaf| Seat { leaf, capable: false }).collect()
}

fn first_at(group: &[Seat], epoch: u64) -> u32 {
    group.iter().find(|s| turn(group, s.leaf, epoch, &[]) == Some(0)).unwrap().leaf
}

#[test]
fn a_call_renews_every_ten_minutes_and_a_crowd_one_key_in_half_a_minute() {
    for members in 1..=20 {
        assert_eq!(renew_after(members), REKEY_AFTER_MS, "{members}");
    }
    assert_eq!(renew_after(21), 21 * REKEY_SPACING_MS);
    // 3000 members: each renews once in 25 hours, the group every 30 seconds.
    assert_eq!(renew_after(3000), 90_000_000);
    assert_eq!(renew_after(usize::MAX), u64::MAX);
}

#[test]
fn the_places_are_all_taken_once_and_spread_from_the_start() {
    assert_eq!((0..8).map(|i| place(i, 8)).collect::<Vec<_>>(), [0, 4, 2, 6, 1, 5, 3, 7]);
    for count in 1..=200 {
        let mut order = vec![usize::MAX; count];
        for index in 0..count {
            order[place(index, count)] = index;
        }
        assert!(order.iter().all(|index| *index < count), "{count}");
        for first in 1..=count {
            let wide = widest(order[..first].to_vec(), count);
            assert!(wide < 2.0, "{first} of {count}: {wide}");
        }
    }
}

/// The order is fixed, so every client finds the same member.
#[test]
fn the_turn_starts_at_the_same_member_in_every_client() {
    let first = |count, epochs: core::ops::Range<u64>| {
        let group = seats(count);
        epochs.map(|epoch| first_at(&group, epoch)).collect::<Vec<_>>()
    };
    assert_eq!(first(8, 0..8), [0, 4, 2, 6, 1, 5, 3, 7]);
    assert_eq!(first(5, 0..8), [0, 2, 1, 3, 0, 3, 1, 4]);
    // Turns follow leaf order from the epoch's start.
    let group = seats(8);
    let turns: Vec<_> = (0..8).map(|leaf| turn(&group, leaf, 1, &[]).unwrap()).collect();
    assert_eq!(turns, [4, 5, 6, 7, 0, 1, 2, 3]);
}

/// Successive epochs give turns to distant members, from any starting epoch.
#[test]
fn the_turn_moves_over_the_whole_tree_with_the_epochs() {
    for count in [2usize, 3, 7, 16, 31, 64, 100, 128, 255, 300] {
        let group = seats(u32::try_from(count).unwrap());
        let first: Vec<_> = (0..300).map(|epoch| first_at(&group, epoch) as usize).collect();
        for run in [2usize, 3, 5, 8, 13, 16, 32, 64] {
            if run > count {
                continue;
            }
            for window in first.windows(run) {
                let wide = widest(window.to_vec(), count);
                assert!(wide < 3.2, "{run} epochs of {count}: {wide} {window:?}");
            }
        }
    }
    // Control: neighbours would exceed the bound.
    assert!(widest((0..16).collect(), 300) > 3.2);
}

proptest! {
    /// Present members have a turn, capable ones first; departed ones none.
    #[test]
    fn every_member_present_has_one_turn(
        capable in proptest::collection::vec(any::<bool>(), 1..40),
        gone in proptest::collection::btree_set(0u32..80, 0..10),
        epoch in any::<u64>(),
    ) {
        // Every other leaf blank, as after removals.
        let group: Vec<_> = capable
            .iter()
            .zip(0u32..)
            .map(|(capable, i)| Seat { leaf: i * 2, capable: *capable })
            .collect();
        let away: Vec<_> = gone.into_iter().collect();
        let mut turns = BTreeSet::new();
        let mut present = 0;
        let capable_present =
            group.iter().filter(|s| s.capable && !away.contains(&s.leaf)).count();
        for seat in &group {
            let turn = turn(&group, seat.leaf, epoch, &away);
            if away.contains(&seat.leaf) {
                prop_assert_eq!(turn, None);
                continue;
            }
            present += 1;
            let turn = turn.unwrap();
            prop_assert_eq!(turn < capable_present, seat.capable);
            turns.insert(turn);
        }
        prop_assert_eq!(turns.into_iter().collect::<Vec<_>>(), (0..present).collect::<Vec<_>>());
        prop_assert_eq!(turn(&group, 1, epoch, &away), None);
    }
}

const PATH: Committed = Committed { by: u32::MAX, added: false, renewed: true };

fn member(me: u32, count: u32, epoch: u64) -> Duties {
    Duties::new(1_000, me, epoch, seats(count))
}

/// The member on turn and the next.
fn first_two(count: u32, epoch: u64, away: &[u32]) -> (u32, u32) {
    let group = seats(count);
    let at = |wanted| {
        group.iter().find(|s| turn(&group, s.leaf, epoch, away) == Some(wanted)).unwrap().leaf
    };
    (at(0), at(1))
}

#[test]
fn those_who_left_are_removed_at_once_by_one_and_a_little_later_by_the_next() {
    let (first, second) = first_two(5, 7, &[3]);
    let mut one = member(first, 5, 7);
    let mut other = member(second, 5, 7);
    for duties in [&mut one, &mut other] {
        duties.left(2_000, 3);
        duties.left(2_500, 3);
        duties.left(2_600, 99);
    }
    assert_eq!(one.deadline(), Some(2_000));
    assert_eq!(one.due(1_999), None);
    assert_eq!(one.due(2_000), Some(Duty::Remove(vec![3])));
    assert_eq!((one.due(9_000), one.deadline()), (None, None), "a commit of ours is out");
    assert_eq!(other.due(2_000 + REMOVE_TAKEOVER_MS - 1), None);
    assert_eq!(other.due(2_000 + REMOVE_TAKEOVER_MS), Some(Duty::Remove(vec![3])));
    // Its removal commit arrives, so nothing is left to do.
    let left: Vec<_> = seats(5).into_iter().filter(|s| s.leaf != 3).collect();
    one.committed(9_000, 8, left, PATH);
    assert!(one.deadline().is_none_or(|due| due > 600_000), "only the renewal is left");
}

#[test]
fn a_member_cannot_be_told_that_it_has_left_itself() {
    let mut duties = member(2, 4, 0);
    duties.left(2_000, 2);
    assert_eq!(duties.due(500_000), None);
}

#[test]
fn the_first_of_a_batch_heals_it_a_few_stand_ready_and_a_call_has_none() {
    let crowd = u32::try_from(SMALL_GROUP).unwrap() + 1;
    for place in 0..=HEAL_BACKUPS + 1 {
        let mut duties = member(1, crowd, 3);
        duties.came_in_batch(5_000, place);
        let wait = u64::try_from(place).unwrap() * HEAL_TAKEOVER_MS;
        if place <= HEAL_BACKUPS {
            assert_eq!(duties.deadline(), Some(5_000 + wait), "{place}");
            assert_eq!(duties.due(5_000 + wait), Some(Duty::Heal));
        } else {
            assert_eq!(duties.due(500_000), None, "{place}");
        }
    }
    let mut call = member(1, crowd - 1, 3);
    call.came_in_batch(5_000, 0);
    assert_eq!(call.due(500_000), None);
}

#[test]
fn a_path_of_another_stands_the_backup_down() {
    let mut duties = member(1, 20, 3);
    duties.came_in_batch(5_000, 1);
    // A commit without a path heals nothing.
    duties.committed(5_100, 4, seats(20), Committed { by: 0, added: true, renewed: false });
    assert_eq!(duties.deadline(), Some(5_000 + HEAL_TAKEOVER_MS));
    duties.committed(5_200, 5, seats(20), PATH);
    assert_eq!(duties.due(500_000), None);
}

#[test]
fn newcomers_are_committed_in_turn_until_a_commit_lets_somebody_in() {
    let (first, second) = first_two(30, 4, &[]);
    let mut one = member(first, 30, 4);
    let mut other = member(second, 30, 4);
    one.newcomers(2_000);
    one.newcomers(8_000);
    other.newcomers(2_000);
    assert_eq!(other.deadline(), Some(2_000 + ADMIT_TAKEOVER_MS));
    assert_eq!(one.due(2_000), Some(Duty::Admit));
    other.committed(2_100, 5, seats(31), Committed { by: first, added: true, renewed: false });
    assert!(other.deadline().is_none_or(|due| due > 600_000), "only the renewal is left");
    // Refused with no following commit: the job remains.
    one.abandoned();
    assert_eq!(one.due(2_200), Some(Duty::Admit));
}

#[test]
fn removing_comes_before_healing_and_healing_before_admitting() {
    let (first, _) = first_two(20, 0, &[19]);
    let mut duties = member(first, 20, 0);
    duties.came_in_batch(2_000, 0);
    duties.newcomers(2_000);
    duties.left(2_000, 19);
    assert_eq!(duties.due(2_000), Some(Duty::Remove(vec![19])));
    duties.abandoned();
    duties.away.clear();
    assert_eq!(duties.due(2_000), Some(Duty::Heal));
    duties.abandoned();
    duties.heal_at = None;
    assert_eq!(duties.due(2_000), Some(Duty::Admit));
}

#[test]
fn keys_that_grew_old_together_are_renewed_one_at_a_time() {
    // A call of two: ten minutes, the second half a minute later.
    let mut first = member(0, 2, 1);
    let mut second = member(1, 2, 1);
    assert_eq!(first.deadline(), Some(1_000 + REKEY_AFTER_MS));
    assert_eq!(second.deadline(), Some(1_000 + REKEY_AFTER_MS + REKEY_SPACING_MS));
    assert_eq!(first.due(1_000 + REKEY_AFTER_MS), Some(Duty::Renew));
    // Another's commit does not renew the own key; an own commit does.
    second.committed(700_000, 2, seats(2), Committed { by: 0, added: false, renewed: true });
    assert_eq!(second.due(1_000 + REKEY_AFTER_MS + REKEY_SPACING_MS), Some(Duty::Renew));
    first.committed(700_000, 2, seats(2), Committed { by: 0, added: false, renewed: true });
    assert_eq!(first.deadline(), Some(700_000 + REKEY_AFTER_MS));
    // Alone there is nothing to renew for.
    assert_eq!(member(0, 1, 0).deadline(), None);
    // In a large group one key falls due every half minute.
    let mut due: Vec<_> = (0..100).map(|me| member(me, 100, 0).deadline().unwrap()).collect();
    due.sort_unstable();
    assert_eq!(due[0], 1_000 + renew_after(100));
    assert!(due.windows(2).all(|pair| pair[1] - pair[0] == REKEY_SPACING_MS));
}
