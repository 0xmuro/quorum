// SPDX-License-Identifier: AGPL-3.0-only
//! The only module that names `str0m`. Its interface uses the relay's own types: a participant's
//! packet, a key frame request from a slot, a datagram to send; an offer, a datagram, a packet for
//! a slot. Replacing the library touches only this file.
//!
//! One [`Link`] is one participant's connection: ICE (lite), DTLS-SRTP and RTCP, with no socket,
//! thread or clock. The host supplies datagrams and time and takes the output.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Instant;

use str0m::bwe::{Bitrate, BweKind};
use str0m::change::SdpOffer;
use str0m::channel::ChannelId;
use str0m::format::Codec;
use str0m::media::{Direction, KeyframeRequestKind, MediaKind, Mid, Pt, Rid};
use str0m::net::{Protocol, Receive};
use str0m::rtp::{ExtensionValues, RtpWrite, SeqNo, Ssrc, Vp8Descriptor};
use str0m::{Candidate, Event, IceConnectionState, Input, Output, Rtc};

use crate::allocate::START_BPS;
use crate::router::{Forward, Head, Kind, LAYERS, SCREEN_LAYER, SCREEN_SLOT, SLOTS, TIERS};
use crate::view::{self, RIDS};

/// Why an offer was rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    /// The text is not an offer the library accepts.
    #[error("not an offer")]
    Offer,
    /// The offer does not describe a participant: one sending line each of audio and video, equal
    /// numbers of receiving lines up to the slot count, and only the two formats.
    #[error("not the shape of a participant")]
    Shape,
}

/// A participant's packet with its header numbers and, for a picture, the layer and the clear VP8
/// descriptor and first frame byte. The payload is forwarded unchanged.
#[derive(Clone, Debug)]
pub(crate) struct Packet {
    pub kind: Kind,
    pub seq: u64,
    pub timestamp: u32,
    pub marker: bool,
    pub arrived: Instant,
    pub payload: Arc<[u8]>,
    pub head: Option<Head>,
    descriptor: Option<Vp8Descriptor>,
}

impl Packet {
    /// Size on the wire: payload, RTP header with extensions, SRTP tag, IP and UDP. Layer costs use
    /// it.
    pub(crate) fn wire_bytes(&self) -> usize {
        self.payload.len().saturating_add(70)
    }
}

/// Whether the packet starts a frame: S bit and partition 0 of the VP8 descriptor (RFC 7741 §4.2).
fn starts_frame(payload: &[u8]) -> bool {
    payload.first().is_some_and(|b| b & 0x17 == 0x10)
}

/// Temporal layer (TID) of a VP8 packet, 0 if the descriptor has none. Every read is bounded; a
/// truncated packet gives 0.
fn tier_of(payload: &[u8]) -> u8 {
    let Some(&first) = payload.first() else { return 0 };
    if first & 0x80 == 0 {
        return 0;
    }
    let Some(&flags) = payload.get(1) else { return 0 };
    let (has_picture, has_tl0, has_tid, has_key) =
        (flags & 0x80 != 0, flags & 0x40 != 0, flags & 0x20 != 0, flags & 0x10 != 0);
    if !has_tid && !has_key {
        return 0;
    }
    let mut at: usize = 2;
    if has_picture {
        let long = payload.get(at).is_some_and(|b| b & 0x80 != 0);
        at = at.saturating_add(if long { 2 } else { 1 });
    }
    if has_tl0 {
        at = at.saturating_add(1);
    }
    match (has_tid, payload.get(at)) {
        (true, Some(byte)) => (byte >> 6).min(TIERS - 1),
        _ => 0,
    }
}

/// [`read_head`] for a screen packet, with the temporal layer in place of the layer.
pub(crate) fn read_screen(payload: &[u8]) -> (Head, Option<Vp8Descriptor>) {
    let (mut head, descriptor) = read_head(0, payload);
    head.layer = tier_of(payload);
    (head, descriptor)
}

