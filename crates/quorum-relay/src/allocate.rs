// SPDX-License-Identifier: AGPL-3.0-only
//! Chooses which layer of each sender a participant gets, by sharing the estimated bandwidth to it
//! among its slots. Like the router, it does no I/O and reads no clock. Every [`EVERY_MS`] the host
//! passes in the estimate, the rate of each layer and what the participant wants, and applies the
//! plan.
//!
//! Audio is never cut: its cost is taken off first. Each wanted slot gets the lowest live layer, in
//! slot order, while bandwidth lasts; then slots are raised one layer at a time in turn. A wanted
//! slot with a live picture that gets nothing is paused, and the participant is told. A hidden
//! tile or a silent sender is not paused. A slot that is wanted anew gets a picture at the next
//! plan if it fits with headroom; otherwise it is retried and reported as paused only after
//! [`PAUSE_ROUNDS`] plans, because the estimate of a previously hidden tab needs some probes to
//! grow.
//!
//! Estimates fluctuate, and every layer change costs a key frame that all receivers of that layer
//! pay for. A layer therefore goes up one step only after fitting with headroom
//! ([`HEADROOM_PERCENT`]) for [`UP_ROUNDS`] plans, and down only after not fitting for
//! [`DOWN_ROUNDS`] plans, or at once when the layer stops arriving. Going down raises no other
//! slot.
//!
//! The plan reports what it could use ([`Plan::desired`]), and the library probes the line for it.
//! There is no padding floor, which would overflow the queue of a shared line.
//!
//! A slot paused again soon after it came back waits [`RESUME_WAIT_MS`] before returning, doubling
//! up to [`RESUME_WAIT_MAX_MS`].

use crate::router::SLOTS;

/// Lines of a plan: line 0 is the screen, with one layer, and the rest are slots. The screen is
/// filled first and follows the same rules.
pub const LINES: usize = SLOTS + 1;

/// Layers of a picture, lowest first (the page's rids `l`, `m`, `h`).
pub const LAYERS: usize = 3;

/// Bandwidth assumed before the connection reports an estimate: enough for seven lowest layers with
/// audio.
pub const START_BPS: u64 = 1_500_000;

/// Planning period.
pub const EVERY_MS: u64 = 500;

/// Share of the bandwidth a plan may cost for a layer to go up.
pub const HEADROOM_PERCENT: u64 = 85;

/// Plans in a row a higher layer must fit before it is taken.
pub const UP_ROUNDS: u8 = 3;

/// Plans in a row a newly wanted slot gets nothing before it is reported as paused.
pub const PAUSE_ROUNDS: u8 = 3;

/// Plans in a row over the bandwidth before a layer goes down.
pub const DOWN_ROUNDS: u8 = 3;

/// Initial wait before a repeatedly paused slot may return; doubled each time.
pub const RESUME_WAIT_MS: u64 = 5_000;

/// Longest such wait.
pub const RESUME_WAIT_MAX_MS: u64 = 30_000;

/// A pause this soon after a return counts as a repeat.
const RESUME_MEMORY_MS: u64 = 30_000;

/// Time a screen that no longer fits keeps its lowest tier before it is paused, because scrolling
/// makes short bursts.
pub const SCREEN_PATIENCE_MS: u64 = 4_000;

/// Wait before a repeatedly paused screen may return; not doubled.
pub const SCREEN_RESUME_WAIT_MS: u64 = 1_000;

/// A layer below this rate has stopped.
pub const ALIVE_BPS: u64 = 10_000;

/// What one slot can offer a participant.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Offer {
    /// Highest wanted layer counted from 1: 0 for a hidden tile, [`LAYERS`] for any.
    pub cap: u8,
    /// Current rate of each layer in bits per second; below [`ALIVE_BPS`] it is absent.
    pub rates: [u64; LAYERS],
}

impl Offer {
    /// Available layers, lowest first.
    fn ladder(&self) -> impl Iterator<Item = u8> + '_ {
        (0..LAYERS)
            .filter(|&layer| layer < usize::from(self.cap))
            .filter(|&layer| self.rates.get(layer).is_some_and(|r| *r >= ALIVE_BPS))
            .filter_map(|layer| u8::try_from(layer).ok())
    }

    fn cost(&self, layer: Option<u8>) -> u64 {
        layer.and_then(|l| self.rates.get(usize::from(l)).copied()).unwrap_or(0)
    }

    /// Highest available layer below `layer`.
    fn below(&self, layer: Option<u8>) -> Option<u8> {
        self.ladder().filter(|&l| layer.is_some_and(|w| l < w)).last()
    }

    /// Next available layer above `layer`.
    fn above(&self, layer: Option<u8>) -> Option<u8> {
        self.ladder().find(|&l| layer.is_none_or(|now| l > now))
    }

    fn holds(&self, layer: Option<u8>) -> bool {
        layer.is_none_or(|l| self.ladder().any(|x| x == l))
    }
}

/// Layers chosen for a participant and the bandwidth it could use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// Layer of each slot; `None` for no picture.
    pub layers: [Option<u8>; LINES],
    /// Slots paused for lack of bandwidth.
    pub paused: [bool; LINES],
    /// Cost if every slot got all it wants.
    pub desired: u64,
}

/// Planner of one participant, with its state between plans.
#[derive(Clone, Copy, Debug, Default)]
pub struct Allocator {
    /// Per slot: plans in a row a higher layer fitted with headroom.
    up: [u8; LINES],
    /// Plans in a row the sent layers did not fit.
    down: u8,
    /// Plans in a row a paused slot would have had a picture in a fair plan.
    starved: u8,
    /// Slots paused by the last plan.
    paused: [bool; LINES],
    /// Per slot: plans in a row a newly wanted picture got nothing.
    waiting: [u8; LINES],
    /// Per slot: time of the last return, the next wait, and the end of the current wait.
    resumed: [Option<u64>; LINES],
    resume_wait: [u64; LINES],
    resume_after: [u64; LINES],
    /// When the carried screen stopped fitting at its lowest tier; `None` while it fits.
    screen_short: Option<u64>,
}

