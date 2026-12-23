// SPDX-License-Identifier: AGPL-3.0-only
//! One relay thread: a socket, its rooms and the datagram loop. A room stays on one thread, so the
//! packet path takes no lock; new participants arrive over a channel.
//!
//! Every call into a connection runs under `catch_unwind`. A panic of the library on a
//! participant's input ends that connection, is counted and logged by location only, and bans the
//! address for a minute. The release profile keeps `panic = "unwind"` for this crate.

use std::collections::HashMap;
use std::net::{SocketAddr, UdpSocket};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use quorum_proto::RoomId;

use crate::admission::{Gate, Refusal, Used, Verified};
use crate::allocate::{ALIVE_BPS, Allocator, EVERY_MS, LINES, Meter, Offer, START_BPS};
use crate::engine::{Link, Packet, Refused, Sink};
use crate::limits::{Attempts, Source};
use crate::metrics::Metrics;
use crate::router::{
    Effect, Forward, Forwards, Kind, LAYERS, MEMBERS, Member, Router, SLOTS, TIERS,
};
use crate::stun::ufrag_of_binding_request;
use crate::view::{self, Carried, Told};

/// Maximum rooms per thread.
pub(crate) const MAX_ROOMS_PER_SHARD: usize = 1_024;

/// A screen counts as present this long after its last packet.
const SCREEN_QUIET_MS: u64 = 3_000;

/// Time from the answer to the first media.
const CONNECT_TERM: Duration = Duration::from_secs(20);

/// Silence after which an established connection is ended. A browser sends reports every second and
/// an ICE check every five. A vanished participant holds one of eight places until then.
const SILENCE_TERM: Duration = Duration::from_secs(10);

/// Minimum time between renewals of one connection, so that a page cannot keep the thread verifying
/// signatures.
const RENEW_SPACING_MS: u64 = 1_000;

/// Ban of an address whose input caused a panic.
const PANIC_PENALTY: Duration = Duration::from_secs(60);

/// Maximum remote addresses per connection.
const MAX_PEERS: usize = 8;

/// Why a participant was refused. It is only counted: the participant gets one generic refusal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Denied {
    /// Certificate, reuse or the room's ticket memory.
    Ticket(Refusal),
    /// Unacceptable offer.
    Offer(Refused),
    /// The room or the thread is full.
    Full,
}

/// A participant to admit: a verified ticket and its offer.
pub(crate) struct Join {
    /// The ticket, from [`crate::admission::Gate::verify`].
    pub ticket: Verified,
    /// Offer, already checked against the limits.
    pub offer: String,
    /// Source address, for banning.
    pub source: Source,
    /// Channel for the answer.
    pub reply: tokio::sync::oneshot::Sender<Result<String, Denied>>,
}

/// Command to a thread.
pub(crate) enum Command {
    /// Admit a participant.
    Join(Join),
}

/// Configuration and handles of a thread.
pub(crate) struct Shard {
    /// Socket of the thread.
    pub socket: UdpSocket,
    /// The single candidate announced in every answer.
    pub announce: SocketAddr,
    /// What it is told.
    pub commands: Receiver<Command>,
    /// Counters, shared with whoever reads them.
    pub metrics: Arc<Metrics>,
    /// Attempt limits per address, shared with the web side.
    pub attempts: Arc<Mutex<Attempts>>,
    /// Origin of the router's millisecond clock.
    pub started: Instant,
    /// Verifies renewal tickets, as the web side verifies the first.
    pub gate: Arc<Gate>,
}

struct Member1 {
    link: Link,
    source: Source,
    /// Remote addresses of the connection.
    peers: Vec<SocketAddr>,
    ufrag: Option<Box<[u8]>>,
    connected: bool,
    since: Instant,
    /// Time of the last datagram.
    heard: Instant,
    /// Has events not processed yet.
    touched: bool,
    /// Time the connection asked to be called.
    due: Option<Instant>,
    /// Bandwidth estimate to it, its wishes, the planner and what it was last told.
    estimate: u64,
    wants: [u8; SLOTS],
    allocator: Allocator,
    told: Option<Told>,
    /// Meters of its video layers and audio.
    layers: [Meter; LAYERS],
    sound: Meter,
    /// Slot whose sender's screen its page asked for.
    screen_from: Option<u8>,
    /// The last plan allowed the screen.
    screen_on: bool,
    /// Meters of its screen by temporal layer, and the time of the last packet.
    screen: [Meter; LAYERS],
    screen_heard_ms: Option<u64>,
    /// Certificate fingerprint that every ticket must name.
    fingerprint: [u8; 32],
    /// Expiry of the last ticket, in seconds.
    until: u64,
    /// Time of the last renewal on the router's clock.
    renewal_ms: Option<u64>,
}

