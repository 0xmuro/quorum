// SPDX-License-Identifier: AGPL-3.0-only
//! Who sits in which slot, and how a packet is rewritten for a slot. No I/O, no clock and no types
//! of the packet library: the host reports events with a time in milliseconds and carries out the
//! result, so the rules can be tested against a model with random event order.
//!
//! A participant's connection has one sending line and `capacity` slots, each a receiving pair
//! of audio and video. Other participants take free slots in arrival order. The relay writes their
//! packets under the slot's own numbers: one source, sequence and clock, whoever sends. The
//! receiver learns the sender from the key id on the frame. When a slot changes sender its numbers
//! continue, so the browser sees one stream with a pause.
//!
//! With simulcast a picture comes in layers of different sizes. A slot carries the layer the
//! host wants ([`Router::set_layer`]) and switches only at a key frame of the new one. Sequence
//! numbers, VP8 picture id and TL0PICIDX continue across the switch. A slot with no wanted layer
//! carries audio only.

/// Maximum number of others a participant can see; an offer has at most 2 + 2 × 7 lines.
pub const SLOTS: usize = 7;

/// Maximum participants in a room.
pub const MEMBERS: usize = SLOTS + 1;

/// Minimum time between key frame requests to one sender.
pub const KEY_REQUEST_GAP_MS: u64 = 300;

/// First sequence number of a slot, far from 0 so that a late packet cannot precede it.
const FIRST_SEQ: u64 = 1000;

/// Number of simulcast layers.
pub const LAYERS: usize = crate::allocate::LAYERS;

/// Slot number that stands for the screen line in a [`Forward`] and in
/// [`Router::key_frame_wanted`].
pub const SCREEN_SLOT: u8 = 7;

/// Layer number that stands for the screen in [`Effect::KeyFrame`].
pub const SCREEN_LAYER: u8 = 3;

/// Sources a key frame can be requested for: the layers and the screen.
const LINES: usize = LAYERS + 1;

/// Temporal layers of a screen (`L1T3`).
pub const TIERS: u8 = 3;
const _: () = assert!(TIERS as usize == LAYERS);

/// The VP8 picture id has 15 bits (RFC 7741).
const PICTURE_MASK: u16 = 0x7fff;

/// What the relay reads from the clear part of a picture packet: the layer, whether it starts a key
/// frame, and the two VP8 descriptor numbers that must continue across a layer switch (RFC 7741).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Head {
    /// The layer, lowest 0; 0 for a sender of one layer.
    pub layer: u8,
    /// The packet starts a key frame.
    pub key: bool,
    /// The packet starts a frame (its first partition).
    pub start: bool,
    /// The picture id (15 bits), if the descriptor has one.
    pub picture: Option<u16>,
    /// TL0PICIDX, if the descriptor has one.
    pub tl0: Option<u8>,
}

/// Kind of media.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// Opus.
    Audio,
    /// VP8: the camera.
    Video,
    /// VP8 of a screen, window, tab or document, on its own line.
    Screen,
}

impl Kind {
    /// Line of a slot; a screen has no slot.
    const fn index(self) -> usize {
        match self {
            Self::Audio => 0,
            Self::Video | Self::Screen => 1,
        }
    }

    /// RTP clock rate.
    const fn clock_hz(self) -> u64 {
        match self {
            Self::Audio => 48_000,
            Self::Video | Self::Screen => 90_000,
        }
    }

    /// Minimum timestamp step on a change of sender: one frame.
    const fn frame_ticks(self) -> u32 {
        match self {
            Self::Audio => 960,
            Self::Video | Self::Screen => 3_000,
        }
    }
}

/// A participant's place, `0..MEMBERS`, reused after a leave.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct Member(u8);

impl Member {
    /// Participant at a place.
    #[must_use]
    pub const fn at(place: u8) -> Self {
        Self(place)
    }

    /// The place, as an index.
    #[must_use]
    pub const fn index(self) -> usize {
        self.0 as usize
    }
}

/// How one packet is written into one receiver's slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Forward {
    /// Receiver.
    pub to: Member,
    /// Slot.
    pub slot: u8,
    /// Extended sequence number of the slot.
    pub seq: u64,
    /// RTP timestamp of the slot.
    pub timestamp: u32,
    /// Picture id of the slot, if the packet had one.
    pub picture: Option<u16>,
    /// TL0PICIDX of the slot, if the packet had one.
    pub tl0: Option<u8>,
}

impl Forward {
    #[cfg(test)]
    const NONE: Self =
        Self { to: Member(0), slot: 0, seq: 0, timestamp: 0, picture: None, tl0: None };
}

/// Forwards of one packet, at most one per other participant.
pub type Forwards = [Forward; MEMBERS];

/// Action for the host after a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    /// `publisher` now occupies `slot` of `subscriber`.
    Assigned { subscriber: Member, slot: u8, publisher: Member },
    /// `slot` of `subscriber` is empty.
    Freed { subscriber: Member, slot: u8 },
    /// Request a key frame of `layer` from `publisher`.
    KeyFrame { publisher: Member, layer: u8 },
}

/// Numbering state of one line of one slot.
#[derive(Clone, Copy, Debug)]
struct Rewrite {
    /// The current sender has written a packet.
    started: bool,
    /// Some sender has written a packet.
    ever: bool,
    /// `out = in + seq_delta`.
    seq_delta: i64,
    /// `out = in + ts_delta`, modulo 2^32.
    ts_delta: u32,
    /// Packets at or below this are dropped: used by an earlier sender or too late.
    floor: u64,
    last_seq: u64,
    last_ts: u32,
    last_ms: u64,
    /// `out = in + picture_delta`, modulo 2^15.
    picture_delta: u16,
    /// `out = in + tl0_delta`, modulo 2^8.
    tl0_delta: u8,
    last_picture: Option<u16>,
    last_tl0: Option<u8>,
}

impl Rewrite {
    const NEW: Self = Self {
        started: false,
        ever: false,
        seq_delta: 0,
        ts_delta: 0,
        floor: 0,
        last_seq: 0,
        last_ts: 0,
        last_ms: 0,
        picture_delta: 0,
        tl0_delta: 0,
        last_picture: None,
        last_tl0: None,
    };

    /// Continues the numbering after a change of sender.
    fn reseat(&mut self) {
        self.started = false;
    }