/// Reads a picture packet of `layer`: key frame start, picture id and TL0PICIDX. A payload that is
/// not VP8 is no key frame and has no numbers, but is still forwarded with its layer.
pub(crate) fn read_head(layer: u8, payload: &[u8]) -> (Head, Option<Vp8Descriptor>) {
    let descriptor = Vp8Descriptor::parse(payload).ok();
    let head = Head {
        layer,
        key: descriptor.is_some_and(|d| d.starts_keyframe(payload)),
        start: starts_frame(payload),
        picture: descriptor.and_then(|d| d.picture_id()),
        tl0: descriptor.and_then(|d| d.tl0_pic_idx()),
    };
    (head, descriptor)
}

/// Events of a connection for the host.
pub(crate) trait Sink {
    /// A datagram to send.
    fn transmit(&mut self, to: SocketAddr, data: &[u8]);
    /// A packet from the participant.
    fn packet(&mut self, packet: Packet);
    /// The browser behind `slot` requests a key frame.
    fn key_frame(&mut self, slot: u8);
    /// The connection is established.
    fn connected(&mut self);
    /// Estimated bandwidth to the participant, in bits per second.
    fn estimate(&mut self, bps: u64);
    /// The participant opened a data channel the page does not have; the connection ends.
    fn channel_refused(&mut self);
    /// A data channel message from the participant.
    fn view(&mut self, message: &[u8]);
}

/// A receiving line: its mid and the outgoing stream, looked up at the first write.
#[derive(Clone, Copy, Debug)]
struct Line {
    mid: Mid,
    ssrc: Option<Ssrc>,
}

#[derive(Clone, Copy, Debug, Default)]
struct SlotLines {
    audio: Option<Line>,
    video: Option<Line>,
}

/// Lines of the offer, in order.
#[derive(Debug, Default)]
struct Shape {
    send_audio: Option<Mid>,
    send_video: Option<Mid>,
    /// More than one sending line of a kind, or another direction: not a participant.
    broken: bool,
    slots: Vec<SlotLines>,
    receive_audio: usize,
    receive_video: usize,
    /// Rids of the layers of the sending video line; empty for a single picture without rids.
    layers: Vec<String>,
    /// Number of data channel lines.
    channels: usize,
    /// Lines of the sent and the received screen: a second sending video line without layers, and a
    /// receiving video line with no audio line before it.
    send_screen: Option<Mid>,
    receive_screen: Option<Line>,
}

/// A participant's connection.
pub(crate) struct Link {
    rtc: Rtc,
    shape: Shape,
    audio_pt: Option<Pt>,
    video_pt: Option<Pt>,
    /// The page's data channel, once open.
    channel: Option<ChannelId>,
}

impl std::fmt::Debug for Link {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Link").field("alive", &self.rtc.is_alive()).finish_non_exhaustive()
    }
}

impl Link {
    /// Accepts an offer whose size and ticket were checked and returns the answer. `local` is the
    /// relay's address, the only candidate.
    ///
    /// # Errors
    ///
    /// [`Refused`] if the offer does not describe a participant.
    pub(crate) fn accept(
        offer: &str,
        local: SocketAddr,
        now: Instant,
    ) -> Result<(Self, String, usize), Refused> {
        let offer = SdpOffer::from_sdp_string(offer).map_err(|_| Refused::Offer)?;
        let mut rtc = Rtc::builder()
            .set_rtp_mode(true)
            .set_ice_lite(true)
            // Only the two formats that pass the frame transform, and their companions, are
            // answered.
            .clear_codecs()
            .enable_opus(true, false)
            .enable_vp8(true)
            // Bandwidth is estimated from TWCC feedback. The plan has its own hysteresis, so the
            // estimate is used unsmoothed.
            .enable_bwe(Some(Bitrate::bps(START_BPS)))
            .set_bwe_smoothing(false)
            .build(now);
        rtc.add_local_candidate(Candidate::host(local, "udp").map_err(|_| Refused::Offer)?);
        let answer = rtc.sdp_api().accept_offer(offer).map_err(|_| Refused::Offer)?.to_sdp_string();
        // The agent stays lite and starts no checks, but the answer omits `a=ice-lite`: libwebrtc
        // nominates a pair of a lite peer one second late, and the library sends no DTLS before
        // nomination.
        let answer = answer.replace("a=ice-lite\r\n", "");
        // The library reports the offer's lines only after connecting, too late to refuse. The
        // shape is read from the answer, which states each line's direction or refusal, before it
        // is sent.
        let mut link = Self {
            rtc,
            shape: shape_of_answer(&answer),
            audio_pt: None,
            video_pt: None,
            channel: None,
        };
        link.audio_pt = link.pt_of(Codec::Opus);
        link.video_pt = link.pt_of(Codec::Vp8);
        let capacity = link.check_shape()?;
        Ok((link, answer, capacity))
    }