impl Member1 {
    /// No screen packet for [`SCREEN_QUIET_MS`].
    fn screen_quiet(&self, now_ms: u64) -> bool {
        self.screen_heard_ms.is_none_or(|at| now_ms.saturating_sub(at) >= SCREEN_QUIET_MS)
    }
}

/// Rate of the screen up to each temporal layer. A screen that is not quiet costs at least
/// [`ALIVE_BPS`].
fn tier_rates(sent: [u64; LAYERS], quiet: bool) -> [u64; LAYERS] {
    let mut out = [0u64; LAYERS];
    if quiet {
        return out;
    }
    let mut sum = 0u64;
    for (rung, rate) in out.iter_mut().zip(sent) {
        sum = sum.saturating_add(rate);
        *rung = sum.max(ALIVE_BPS);
    }
    out
}

struct Room {
    router: Router,
    members: [Option<Member1>; MEMBERS],
    /// Time of the last plan.
    planned_ms: Option<u64>,
}

impl Room {
    fn new() -> Self {
        Self { router: Router::new(), members: std::array::from_fn(|_| None), planned_ms: None }
    }
}

/// Collects the output of a polled connection; transmits are sent at once.
struct Collector<'a> {
    socket: &'a UdpSocket,
    metrics: &'a Metrics,
    packets: &'a mut Vec<Packet>,
    key_frames: &'a mut Vec<u8>,
    connected: &'a mut bool,
    estimate: &'a mut Option<u64>,
    wants: &'a mut Option<view::Wants>,
    renewal: &'a mut Option<[u8; quorum_proto::ticket::LEN]>,
}

impl Sink for Collector<'_> {
    fn transmit(&mut self, to: SocketAddr, data: &[u8]) {
        if self.socket.send_to(data, to).is_ok() {
            self.metrics.datagrams_out.fetch_add(1, Relaxed);
            self.metrics.bytes_out.fetch_add(data.len() as u64, Relaxed);
        } else {
            self.metrics.send_failed.fetch_add(1, Relaxed);
        }
    }
    fn packet(&mut self, packet: Packet) {
        self.packets.push(packet);
    }
    fn key_frame(&mut self, slot: u8) {
        self.key_frames.push(slot);
    }
    fn connected(&mut self) {
        *self.connected = true;
    }
    fn estimate(&mut self, bps: u64) {
        *self.estimate = Some(bps);
    }
    fn channel_refused(&mut self) {
        self.metrics.channels_refused.fetch_add(1, Relaxed);
    }
    fn view(&mut self, message: &[u8]) {
        if let Some(ticket) = view::read_renewal(message) {
            *self.renewal = Some(*ticket);
            return;
        }
        match view::read_wants(message) {
            Some(wants) => {
                *self.wants = Some(wants);
                self.metrics.view_messages.fetch_add(1, Relaxed);
            }
            None => {
                self.metrics.view_refused.fetch_add(1, Relaxed);
            }
        }
    }
}

impl Shard {
    /// Runs the thread until its channel closes.
    pub(crate) fn run(self) {
        let mut state = State {
            rooms: HashMap::new(),
            used: Used::new(),
            by_source: HashMap::new(),
            by_ufrag: HashMap::new(),
            packets: Vec::new(),
            key_frames: Vec::new(),
            buffer: vec![0u8; 2_048],
            shard: self,
            last_sweep: Instant::now(),
            reported: [0; 3],
        };
        state.run();
    }
}

struct State {
    shard: Shard,
    rooms: HashMap<RoomId, Room>,
    used: Used,
    by_source: HashMap<SocketAddr, (RoomId, Member)>,
    by_ufrag: HashMap<Box<[u8]>, (RoomId, Member)>,
    /// Scratch space, so that the packet path does not allocate.
    packets: Vec<Packet>,
    key_frames: Vec<u8>,
    buffer: Vec<u8>,
    last_sweep: Instant,
    /// Rooms, connections and tickets already added to the counters.
    reported: [u64; 3],
}

/// Whether a renewal comes sooner than [`RENEW_SPACING_MS`].
fn too_soon(last_ms: Option<u64>, now_ms: u64) -> bool {
    last_ms.is_some_and(|at| now_ms.saturating_sub(at) < RENEW_SPACING_MS)
}

fn unix_seconds() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

impl State {
    fn millis(&self, now: Instant) -> u64 {
        u64::try_from(now.saturating_duration_since(self.shard.started).as_millis())
            .unwrap_or(u64::MAX)
    }

    fn run(&mut self) {
        loop {
            let now = Instant::now();
            loop {
                match self.shard.commands.try_recv() {
                    Ok(Command::Join(join)) => self.join(join, now),
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
                }
            }
            self.drive_all(now);
            self.housekeeping(now);
            #[cfg(feature = "count-allocs")]
            self.shard.metrics.allocs_thread.store(quorum_test_alloc::allocations(), Relaxed);
            let wait = self
                .next_wake(now)
                .saturating_duration_since(now)
                .clamp(Duration::from_micros(200), Duration::from_millis(50));
            self.shard.socket.set_read_timeout(Some(wait)).ok();
            let mut buffer = std::mem::take(&mut self.buffer);
            buffer.resize(2_048, 0);
            if let Ok((n, source)) = self.shard.socket.recv_from(&mut buffer)
                && let Some(data) = buffer.get(..n)
            {
                self.datagram(Instant::now(), source, data);
            }
            self.buffer = buffer;
        }
    }