    /// Closes the gap left by a packet that is not forwarded, so that the receiver sees no loss.
    fn skip(&mut self, starts_frame: bool, has_picture: bool) {
        self.seq_delta = self.seq_delta.saturating_sub(1);
        if starts_frame && has_picture {
            self.picture_delta = self.picture_delta.wrapping_sub(1) & PICTURE_MASK;
        }
    }

    fn apply(
        &mut self,
        kind: Kind,
        seq: u64,
        ts: u32,
        now_ms: u64,
        head: Option<Head>,
    ) -> Option<(u64, u32, Option<u16>, Option<u8>)> {
        let picture = head.and_then(|h| h.picture);
        let tl0 = head.and_then(|h| h.tl0);
        if !self.started {
            // Picture id and TL0PICIDX continue from the last used in the slot.
            self.picture_delta = match (self.last_picture, picture) {
                (Some(last), Some(now)) => last.wrapping_add(1).wrapping_sub(now) & PICTURE_MASK,
                _ => 0,
            };
            self.tl0_delta = match (self.last_tl0, tl0) {
                (Some(last), Some(now)) => last.wrapping_add(1).wrapping_sub(now),
                _ => 0,
            };
            let base = if self.ever { self.last_seq.checked_add(1)? } else { FIRST_SEQ };
            self.seq_delta = i64::try_from(base).ok()?.checked_sub(i64::try_from(seq).ok()?)?;
            self.ts_delta = if self.ever {
                let elapsed = now_ms.saturating_sub(self.last_ms);
                let ticks = (elapsed.saturating_mul(kind.clock_hz()) / 1000)
                    .clamp(u64::from(kind.frame_ticks()), u64::from(u32::MAX / 2));
                let ticks = u32::try_from(ticks).unwrap_or(u32::MAX / 2);
                self.last_ts.wrapping_add(ticks).wrapping_sub(ts)
            } else {
                0
            };
            self.floor = if self.ever { self.last_seq } else { FIRST_SEQ - 1 };
            self.started = true;
        }
        let out = i64::try_from(seq).ok()?.checked_add(self.seq_delta)?;
        let out = u64::try_from(out).ok()?;
        if out <= self.floor {
            return None;
        }
        let out_ts = ts.wrapping_add(self.ts_delta);
        let out_picture = picture.map(|p| p.wrapping_add(self.picture_delta) & PICTURE_MASK);
        let out_tl0 = tl0.map(|t| t.wrapping_add(self.tl0_delta));
        if !self.ever || out > self.last_seq {
            self.last_seq = out;
            self.last_ts = out_ts;
            self.last_ms = now_ms;
            self.last_picture = out_picture.or(self.last_picture);
            self.last_tl0 = out_tl0.or(self.last_tl0);
        }
        self.ever = true;
        Some((out, out_ts, out_picture, out_tl0))
    }
}

#[derive(Clone, Copy, Debug)]
struct Slot {
    publisher: Option<Member>,
    lines: [Rewrite; 2],
    /// Layer the slot carries.
    layer: Option<u8>,
    /// Wanted layer, taken at its next key frame.
    want: Option<u8>,
}

impl Slot {
    /// A new sender starts at the lowest layer.
    const FREE: Self =
        Self { publisher: None, lines: [Rewrite::NEW; 2], layer: None, want: Some(0) };
}

/// The screen line of a participant: the screen of the sender its page named, while the bandwidth
/// plan allows it.
#[derive(Clone, Copy, Debug)]
struct Screen {
    publisher: Option<Member>,
    /// The plan has not paused it.
    on: bool,
    /// It has started at a key frame.
    carrying: bool,
    line: Rewrite,
    /// Highest temporal layer the plan allows.
    tier: u8,
    /// Highest temporal layer carried now. It drops between frames and rises one step at a frame of
    /// that layer, so no frame is cut or lacks its reference.
    sent: u8,
    /// Whether the current frame is forwarded.
    kept: bool,
}

impl Screen {
    const NONE: Self = Self {
        publisher: None,
        on: true,
        carrying: false,
        line: Rewrite::NEW,
        tier: TIERS - 1,
        sent: TIERS - 1,
        kept: true,
    };
}

#[derive(Clone, Copy, Debug)]
struct Entry {
    capacity: usize,
    slots: [Slot; SLOTS],
    screen: Screen,
    /// Time of the last key frame request per source.
    asked_ms: [Option<u64>; LINES],
    /// Requests held back by the gap.
    wanted: [bool; LINES],
}

/// Slots of one room.
#[derive(Clone, Debug)]
pub struct Router {
    entries: [Option<Entry>; MEMBERS],
    /// Number of layer switches.
    switches: u64,
}

impl Default for Router {
    fn default() -> Self {
        Self::new()
    }
}

impl Router {
    /// Creates an empty room.
    #[must_use]
    pub const fn new() -> Self {
        Self { entries: [None; MEMBERS], switches: 0 }
    }