    fn pt_of(&self, codec: Codec) -> Option<Pt> {
        self.rtc.codec_config().iter().find(|p| p.spec().codec == codec).map(|p| p.pt())
    }

    fn check_shape(&self) -> Result<usize, Refused> {
        let shape = &self.shape;
        let formats = self.audio_pt.is_some() && self.video_pt.is_some();
        let lines = shape.send_audio.is_some() && shape.send_video.is_some();
        let pairs = shape.receive_audio == shape.receive_video
            && shape.slots.iter().all(|s| s.audio.is_some() && s.video.is_some());
        // Only the page's layer names, each once; at most one data channel.
        let layers = shape.layers.len() <= LAYERS
            && shape.layers.iter().all(|r| RIDS.contains(&r.as_str()))
            && shape
                .layers
                .iter()
                .enumerate()
                .all(|(at, r)| shape.layers.iter().take(at).all(|x| x != r));
        if shape.broken
            || !formats
            || !lines
            || !pairs
            || !layers
            || shape.channels > 1
            || shape.slots.len() > SLOTS
        {
            return Err(Refused::Shape);
        }
        Ok(shape.slots.len())
    }

    /// Whether a datagram belongs to this connection.
    pub(crate) fn accepts(&self, source: SocketAddr, destination: SocketAddr, data: &[u8]) -> bool {
        let Ok(receive) = Receive::new(Protocol::Udp, source, destination, data) else {
            return false;
        };
        self.rtc.accepts(&Input::Receive(Instant::now(), receive))
    }

    /// Feeds a datagram.
    pub(crate) fn receive(
        &mut self,
        now: Instant,
        source: SocketAddr,
        destination: SocketAddr,
        data: &[u8],
    ) {
        let Ok(receive) = Receive::new(Protocol::Udp, source, destination, data) else {
            return;
        };
        if self.rtc.handle_input(Input::Receive(now, receive)).is_err() {
            self.rtc.disconnect();
        }
    }

    /// Advances the time.
    pub(crate) fn tick(&mut self, now: Instant) {
        if self.rtc.handle_input(Input::Timeout(now)).is_err() {
            self.rtc.disconnect();
        }
    }

    /// Whether the connection is alive.
    pub(crate) fn is_alive(&self) -> bool {
        self.rtc.is_alive()
    }

    /// Closes the connection.
    pub(crate) fn close(&mut self) {
        self.rtc.disconnect();
    }

    /// Drains output and events until the next deadline, which is returned.
    pub(crate) fn poll(&mut self, sink: &mut impl Sink) -> Option<Instant> {
        loop {
            if !self.rtc.is_alive() {
                return None;
            }
            match self.rtc.poll_output() {
                Ok(Output::Transmit(t)) => sink.transmit(t.destination, &t.contents),
                Ok(Output::Timeout(at)) => return Some(at),
                Ok(Output::Event(event)) => self.event(event, sink),
                Err(_) => {
                    self.rtc.disconnect();
                    return None;
                }
            }
        }
    }