    fn next_wake(&self, now: Instant) -> Instant {
        let mut next = now + Duration::from_millis(50);
        for room in self.rooms.values() {
            for member in room.members.iter().flatten() {
                if member.touched {
                    return now;
                }
                if let Some(due) = member.due {
                    next = next.min(due);
                }
            }
            if let Some(held) = room.router.next_tick() {
                let at = self.shard.started + Duration::from_millis(held);
                next = next.min(at);
            }
            if let Some(planned) = room.planned_ms {
                let at =
                    self.shard.started + Duration::from_millis(planned.saturating_add(EVERY_MS));
                next = next.min(at);
            }
        }
        next
    }

    // ---------------------------------------------------------------- taking a participant in

    fn join(&mut self, join: Join, now: Instant) {
        let result = self.admit(&join, now);
        match &result {
            Ok(_) => self.shard.metrics.joined.fetch_add(1, Relaxed),
            Err(Denied::Ticket(_)) => self.shard.metrics.refused_ticket.fetch_add(1, Relaxed),
            Err(Denied::Offer(Refused::Shape)) => {
                self.shard.metrics.refused_shape.fetch_add(1, Relaxed)
            }
            Err(Denied::Offer(Refused::Offer)) => {
                self.shard.metrics.refused_offer.fetch_add(1, Relaxed)
            }
            Err(Denied::Full) => self.shard.metrics.refused_full.fetch_add(1, Relaxed),
        };
        // The requester may be gone.
        join.reply.send(result).ok();
    }

    /// Checks the certificate, then the offer and the room, and marks the ticket used last, so
    /// that only an admitted participant spends it.
    fn admit(&mut self, join: &Join, now: Instant) -> Result<String, Denied> {
        let seconds = unix_seconds();
        self.used.check(&join.ticket, &join.offer, seconds).map_err(Denied::Ticket)?;
        let room_id = join.ticket.room;
        if !self.rooms.contains_key(&room_id) && self.rooms.len() >= MAX_ROOMS_PER_SHARD {
            return Err(Denied::Full);
        }
        let metrics = &self.shard.metrics;
        // The offer is untrusted, so it is parsed under the guard.
        let accepted =
            catch_unwind(AssertUnwindSafe(|| Link::accept(&join.offer, self.shard.announce, now)));
        let (link, answer, capacity) = match accepted {
            Ok(Ok(accepted)) => accepted,
            Ok(Err(refused)) => return Err(Denied::Offer(refused)),
            Err(_) => {
                metrics.panics.fetch_add(1, Relaxed);
                punish_source(&self.shard.attempts, join.source, self.millis(now));
                return Err(Denied::Offer(Refused::Offer));
            }
        };
        let room = self.rooms.entry(room_id).or_insert_with(Room::new);
        let Some((member, effects)) = room.router.join(capacity) else {
            if room.router.is_empty() {
                self.rooms.remove(&room_id);
            }
            return Err(Denied::Full);
        };
        if let Err(refusal) = self.used.mark(&join.ticket, seconds) {
            let room = self.rooms.get_mut(&room_id);
            if let Some(room) = room {
                room.router.leave(member);
                if room.router.is_empty() {
                    self.rooms.remove(&room_id);
                }
            }
            return Err(Denied::Ticket(refusal));
        }
        let ufrag = ufrag_of_answer(&answer);
        if let Some(room) = self.rooms.get_mut(&room_id)
            && let Some(place) = room.members.get_mut(member.index())
        {
            *place = Some(Member1 {
                link,
                source: join.source,
                peers: Vec::new(),
                ufrag: ufrag.clone(),
                connected: false,
                since: now,
                heard: now,
                touched: true,
                due: None,
                estimate: START_BPS,
                wants: [u8::try_from(LAYERS).unwrap_or(u8::MAX); SLOTS],
                allocator: Allocator::default(),
                told: None,
                layers: [Meter::default(); LAYERS],
                sound: Meter::default(),
                screen_from: None,
                screen_on: false,
                screen: Default::default(),
                screen_heard_ms: None,
                fingerprint: join.ticket.fingerprint,
                until: join.ticket.expires_at,
                renewal_ms: None,
            });
        }
        if let Some(ufrag) = ufrag {
            self.by_ufrag.insert(ufrag, (room_id, member));
        }
        self.apply(room_id, &effects, now);
        Ok(answer)
    }

    // ---------------------------------------------------------------- datagrams