/// Gives each wanted slot its lowest layer in slot order within `budget`, then raises slots one
/// layer at a time in turn.
fn fill(offers: &[Offer; LINES], budget: u64) -> [Option<u8>; LINES] {
    let mut layers = [None; LINES];
    let mut spent = 0u64;
    for (layer, offer) in layers.iter_mut().zip(offers) {
        let Some(lowest) = offer.above(None) else { continue };
        let cost = offer.cost(Some(lowest));
        if spent.saturating_add(cost) <= budget {
            *layer = Some(lowest);
            spent = spent.saturating_add(cost);
        }
    }
    loop {
        let mut moved = false;
        for (layer, offer) in layers.iter_mut().zip(offers) {
            let Some(now) = *layer else { continue };
            let Some(next) = offer.above(Some(now)) else { continue };
            let extra = offer.cost(Some(next)).saturating_sub(offer.cost(Some(now)));
            if spent.saturating_add(extra) <= budget {
                *layer = Some(next);
                spent = spent.saturating_add(extra);
                moved = true;
            }
        }
        if !moved {
            return layers;
        }
    }
}

/// Per slot the lower of two plans, so it costs no more than either.
fn lowest_of(a: &[Option<u8>; LINES], b: &[Option<u8>; LINES]) -> [Option<u8>; LINES] {
    let mut out = *a;
    for (place, other) in out.iter_mut().zip(b) {
        *place = (*place).min(*other);
    }
    out
}

fn total(offers: &[Offer; LINES], layers: &[Option<u8>; LINES]) -> u64 {
    offers.iter().zip(layers).map(|(o, l)| o.cost(*l)).sum()
}

const fn share(bps: u64, percent: u64) -> u64 {
    bps.saturating_mul(percent) / 100
}

impl Allocator {
    /// Whether `line` is free of a wait after a repeated pause.
    #[must_use]
    pub fn may_resume(&self, line: usize, now_ms: u64) -> bool {
        self.resume_after.get(line).is_some_and(|after| now_ms >= *after)
    }

    /// Makes the plan at `now_ms` from the bandwidth `estimate`, the `audio` cost, the `offers` of
    /// the slots and the layers of the last plan (`now`).
    #[must_use]
    pub fn plan(
        &mut self,
        now_ms: u64,
        estimate: u64,
        audio: u64,
        offers: &[Offer; LINES],
        now: &[Option<u8>; LINES],
    ) -> Plan {
        let budget = estimate.saturating_sub(audio);
        let room = share(budget, HEADROOM_PERCENT);
        let fits = fill(offers, budget);
        let roomy = fill(offers, room);
        // A layer that stopped or is no longer wanted drops at once to the highest available one
        // below it.
        let mut layers = *now;
        let mut gone = false;
        for (layer, offer) in layers.iter_mut().zip(offers) {
            if !offer.holds(*layer) {
                *layer = offer.below(*layer);
                gone = true;
            }
        }
        let base = layers;
        if total(offers, &layers) > budget {
            self.down = self.down.saturating_add(1);
            self.screen_short =
                match (base.first().copied().flatten(), fits.first().copied().flatten()) {
                    (Some(_), None) => Some(self.screen_short.unwrap_or(now_ms)),
                    _ => self.screen_short,
                };
            if gone || self.down >= DOWN_ROUNDS {
                // Go down to the fair plan without raising any slot, since a raise costs a key
                // frame.
                layers = lowest_of(&layers, &fits);
                self.down = 0;
                self.up = [0; LINES];
                self.keep_screen(now_ms, offers, &mut layers);
            }
        } else {
            self.down = 0;
            self.screen_short = None;
            if !self.welcome(now_ms, offers, room, &roomy, &mut layers) {
                if self.starving(now_ms, offers, &roomy, &layers) {
                    self.starved = self.starved.saturating_add(1);
                    if self.starved >= UP_ROUNDS {
                        layers = self.bring_back(now_ms, offers, room, &roomy, &layers);
                        self.starved = 0;
                        self.up = [0; LINES];
                    }
                } else {
                    self.starved = 0;
                    self.go_up(offers, room, &roomy, &mut layers);
                }
            }
        }
        let mut paused = [false; LINES];
        for slot in 0..LINES {
            let (
                Some(pause),
                Some(offer),
                Some(layer),
                Some(had),
                Some(was),
                Some(waiting),
                Some(after),
            ) = (
                paused.get_mut(slot),
                offers.get(slot),
                layers.get(slot),
                base.get(slot),
                self.paused.get(slot),
                self.waiting.get_mut(slot),
                self.resume_after.get(slot),
            )
            else {
                continue;
            };
            if layer.is_some() || offer.above(None).is_none() {
                *waiting = 0;
                continue;
            }
            *waiting = waiting.saturating_add(1);
            // Paused: taken away or already paused for lack of bandwidth, waiting to return, or
            // newly wanted and still empty after the probe rounds.
            *pause = had.is_some() || *was || now_ms < *after || *waiting >= PAUSE_ROUNDS;
        }
        self.remember_pauses(now_ms, now, &layers, &paused);
        self.paused = paused;
        let all: u64 = offers.iter().map(|o| o.cost(o.ladder().last())).sum();
        let planned = total(offers, &layers);
        // Include the headroom, rounded up: otherwise the library stops probing below what `go_up`
        // requires.
        let with_room = all.saturating_mul(100).div_ceil(HEADROOM_PERCENT);
        Plan { layers, paused, desired: audio.saturating_add(with_room.max(planned)) }
    }

    /// A carried screen that does not fit keeps its lowest tier for [`SCREEN_PATIENCE_MS`]. Other
    /// slots give way at the next plan.
    fn keep_screen(&self, now_ms: u64, offers: &[Offer; LINES], layers: &mut [Option<u8>; LINES]) {
        let (Some(layer), Some(offer), Some(since)) =
            (layers.first_mut(), offers.first(), self.screen_short)
        else {
            return;
        };
        if layer.is_none() && now_ms.saturating_sub(since) < SCREEN_PATIENCE_MS {
            *layer = offer.above(None);
        }
    }