    fn event(&mut self, event: Event, sink: &mut impl Sink) {
        match event {
            Event::Connected => sink.connected(),
            Event::IceConnectionStateChange(IceConnectionState::Disconnected) => {
                self.rtc.disconnect();
            }
            Event::EgressBitrateEstimate(BweKind::Twcc { estimate, .. }) => {
                sink.estimate(estimate.as_u64());
            }
            Event::ChannelOpen(id, label) => {
                if label == view::LABEL && self.channel.is_none() {
                    self.channel = Some(id);
                } else {
                    // The page opens one channel of this name. Any other channel would hold a
                    // library stream (up to 65 535), so the connection ends.
                    sink.channel_refused();
                    self.rtc.disconnect();
                }
            }
            Event::ChannelData(data) => {
                if Some(data.id) == self.channel && data.binary {
                    sink.view(&data.data);
                }
            }
            Event::RtpPacket(packet) => {
                let Some((mid, rid)) = self
                    .rtc
                    .direct_api()
                    .stream_rx(&packet.header.ssrc)
                    .map(|s| (s.mid(), s.rid()))
                else {
                    return;
                };
                let (kind, expected) = if Some(mid) == self.shape.send_audio {
                    (Kind::Audio, self.audio_pt)
                } else if Some(mid) == self.shape.send_video {
                    (Kind::Video, self.video_pt)
                } else if Some(mid) == self.shape.send_screen {
                    (Kind::Screen, self.video_pt)
                } else {
                    return;
                };
                // Only the negotiated format is forwarded.
                if Some(packet.header.payload_type) != expected {
                    return;
                }
                // The layer of a picture comes from its rid, or is the single layer of a sender
                // without rids. An unknown rid is dropped.
                let (head, descriptor) = if kind == Kind::Screen {
                    // A screen has no rid; its temporal layers are in the descriptor.
                    if rid.is_some() {
                        return;
                    }
                    let (head, descriptor) = read_screen(&packet.payload);
                    (Some(head), descriptor)
                } else if kind == Kind::Video {
                    let layer = match rid {
                        Some(rid) => match RIDS.iter().position(|name| **name == *rid) {
                            Some(at) if self.shape.layers.iter().any(|l| **l == *rid) => at,
                            _ => return,
                        },
                        None if self.shape.layers.is_empty() => 0,
                        None => return,
                    };
                    let Ok(layer) = u8::try_from(layer) else { return };
                    let (head, descriptor) = read_head(layer, &packet.payload);
                    (Some(head), descriptor)
                } else {
                    (None, None)
                };
                sink.packet(Packet {
                    kind,
                    seq: *packet.seq_no,
                    timestamp: packet.header.timestamp,
                    marker: packet.header.marker,
                    arrived: packet.timestamp,
                    payload: Arc::clone(&packet.payload),
                    head,
                    descriptor,
                });
            }
            Event::KeyframeRequest(request)
                if self.shape.receive_screen.is_some_and(|l| l.mid == request.mid) =>
            {
                sink.key_frame(SCREEN_SLOT);
            }
            Event::KeyframeRequest(request) => {
                let slot = self
                    .shape
                    .slots
                    .iter()
                    .position(|s| s.video.is_some_and(|l| l.mid == request.mid));
                if let Some(slot) = slot.and_then(|at| u8::try_from(at).ok()) {
                    sink.key_frame(slot);
                }
            }
            _ => {}
        }
    }

    /// Writes a packet into the slot with the router's numbers. False if the slot or its stream is
    /// missing.
    pub(crate) fn write(&mut self, forward: &Forward, packet: &Packet) -> bool {
        let (slot, kind, seq, timestamp) =
            (forward.slot, packet.kind, forward.seq, forward.timestamp);
        let pt = match kind {
            Kind::Audio => self.audio_pt,
            Kind::Video | Kind::Screen => self.video_pt,
        };
        let Some(pt) = pt else { return false };
        let line = match kind {
            Kind::Screen if slot == SCREEN_SLOT => self.shape.receive_screen.as_mut(),
            Kind::Screen => None,
            Kind::Audio => {
                self.shape.slots.get_mut(usize::from(slot)).and_then(|l| l.audio.as_mut())
            }
            Kind::Video => {
                self.shape.slots.get_mut(usize::from(slot)).and_then(|l| l.video.as_mut())
            }
        };
        let Some(line) = line else { return false };
        let mut direct = self.rtc.direct_api();
        let ssrc = match line.ssrc {
            Some(ssrc) => ssrc,
            None => {
                // The library creates the stream of a sending line. A second declaration for the
                // line would replace it by hash table chance and stall this one, so declare only if
                // none exists.
                let ssrc = match direct.stream_tx_by_mid(line.mid, None).map(|s| s.ssrc()) {
                    Some(ssrc) => ssrc,
                    None => {
                        let ssrc = direct.new_ssrc();
                        let rtx = (kind != Kind::Audio).then(|| direct.new_ssrc());
                        direct.declare_stream_tx(ssrc, rtx, line.mid, None);
                        ssrc
                    }
                };
                line.ssrc = Some(ssrc);
                ssrc
            }
        };
        // No header extension is passed on: they belong to the sender's connection, and the audio
        // level would reveal who speaks.
        let mut write = RtpWrite::new(
            pt,
            SeqNo::from(seq),
            timestamp,
            packet.arrived,
            Arc::clone(&packet.payload),
        )
        .marker(packet.marker)
        .ext_vals(ExtensionValues::default())
        .nackable(kind != Kind::Audio);
        // The slot's picture id and TL0PICIDX overwrite the sender's on send; the payload is not
        // copied.
        if let Some(descriptor) = packet.descriptor {
            let mut patch = descriptor.patch();
            if let Some(picture) = forward.picture {
                patch = patch.picture_id(picture);
            }
            if let Some(tl0) = forward.tl0 {
                patch = patch.tl0_pic_idx(tl0);
            }
            if let Ok(patch) = patch.build() {
                write = write.vp8_patch(patch);
            }
        }
        let Some(stream) = direct.stream_tx(&ssrc) else { return false };
        stream.write_rtp(write);
        true
    }