    fn datagram(&mut self, now: Instant, source: SocketAddr, data: &[u8]) {
        let now_ms = self.millis(now);
        self.shard.metrics.datagrams_in.fetch_add(1, Relaxed);
        let target = if let Some(ufrag) = ufrag_of_binding_request(data) {
            // The ICE check names its connection; the remote address is learned here.
            self.by_ufrag.get(ufrag).copied()
        } else {
            self.by_source.get(&source).copied()
        };
        let Some((room_id, member)) = target else {
            self.shard.metrics.stray.fetch_add(1, Relaxed);
            return;
        };
        let announce = self.shard.announce;
        let learned = {
            let Some(entry) = self
                .rooms
                .get_mut(&room_id)
                .and_then(|r| r.members.get_mut(member.index()))
                .and_then(Option::as_mut)
            else {
                return;
            };
            let first_time = !entry.peers.contains(&source);
            entry.heard = now;
            if first_time && !entry.link.accepts(source, announce, data) {
                // A known ufrag without valid integrity.
                self.shard.metrics.stray.fetch_add(1, Relaxed);
                return;
            }
            if first_time {
                if entry.peers.len() >= MAX_PEERS {
                    entry.peers.remove(0);
                }
                entry.peers.push(source);
            }
            // A panic ends the connection and bans the address.
            let received = guard(&self.shard.metrics, &mut entry.link, |link| {
                link.receive(now, source, announce, data)
            });
            if received.is_none() {
                punish_source(&self.shard.attempts, entry.source, now_ms);
            }
            entry.touched = true;
            first_time
        };
        if learned {
            self.by_source.insert(source, (room_id, member));
        }
    }

    // ---------------------------------------------------------------- driving connections

    fn drive_all(&mut self, now: Instant) {
        let ids: Vec<RoomId> = self.rooms.keys().copied().collect();
        for id in ids {
            self.drive(id, now);
        }
    }

    /// Polls every touched or due connection of the room until it is quiet.
    fn drive(&mut self, room_id: RoomId, now: Instant) {
        self.plan(room_id, now);
        for _round in 0..8 {
            let mut again = false;
            for place in 0..MEMBERS {
                again |= self.poll_one(room_id, place, now);
            }
            if !again {
                break;
            }
        }
        self.reap(room_id, now);
    }

    /// Handles one connection's timeout and output. Returns whether another now needs a turn.
    fn poll_one(&mut self, room_id: RoomId, place: usize, now: Instant) -> bool {
        let now_ms = self.millis(now);
        let Ok(index) = u8::try_from(place) else { return false };
        let member = member_at(index);
        let mut connected = false;
        let mut estimate = None;
        let mut wants = None;
        let mut named_screen = None;
        let mut renewal = None;
        let metrics = Arc::clone(&self.shard.metrics);
        {
            let Some(entry) = self
                .rooms
                .get_mut(&room_id)
                .and_then(|r| r.members.get_mut(place))
                .and_then(Option::as_mut)
            else {
                return false;
            };
            let due = entry.due.is_some_and(|at| at <= now);
            if !entry.touched && !due {
                return false;
            }
            entry.touched = false;
            let socket = &self.shard.socket;
            let (packets, key_frames) = (&mut self.packets, &mut self.key_frames);
            packets.clear();
            key_frames.clear();
            let alive = guard(&metrics, &mut entry.link, |link| {
                if due {
                    link.tick(now);
                }
                let mut collector = Collector {
                    socket,
                    metrics: &metrics,
                    packets,
                    key_frames,
                    connected: &mut connected,
                    estimate: &mut estimate,
                    wants: &mut wants,
                    renewal: &mut renewal,
                };
                link.poll(&mut collector)
            });
            match alive {
                Some(next) => entry.due = next,
                None => {
                    entry.link.close();
                    entry.due = None;
                    punish_source(&self.shard.attempts, entry.source, now_ms);
                }
            }
            if connected {
                entry.connected = true;
            }
            if let Some(bps) = estimate {
                entry.estimate = bps;
            }
            if let Some(wants) = wants {
                entry.wants = wants.caps;
                named_screen = wants.screen.filter(|slot| entry.screen_from != Some(*slot));
                entry.screen_from = wants.screen;
            }
        }
        if let Some(ticket) = renewal {
            self.renew(room_id, place, &ticket, now_ms);
        }
        if let Some(slot) = named_screen {
            let effects = self.await_screen(room_id, member, slot, now_ms);
            self.apply(room_id, &effects, now);
        }
        let mut touched_others = false;
        if connected {
            let effects = self
                .rooms
                .get_mut(&room_id)
                .map(|r| r.router.ready(member, now_ms))
                .unwrap_or_default();
            touched_others |= self.apply(room_id, &effects, now);
        }
        let packets = std::mem::take(&mut self.packets);
        let key_frames = std::mem::take(&mut self.key_frames);
        for slot in &key_frames {
            let effects = self
                .rooms
                .get_mut(&room_id)
                .map(|r| r.router.key_frame_wanted(member, *slot, now_ms))
                .unwrap_or_default();
            touched_others |= self.apply(room_id, &effects, now);
        }
        for packet in &packets {
            #[cfg(feature = "count-allocs")]
            let before = quorum_test_alloc::allocations();
            touched_others |= self.forward(room_id, member, packet, now, now_ms);
            #[cfg(feature = "count-allocs")]
            metrics
                .allocs_forward
                .fetch_add(quorum_test_alloc::allocations().wrapping_sub(before), Relaxed);
        }
        self.packets = packets;
        self.key_frames = key_frames;
        touched_others
    }