    /// Gives an empty slot that was not paused for bandwidth its fair layer with headroom, or else
    /// its lowest, if it fits and no wait applies. This takes one key frame. Returns whether any
    /// slot got one.
    fn welcome(
        &self,
        now_ms: u64,
        offers: &[Offer; LINES],
        room: u64,
        roomy: &[Option<u8>; LINES],
        layers: &mut [Option<u8>; LINES],
    ) -> bool {
        let mut any = false;
        for slot in 0..LINES {
            let (Some(offer), Some(&paused), Some(&after), Some(&layer)) = (
                offers.get(slot),
                self.paused.get(slot),
                self.resume_after.get(slot),
                layers.get(slot),
            ) else {
                continue;
            };
            let Some(lowest) = offer.above(None) else { continue };
            if paused || layer.is_some() || now_ms < after {
                continue;
            }
            let fair = roomy.get(slot).copied().flatten();
            for candidate in [fair, Some(lowest)].into_iter().flatten() {
                let mut tried = *layers;
                if let Some(place) = tried.get_mut(slot) {
                    *place = Some(candidate);
                }
                if total(offers, &tried) <= room {
                    *layers = tried;
                    any = true;
                    break;
                }
            }
        }
        any
    }

    /// Whether a paused slot would have a picture in a fair plan with headroom and may return.
    fn starving(
        &self,
        now_ms: u64,
        offers: &[Offer; LINES],
        roomy: &[Option<u8>; LINES],
        layers: &[Option<u8>; LINES],
    ) -> bool {
        (0..LINES).any(|slot| self.may_come_back(slot, now_ms, offers, roomy, layers))
    }

    fn may_come_back(
        &self,
        slot: usize,
        now_ms: u64,
        offers: &[Offer; LINES],
        roomy: &[Option<u8>; LINES],
        layers: &[Option<u8>; LINES],
    ) -> bool {
        self.paused.get(slot).is_some_and(|p| *p)
            && layers.get(slot).is_some_and(Option::is_none)
            && roomy.get(slot).is_some_and(Option::is_some)
            && offers.get(slot).is_some_and(|o| o.above(None).is_some())
            && self.resume_after.get(slot).is_some_and(|a| now_ms >= *a)
    }

    /// Returns one paused slot at its lowest layer, since returning two on an overestimate would
    /// double the overload. Others go down only if needed.
    fn bring_back(
        &self,
        now_ms: u64,
        offers: &[Offer; LINES],
        room: u64,
        roomy: &[Option<u8>; LINES],
        layers: &[Option<u8>; LINES],
    ) -> [Option<u8>; LINES] {
        let Some(first) =
            (0..LINES).find(|&s| self.may_come_back(s, now_ms, offers, roomy, layers))
        else {
            return *layers;
        };
        let lowest = offers.get(first).and_then(|o| o.above(None));
        let mut one = *layers;
        if let Some(place) = one.get_mut(first) {
            *place = lowest;
        }
        if total(offers, &one) <= room {
            return one;
        }
        let mut fair = lowest_of(layers, roomy);
        if let Some(place) = fair.get_mut(first) {
            *place = lowest;
        }
        fair
    }

    /// Raises by one layer each slot that has been below its fair layer for [`UP_ROUNDS`] plans,
    /// while the plan keeps its headroom.
    fn go_up(
        &mut self,
        offers: &[Offer; LINES],
        room: u64,
        roomy: &[Option<u8>; LINES],
        layers: &mut [Option<u8>; LINES],
    ) {
        for slot in 0..LINES {
            let (Some(offer), Some(&fair), Some(&was)) =
                (offers.get(slot), roomy.get(slot), layers.get(slot))
            else {
                continue;
            };
            // Empty slots return by other paths.
            let higher = was.is_some() && fair > was;
            let Some(count) = self.up.get_mut(slot) else { continue };
            if !higher {
                *count = 0;
                continue;
            }
            *count = count.saturating_add(1);
            if *count < UP_ROUNDS {
                continue;
            }
            *count = 0;
            let mut tried = *layers;
            if let Some(place) = tried.get_mut(slot) {
                *place = offer.above(was);
            }
            if total(offers, &tried) <= room {
                *layers = tried;
            }
        }
    }

    /// Records returns and quick pauses after them.
    fn remember_pauses(
        &mut self,
        now_ms: u64,
        before: &[Option<u8>; LINES],
        after: &[Option<u8>; LINES],
        paused: &[bool; LINES],
    ) {
        for slot in 0..LINES {
            let (Some(was), Some(is), Some(&pause)) =
                (before.get(slot), after.get(slot), paused.get(slot))
            else {
                continue;
            };
            let (Some(resumed), Some(wait), Some(until)) = (
                self.resumed.get_mut(slot),
                self.resume_wait.get_mut(slot),
                self.resume_after.get_mut(slot),
            ) else {
                continue;
            };
            if was.is_none() && is.is_some() {
                *resumed = Some(now_ms);
            } else if was.is_some() && pause {
                let soon = resumed.is_some_and(|t| now_ms.saturating_sub(t) < RESUME_MEMORY_MS);
                *wait = if !soon {
                    0
                } else if slot == 0 {
                    // A screen is bursty: its wait is short and fixed.
                    SCREEN_RESUME_WAIT_MS
                } else if *wait == 0 {
                    RESUME_WAIT_MS
                } else {
                    wait.saturating_mul(2).min(RESUME_WAIT_MAX_MS)
                };
                *until = now_ms.saturating_add(*wait);
            }
        }
    }
}

/// Rate of a stream over the last second in four 250 ms steps, on the host's clock.
#[derive(Clone, Copy, Debug, Default)]
pub struct Meter {
    /// Bits per step; the newest is at `step % 4`.
    bits: [u64; 4],
    /// Step (`ms / 250`) of the newest bits.
    step: u64,
}

impl Meter {
    const STEP_MS: u64 = 250;

    fn roll(&mut self, now_ms: u64) {
        let step = now_ms / Self::STEP_MS;
        let gone = step.saturating_sub(self.step).min(4);
        for k in 1..=gone {
            if let Some(bits) = self.bits.get_mut(usize::try_from((self.step + k) % 4).unwrap_or(0))
            {
                *bits = 0;
            }
        }
        self.step = self.step.max(step);
    }

