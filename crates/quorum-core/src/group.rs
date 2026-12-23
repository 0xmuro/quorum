// SPDX-License-Identifier: AGPL-3.0-only
//! Who commits what in a group, and when.
//!
//! No clock or I/O: the host reports what it saw and asks what is due. Every member holds the same
//! tree and so derives the same order without messages or the server choosing. The member whose
//! turn it is acts; otherwise the next one does later. The delivery service still decides which
//! commit came first.
//!
//! The order spreads over the tree: from epoch to epoch the turn jumps to the other half, then
//! the quarters. A commit with a path keys the branches above its sender, so neighbouring senders
//! would leave the rest of the tree unkeyed and make later commits expensive.

/// Largest group treated as a call: its batches are not healed.
pub const SMALL_GROUP: usize = 8;
/// Age at which a member renews its key in a small group. Every member renews its own, since a
/// leaked key is followed through others' commits until its owner commits (RFC 9420 §16.6).
pub const REKEY_AFTER_MS: u64 = 600_000;
/// Minimum time between renewals in a large group, as every member receives each commit.
pub const REKEY_SPACING_MS: u64 = 30_000;
/// Time before the next member takes over removing departed members.
pub const REMOVE_TAKEOVER_MS: u64 = 3_000;
/// The same for healing a batch.
pub const HEAL_TAKEOVER_MS: u64 = 3_000;
/// The same for admitting newcomers; a large batch takes seconds to build.
pub const ADMIT_TAKEOVER_MS: u64 = 10_000;
/// Number of backup newcomers that can heal a batch after the first.
pub const HEAL_BACKUPS: usize = 2;

/// A member as its leaf describes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seat {
    /// Leaf index.
    pub leaf: u32,
    /// The device can carry heavy commits.
    pub capable: bool,
}

/// What a merged commit did, for scheduling duties.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Committed {
    /// Sender leaf.
    pub by: u32,
    /// It added members.
    pub added: bool,
    /// It carried a path, renewing the sender's key.
    pub renewed: bool,
}

/// A commit this member should make now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Duty {
    /// Remove these departed leaves.
    Remove(Vec<u32>),
    /// Renew the own key to key the branches of the batch this member joined with.
    Heal,
    /// Admit waiting newcomers.
    Admit,
    /// Renew an old key.
    Renew,
}

/// Maximum own key age in a group of `members`.
#[must_use]
pub fn renew_after(members: usize) -> u64 {
    let members = u64::try_from(members).unwrap_or(u64::MAX);
    members.saturating_mul(REKEY_SPACING_MS).max(REKEY_AFTER_MS)
}

/// Position of item `index` of `count` in the spreading order `0, count/2, count/4, …` (van der
/// Corput: index bits reversed).
fn place(index: usize, count: usize) -> usize {
    let Some(width) = count.checked_next_power_of_two().filter(|width| *width > 1) else {
        return 0;
    };
    let shift = usize::BITS - width.trailing_zeros();
    let key = |i: usize| i.reverse_bits() >> shift;
    let own = key(index);
    (0..count).filter(|other| key(*other) < own).count()
}

/// Which of `count` members, in leaf order, starts at `epoch`. Over consecutive epochs the widest
/// gap between starts is under 3.2 even shares (tested).
fn start(epoch: u64, count: usize) -> usize {
    let share = u128::from(epoch.reverse_bits()) * u128::try_from(count).unwrap_or(0);
    usize::try_from(share >> u64::BITS).unwrap_or(0)
}

/// Number of members ahead of `me` at `epoch`; `None` if `me` is not in `seats` or is in `away`.
/// Capable members go first, from the epoch's start in leaf order, then the others, so someone
/// always has a turn.
#[must_use]
pub fn turn(seats: &[Seat], me: u32, epoch: u64, away: &[u32]) -> Option<usize> {
    let here = |seat: &&Seat| !away.contains(&seat.leaf);
    let mine = seats.iter().filter(here).find(|seat| seat.leaf == me)?.capable;
    let alike = |seat: &&Seat| here(seat) && seat.capable == mine;
    let count = seats.iter().filter(alike).count();
    let index = seats.iter().filter(alike).filter(|seat| seat.leaf < me).count();
    let own = (index + count - start(epoch, count)).checked_rem(count)?;
    let ahead = if mine { 0 } else { seats.iter().filter(|s| here(s) && s.capable).count() };
    Some(ahead + own)
}

/// The duties of one group member and their times.
#[derive(Debug)]
pub struct Duties {
    me: u32,
    epoch: u64,
    seats: Vec<Seat>,
    /// Time the own key came into use.
    key_since: u64,
    /// Time to heal the joined batch, unless someone does first.
    heal_at: Option<u64>,
    /// Time since newcomers wait.
    admit_since: Option<u64>,
    /// Departed leaves and when they were reported.
    away: Vec<(u32, u64)>,
    /// An own commit is pending or lost a race; nothing more until a merge.
    busy: bool,
}