    /// Forwards one packet of `from`.
    fn forward(
        &mut self,
        room_id: RoomId,
        from: Member,
        packet: &Packet,
        now: Instant,
        now_ms: u64,
    ) -> bool {
        self.shard.metrics.packets_in.fetch_add(1, Relaxed);
        let mut out: Forwards = [Forward::default(); MEMBERS];
        let Some(room) = self.rooms.get_mut(&room_id) else { return false };
        if let Some(sender) = room.members.get_mut(from.index()).and_then(Option::as_mut) {
            let meter = match (packet.kind, packet.head) {
                (Kind::Screen, head) => {
                    sender.screen_heard_ms = Some(now_ms);
                    sender.screen.get_mut(usize::from(head.map_or(0, |h| h.layer)))
                }
                (_, Some(head)) => sender.layers.get_mut(usize::from(head.layer)),
                (_, None) => Some(&mut sender.sound),
            };
            if let Some(meter) = meter {
                meter.add(now_ms, packet.wire_bytes());
            }
        }
        let count = room.router.route(
            from,
            packet.kind,
            packet.seq,
            packet.timestamp,
            packet.head,
            now_ms,
            &mut out,
        );
        let metrics = Arc::clone(&self.shard.metrics);
        let mut touched = false;
        for forward in out.iter().take(count) {
            let Some(entry) = room.members.get_mut(forward.to.index()).and_then(Option::as_mut)
            else {
                continue;
            };
            if !entry.connected {
                metrics.not_connected.fetch_add(1, Relaxed);
                continue;
            }
            let ok = guard(&metrics, &mut entry.link, |link| link.write(forward, packet));
            match ok {
                Some(true) => {
                    metrics.packets_forwarded.fetch_add(1, Relaxed);
                    entry.touched = true;
                    touched = true;
                }
                Some(false) => {
                    metrics.write_failed.fetch_add(1, Relaxed);
                }
                None => {
                    entry.link.close();
                    punish_source(&self.shard.attempts, entry.source, now_ms);
                }
            }
        }
        let _ = now;
        touched
    }

    /// A named screen that sends nothing yet opens its line at once, so that its first key frame
    /// passes.
    fn await_screen(
        &mut self,
        room_id: RoomId,
        member: Member,
        slot: u8,
        now_ms: u64,
    ) -> Vec<Effect> {
        let Some(room) = self.rooms.get_mut(&room_id) else { return Vec::new() };
        let Some(publisher) = room.router.publisher_in(member, slot) else { return Vec::new() };
        let quiet = room
            .members
            .get(publisher.index())
            .and_then(Option::as_ref)
            .is_some_and(|sender| sender.screen_quiet(now_ms));
        let Some(entry) = room.members.get_mut(member.index()).and_then(Option::as_mut) else {
            return Vec::new();
        };
        if !quiet || !entry.allocator.may_resume(0, now_ms) {
            return Vec::new();
        }
        entry.screen_on = true;
        room.router.set_screen(member, Some(publisher), true, now_ms)
    }