    /// Records a packet of `bytes`, overhead included.
    pub fn add(&mut self, now_ms: u64, bytes: usize) {
        self.roll(now_ms);
        let at = usize::try_from(self.step % 4).unwrap_or(0);
        if let Some(bits) = self.bits.get_mut(at) {
            *bits = bits.saturating_add(u64::try_from(bytes).unwrap_or(u64::MAX).saturating_mul(8));
        }
    }

    /// Bits per second over the last second.
    #[must_use]
    pub fn bps(&mut self, now_ms: u64) -> u64 {
        self.roll(now_ms);
        self.bits.iter().sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const L: u64 = 150_000;
    const M: u64 = 500_000;
    const H: u64 = 1_500_000;

    fn three(cap: u8) -> Offer {
        Offer { cap, rates: [L, M, H] }
    }

    fn offers(list: &[Offer]) -> [Offer; LINES] {
        let mut all = [Offer::default(); LINES];
        for (place, offer) in all.iter_mut().zip(list) {
            *place = *offer;
        }
        all
    }

    /// Plans until the plan stops changing.
    fn settle(
        a: &mut Allocator,
        estimate: u64,
        offers: &[Offer; LINES],
        start: [Option<u8>; LINES],
    ) -> Plan {
        let mut now = start;
        let mut plan = a.plan(0, estimate, 0, offers, &now);
        for _ in 0..40 {
            now = plan.layers;
            plan = a.plan(0, estimate, 0, offers, &now);
        }
        plan
    }

    #[test]
    fn a_meter_counts_the_last_second_and_forgets_what_is_older() {
        let mut m = Meter::default();
        for ms in (0..1_000).step_by(20) {
            m.add(ms, 125);
        }
        assert_eq!(m.bps(999), 50 * 1_000);
        // The 13 packets of the first 250 ms have expired at 1100 ms.
        assert_eq!(m.bps(1_100), 37 * 1_000);
        assert_eq!(m.bps(5_000), 0);
    }

    #[test]
    fn with_bandwidth_enough_everybody_gets_all_they_want() {
        let o = offers(&[three(3), three(2), three(1)]);
        let plan = settle(&mut Allocator::default(), 10_000_000, &o, [None; LINES]);
        assert_eq!(&plan.layers[..3], &[Some(2), Some(1), Some(0)]);
        assert_eq!(plan.paused, [false; LINES]);
    }

    #[test]
    fn a_slot_that_wants_no_picture_gets_none_and_is_not_paused() {
        let o = offers(&[three(0), three(3)]);
        let plan = settle(&mut Allocator::default(), 10_000_000, &o, [None; LINES]);
        assert_eq!(&plan.layers[..2], &[None, Some(2)]);
        assert!(!plan.paused[0]);
    }

    #[test]
    fn everybody_gets_a_lowest_layer_before_anybody_gets_a_second() {
        // Room for three lowest layers: no slot goes up while one waits.
        let o = offers(&[three(3), three(3), three(3)]);
        let plan = settle(&mut Allocator::default(), 3 * L + 100_000, &o, [None; LINES]);
        assert_eq!(&plan.layers[..3], &[Some(0), Some(0), Some(0)]);
    }

    #[test]
    fn what_does_not_fit_is_paused_and_said_to_be() {
        let o = offers(&[three(3), three(3), three(3)]);
        // Two lowest layers fit with headroom, a third does not fit.
        let estimate = 2 * L * 100 / HEADROOM_PERCENT + 10_000;
        assert!(3 * L > estimate);
        let plan = settle(&mut Allocator::default(), estimate, &o, [None; LINES]);
        assert_eq!(&plan.layers[..3], &[Some(0), Some(0), None]);
        assert_eq!(&plan.paused[..3], &[false, false, true]);
    }

    #[test]
    fn sound_is_paid_for_first() {
        let o = offers(&[three(3)]);
        let mut a = Allocator::default();
        let mut now = [None; LINES];
        // 150 of video and 100 of audio never fit in 200.
        for round in 0..(4 * UP_ROUNDS) {
            let plan = a.plan(u64::from(round) * EVERY_MS, L + 50_000, 100_000, &o, &now);
            assert_eq!(plan.layers[0], None, "round {round}");
            assert_eq!(plan.paused[0], round + 1 >= PAUSE_ROUNDS, "round {round}");
            now = plan.layers;
        }
    }

    #[test]
    fn a_paused_slot_comes_back_only_with_room_to_spare() {
        let o = offers(&[three(1), three(1)]);
        let mut a = Allocator::default();
        let mut now = [None; LINES];
        now[0] = Some(0);
        // Both lowest layers fit the bandwidth but not 85 % of it.
        let estimate = 2 * L + 10_000;
        for round in 0..(4 * UP_ROUNDS) {
            now = a.plan(u64::from(round) * EVERY_MS, estimate, 0, &o, &now).layers;
            assert_eq!(now[1], None, "round {round}");
        }
    }

    #[test]
    fn a_layer_goes_up_only_after_it_fitted_with_room_for_some_plans() {
        let o = offers(&[three(3)]);
        let mut a = Allocator::default();
        let mut now = [None; LINES];
        now[0] = Some(0);
        let estimate = 2 * M;
        for round in 1..UP_ROUNDS {
            let plan = a.plan(0, estimate, 0, &o, &now);
            assert_eq!(plan.layers[0], Some(0), "round {round}");
        }
        assert_eq!(a.plan(0, estimate, 0, &o, &now).layers[0], Some(1), "then one layer, not two");
    }

    #[test]
    fn a_layer_does_not_go_up_without_room_to_spare() {
        let o = offers(&[three(3)]);
        let mut a = Allocator::default();
        let mut now = [None; LINES];
        now[0] = Some(0);
        // M fits the bandwidth but not 85 % of it.
        let estimate = M + 10_000;
        for _ in 0..10 {
            assert_eq!(a.plan(0, estimate, 0, &o, &now).layers[0], Some(0));
        }
    }

    #[test]
    fn a_dip_of_one_plan_changes_nothing_and_a_lasting_one_does() {
        let o = offers(&[three(3)]);
        let mut a = Allocator::default();
        let mut now = [None; LINES];
        now[0] = Some(2);
        // Just under the cost of h: one plan keeps it, the next goes down.
        let estimate = H - 50_000;
        assert_eq!(a.plan(0, estimate, 0, &o, &now).layers[0], Some(2));
        assert_eq!(a.plan(0, H * 2, 0, &o, &now).layers[0], Some(2), "it came back");
        for _ in 1..DOWN_ROUNDS {
            assert_eq!(a.plan(0, estimate, 0, &o, &now).layers[0], Some(2));
        }
        assert_eq!(a.plan(0, estimate, 0, &o, &now).layers[0], Some(1));
    }

    #[test]
    fn even_far_over_one_plan_takes_nothing_away() {
        let o = offers(&[three(3)]);
        let mut a = Allocator::default();
        let mut now = [None; LINES];
        now[0] = Some(2);
        assert_eq!(a.plan(0, H / 4, 0, &o, &now).layers[0], Some(2));
        assert_eq!(a.plan(0, H * 2, 0, &o, &now).layers[0], Some(2));
    }

    #[test]
    fn a_layer_that_stopped_is_left_at_once_for_one_that_comes() {
        let mut o = offers(&[three(3)]);
        o[0].rates[2] = 0;
        let mut a = Allocator::default();
        let mut now = [None; LINES];
        now[0] = Some(2);
        assert_eq!(a.plan(0, 10_000_000, 0, &o, &now).layers[0], Some(1));
    }

    #[test]
    fn a_sender_of_one_layer_is_given_it() {
        let o = offers(&[Offer { cap: 3, rates: [800_000, 0, 0] }]);
        let plan = settle(&mut Allocator::default(), 2_000_000, &o, [None; LINES]);
        assert_eq!(plan.layers[0], Some(0));
    }

    /// The reported `desired` must be enough, headroom included, to take every wanted layer.
    #[test]
    fn an_estimate_that_reaches_what_the_connection_was_told_takes_every_wanted_layer() {
        let o = offers(&[three(3), three(2)]);
        let audio = 30_000;
        let mut now = [None; LINES];
        now[0] = Some(0);
        now[1] = Some(0);
        let mut a = Allocator::default();
        let told = a.plan(0, START_BPS, audio, &o, &now).desired;
        let mut t = 0;
        for _ in 0..40 {
            t += EVERY_MS;
            now = a.plan(t, told, audio, &o, &now).layers;
        }
        assert_eq!(&now[..2], &[Some(2), Some(1)]);
    }

    #[test]
    fn the_connection_is_told_what_it_would_carry_with_all_that_is_wanted() {
        let o = offers(&[three(3), three(3)]);
        let mut a = Allocator::default();
        let mut now = [None; LINES];
        now[0] = Some(0);
        now[1] = Some(0);
        let plan = a.plan(0, 2 * L + 50_000, 30_000, &o, &now);
        assert_eq!(plan.layers[..2], [Some(0), Some(0)]);
        assert_eq!(plan.desired, 30_000 + (2 * H * 100).div_ceil(HEADROOM_PERCENT));
    }

    #[test]
    fn a_slot_paused_soon_after_it_came_back_waits_longer_each_time_before_it_comes_back() {
        let o = offers(&[three(1), three(1)]);
        let mut a = Allocator::default();
        // The estimate swings between room for two lowest layers and for one.
        let wide = 2 * L * 100 / HEADROOM_PERCENT + 10_000;
        let narrow = L + 10_000;
        let mut now = [None; LINES];
        let mut back = Vec::new();
        let mut t = 0;
        while t < 120_000 {
            let estimate = if (t / 2_000) % 2 == 0 { wide } else { narrow };
            let plan = a.plan(t, estimate, 0, &o, &now);
            if now[1].is_none() && plan.layers[1].is_some() {
                back.push(t);
            }
            now = plan.layers;
            t += EVERY_MS;
        }
        let gaps: Vec<u64> = back.windows(2).map(|w| w[1] - w[0]).collect();
        assert!(gaps.windows(2).all(|w| w[1] >= w[0]), "the waits grow: {gaps:?}");
        assert!(*gaps.last().unwrap() >= RESUME_WAIT_MAX_MS, "up to the longest: {gaps:?}");
        assert!(back.len() <= 8, "it came back {} times in two minutes", back.len());
    }

    #[test]
    fn paused_slots_come_back_one_at_a_time() {
        let o = offers(&[three(1), three(1), three(1)]);
        let mut a = Allocator::default();
        let mut now = [None; LINES];
        let mut t = 0;
        // Room for one picture: the other two are paused.
        for _ in 0..4 {
            now = a.plan(t, 2 * L, 0, &o, &now).layers;
            t += EVERY_MS;
        }
        assert_eq!(now.iter().filter(|l| l.is_some()).count(), 1);
        // When the line grows they return one at a time.
        let mut counts = vec![1];
        for _ in 0..(4 * UP_ROUNDS) {
            now = a.plan(t, 10_000_000, 0, &o, &now).layers;
            t += EVERY_MS;
            counts.push(now.iter().filter(|l| l.is_some()).count());
        }
        assert!(counts.windows(2).all(|w| w[1] <= w[0] + 1), "two at once: {counts:?}");
        assert_eq!(*counts.last().unwrap(), 3);
    }

    #[test]
    fn a_slot_that_waits_to_come_back_waits_also_if_its_tab_was_hidden_and_shown_meanwhile() {
        let o = offers(&[three(1), three(1)]);
        let hidden = offers(&[three(1), three(0)]);
        let mut a = Allocator::default();
        let wide = 10_000_000;
        // The line narrows soon after both got a picture: the second is paused and waits.
        let mut now = a.plan(0, wide, 0, &o, &[None; LINES]).layers;
        assert_eq!(&now[..2], &[Some(0), Some(0)]);
        let mut t = EVERY_MS;
        for _ in 0..DOWN_ROUNDS {
            now = a.plan(t, L + 10_000, 0, &o, &now).layers;
            t += EVERY_MS;
        }
        assert_eq!(&now[..2], &[Some(0), None]);
        // Hiding and showing the tab does not end the wait.
        now = a.plan(t, wide, 0, &hidden, &now).layers;
        t += EVERY_MS;
        let plan = a.plan(t, wide, 0, &o, &now);
        assert_eq!(plan.layers[1], None, "came back before its wait was over");
        assert!(plan.paused[1]);
    }

    #[test]
    fn bringing_a_paused_slot_back_raises_no_other() {
        let o = offers(&[three(3), three(1), three(3)]);
        let mut a = Allocator::default();
        // The second returns at the cost of the first; the third is unchanged.
        let estimate = 2_000_000;
        let mut now = [None; LINES];
        now[0] = Some(2);
        now[2] = Some(0);
        assert_eq!(&fill(&o, share(estimate, HEADROOM_PERCENT))[..3], &[Some(1), Some(0), Some(1)]);
        let mut t = 0;
        let plan = loop {
            let plan = a.plan(t, estimate, 0, &o, &now);
            if plan.layers[1].is_some() {
                break plan;
            }
            now = plan.layers;
            t += EVERY_MS;
            assert!(t < 10_000, "it never came back");
        };
        assert_eq!(&plan.layers[..3], &[Some(1), Some(0), Some(0)]);
    }

    #[test]
    fn the_layer_below_is_the_highest_that_may_be_given_under_it() {
        let o = three(3);
        assert_eq!(o.below(Some(2)), Some(1));
        assert_eq!(o.below(Some(1)), Some(0));
        assert_eq!(o.below(Some(0)), None);
        assert_eq!(o.below(None), None);
        let gap = Offer { cap: 3, rates: [L, 0, H] };
        assert_eq!(gap.below(Some(2)), Some(0), "over a layer that does not come");
        assert_eq!(three(1).below(Some(2)), Some(0), "not above what is wanted");
    }

    #[test]
    fn a_layer_that_stops_is_left_for_the_one_below_even_without_room_to_spare() {
        // m stops and l fits without headroom: the slot keeps a picture.
        let o = offers(&[Offer { cap: 3, rates: [L, 0, H] }]);
        let mut now = [None; LINES];
        now[0] = Some(1);
        let plan = Allocator::default().plan(0, L + 10_000, 0, &o, &now);
        assert_eq!(plan.layers[0], Some(0));
    }

    #[test]
    fn a_plan_that_costs_exactly_the_bandwidth_is_not_over_it() {
        // l and m cost exactly the estimate, so the second is not lowered.
        let o = offers(&[three(3), three(3)]);
        let mut a = Allocator::default();
        let mut now = [None; LINES];
        now[0] = Some(0);
        now[1] = Some(1);
        for round in 0..=DOWN_ROUNDS {
            now = a.plan(u64::from(round) * EVERY_MS, L + M, 0, &o, &now).layers;
            assert_eq!(&now[..2], &[Some(0), Some(1)], "round {round}");
        }
    }

    #[test]
    fn a_pause_long_after_the_picture_came_back_does_not_wait() {
        let o = offers(&[three(1), three(1)]);
        let mut a = Allocator::default();
        let (wide, narrow) = (10_000_000, L + 10_000);
        // A pause exactly RESUME_MEMORY_MS after a return is not a repeat.
        let mut now = [None; LINES];
        let mut t = 0;
        while t < RESUME_MEMORY_MS - EVERY_MS * u64::from(DOWN_ROUNDS - 1) {
            now = a.plan(t, wide, 0, &o, &now).layers;
            t += EVERY_MS;
        }
        while now[1].is_some() {
            now = a.plan(t, narrow, 0, &o, &now).layers;
            t += EVERY_MS;
        }
        assert_eq!(t, RESUME_MEMORY_MS + EVERY_MS, "taken away at RESUME_MEMORY_MS");
        let back_by = t + EVERY_MS * u64::from(UP_ROUNDS);
        while now[1].is_none() {
            assert!(t < back_by, "it waited to come back");
            now = a.plan(t, wide, 0, &o, &now).layers;
            t += EVERY_MS;
        }
    }

    #[test]
    fn a_line_held_back_after_a_pause_may_not_resume_before_its_time() {
        let mut allocator = Allocator::default();
        assert!(allocator.may_resume(0, 0));
        allocator.resume_after[0] = 5_000;
        assert!(!allocator.may_resume(0, 4_999));
        assert!(allocator.may_resume(0, 5_000));
        assert!(allocator.may_resume(1, 0));
    }

    #[test]
    fn the_screen_line_is_given_its_picture_before_any_slot() {
        // Room for the screen and one lowest layer with headroom.
        let screen = Offer { cap: 1, rates: [600_000, 0, 0] };
        let o = offers(&[screen, three(3), three(3)]);
        let plan = Allocator::default().plan(0, 1_000_000, 0, &o, &[None; LINES]);
        assert_eq!(&plan.layers[..3], &[Some(0), Some(0), None]);
        // Not even the screen fits beside audio: it is paused and audio is kept.
        let mut a = Allocator::default();
        let mut now = [None; LINES];
        for round in 0..PAUSE_ROUNDS {
            now = a.plan(u64::from(round) * EVERY_MS, 500_000, 100_000, &o, &now).layers;
        }
        let plan = a.plan(u64::from(PAUSE_ROUNDS) * EVERY_MS, 500_000, 100_000, &o, &now);
        assert_eq!(plan.layers[0], None);
        assert!(plan.paused[0]);
    }

    /// A three-tier screen whose lowest tier costs 1 Mbit/s during scrolling.
    fn burst() -> [Offer; LINES] {
        offers(&[Offer { cap: 3, rates: [1_000_000, 2_000_000, 3_000_000] }, three(1)])
    }

    #[test]
    fn a_screen_that_does_not_fit_keeps_its_lowest_tier_for_a_while_before_it_is_paused() {
        // The estimate drops under the burst.
        let o = burst();
        let mut a = Allocator::default();
        let mut now = [None; LINES];
        now[0] = Some(2);
        now[1] = Some(0);
        let mut t = 0;
        while t < SCREEN_PATIENCE_MS {
            let plan = a.plan(t, 600_000, 0, &o, &now);
            assert!(!plan.paused[0], "paused at {t} ms, before the screen had its time");
            if t >= DOWN_ROUNDS as u64 * EVERY_MS {
                assert_eq!(plan.layers[0], Some(0), "not the lowest tier at {t} ms");
            }
            now = plan.layers;
            t += EVERY_MS;
        }
        // Still not fitting after the patience: paused.
        let mut paused = false;
        for _ in 0..8 {
            let plan = a.plan(t, 600_000, 0, &o, &now);
            paused |= plan.paused[0];
            now = plan.layers;
            t += EVERY_MS;
        }
        assert!(paused, "never paused though the lowest tier did not fit for {t} ms");
    }

    #[test]
    fn a_screen_paused_for_want_of_bandwidth_comes_back_soon_each_time_not_after_longer_waits() {
        let o = burst();
        let mut a = Allocator::default();
        let mut now = [None; LINES];
        now[0] = Some(2);
        now[1] = Some(0);
        let mut t = 0;
        let mut waits = Vec::new();
        for _ in 0..4 {
            // After a long shortfall and then room, the screen returns.
            let mut paused_at = None;
            while paused_at.is_none() && t < 600_000 {
                let plan = a.plan(t, 300_000, 0, &o, &now);
                if plan.paused[0] {
                    paused_at = Some(t);
                }
                now = plan.layers;
                t += EVERY_MS;
            }
            let paused_at = paused_at.expect("it was not paused");
            let mut back_at = None;
            while back_at.is_none() && t < paused_at + 60_000 {
                let plan = a.plan(t, 5_000_000, 0, &o, &now);
                if plan.layers[0].is_some() {
                    back_at = Some(t);
                }
                now = plan.layers;
                t += EVERY_MS;
            }
            waits.push(back_at.expect("it did not come back") - paused_at);
        }
        assert!(waits.iter().all(|w| *w <= 4_000), "the screen waited too long: {waits:?}");
    }

    #[test]
    fn a_tile_shown_again_gets_its_picture_at_the_next_plan_and_is_never_said_to_be_paused() {
        // Three lowest layers with enough bandwidth; the tab is hidden, then shown.
        let shown = offers(&[three(1), three(1), three(1)]);
        let hidden = offers(&[three(0), three(0), three(0)]);
        let mut a = Allocator::default();
        let mut now = [None; LINES];
        let mut t = 0;
        for _ in 0..8 {
            now = a.plan(t, 10_000_000, 0, &shown, &now).layers;
            t += EVERY_MS;
        }
        assert_eq!(&now[..3], &[Some(0); 3]);
        let plan = a.plan(t, 10_000_000, 0, &hidden, &now);
        assert_eq!(&plan.layers[..3], &[None; 3]);
        assert_eq!(plan.paused, [false; LINES], "a hidden tile is not paused");
        now = plan.layers;
        t += EVERY_MS;
        let plan = a.plan(t, 10_000_000, 0, &shown, &now);
        assert_eq!(&plan.layers[..3], &[Some(0); 3], "all three come back at once");
        assert_eq!(plan.paused, [false; LINES], "nothing waited for bandwidth");
    }

    #[test]
    fn a_tile_that_does_not_fit_at_once_is_not_said_to_be_paused_before_the_estimate_could_tell() {
        let o = offers(&[three(1), three(1), three(1)]);
        let mut a = Allocator::default();
        // Room for two lowest layers, not three, as after a tab is shown again.
        let narrow = 2 * L * 100 / HEADROOM_PERCENT + 10_000;
        let plan = a.plan(0, narrow, 0, &o, &[None; LINES]);
        assert_eq!(&plan.layers[..3], &[Some(0), Some(0), None]);
        assert!(!plan.paused[2], "said to be paused before the estimate could tell");
        // With room it returns at the next plan.
        let plan = a.plan(EVERY_MS, 10_000_000, 0, &o, &plan.layers);
        assert_eq!(plan.layers[2], Some(0));
        assert!(!plan.paused[2]);
    }

    #[test]
    fn a_tile_that_never_fits_is_said_to_be_paused_after_the_rounds_and_one_taken_away_at_once() {
        let o = offers(&[three(1), three(1), three(1)]);
        let mut a = Allocator::default();
        let narrow = 2 * L * 100 / HEADROOM_PERCENT + 10_000;
        let mut now = [None; LINES];
        for round in 0..PAUSE_ROUNDS {
            let plan = a.plan(u64::from(round) * EVERY_MS, narrow, 0, &o, &now);
            assert_eq!(plan.paused[2], round + 1 == PAUSE_ROUNDS, "round {round}");
            now = plan.layers;
        }
        // A picture removed for lack of bandwidth is reported as paused at once.
        let mut b = Allocator::default();
        // Line 0 is the screen, which gets `SCREEN_PATIENCE_MS`.
        let mut now = [None; LINES];
        now[1] = Some(0);
        let mut plan = b.plan(0, L / 2, 0, &o, &now);
        for _ in 1..DOWN_ROUNDS {
            plan = b.plan(0, L / 2, 0, &o, &now);
        }
        assert_eq!(plan.layers[1], None);
        assert!(plan.paused[1]);
        // It stays paused in later plans.
        let mut now = plan.layers;
        for round in 1..=PAUSE_ROUNDS {
            let plan = b.plan(u64::from(round) * EVERY_MS, L / 2, 0, &o, &now);
            assert!(plan.paused[1], "round {round}");
            now = plan.layers;
        }
    }

    #[test]
    fn a_tile_wanted_again_gets_at_once_the_layer_that_fits_not_the_lowest_first() {
        let o = offers(&[three(2), three(2)]);
        let mut a = Allocator::default();
        let plan = a.plan(0, 10_000_000, 0, &o, &[None; LINES]);
        assert_eq!(
            &plan.layers[..2],
            &[Some(1), Some(1)],
            "one key frame each, of the layer it keeps"
        );
    }

    #[test]
    fn a_picture_whose_sender_stopped_it_comes_back_as_soon_as_it_comes_again() {
        // A camera turned off and on again is not reported as paused and does not wait.
        let on = offers(&[three(1)]);
        let off = offers(&[Offer { cap: 1, rates: [0; LAYERS] }]);
        let mut a = Allocator::default();
        let mut now = [None; LINES];
        let mut t = 0;
        while now[0].is_none() {
            now = a.plan(t, 10_000_000, 0, &on, &now).layers;
            t += EVERY_MS;
            assert!(t < 10_000, "it never got its picture");
        }
        for _ in 0..4 {
            let plan = a.plan(t, 10_000_000, 0, &off, &now);
            assert_eq!(plan.layers[0], None);
            assert!(!plan.paused[0], "a picture that does not come is not paused");
            now = plan.layers;
            t += EVERY_MS;
        }
        let plan = a.plan(t, 10_000_000, 0, &on, &now);
        assert_eq!(plan.layers[0], Some(0), "it comes back at once");
        assert!(!plan.paused[0]);
    }

    #[test]
    fn a_layer_that_stops_moves_its_own_slot_and_no_other() {
        let mut o = offers(&[three(3), three(3)]);
        let mut a = Allocator::default();
        let mut now = [None; LINES];
        now[0] = Some(0);
        now[1] = Some(1);
        // When the second camera turns off, the first goes up only by the usual rule.
        o[1].rates = [0; LAYERS];
        let plan = a.plan(0, 10_000_000, 0, &o, &now);
        assert_eq!(&plan.layers[..2], &[Some(0), None]);
    }

    #[test]
    fn going_down_raises_no_slot() {
        let o = offers(&[three(3), three(3)]);
        let mut a = Allocator::default();
        let mut now = [None; LINES];
        now[0] = Some(2);
        now[1] = Some(0);
        // h and l no longer fit: the second slot is not raised on a full line.
        let estimate = 2 * M;
        assert_eq!(&fill(&o, estimate)[..2], &[Some(1), Some(1)]);
        let mut plan = a.plan(0, estimate, 0, &o, &now);
        for _ in 1..DOWN_ROUNDS {
            plan = a.plan(0, estimate, 0, &o, &now);
        }
        assert_eq!(&plan.layers[..2], &[Some(1), Some(0)]);
    }

    proptest::proptest! {
        /// Property: a live layer rises one step at a time, and only in a plan within the headroom
        /// share.
        #[test]
        fn no_plan_raises_a_slot_by_more_than_a_layer_or_beyond_the_room_to_spare(
            rounds in proptest::collection::vec(
                (
                    0u64..6_000_000,
                    proptest::collection::vec(0u8..4, LINES),
                    proptest::collection::vec(proptest::bool::weighted(0.15), LINES * LAYERS),
                ),
                1..60,
            ),
            audio in 0u64..400_000,
        ) {
            let mut a = Allocator::default();
            let mut now = [None; LINES];
            let mut t = 0;
            for (estimate, caps, dead) in rounds {
                let mut o = [Offer::default(); LINES];
                for (slot, offer) in o.iter_mut().enumerate() {
                    offer.cap = caps[slot];
                    offer.rates = [L, M, H];
                    for layer in 0..LAYERS {
                        if dead[slot * LAYERS + layer] {
                            offer.rates[layer] = 0;
                        }
                    }
                }
                let plan = a.plan(t, estimate, audio, &o, &now);
                let room = share(estimate.saturating_sub(audio), HEADROOM_PERCENT);
                let mut raised = false;
                // Line 0, the screen, may exceed the share during its patience.
                for slot in 1..LINES {
                    let (was, is) = (now[slot], plan.layers[slot]);
                    if is.is_some() && is > was {
                        raised = true;
                        // Only slots whose layer is still alive.
                        if was.is_some() && o[slot].holds(was) {
                            proptest::prop_assert_eq!(is, o[slot].above(was), "slot {} went from {:?} to {:?}", slot, was, is);
                        }
                    }
                }
                if raised {
                    proptest::prop_assert!(total(&o, &plan.layers) <= room, "raised beyond the room to spare");
                }
                now = plan.layers;
                t += EVERY_MS;
            }
        }
    }

    proptest::proptest! {
        /// Property: a settled plan stays within the bandwidth, gives no unwanted or dead layer,
        /// and pauses only for lack of bandwidth.
        #[test]
        fn a_settled_plan_keeps_to_the_bandwidth_and_to_what_is_wanted(
            estimates in proptest::collection::vec(0u64..6_000_000, 1..30),
            caps in proptest::collection::vec(0u8..4, LINES),
            dead in proptest::collection::vec(proptest::bool::ANY, LINES * LAYERS),
            audio in 0u64..400_000,
        ) {
            let mut o = [Offer::default(); LINES];
            for (slot, offer) in o.iter_mut().enumerate() {
                offer.cap = caps[slot];
                offer.rates = [L, M, H];
                for layer in 0..LAYERS {
                    if dead[slot * LAYERS + layer] {
                        offer.rates[layer] = 0;
                    }
                }
            }
            let mut a = Allocator::default();
            let mut now = [None; LINES];
            let mut t = 0;
            // Longer than the longest wait and the rounds after it.
            let rounds = RESUME_WAIT_MAX_MS / EVERY_MS + u64::from(DOWN_ROUNDS + 2 * UP_ROUNDS) + 2;
            for estimate in estimates {
                let mut plan = a.plan(t, estimate, audio, &o, &now);
                for _ in 0..rounds {
                    t += EVERY_MS;
                    now = plan.layers;
                    plan = a.plan(t, estimate, audio, &o, &now);
                }
                now = plan.layers;
                let budget = estimate.saturating_sub(audio);
                proptest::prop_assert!(total(&o, &now) <= budget, "over the bandwidth");
                for slot in 0..LINES {
                    if let Some(layer) = now[slot] {
                        proptest::prop_assert!(layer < o[slot].cap, "more than wanted");
                        proptest::prop_assert!(o[slot].rates[usize::from(layer)] >= ALIVE_BPS, "a layer that is not there");
                    }
                    let fair = fill(&o, share(budget, HEADROOM_PERCENT));
                    proptest::prop_assert!(!(plan.paused[slot] && fair[slot].is_some()), "paused though a fair plan has room for it");
                }
            }
        }
    }
}