    /// Number of participants.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.iter().flatten().count()
    }

    /// Whether the room is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.iter().all(Option::is_none)
    }

    /// Adds a participant with `capacity` slots (at most [`SLOTS`]) and fills slots both ways.
    /// `None` if the room is full or the capacity is out of range. No key frame is requested until
    /// [`Router::ready`].
    pub fn join(&mut self, capacity: usize) -> Option<(Member, Vec<Effect>)> {
        if capacity > SLOTS {
            return None;
        }
        let place = self.entries.iter().position(Option::is_none)?;
        let member = Member(u8::try_from(place).ok()?);
        *self.entries.get_mut(place)? = Some(Entry {
            capacity,
            slots: [Slot::FREE; SLOTS],
            screen: Screen::NONE,
            asked_ms: [None; LINES],
            wanted: [false; LINES],
        });
        let mut effects = Vec::new();
        self.fill(&mut effects);
        Some((member, effects))
    }

    /// Marks the connection of `member` as established and returns the key frame requests in both
    /// directions.
    pub fn ready(&mut self, member: Member, now_ms: u64) -> Vec<Effect> {
        let mut effects = Vec::new();
        let Some(entry) = self.entries.get(member.index()).and_then(Option::as_ref) else {
            return effects;
        };
        let senders: Vec<(Member, u8)> = entry
            .slots
            .iter()
            .take(entry.capacity)
            .filter_map(|s| s.publisher.zip(s.want))
            .collect();
        for (sender, layer) in senders {
            self.want_key(sender, layer, now_ms, &mut effects);
        }
        let mut layers = [false; LAYERS];
        for other in self.members() {
            if let Some(slot) = self.slot_of(other, member) {
                let want = self.layer_of(other, slot).1;
                if let Some(seen) = want.and_then(|l| layers.get_mut(usize::from(l))) {
                    *seen = true;
                }
            }
        }
        for (layer, wanted) in (0u8..).zip(layers) {
            if wanted {
                self.want_key(member, layer, now_ms, &mut effects);
            }
        }
        effects
    }

    /// Current and wanted layer of `slot` of `subscriber`.
    #[must_use]
    pub fn layer_of(&self, subscriber: Member, slot: u8) -> (Option<u8>, Option<u8>) {
        self.entries
            .get(subscriber.index())
            .and_then(Option::as_ref)
            .and_then(|e| e.slots.get(usize::from(slot)))
            .filter(|s| s.publisher.is_some())
            .map_or((None, None), |s| (s.layer, s.want))
    }

    /// Sets the wanted layer of a slot; `None` stops the picture at once. A new layer starts at its
    /// next key frame, which is requested.
    pub fn set_layer(
        &mut self,
        subscriber: Member,
        slot: u8,
        want: Option<u8>,
        now_ms: u64,
    ) -> Vec<Effect> {
        let mut effects = Vec::new();
        let Some(place) = self
            .entries
            .get_mut(subscriber.index())
            .and_then(Option::as_mut)
            .and_then(|e| e.slots.get_mut(usize::from(slot)))
        else {
            return effects;
        };
        let Some(publisher) = place.publisher else { return effects };
        if want.is_some_and(|l| usize::from(l) >= LAYERS) || place.want == want {
            return effects;
        }
        place.want = want;
        match want {
            None => place.layer = None,
            Some(layer) if place.layer != Some(layer) => {
                self.want_key(publisher, layer, now_ms, &mut effects);
            }
            Some(_) => {}
        }
        effects
    }

    /// Sets whose screen the screen line of `subscriber` carries (`None` for none, never its own),
    /// and whether the plan allows it (`on`). It starts at a key frame, which is requested while
    /// waiting.
    pub fn set_screen(
        &mut self,
        subscriber: Member,
        publisher: Option<Member>,
        on: bool,
        now_ms: u64,
    ) -> Vec<Effect> {
        let mut effects = Vec::new();
        let Some(entry) = self.entries.get_mut(subscriber.index()).and_then(Option::as_mut) else {
            return effects;
        };
        let publisher = publisher.filter(|p| *p != subscriber);
        let screen = &mut entry.screen;
        if screen.publisher != publisher {
            screen.publisher = publisher;
            screen.carrying = false;
            screen.line.reseat();
        }
        if screen.on != on {
            // When off nothing is sent; when on again it starts at a key frame and continues the
            // numbering.
            screen.on = on;
            screen.carrying = false;
            screen.line.reseat();
        }
        if let (Some(publisher), true, false) = (screen.publisher, screen.on, screen.carrying) {
            self.want_key(publisher, SCREEN_LAYER, now_ms, &mut effects);
        }
        effects
    }

    /// Limits the screen line of `subscriber` to temporal layers up to `tier`.
    pub fn set_screen_tier(&mut self, subscriber: Member, tier: u8) {
        if let Some(entry) = self.entries.get_mut(subscriber.index()).and_then(Option::as_mut) {
            entry.screen.tier = tier.min(TIERS - 1);
        }
    }

    /// Highest temporal layer the screen line may carry.
    #[must_use]
    pub fn screen_tier(&self, subscriber: Member) -> u8 {
        self.entries
            .get(subscriber.index())
            .and_then(Option::as_ref)
            .map_or(TIERS - 1, |entry| entry.screen.tier)
    }

    /// Leaves the screen line open for a publisher that sends nothing now, so that its next key
    /// frame goes without waiting for a plan.
    pub fn rest_screen(&mut self, subscriber: Member, publisher: Member) {
        let Some(entry) = self.entries.get_mut(subscriber.index()).and_then(Option::as_mut) else {
            return;
        };
        let screen = &mut entry.screen;
        let publisher = Some(publisher).filter(|p| *p != subscriber);
        if screen.publisher != publisher || !screen.on || screen.carrying {
            screen.publisher = publisher;
            screen.on = true;
            screen.carrying = false;
            screen.line.reseat();
        }
    }

    /// Publisher of the screen line of `subscriber` and whether it carries it.
    #[must_use]
    pub fn screen_of(&self, subscriber: Member) -> (Option<Member>, bool) {
        self.entries
            .get(subscriber.index())
            .and_then(Option::as_ref)
            // `carrying` is reset whenever `on` changes and set only by a forwarded packet.
            .map_or((None, false), |e| (e.screen.publisher, e.screen.carrying))
    }

    /// Returns the number of layer switches since the last call.
    pub fn take_switches(&mut self) -> u64 {
        std::mem::take(&mut self.switches)
    }

    /// Removes a participant, frees its slots in others and gives them to waiting participants.
    pub fn leave(&mut self, member: Member) -> Vec<Effect> {
        let mut effects = Vec::new();
        if self.entries.get_mut(member.index()).and_then(Option::take).is_none() {
            return effects;
        }
        for (place, entry) in self.entries.iter_mut().enumerate() {
            let Some(entry) = entry else { continue };
            for (at, slot) in entry.slots.iter_mut().enumerate() {
                if slot.publisher == Some(member) {
                    slot.publisher = None;
                    slot.layer = None;
                    slot.want = Some(0);
                    if let (Ok(subscriber), Ok(slot)) = (u8::try_from(place), u8::try_from(at)) {
                        effects.push(Effect::Freed { subscriber: Member(subscriber), slot });
                    }
                }
            }
            if entry.screen.publisher == Some(member) {
                entry.screen.publisher = None;
                entry.screen.carrying = false;
                entry.screen.line.reseat();
            }
        }
        self.fill(&mut effects);
        effects
    }

    /// Slot of `publisher` at `subscriber`.
    #[must_use]
    pub fn slot_of(&self, subscriber: Member, publisher: Member) -> Option<u8> {
        let entry = self.entries.get(subscriber.index())?.as_ref()?;
        let at =
            entry.slots.iter().take(entry.capacity).position(|s| s.publisher == Some(publisher))?;
        u8::try_from(at).ok()
    }

    /// Publisher in a slot of `subscriber`.
    #[must_use]
    pub fn publisher_in(&self, subscriber: Member, slot: u8) -> Option<Member> {
        let entry = self.entries.get(subscriber.index())?.as_ref()?;
        entry.slots.get(usize::from(slot))?.publisher
    }

    /// Routes one packet of `from`, given its sender numbers and, for a picture, its parsed head
    /// (`None` counts as a key frame of a single layer). Writes the destinations to `out` and
    /// returns their number.
    #[allow(clippy::too_many_arguments, reason = "the numbers of one packet, each a plain value")]
    pub fn route(
        &mut self,
        from: Member,
        kind: Kind,
        seq: u64,
        timestamp: u32,
        head: Option<Head>,
        now_ms: u64,
        out: &mut Forwards,
    ) -> usize {
        if kind == Kind::Screen {
            return self.route_screen(from, seq, timestamp, head, now_ms, out);
        }
        let mut written = 0;
        let (layer, key) = head.map_or((0, true), |h| (h.layer, h.key));
        for (place, entry) in self.entries.iter_mut().enumerate() {
            let Some(entry) = entry else { continue };
            let capacity = entry.capacity;
            let Some((at, slot)) = entry
                .slots
                .iter_mut()
                .enumerate()
                .take(capacity)
                .find(|(_, s)| s.publisher == Some(from))
            else {
                continue;
            };
            if kind == Kind::Video {
                // The slot switches at a key frame of the wanted layer and keeps the old one until
                // then.
                if slot.want == Some(layer) && slot.layer != Some(layer) && key {
                    if slot.layer.is_some() {
                        self.switches = self.switches.saturating_add(1);
                    }
                    slot.layer = Some(layer);
                    if let Some(line) = slot.lines.get_mut(kind.index()) {
                        line.reseat();
                    }
                }
                if slot.layer != Some(layer) {
                    continue;
                }
            }
            let Some(line) = slot.lines.get_mut(kind.index()) else { continue };
            let Some((seq, timestamp, picture, tl0)) =
                line.apply(kind, seq, timestamp, now_ms, head)
            else {
                continue;
            };
            let (Ok(to), Ok(slot)) = (u8::try_from(place), u8::try_from(at)) else { continue };
            if let Some(target) = out.get_mut(written) {
                *target = Forward { to: Member(to), slot, seq, timestamp, picture, tl0 };
                written += 1;
            }
        }
        written
    }

    /// Sends a screen packet to every screen line that carries it, or starts to at a key frame.
    fn route_screen(
        &mut self,
        from: Member,
        seq: u64,
        timestamp: u32,
        head: Option<Head>,
        now_ms: u64,
        out: &mut Forwards,
    ) -> usize {
        let mut written = 0;
        let key = head.is_none_or(|h| h.key);
        let (tier, start) = head.map_or((0, true), |h| (h.layer, h.start || h.key));
        for (place, entry) in self.entries.iter_mut().enumerate() {
            let Some(entry) = entry else { continue };
            let screen = &mut entry.screen;
            if screen.publisher != Some(from) || !screen.on {
                continue;
            }
            if !screen.carrying {
                if !key {
                    continue;
                }
                screen.carrying = true;
                screen.sent = screen.tier;
                screen.kept = true;
            }
            if start {
                // The temporal layer limit changes only between frames.
                if screen.tier < screen.sent {
                    screen.sent = screen.tier;
                } else if screen.tier > screen.sent && tier == screen.sent.saturating_add(1) {
                    screen.sent = tier;
                }
                screen.kept = tier <= screen.sent;
            }
            if !screen.kept {
                screen.line.skip(start, head.is_some_and(|h| h.picture.is_some()));
                continue;
            }
            let Some((seq, timestamp, picture, tl0)) =
                screen.line.apply(Kind::Screen, seq, timestamp, now_ms, head)
            else {
                continue;
            };
            let Ok(to) = u8::try_from(place) else { continue };
            if let Some(target) = out.get_mut(written) {
                *target =
                    Forward { to: Member(to), slot: SCREEN_SLOT, seq, timestamp, picture, tl0 };
                written += 1;
            }
        }
        written
    }

    /// Handles a key frame request for the sender of `slot` of `subscriber` ([`SCREEN_SLOT`] for
    /// the screen line). At most one per gap; the rest are merged and released by [`Router::tick`].
    pub fn key_frame_wanted(&mut self, subscriber: Member, slot: u8, now_ms: u64) -> Vec<Effect> {
        let mut effects = Vec::new();
        if slot == SCREEN_SLOT {
            if let Some(publisher) = self.screen_of(subscriber).0 {
                self.want_key(publisher, SCREEN_LAYER, now_ms, &mut effects);
            }
            return effects;
        }
        let (layer, want) = self.layer_of(subscriber, slot);
        if let (Some(publisher), Some(layer)) =
            (self.publisher_in(subscriber, slot), want.or(layer))
        {
            self.want_key(publisher, layer, now_ms, &mut effects);
        }
        effects
    }

    /// Releases requests held back by the gap.
    pub fn tick(&mut self, now_ms: u64) -> Vec<Effect> {
        let mut effects = Vec::new();
        for place in 0..MEMBERS {
            let Ok(index) = u8::try_from(place) else { continue };
            let Some(wanted) = self.entries.get(place).and_then(Option::as_ref).map(|e| e.wanted)
            else {
                continue;
            };
            for (layer, wanted) in (0u8..).zip(wanted) {
                if wanted {
                    self.want_key(Member(index), layer, now_ms, &mut effects);
                }
            }
        }
        effects
    }

    /// Next time [`Router::tick`] has something to release.
    #[must_use]
    pub fn next_tick(&self) -> Option<u64> {
        self.entries
            .iter()
            .flatten()
            .flat_map(|e| e.wanted.iter().zip(e.asked_ms))
            .filter(|(wanted, _)| **wanted)
            .filter_map(|(_, asked)| asked.map(|t| t.saturating_add(KEY_REQUEST_GAP_MS)))
            .min()
    }

    fn members(&self) -> Vec<Member> {
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, e)| e.is_some())
            .filter_map(|(place, _)| u8::try_from(place).ok().map(Member))
            .collect()
    }

    fn want_key(&mut self, publisher: Member, layer: u8, now_ms: u64, effects: &mut Vec<Effect>) {
        let Some(entry) = self.entries.get_mut(publisher.index()).and_then(Option::as_mut) else {
            return;
        };
        let (Some(asked), Some(wanted)) =
            (entry.asked_ms.get_mut(usize::from(layer)), entry.wanted.get_mut(usize::from(layer)))
        else {
            return;
        };
        let held_back =
            asked.is_some_and(|before| now_ms.saturating_sub(before) < KEY_REQUEST_GAP_MS);
        if held_back {
            *wanted = true;
        } else {
            *wanted = false;
            *asked = Some(now_ms);
            effects.push(Effect::KeyFrame { publisher, layer });
        }
    }

    /// Fills free slots with participants not yet shown there, in arrival order.
    fn fill(&mut self, effects: &mut Vec<Effect>) {
        let members = self.members();
        for &subscriber in &members {
            for &publisher in &members {
                if publisher == subscriber || self.slot_of(subscriber, publisher).is_some() {
                    continue;
                }
                let Some(entry) = self.entries.get_mut(subscriber.index()).and_then(Option::as_mut)
                else {
                    continue;
                };
                let capacity = entry.capacity;
                let Some((at, slot)) = entry
                    .slots
                    .iter_mut()
                    .enumerate()
                    .take(capacity)
                    .find(|(_, s)| s.publisher.is_none())
                else {
                    break;
                };
                slot.publisher = Some(publisher);
                slot.layer = None;
                slot.want = Some(0);
                for line in &mut slot.lines {
                    line.reseat();
                }
                if let Ok(slot) = u8::try_from(at) {
                    effects.push(Effect::Assigned { subscriber, slot, publisher });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route_one(
        r: &mut Router,
        from: Member,
        kind: Kind,
        seq: u64,
        ts: u32,
        now: u64,
    ) -> Vec<Forward> {
        // Every packet here is a key frame of the lowest layer, as of a single-layer sender.
        let mut out = [Forward::NONE; MEMBERS];
        let n = r.route(from, kind, seq, ts, None, now, &mut out);
        out.iter().take(n).copied().collect()
    }

    fn route_head(
        r: &mut Router,
        from: Member,
        seq: u64,
        ts: u32,
        head: Head,
        now: u64,
    ) -> Vec<Forward> {
        let mut out = [Forward::NONE; MEMBERS];
        let n = r.route(from, Kind::Video, seq, ts, Some(head), now, &mut out);
        out.iter().take(n).copied().collect()
    }

    fn three() -> (Router, Member, Member, Member) {
        let mut r = Router::new();
        let (a, _) = r.join(SLOTS).unwrap();
        let (b, _) = r.join(SLOTS).unwrap();
        let (c, _) = r.join(SLOTS).unwrap();
        (r, a, b, c)
    }

    #[test]
    fn everybody_sees_everybody_else_and_not_themselves() {
        let (r, a, b, c) = three();
        for (me, others) in [(a, [b, c]), (b, [a, c]), (c, [a, b])] {
            for other in others {
                assert!(r.slot_of(me, other).is_some());
            }
            assert!(r.slot_of(me, me).is_none());
        }
    }

    #[test]
    fn a_packet_goes_to_each_other_participant_once_under_the_numbers_of_the_slot() {
        let (mut r, a, b, c) = three();
        let out = route_one(&mut r, a, Kind::Video, 40_000, 7, 10);
        let mut to: Vec<_> = out.iter().map(|f| f.to).collect();
        to.sort();
        assert_eq!(to, vec![b, c]);
        assert!(out.iter().all(|f| f.seq == FIRST_SEQ));
        // Numbers continue regardless of the sender's own.
        let out = route_one(&mut r, a, Kind::Video, 40_001, 3_007, 40);
        assert!(out.iter().all(|f| f.seq == FIRST_SEQ + 1 && f.timestamp == 3_007));
    }

    fn screen(r: &mut Router, from: Member, seq: u64, key: bool, now: u64) -> Vec<Forward> {
        let mut out = [Forward::NONE; MEMBERS];
        let head = Head { layer: 0, key, start: true, picture: None, tl0: None };
        let n = r.route(
            from,
            Kind::Screen,
            seq,
            90 * u32::try_from(seq).unwrap(),
            Some(head),
            now,
            &mut out,
        );
        out.iter().take(n).copied().collect()
    }

    #[test]
    fn the_screen_line_goes_by_numbers_one_past_the_slots_and_the_layers() {
        assert_eq!(usize::from(SCREEN_SLOT), SLOTS);
        assert_eq!(usize::from(SCREEN_LAYER), LAYERS);
    }

    #[test]
    fn a_screen_goes_to_the_lines_that_name_its_sender_from_a_key_frame_on() {
        let (mut r, a, b, c) = three();
        let effects = r.set_screen(b, Some(a), true, 0);
        assert_eq!(effects, vec![Effect::KeyFrame { publisher: a, layer: SCREEN_LAYER }]);
        assert!(screen(&mut r, a, 1, false, 10).is_empty(), "before a key frame");
        let out = screen(&mut r, a, 2, true, 20);
        assert_eq!(out.len(), 1);
        assert_eq!((out[0].to, out[0].slot, out[0].seq), (b, SCREEN_SLOT, FIRST_SEQ));
        let out = screen(&mut r, a, 3, false, 30);
        assert_eq!((out[0].to, out[0].seq), (b, FIRST_SEQ + 1));
        assert_eq!(r.screen_of(b), (Some(a), true));
        assert_eq!(r.screen_of(c), (None, false), "a line that named nobody");
        // A presenter is never sent its own screen.
        assert!(r.set_screen(a, Some(a), true, 40).is_empty());
        assert!(screen(&mut r, a, 4, true, 50).iter().all(|f| f.to != a));
    }

    #[test]
    fn a_screen_line_that_rests_takes_the_next_key_frame_and_nothing_before_it() {
        let (mut r, a, b, _) = three();
        r.rest_screen(b, a);
        assert!(screen(&mut r, a, 1, false, 10).is_empty(), "a delta frame went to an empty line");
        assert_eq!(screen(&mut r, a, 2, true, 20).len(), 1);
        r.rest_screen(b, a);
        assert!(screen(&mut r, a, 3, false, 30).is_empty(), "a resting line went on without a key");
        assert_eq!(screen(&mut r, a, 4, true, 40).len(), 1);
        r.rest_screen(a, a);
        assert!(
            screen(&mut r, a, 5, true, 50).iter().all(|f| f.to == b),
            "its own screen came back"
        );
    }

    /// One screen packet of a temporal layer.
    fn tiered(
        r: &mut Router,
        from: Member,
        seq: u64,
        tier: u8,
        start: bool,
        key: bool,
    ) -> Vec<Forward> {
        let mut out = [Forward::NONE; MEMBERS];
        let picture = u16::try_from(100 + seq).unwrap();
        let head = Head { layer: tier, key, start, picture: Some(picture), tl0: Some(7) };
        let n = r.route(
            from,
            Kind::Screen,
            seq,
            90 * u32::try_from(seq).unwrap(),
            Some(head),
            seq,
            &mut out,
        );
        out.iter().take(n).copied().collect()
    }

    #[test]
    fn a_screen_line_at_a_lower_tier_drops_the_frames_above_it_and_its_numbers_go_on_without_a_gap()
    {
        let (mut r, a, b, _) = three();
        let _ = r.set_screen(b, Some(a), true, 0);
        r.set_screen_tier(b, 0);
        let first = tiered(&mut r, a, 1, 0, true, true);
        assert_eq!(first.len(), 1);
        assert!(tiered(&mut r, a, 2, 2, true, false).is_empty(), "a frame of tier 2 went by");
        assert!(tiered(&mut r, a, 3, 1, true, false).is_empty(), "a frame of tier 1 went by");
        let next = tiered(&mut r, a, 4, 0, true, false);
        assert_eq!(next.len(), 1);
        assert_eq!(next[0].seq, first[0].seq + 1, "a gap in the sequence of the line");
        assert_eq!(
            next[0].picture.unwrap(),
            first[0].picture.unwrap() + 1,
            "a gap in the picture ids of the line"
        );
    }

    #[test]
    fn a_screen_line_goes_up_one_tier_at_a_time_each_at_a_frame_of_that_tier() {
        let (mut r, a, b, _) = three();
        let _ = r.set_screen(b, Some(a), true, 0);
        r.set_screen_tier(b, 0);
        assert_eq!(tiered(&mut r, a, 1, 0, true, true).len(), 1);
        r.set_screen_tier(b, 2);
        assert!(
            tiered(&mut r, a, 2, 2, true, false).is_empty(),
            "tier 2 came before a frame of tier 1 had gone"
        );
        assert_eq!(tiered(&mut r, a, 3, 1, true, false).len(), 1, "tier 1 is taken at its frame");
        assert_eq!(tiered(&mut r, a, 4, 2, true, false).len(), 1, "tier 2 is taken after it");
    }

    #[test]
    fn a_screen_line_that_goes_down_keeps_the_frame_it_is_in_whole() {
        let (mut r, a, b, _) = three();
        let _ = r.set_screen(b, Some(a), true, 0);
        assert_eq!(tiered(&mut r, a, 1, 0, true, true).len(), 1);
        assert_eq!(tiered(&mut r, a, 2, 2, true, false).len(), 1);
        r.set_screen_tier(b, 0);
        assert_eq!(tiered(&mut r, a, 3, 2, false, false).len(), 1, "a frame was cut in two");
        assert!(
            tiered(&mut r, a, 4, 2, true, false).is_empty(),
            "the next frame of tier 2 went by"
        );
    }

    #[test]
    fn a_screen_line_that_is_paused_stops_and_starts_again_at_a_key_frame_with_its_numbers_going_on()
     {
        let (mut r, a, b, _) = three();
        let _ = r.set_screen(b, Some(a), true, 0);
        let _ = screen(&mut r, a, 1, true, 10);
        let _ = screen(&mut r, a, 2, false, 20);
        let _ = r.set_screen(b, Some(a), false, 30);
        assert_eq!(r.screen_of(b), (Some(a), false), "a paused line carries nothing");
        assert!(screen(&mut r, a, 3, true, 40).is_empty(), "paused");
        let effects = r.set_screen(b, Some(a), true, 5_000);
        assert_eq!(effects, vec![Effect::KeyFrame { publisher: a, layer: SCREEN_LAYER }]);
        assert!(screen(&mut r, a, 4, false, 5_010).is_empty(), "before a key frame");
        let out = screen(&mut r, a, 5, true, 5_020);
        assert_eq!(out[0].seq, FIRST_SEQ + 2, "the numbers of the line go on");
    }

    #[test]
    fn a_page_asking_for_a_key_frame_of_its_screen_line_asks_the_presenter() {
        let (mut r, a, b, c) = three();
        let _ = r.set_screen(b, Some(a), true, 0);
        let _ = screen(&mut r, a, 1, true, 10);
        let effects = r.key_frame_wanted(b, SCREEN_SLOT, 10_000);
        assert_eq!(effects, vec![Effect::KeyFrame { publisher: a, layer: SCREEN_LAYER }]);
        assert!(r.key_frame_wanted(c, SCREEN_SLOT, 10_000).is_empty(), "no screen named");
    }

    #[test]
    fn a_presenter_who_leaves_frees_every_screen_line_that_named_it() {
        let (mut r, a, b, _) = three();
        let _ = r.set_screen(b, Some(a), true, 0);
        let _ = screen(&mut r, a, 1, true, 10);
        let _ = r.leave(a);
        assert_eq!(r.screen_of(b), (None, false));
    }

    #[test]
    fn a_packet_goes_nowhere_without_a_slot() {
        let mut r = Router::new();
        let (a, _) = r.join(SLOTS).unwrap();
        assert!(route_one(&mut r, a, Kind::Audio, 1, 1, 0).is_empty());
    }

    #[test]
    fn a_full_room_takes_nobody() {
        let mut r = Router::new();
        for _ in 0..MEMBERS {
            assert!(r.join(SLOTS).is_some());
        }
        assert!(r.join(SLOTS).is_none());
        assert_eq!(r.len(), MEMBERS);
    }

    #[test]
    fn a_capacity_larger_than_the_slots_is_refused() {
        assert!(Router::new().join(SLOTS + 1).is_none());
    }

    #[test]
    fn a_participant_with_fewer_slots_sees_the_first_to_come_and_the_next_when_one_goes() {
        let mut r = Router::new();
        let (a, _) = r.join(SLOTS).unwrap();
        let (b, _) = r.join(SLOTS).unwrap();
        let (c, _) = r.join(1).unwrap();
        let (d, _) = r.join(SLOTS).unwrap();
        assert!(r.slot_of(c, a).is_some());
        assert!(r.slot_of(c, b).is_none() && r.slot_of(c, d).is_none());
        let effects = r.leave(a);
        assert!(effects.contains(&Effect::Freed { subscriber: c, slot: 0 }));
        assert!(effects.contains(&Effect::Assigned { subscriber: c, slot: 0, publisher: b }));
        assert_eq!(r.publisher_in(c, 0), Some(b));
    }

    #[test]
    fn a_slot_goes_on_from_where_it_stopped_when_its_sender_changes() {
        let mut r = Router::new();
        let (a, _) = r.join(1).unwrap();
        let (b, _) = r.join(1).unwrap();
        // `a` sees `b`, which sends 5 video packets at 30 fps (90 kHz).
        let mut last = Forward::NONE;
        for i in 0..5u64 {
            let out = route_one(
                &mut r,
                b,
                Kind::Video,
                500 + i,
                90_000 + 3_000 * u32::try_from(i).unwrap(),
                33 * i,
            );
            last = *out.iter().find(|f| f.to == a).unwrap();
        }
        assert_eq!(last.seq, FIRST_SEQ + 4);
        r.leave(b);
        let (c, _) = r.join(1).unwrap();
        assert_eq!(r.publisher_in(a, 0), Some(c));
        // The numbers of `c` differ; those of the slot continue.
        let out = route_one(&mut r, c, Kind::Video, 9, 123_456, 1_200);
        let next = *out.iter().find(|f| f.to == a).unwrap();
        assert_eq!(next.seq, last.seq + 1);
        // The clock advanced by the elapsed 1.068 s.
        let gap = next.timestamp.wrapping_sub(last.timestamp);
        assert!((90_000..=110_000).contains(&gap), "gap {gap}");
    }

    #[test]
    fn a_late_packet_of_before_the_first_one_is_not_written_below_the_slot() {
        let mut r = Router::new();
        let (a, _) = r.join(1).unwrap();
        let (b, _) = r.join(1).unwrap();
        let first = route_one(&mut r, b, Kind::Audio, 100, 0, 0);
        assert_eq!(first.iter().find(|f| f.to == a).unwrap().seq, FIRST_SEQ);
        // Packet 99 arrives late, below the slot's first.
        assert!(route_one(&mut r, b, Kind::Audio, 99, 0, 5).is_empty());
        // But 101 and then a reordered pair still go.
        assert!(!route_one(&mut r, b, Kind::Audio, 102, 0, 10).is_empty());
        assert!(!route_one(&mut r, b, Kind::Audio, 101, 0, 11).is_empty());
    }

    #[test]
    fn nothing_the_old_sender_used_is_used_again_by_the_new_one() {
        let mut r = Router::new();
        let (a, _) = r.join(1).unwrap();
        let (b, _) = r.join(1).unwrap();
        for i in 0..10 {
            route_one(&mut r, b, Kind::Audio, 700 + i, 960 * u32::try_from(i).unwrap(), 20 * i);
        }
        r.leave(b);
        let (c, _) = r.join(1).unwrap();
        // 50 arrives after 51, below the first, and is dropped.
        let first = route_one(&mut r, c, Kind::Audio, 51, 1, 310);
        let used = first.iter().find(|f| f.to == a).unwrap().seq;
        assert_eq!(used, FIRST_SEQ + 10);
        assert!(route_one(&mut r, c, Kind::Audio, 50, 1, 311).is_empty());
    }

    #[test]
    fn the_numbers_of_the_sender_may_wrap_and_those_of_the_slot_follow() {
        let mut r = Router::new();
        let (a, _) = r.join(1).unwrap();
        let (b, _) = r.join(1).unwrap();
        let mut seqs = Vec::new();
        for (i, seq) in [65_534u64, 65_535, 65_536, 65_537].into_iter().enumerate() {
            let out = route_one(
                &mut r,
                b,
                Kind::Video,
                seq,
                (u32::MAX - 2_000).wrapping_add(1_000 * u32::try_from(i).unwrap()),
                30 * i as u64,
            );
            seqs.push(out.iter().find(|f| f.to == a).unwrap().seq);
        }
        assert_eq!(seqs, vec![1000, 1001, 1002, 1003]);
    }

    #[test]
    fn a_request_for_a_key_frame_is_made_at_once_and_then_held_for_the_gap() {
        let mut r = Router::new();
        let (a, _) = r.join(1).unwrap();
        let (b, effects) = r.join(1).unwrap();
        // No request before the newcomer's connection is established.
        assert!(!effects.iter().any(|e| matches!(e, Effect::KeyFrame { .. })));
        let effects = r.ready(b, 0);
        assert!(effects.contains(&Effect::KeyFrame { publisher: a, layer: 0 }));
        assert!(effects.contains(&Effect::KeyFrame { publisher: b, layer: 0 }));
        // A second request within the gap is held.
        assert!(r.key_frame_wanted(a, 0, 100).is_empty());
        assert!(r.tick(200).is_empty());
        assert_eq!(r.next_tick(), Some(KEY_REQUEST_GAP_MS));
        assert_eq!(r.tick(300), vec![Effect::KeyFrame { publisher: b, layer: 0 }]);
        assert_eq!(r.next_tick(), None);
    }

    #[test]
    fn leaving_twice_changes_nothing_and_a_place_is_reused() {
        let (mut r, a, b, _c) = three();
        assert!(!r.leave(a).is_empty());
        assert!(r.leave(a).is_empty());
        assert_eq!(r.len(), 2);
        let (d, _) = r.join(SLOTS).unwrap();
        assert_eq!(d, a, "the place of the one who left");
        assert!(r.slot_of(d, b).is_some());
    }

    fn head(layer: u8, key: bool, picture: u16, tl0: u8) -> Head {
        Head { layer, key, start: true, picture: Some(picture), tl0: Some(tl0) }
    }

    #[test]
    fn a_slot_carries_one_layer_and_takes_another_only_at_a_key_frame_of_it() {
        let mut r = Router::new();
        let (a, _) = r.join(1).unwrap();
        let (b, _) = r.join(1).unwrap();
        // `b` sends three layers; the slot starts at the lowest, at its key frame.
        assert!(
            route_head(&mut r, b, 10, 0, head(0, false, 5, 1), 0).is_empty(),
            "no key frame yet"
        );
        assert_eq!(route_head(&mut r, b, 11, 0, head(0, true, 6, 1), 1).len(), 1);
        assert!(route_head(&mut r, b, 900, 0, head(2, true, 77, 9), 2).is_empty(), "not its layer");
        // A key frame of the highest layer is requested; the lowest stays until it arrives.
        let effects = r.set_layer(a, 0, Some(2), 3);
        assert_eq!(effects, vec![Effect::KeyFrame { publisher: b, layer: 2 }]);
        assert_eq!(route_head(&mut r, b, 12, 3_000, head(0, false, 7, 1), 33).len(), 1);
        assert!(route_head(&mut r, b, 901, 3_000, head(2, false, 78, 9), 34).is_empty());
        let moved = route_head(&mut r, b, 902, 6_000, head(2, true, 79, 10), 66);
        assert_eq!(moved.len(), 1);
        assert_eq!(r.layer_of(a, 0), (Some(2), Some(2)));
        assert!(
            route_head(&mut r, b, 13, 6_000, head(0, false, 8, 1), 67).is_empty(),
            "the old layer stops"
        );
        assert_eq!(r.take_switches(), 1);
    }

    #[test]
    fn across_a_change_of_layer_every_number_of_the_slot_goes_on() {
        let mut r = Router::new();
        let (a, _) = r.join(1).unwrap();
        let (b, _) = r.join(1).unwrap();
        let first = route_head(&mut r, b, 100, 50_000, head(0, true, 30_000, 200), 0)[0];
        let second = route_head(&mut r, b, 101, 53_000, head(0, false, 30_001, 200), 33)[0];
        r.set_layer(a, 0, Some(1), 40);
        // The other layer has its own numbers, with the picture id near the 15-bit wrap.
        let third = route_head(&mut r, b, 7_000, 9_000_000, head(1, true, 32_767, 3), 66)[0];
        let fourth = route_head(&mut r, b, 7_001, 9_003_000, head(1, false, 0, 3), 99)[0];
        assert_eq!([first.seq, second.seq, third.seq, fourth.seq], [1000, 1001, 1002, 1003]);
        assert_eq!(first.picture, Some(30_000));
        assert_eq!(
            [second.picture, third.picture, fourth.picture],
            [Some(30_001), Some(30_002), Some(30_003)]
        );
        assert_eq!([first.tl0, third.tl0], [Some(200), Some(201)]);
        let gap = third.timestamp.wrapping_sub(second.timestamp);
        assert!((2_000..=4_000).contains(&gap), "the clock went on by the time that passed: {gap}");
        assert_eq!(fourth.timestamp.wrapping_sub(third.timestamp), 3_000);
    }

    #[test]
    fn a_slot_that_wants_no_picture_carries_none_and_its_sound_goes_on() {
        let mut r = Router::new();
        let (a, _) = r.join(1).unwrap();
        let (b, _) = r.join(1).unwrap();
        assert_eq!(route_head(&mut r, b, 1, 0, head(0, true, 1, 1), 0).len(), 1);
        assert!(r.set_layer(a, 0, None, 10).is_empty(), "nobody is asked for anything");
        assert!(route_head(&mut r, b, 2, 0, head(0, true, 2, 1), 20).is_empty());
        assert_eq!(route_one(&mut r, b, Kind::Audio, 1, 0, 20).len(), 1);
        // Wanted again: resumes at the next key frame under the slot's numbers.
        assert_eq!(
            r.set_layer(a, 0, Some(0), 30),
            vec![Effect::KeyFrame { publisher: b, layer: 0 }]
        );
        assert!(route_head(&mut r, b, 3, 0, head(0, false, 3, 1), 40).is_empty());
        let back = route_head(&mut r, b, 4, 0, head(0, true, 4, 2), 50);
        assert_eq!(back[0].seq, FIRST_SEQ + 1);
    }

    #[test]
    fn key_frames_of_different_layers_are_asked_for_apart_and_each_is_held_for_the_gap() {
        let mut r = Router::new();
        let (a, _) = r.join(2).unwrap();
        let (b, _) = r.join(2).unwrap();
        let (c, _) = r.join(2).unwrap();
        let slot_ab = r.slot_of(a, b).unwrap();
        let slot_cb = r.slot_of(c, b).unwrap();
        assert_eq!(
            r.set_layer(a, slot_ab, Some(2), 0),
            vec![Effect::KeyFrame { publisher: b, layer: 2 }]
        );
        assert_eq!(
            r.set_layer(c, slot_cb, Some(1), 10),
            vec![Effect::KeyFrame { publisher: b, layer: 1 }]
        );
        // A second request within the gap is held and released after it.
        assert!(r.key_frame_wanted(a, slot_ab, 100).is_empty());
        assert_eq!(r.tick(KEY_REQUEST_GAP_MS), vec![Effect::KeyFrame { publisher: b, layer: 2 }]);
        // A key frame of layer 0 satisfies neither.
        assert!(route_head(&mut r, b, 1, 0, head(0, true, 1, 1), KEY_REQUEST_GAP_MS).is_empty());
    }

    #[test]
    fn a_new_sender_in_a_slot_starts_at_the_lowest_layer() {
        let mut r = Router::new();
        let (a, _) = r.join(1).unwrap();
        let (b, _) = r.join(1).unwrap();
        r.set_layer(a, 0, Some(2), 0);
        r.leave(b);
        let (_c, _) = r.join(1).unwrap();
        assert_eq!(r.layer_of(a, 0), (None, Some(0)));
    }

    #[test]
    fn a_layer_out_of_range_is_not_taken() {
        let mut r = Router::new();
        let (a, _) = r.join(1).unwrap();
        let (_b, _) = r.join(1).unwrap();
        assert!(r.set_layer(a, 0, Some(u8::try_from(LAYERS).unwrap()), 0).is_empty());
        assert_eq!(r.layer_of(a, 0), (None, Some(0)));
    }
}