    /// Every [`EVERY_MS`], plans the layers of each participant and reports them.
    fn plan(&mut self, room_id: RoomId, now: Instant) {
        let now_ms = self.millis(now);
        let metrics = Arc::clone(&self.shard.metrics);
        let Some(room) = self.rooms.get_mut(&room_id) else { return };
        if room.planned_ms.is_some_and(|at| now_ms < at.saturating_add(EVERY_MS)) {
            return;
        }
        room.planned_ms = Some(now_ms);
        // Current send rates. A still screen may send a frame a second or less, so it counts as
        // present for 3 s after its last packet.
        let mut rates = [[0u64; LAYERS]; MEMBERS];
        let mut sound = [0u64; MEMBERS];
        let mut screens = [0u64; MEMBERS];
        let mut tiers = [[0u64; LAYERS]; MEMBERS];
        for (place, entry) in room.members.iter_mut().enumerate() {
            let Some(entry) = entry else { continue };
            if let (Some(rate), Some(heard), Some(screen), Some(tier)) = (
                rates.get_mut(place),
                sound.get_mut(place),
                screens.get_mut(place),
                tiers.get_mut(place),
            ) {
                for (r, meter) in rate.iter_mut().zip(&mut entry.layers) {
                    *r = meter.bps(now_ms);
                }
                *heard = entry.sound.bps(now_ms);
                let mut by_tier = [0u64; LAYERS];
                for (r, meter) in by_tier.iter_mut().zip(&mut entry.screen) {
                    *r = meter.bps(now_ms);
                }
                *tier = tier_rates(by_tier, entry.screen_quiet(now_ms));
                *screen = tier.last().copied().unwrap_or(0);
            }
        }
        // Layers that some tile needs; senders encode only these. It ignores bandwidth, since a
        // layer that is not sent could never be planned.
        let mut needed = [0u8; MEMBERS];
        for place in 0..MEMBERS {
            let Ok(index) = u8::try_from(place) else { continue };
            let member = member_at(index);
            let Some(entry) = room.members.get(place).and_then(Option::as_ref) else { continue };
            for (at, want) in (0u8..).zip(entry.wants) {
                if let Some(cap) =
                    room.router.publisher_in(member, at).and_then(|p| needed.get_mut(p.index()))
                {
                    *cap = (*cap).max(want);
                }
            }
        }
        let mut effects = Vec::new();
        for place in 0..MEMBERS {
            let Ok(index) = u8::try_from(place) else { continue };
            let member = member_at(index);
            let Some(entry) = room.members.get_mut(place).and_then(Option::as_mut) else {
                continue;
            };
            if !entry.connected {
                continue;
            }
            // Line 0 of the plan is the screen line.
            let mut offers = [Offer::default(); LINES];
            let mut now_layers = [None; LINES];
            let screen_publisher =
                entry.screen_from.and_then(|slot| room.router.publisher_in(member, slot));
            if let (Some(publisher), Some(offer), Some(layer)) =
                (screen_publisher, offers.get_mut(0), now_layers.get_mut(0))
            {
                let rates = tiers.get(publisher.index()).copied().unwrap_or_default();
                *offer = Offer { cap: TIERS, rates };
                let (carrying, on) = (room.router.screen_of(member), entry.screen_on);
                *layer =
                    (carrying.0 == Some(publisher) && on).then(|| room.router.screen_tier(member));
            }
            let mut audio = 0u64;
            let mut count = 0u8;
            for slot in 0..SLOTS {
                let Ok(at) = u8::try_from(slot) else { continue };
                let Some(publisher) = room.router.publisher_in(member, at) else { continue };
                count = at.saturating_add(1);
                if let (Some(offer), Some(layer), Some(rate), Some(want)) = (
                    offers.get_mut(slot + 1),
                    now_layers.get_mut(slot + 1),
                    rates.get(publisher.index()),
                    entry.wants.get(slot),
                ) {
                    *offer = Offer { cap: *want, rates: *rate };
                    *layer = room.router.layer_of(member, at).1;
                }
                audio = audio.saturating_add(sound.get(publisher.index()).copied().unwrap_or(0));
            }
            let plan = entry.allocator.plan(now_ms, entry.estimate, audio, &offers, &now_layers);
            // A silent screen costs nothing and its line waits open.
            let waits = screen_publisher.filter(|p| {
                screens.get(p.index()) == Some(&0) && entry.allocator.may_resume(0, now_ms)
            });
            let screen_tier = plan.layers.first().copied().flatten();
            let screen_on = waits.is_some() || screen_tier.is_some();
            if let Some(tier) = screen_tier {
                room.router.set_screen_tier(member, tier);
            }
            entry.screen_on = screen_on;
            match waits {
                Some(publisher) => room.router.rest_screen(member, publisher),
                None => effects.extend(room.router.set_screen(
                    member,
                    screen_publisher,
                    screen_on,
                    now_ms,
                )),
            }
            let screen = match (plan.paused.first(), room.router.screen_of(member)) {
                (Some(true), _) => Carried::Paused,
                (_, (Some(_), true)) => Carried::Layer(0),
                _ => Carried::Nothing,
            };
            let mut carried = [Carried::Nothing; SLOTS];
            for slot in 0..SLOTS {
                let Ok(at) = u8::try_from(slot) else { continue };
                let (Some(&layer), Some(&paused), Some(was)) = (
                    plan.layers.get(slot + 1),
                    plan.paused.get(slot + 1),
                    now_layers.get(slot + 1),
                ) else {
                    continue;
                };
                if layer != *was {
                    effects.extend(room.router.set_layer(member, at, layer, now_ms));
                }
                let (now_layer, want) = room.router.layer_of(member, at);
                if want.is_some() && want != now_layer {
                    // Repeat the request for a layer still awaited.
                    effects.extend(room.router.key_frame_wanted(member, at, now_ms));
                }
                if let Some(c) = carried.get_mut(slot) {
                    *c = match (paused, now_layer) {
                        (true, _) => Carried::Paused,
                        (false, Some(l)) => Carried::Layer(l),
                        (false, None) => Carried::Nothing,
                    };
                }
                if paused {
                    metrics.slots_paused.fetch_add(1, Relaxed);
                }
            }
            if guard(&metrics, &mut entry.link, |link| link.set_bitrate(plan.desired)).is_none() {
                continue;
            }
            let wanted = needed.get(place).map_or(0, |cap| {
                u8::try_from((1u16 << u16::from((*cap).min(8))).saturating_sub(1))
                    .unwrap_or(u8::MAX)
            });
            let told = Told { wanted, count, carried, screen };
            if entry.told != Some(told) {
                let (bytes, len) = told.bytes();
                let sent = guard(&metrics, &mut entry.link, |link| {
                    link.tell(bytes.get(..len).unwrap_or_default())
                });
                if sent == Some(true) {
                    entry.told = Some(told);
                    metrics.view_told.fetch_add(1, Relaxed);
                }
            }
            entry.touched = true;
        }
        metrics.layer_switches.fetch_add(room.router.take_switches(), Relaxed);
        self.apply(room_id, &effects, now);
    }