    /// Requests a key frame of a sent layer, or of the screen ([`SCREEN_LAYER`]).
    pub(crate) fn request_key_frame(&mut self, layer: u8) {
        if layer == SCREEN_LAYER {
            let Some(mid) = self.shape.send_screen else { return };
            if let Some(stream) = self.rtc.direct_api().stream_rx_by_mid(mid, None) {
                stream.request_keyframe(KeyframeRequestKind::Pli);
            }
            return;
        }
        let Some(mid) = self.shape.send_video else { return };
        let rid = if self.shape.layers.is_empty() {
            None
        } else {
            match RIDS.get(usize::from(layer)) {
                Some(name) if self.shape.layers.iter().any(|l| l == name) => Some(Rid::from(*name)),
                _ => return,
            }
        };
        if let Some(stream) = self.rtc.direct_api().stream_rx_by_mid(mid, rid) {
            stream.request_keyframe(KeyframeRequestKind::Pli);
        }
    }

    /// Sets the bitrate the library probes for, with no padding floor.
    pub(crate) fn set_bitrate(&mut self, desired: u64) {
        self.rtc.bwe().set_bitrate(Bitrate::ZERO, Bitrate::bps(desired));
    }

    /// Sends a message to the page on its data channel, if open.
    pub(crate) fn tell(&mut self, message: &[u8]) -> bool {
        let Some(id) = self.channel else { return false };
        self.rtc.channel(id).is_some_and(|mut channel| channel.write(true, message).is_ok())
    }
}

/// One section of the answer: kind, open, mid, direction, rids.
type Section = (MediaKind, bool, Option<Mid>, Option<Direction>, Vec<String>);