impl Duties {
    /// A member at leaf `me` that just joined or founded the group.
    #[must_use]
    pub fn new(now: u64, me: u32, epoch: u64, seats: Vec<Seat>) -> Self {
        Self {
            me,
            epoch,
            seats,
            key_since: now,
            heal_at: None,
            admit_since: None,
            away: Vec::new(),
            busy: false,
        }
    }

    /// This member joined as number `place` of a batch (0 first). In a large group the first heals
    /// at once, with a few backups.
    pub fn came_in_batch(&mut self, now: u64, place: usize) {
        if self.seats.len() > SMALL_GROUP && place <= HEAL_BACKUPS {
            let wait = u64::try_from(place).unwrap_or(u64::MAX).saturating_mul(HEAL_TAKEOVER_MS);
            self.heal_at = Some(now.saturating_add(wait));
        }
    }

    /// The service reports waiting newcomers.
    pub fn newcomers(&mut self, now: u64) {
        self.admit_since.get_or_insert(now);
    }

    /// The member at `leaf` left.
    pub fn left(&mut self, now: u64, leaf: u32) {
        let known = self.away.iter().any(|(away, _)| *away == leaf);
        if leaf != self.me && !known && self.seats.iter().any(|seat| seat.leaf == leaf) {
            self.away.push((leaf, now));
        }
    }

    /// A commit was merged: the group is at `epoch` with `seats`.
    pub fn committed(&mut self, now: u64, epoch: u64, seats: Vec<Seat>, what: Committed) {
        self.epoch = epoch;
        self.seats = seats;
        self.busy = false;
        self.away.retain(|(leaf, _)| self.seats.iter().any(|seat| seat.leaf == *leaf));
        if what.added {
            // A newcomer left out asks again and the service puts it first.
            self.admit_since = None;
        }
        if what.renewed {
            // An own path renews this member; any path means someone is healing.
            self.heal_at = None;
            if what.by == self.me {
                self.key_since = now;
            }
        }
    }

    /// The own commit was refused and no other commit will follow.
    pub fn abandoned(&mut self) {
        self.busy = false;
    }

    fn away_leaves(&self) -> Vec<u32> {
        self.away.iter().map(|(leaf, _)| *leaf).collect()
    }

    /// Time of this member's turn for a job waiting since `since`.
    fn my_turn(&self, since: u64, takeover: u64) -> Option<u64> {
        let turn = turn(&self.seats, self.me, self.epoch, &self.away_leaves())?;
        let wait = u64::try_from(turn).unwrap_or(u64::MAX).saturating_mul(takeover);
        Some(since.saturating_add(wait))
    }

    fn remove_at(&self) -> Option<u64> {
        let since = self.away.iter().map(|(_, since)| *since).min()?;
        self.my_turn(since, REMOVE_TAKEOVER_MS)
    }

    fn admit_at(&self) -> Option<u64> {
        self.my_turn(self.admit_since?, ADMIT_TAKEOVER_MS)
    }

    /// Keys that aged together renew one per [`REKEY_SPACING_MS`].
    fn renew_at(&self) -> Option<u64> {
        if self.seats.len() < 2 {
            return None;
        }
        let index = self.seats.iter().filter(|seat| seat.leaf < self.me).count();
        let behind = u64::try_from(place(index, self.seats.len())).unwrap_or(u64::MAX);
        let age = renew_after(self.seats.len());
        Some(
            self.key_since
                .saturating_add(age)
                .saturating_add(behind.saturating_mul(REKEY_SPACING_MS)),
        )
    }

    /// Time to call [`Self::due`] next.
    #[must_use]
    pub fn deadline(&self) -> Option<u64> {
        if self.busy {
            return None;
        }
        [self.remove_at(), self.heal_at, self.admit_at(), self.renew_at()]
            .into_iter()
            .flatten()
            .min()
    }

    /// The most urgent duty now; departed members can read until removed. Nothing further is due
    /// until a commit is merged.
    pub fn due(&mut self, now: u64) -> Option<Duty> {
        if self.busy {
            return None;
        }
        let is_due = |at: Option<u64>| at.is_some_and(|at| now >= at);
        let duty = if is_due(self.remove_at()) {
            Duty::Remove(self.away_leaves())
        } else if is_due(self.heal_at) {
            Duty::Heal
        } else if is_due(self.admit_at()) {
            Duty::Admit
        } else if is_due(self.renew_at()) {
            Duty::Renew
        } else {
            return None;
        };
        self.busy = true;
        Some(duty)
    }
}

#[cfg(test)]
mod tests;