    /// Applies the router's effects. Returns whether a connection needs a turn.
    fn apply(&mut self, room_id: RoomId, effects: &[Effect], now: Instant) -> bool {
        let now_ms = self.millis(now);
        let metrics = Arc::clone(&self.shard.metrics);
        let mut touched = false;
        let Some(room) = self.rooms.get_mut(&room_id) else { return false };
        // A publisher placed in an established connection is asked for a key frame at once.
        let mut asked: Vec<Effect> = effects.to_vec();
        for effect in effects {
            if let Effect::Assigned { subscriber, slot, .. } = effect {
                let up = room
                    .members
                    .get(subscriber.index())
                    .and_then(Option::as_ref)
                    .is_some_and(|m| m.connected);
                if up {
                    asked.extend(room.router.key_frame_wanted(*subscriber, *slot, now_ms));
                }
            }
        }
        for effect in &asked {
            let Effect::KeyFrame { publisher, layer } = *effect else { continue };
            let Some(entry) = room.members.get_mut(publisher.index()).and_then(Option::as_mut)
            else {
                continue;
            };
            if !entry.connected {
                continue;
            }
            if guard(&metrics, &mut entry.link, |link| link.request_key_frame(layer)).is_some() {
                metrics.key_requests.fetch_add(1, Relaxed);
            } else {
                punish_source(&self.shard.attempts, entry.source, now_ms);
            }
            entry.touched = true;
            touched = true;
        }
        touched
    }

    /// Renews a stay with a new ticket for the same room and certificate that expires later.
    /// Anything else changes nothing. The ticket is not recorded as used: it renews only once and
    /// only its own connection, and recording it would let frequent renewals fill the room's share
    /// (`MAX_PER_ROOM`).
    fn renew(
        &mut self,
        room_id: RoomId,
        place: usize,
        ticket: &[u8; quorum_proto::ticket::LEN],
        now_ms: u64,
    ) {
        let seconds = unix_seconds();
        let metrics = Arc::clone(&self.shard.metrics);
        let Some(entry) = self
            .rooms
            .get_mut(&room_id)
            .and_then(|r| r.members.get_mut(place))
            .and_then(Option::as_mut)
        else {
            return;
        };
        let soon = too_soon(entry.renewal_ms, now_ms);
        entry.renewal_ms = Some(now_ms);
        let good = if soon {
            None
        } else {
            self.shard.gate.verify(ticket, seconds).ok().filter(|t| {
                t.room == room_id
                    && t.fingerprint == entry.fingerprint
                    && t.expires_at > entry.until
            })
        };
        match good {
            Some(t) => {
                entry.until = t.expires_at;
                metrics.renewed.fetch_add(1, Relaxed);
            }
            None => {
                metrics.renew_refused.fetch_add(1, Relaxed);
            }
        }
    }

    /// Removes dead and never-established connections.
    fn reap(&mut self, room_id: RoomId, now: Instant) {
        let Some(room) = self.rooms.get_mut(&room_id) else { return };
        let mut gone = Vec::new();
        let mut freed: Vec<Effect> = Vec::new();
        let seconds = unix_seconds();
        for (place, slot) in room.members.iter().enumerate() {
            let Some(entry) = slot else { continue };
            let never_came =
                !entry.connected && now.saturating_duration_since(entry.since) > CONNECT_TERM;
            let silent =
                entry.connected && now.saturating_duration_since(entry.heard) > SILENCE_TERM;
            // No new ticket in time: it may no longer be a member.
            let expired = seconds >= entry.until;
            if expired {
                self.shard.metrics.expired.fetch_add(1, Relaxed);
            }
            if !entry.link.is_alive() || never_came || silent || expired {
                gone.push(place);
            }
        }
        for place in gone {
            let Ok(index) = u8::try_from(place) else { continue };
            let member = member_at(index);
            let Some(entry) = room.members.get_mut(place).and_then(Option::take) else { continue };
            if let Some(ufrag) = &entry.ufrag {
                self.by_ufrag.remove(ufrag);
            }
            for peer in &entry.peers {
                self.by_source.remove(peer);
            }
            freed.extend(room.router.leave(member));
            self.shard.metrics.left.fetch_add(1, Relaxed);
        }
        let now_ms = self.millis(now);
        let mut held =
            self.rooms.get_mut(&room_id).map(|r| r.router.tick(now_ms)).unwrap_or_default();
        held.extend(freed);
        self.apply(room_id, &held, now);
        if self.rooms.get(&room_id).is_some_and(|r| r.router.is_empty()) {
            self.rooms.remove(&room_id);
        }
    }