/// Reads the shape from the relay's answer. A refused line (port 0), a line that is not simply
/// sending or receiving, or too many lines make it `broken`.
fn shape_of_answer(answer: &str) -> Shape {
    let mut shape = Shape::default();
    let mut section: Option<Section> = None;
    let finish = |shape: &mut Shape, section: Option<Section>| {
        let Some((kind, open, mid, direction, rids)) = section else { return };
        let (Some(mid), Some(direction), true) = (mid, direction, open) else {
            shape.broken = true;
            return;
        };
        // Only the first sent video line may have layers.
        if !rids.is_empty() {
            if (kind, direction) == (MediaKind::Video, Direction::RecvOnly)
                && shape.layers.is_empty()
                && shape.send_video.is_none()
            {
                shape.layers = rids;
            } else {
                shape.broken = true;
                return;
            }
        }
        match direction {
            // A line the relay receives on. The second such video line is the screen.
            Direction::RecvOnly => {
                let place = match kind {
                    MediaKind::Audio => &mut shape.send_audio,
                    MediaKind::Video if shape.send_video.is_some() => &mut shape.send_screen,
                    MediaKind::Video => &mut shape.send_video,
                };
                if place.replace(mid).is_some() {
                    shape.broken = true;
                }
            }
            // A received video line with no audio line waiting is the screen line, at most one.
            Direction::SendOnly
                if kind == MediaKind::Video && shape.receive_video == shape.receive_audio =>
            {
                if shape.receive_screen.replace(Line { mid, ssrc: None }).is_some() {
                    shape.broken = true;
                }
            }
            // A line the relay sends on: a slot.
            Direction::SendOnly => {
                let count = match kind {
                    MediaKind::Audio => &mut shape.receive_audio,
                    MediaKind::Video => &mut shape.receive_video,
                };
                *count += 1;
                let at = count.saturating_sub(1);
                if at >= SLOTS {
                    shape.broken = true;
                    return;
                }
                if shape.slots.len() <= at {
                    shape.slots.resize(at + 1, SlotLines::default());
                }
                if let Some(slot) = shape.slots.get_mut(at) {
                    let line = Line { mid, ssrc: None };
                    match kind {
                        MediaKind::Audio => slot.audio = Some(line),
                        MediaKind::Video => slot.video = Some(line),
                    }
                }
            }
            _ => shape.broken = true,
        }
    };
    for line in answer.lines().map(str::trim_end) {
        if let Some(rest) = line.strip_prefix("m=") {
            finish(&mut shape, section.take());
            let mut words = rest.split(' ');
            let kind = match words.next() {
                Some("audio") => Some(MediaKind::Audio),
                Some("video") => Some(MediaKind::Video),
                _ => None,
            };
            let open = words.next().is_some_and(|port| port != "0");
            match (kind, rest.starts_with("application ")) {
                (Some(kind), _) => section = Some((kind, open, None, None, Vec::new())),
                // The page's data channel.
                (None, true) if open => shape.channels += 1,
                _ => shape.broken = true,
            }
        } else if let Some((_, _, mid, direction, rids)) = section.as_mut() {
            if let Some(value) = line.strip_prefix("a=mid:") {
                *mid = Some(Mid::from(value));
            } else if let Some(rid) = line.strip_prefix("a=rid:") {
                // The answer receives the sender's layers as `a=rid:<name> recv`.
                let mut words = rid.split(' ');
                match (words.next(), words.next()) {
                    (Some(name), Some("recv")) if rids.len() < LAYERS => rids.push(name.to_owned()),
                    _ => shape.broken = true,
                }
            } else {
                *direction = match line {
                    "a=sendonly" => Some(Direction::SendOnly),
                    "a=recvonly" => Some(Direction::RecvOnly),
                    "a=sendrecv" => Some(Direction::SendRecv),
                    "a=inactive" => Some(Direction::Inactive),
                    _ => *direction,
                };
            }
        }
    }
    finish(&mut shape, section.take());
    shape
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_screen_packet_says_its_tier_and_whether_it_starts_a_frame() {
        // S set, partition 0, no extension: first packet of a frame of layer 0.
        assert_eq!(read_tier(&[0x10, 0x00]), (0, true));
        // The same, not the first of its frame.
        assert_eq!(read_tier(&[0x00, 0x00]), (0, false));
        // X, then T; TID 2 in the top two bits of the T byte.
        assert_eq!(read_tier(&[0x90, 0x20, 0x80, 0x00]), (2, true));
        // X, then I (15-bit picture id) and T: TID 1, not the first of its frame.
        assert_eq!(read_tier(&[0x80, 0xa0, 0x92, 0x34, 0x40, 0x00]), (1, false));
        // X, then L and T: TL0PICIDX precedes the T byte.
        assert_eq!(read_tier(&[0x90, 0x60, 0x05, 0xc0, 0x00]), (2, true));
        // 7-bit picture id.
        assert_eq!(read_tier(&[0x90, 0xa0, 0x12, 0x40, 0x00]), (1, true));
        // A layer beyond the known ones counts as the highest.
        assert_eq!(read_tier(&[0x90, 0x20, 0xc0, 0x00]), (TIERS - 1, true));
    }

    #[test]
    fn a_screen_packet_that_is_cut_short_says_nothing_and_does_not_panic() {
        for cut in 0..6 {
            let packet = [0x90, 0xe0, 0x92, 0x34, 0x05, 0x40];
            let _ = read_tier(packet.get(..cut).unwrap_or_default());
        }
        assert_eq!(read_tier(&[]), (0, false));
        assert_eq!(read_tier(&[0x90, 0x20]), (0, true));
    }

    fn read_tier(payload: &[u8]) -> (u8, bool) {
        let head = read_screen(payload).0;
        (head.layer, head.start)
    }
}