    fn housekeeping(&mut self, now: Instant) {
        if now.saturating_duration_since(self.last_sweep) < Duration::from_secs(10) {
            return;
        }
        self.last_sweep = now;
        self.used.sweep(unix_seconds());
        let metrics = &self.shard.metrics;
        let links: usize = self.rooms.values().map(|r| r.members.iter().flatten().count()).sum();
        let counts = [self.rooms.len() as u64, links as u64, self.used.len() as u64];
        let gauges = [&metrics.rooms, &metrics.links, &metrics.used_tickets];
        for ((gauge, last), now) in gauges.into_iter().zip(&mut self.reported).zip(counts) {
            crate::metrics::report(gauge, last, now);
        }
    }
}

/// Bans an address whose connection panicked.
fn punish_source(attempts: &Mutex<Attempts>, source: Source, now_ms: u64) {
    if let Ok(mut attempts) = attempts.lock() {
        attempts.penalize(
            source,
            now_ms,
            u64::try_from(PANIC_PENALTY.as_millis()).unwrap_or(u64::MAX),
        );
    }
}

fn member_at(index: u8) -> Member {
    Member::at(index)
}

/// Something that can be closed after a failure.
trait Closable {
    fn close(&mut self);
}

impl Closable for Link {
    fn close(&mut self) {
        Self::close(self);
    }
}

/// Runs `step` on a connection. A panic closes it and logs only the location.
fn guard<L: Closable, R>(
    metrics: &Metrics,
    link: &mut L,
    step: impl FnOnce(&mut L) -> R,
) -> Option<R> {
    match catch_unwind(AssertUnwindSafe(|| step(link))) {
        Ok(result) => Some(result),
        Err(_) => {
            metrics.panics.fetch_add(1, Relaxed);
            link.close();
            None
        }
    }
}

/// The `ice-ufrag` of the answer, by which ICE checks name the connection.
fn ufrag_of_answer(answer: &str) -> Option<Box<[u8]>> {
    let line = answer.lines().find_map(|l| l.strip_prefix("a=ice-ufrag:"))?;
    let ufrag = line.trim();
    (!ufrag.is_empty()).then(|| ufrag.as_bytes().into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_screen_costs_is_counted_by_the_tiers_it_goes_in() {
        // Each step costs its own layer and those below.
        assert_eq!(tier_rates([100_000, 200_000, 400_000], false), [100_000, 300_000, 700_000]);
        // A live but nearly silent screen counts at the lowest layer.
        assert_eq!(tier_rates([0, 0, 0], false), [ALIVE_BPS; LAYERS]);
        // A quiet screen costs nothing.
        assert_eq!(tier_rates([100_000, 200_000, 400_000], true), [0; LAYERS]);
    }

    #[test]
    fn a_renewal_comes_a_whole_second_after_the_last_or_is_too_soon() {
        assert!(!too_soon(None, 0));
        assert!(too_soon(Some(5_000), 5_000));
        assert!(too_soon(Some(5_000), 5_999));
        assert!(!too_soon(Some(5_000), 6_000));
        // A clock that went back does not allow a check.
        assert!(too_soon(Some(5_000), 4_000));
    }

    #[derive(Default)]
    struct Fake {
        closed: bool,
        calls: u32,
    }

    impl Closable for Fake {
        fn close(&mut self) {
            self.closed = true;
        }
    }

    #[test]
    fn a_panic_ends_the_connection_and_is_counted_and_the_thread_goes_on() {
        let metrics = Metrics::default();
        let mut bad = Fake::default();
        let outcome = guard(&metrics, &mut bad, |f| {
            f.calls += 1;
            panic!("the library did not like the bytes");
        });
        assert!(outcome.is_none());
        assert!(bad.closed);
        assert_eq!(bad.calls, 1);
        assert_eq!(metrics.panics.load(Relaxed), 1);
        // Other connections are unaffected.
        let mut good = Fake::default();
        assert_eq!(
            guard(&metrics, &mut good, |f| {
                f.calls += 1;
                7
            }),
            Some(7)
        );
        assert!(!good.closed);
        assert_eq!(metrics.panics.load(Relaxed), 1);
    }
}
