// SPDX-License-Identifier: AGPL-3.0-only
//! Shared by the end-to-end tests and the load example: the relay with its web side on loopback,
//! and participants built from the client side of `str0m` that offer over real UDP. Tests assert
//! what a participant sees, not a model of the relay.
//!
//! Browser behaviour is checked with real browsers; this shows the relay's rules.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::cast_possible_truncation,
    clippy::let_underscore_must_use,
    unreachable_pub,
    dead_code,
    reason = "a test: a failure is how it reports"
)]

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, UdpSocket};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64ct::{Base64UrlUnpadded, Encoding};
use ed25519_dalek::{Signer, SigningKey};
use quorum_proto::RoomId;
use quorum_proto::ticket::Ticket;
use quorum_relay::admission::{Keys, fingerprint_of_offer};
use quorum_relay::metrics::Metrics;
use quorum_relay::server::{Config, Relay};
use str0m::change::{SdpAnswer, SdpPendingOffer};
use str0m::channel::ChannelId;
use str0m::crypto::from_feature_flags;
use str0m::format::Codec;
use str0m::media::{Direction, MediaKind, Mid};
use str0m::media::{Simulcast, SimulcastLayer};
use str0m::net::{Protocol, Receive};
use str0m::rtp::{RtpWrite, SeqNo, Ssrc};
use str0m::{Candidate, Event, Input, Output, Rtc};

pub const RELAY: [u8; 16] = [0x11; 16];

pub fn key() -> SigningKey {
    SigningKey::from_bytes(&[5; 32])
}

pub fn seconds() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()
}

pub fn ticket_text(room: [u8; 16], fingerprint: [u8; 32], id: u8, relay: [u8; 16]) -> String {
    text_of(&ticket_bytes(room, fingerprint, id, relay, 60))
}

/// A ticket valid for `lifetime` seconds from now.
pub fn ticket_bytes(
    room: [u8; 16],
    fingerprint: [u8; 32],
    id: u8,
    relay: [u8; 16],
    lifetime: u16,
) -> Vec<u8> {
    let ticket = Ticket {
        key_id: 1,
        relay,
        room: RoomId::from_bytes(room),
        fingerprint,
        issued_at: seconds(),
        lifetime,
        id: [id; 16],
    };
    let signature = key().sign(&ticket.signed_message()).to_bytes();
    ticket.encode(&signature).to_vec()
}

pub fn text_of(bytes: &[u8]) -> String {
    let mut text = [0u8; 214];
    Base64UrlUnpadded::encode(bytes, &mut text).unwrap().to_owned()
}

/// The relay with its web side on a loopback port.
pub struct Harness {
    pub relay: Relay,
    pub http: SocketAddr,
    pub _runtime: tokio::runtime::Runtime,
}

impl Harness {
    pub fn start(shards: usize) -> Self {
        Self::start_with(shards, 100)
    }

    pub fn start_with(shards: usize, burst: u32) -> Self {
        from_feature_flags().install_process_default();
        let relay = Relay::start(Config {
            relay: RELAY,
            keys: Keys::new().with(1, key().verifying_key().to_bytes()),
            announce: "127.0.0.1".parse().unwrap(),
            bind: "127.0.0.1".parse().unwrap(),
            udp_port: 0,
            shards,
            trust_proxy: false,
            announce_port: 0,
            burst,
        })
        .unwrap();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let listener = runtime.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
        let http = listener.local_addr().unwrap();
        let app = relay.router().into_make_service_with_connect_info::<SocketAddr>();
        runtime.spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Self { relay, http, _runtime: runtime }
    }

    pub fn metrics(&self) -> Arc<Metrics> {
        self.relay.metrics()
    }

    /// `POST /join`: status and body.
    pub fn post(&self, authorization: Option<&str>, body: &[u8]) -> (u16, Vec<u8>) {
        let mut stream = TcpStream::connect(self.http).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let mut head = format!(
            "POST /join HTTP/1.1\r\nHost: relay\r\nContent-Length: {}\r\nConnection: close\r\n",
            body.len()
        );
        if let Some(value) = authorization {
            head += &format!("Authorization: {value}\r\n");
        }
        head += "\r\n";
        stream.write_all(head.as_bytes()).unwrap();
        stream.write_all(body).unwrap();
        let mut reply = Vec::new();
        let _ = stream.read_to_end(&mut reply);
        let split =
            reply.windows(4).position(|w| w == b"\r\n\r\n").map_or(reply.len(), |at| at + 4);
        let status = std::str::from_utf8(&reply[..split])
            .unwrap()
            .split(' ')
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        (status, reply[split..].to_vec())
    }
}

/// Slot number of packets received on the screen line.
pub const SCREEN: usize = 7;

#[derive(Clone, Debug)]
pub struct Received {
    pub slot: usize,
    pub kind: MediaKind,
    pub seq: u64,
    pub timestamp: u32,
    pub ssrc: Ssrc,
    /// Payload given to [`Client::send`]; for a picture, the part after the VP8 head.
    pub payload: Vec<u8>,
    /// The whole payload, VP8 head included.
    pub raw: Vec<u8>,
}

/// A browser-like VP8 packet (RFC 7741): descriptor with a 15-bit picture id, first frame byte (low
/// bit 0 for a key frame), then `body`.
pub fn vp8(key: bool, picture: u16, body: &[u8]) -> Vec<u8> {
    let mut out = vec![0x90, 0x80, 0x80 | ((picture >> 8) as u8 & 0x7f), picture as u8];
    out.push(if key { 0x00 } else { 0x01 });
    out.extend_from_slice(body);
    out
}

/// [`vp8`] with a temporal layer (TID) in the descriptor.
pub fn vp8_tier(key: bool, picture: u16, tier: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![0x90, 0xa0, 0x80 | ((picture >> 8) as u8 & 0x7f), picture as u8, tier << 6];
    out.push(if key { 0x00 } else { 0x01 });
    out.extend_from_slice(body);
    out
}

/// Payload after the VP8 head of a packet from [`vp8`] or [`Client::send`].
pub fn vp8_body(raw: &[u8]) -> Vec<u8> {
    let mut at = 1;
    if raw[0] & 0x80 != 0 {
        let flags = raw[1];
        at = 2;
        if flags & 0x80 != 0 {
            at += if raw[at] & 0x80 != 0 { 2 } else { 1 };
        }
        if flags & 0x40 != 0 {
            at += 1;
        }
        if flags & 0x30 != 0 {
            at += 1;
        }
    }
    raw[at + 1..].to_vec()
}

/// Picture id of a packet from [`vp8`].
pub fn vp8_picture(raw: &[u8]) -> u16 {
    (u16::from(raw[2] & 0x7f) << 8) | u16::from(raw[3])
}

/// A participant: a library connection that offers, with its own socket.
pub struct Client {
    pub rtc: Rtc,
    pub socket: UdpSocket,
    pub local: SocketAddr,
    pub send_audio: Mid,
    pub send_video: Mid,
    /// Receiving (audio, video) lines per slot.
    pub slots: Vec<(Mid, Mid)>,
    /// Sending and receiving screen lines, if any.
    pub send_screen: Option<Mid>,
    pub receive_screen: Option<Mid>,
    pub screen_seq: u64,
    pub offer: String,
    pub pending: Option<SdpPendingOffer>,
    pub connected: bool,
    pub received: Vec<Received>,
    /// Bytes of all received datagrams.
    pub bytes_in: usize,
    pub key_frame_requests: usize,
    pub next_seq: [u64; 2],
    /// Sent layer rids; empty for one picture without rids.
    pub layers: Vec<&'static str>,
    pub layer_seq: Vec<u64>,
    /// Data channel to the relay and the messages received on it.
    pub channel: Option<ChannelId>,
    pub channel_open: bool,
    pub told: Vec<Vec<u8>>,
}

impl Client {
    pub fn new(slots: usize) -> Self {
        Self::with(slots, &[], false)
    }

    /// A participant with picture `layers` (rids, lowest first) and, if `channel`, a data channel.
    pub fn with(slots: usize, layers: &[&'static str], channel: bool) -> Self {
        Self::shaped(slots, layers, channel, false)
    }

    /// [`Client::with`], plus the two screen lines if `screen`, ordered as the page orders them.
    pub fn shaped(slots: usize, layers: &[&'static str], channel: bool, screen: bool) -> Self {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket.set_nonblocking(true).unwrap();
        let local = socket.local_addr().unwrap();
        let mut rtc = Rtc::builder()
            .set_rtp_mode(true)
            .clear_codecs()
            .enable_opus(true, false)
            .enable_vp8(true)
            .build(Instant::now());
        rtc.add_local_candidate(Candidate::host(local, "udp").unwrap());
        let mut api = rtc.sdp_api();
        let send_audio = api.add_media(MediaKind::Audio, Direction::SendOnly, None, None, None);
        let simulcast = (!layers.is_empty()).then(|| {
            let mut simulcast = Simulcast::new();
            for layer in layers {
                simulcast.add_send_layer(SimulcastLayer::new(layer));
            }
            simulcast
        });
        let send_video =
            api.add_media(MediaKind::Video, Direction::SendOnly, None, None, simulcast);
        let send_screen =
            screen.then(|| api.add_media(MediaKind::Video, Direction::SendOnly, None, None, None));
        let mut lines = Vec::new();
        for _ in 0..slots {
            let audio = api.add_media(MediaKind::Audio, Direction::RecvOnly, None, None, None);
            let video = api.add_media(MediaKind::Video, Direction::RecvOnly, None, None, None);
            lines.push((audio, video));
        }
        let receive_screen =
            screen.then(|| api.add_media(MediaKind::Video, Direction::RecvOnly, None, None, None));
        let channel_id = channel.then(|| api.add_channel("quorum-view".into()));
        let (offer, pending) = api.apply().unwrap();
        Self {
            rtc,
            socket,
            local,
            send_audio,
            send_video,
            slots: lines,
            send_screen,
            receive_screen,
            screen_seq: 7_000,
            offer: offer.to_sdp_string(),
            pending: Some(pending),
            connected: false,
            received: Vec::new(),
            bytes_in: 0,
            key_frame_requests: 0,
            next_seq: [100, 500],
            layers: layers.to_vec(),
            layer_seq: vec![2_000; layers.len()],
            channel: channel_id,
            channel_open: false,
            told: Vec::new(),
        }
    }

    /// Sends one picture packet of `layer` with id `picture`, starting a key frame if `key`.
    pub fn send_layer(&mut self, layer: usize, key: bool, picture: u16, body: &[u8]) {
        let rid = self.layers[layer];
        let pt = self.pt(Codec::Vp8);
        let seq = self.layer_seq[layer];
        self.layer_seq[layer] += 1;
        let write = RtpWrite::new(
            pt,
            SeqNo::from(seq),
            (u32::from(picture)).wrapping_mul(3_000),
            Instant::now(),
            vp8(key, picture, body),
        )
        .marker(true)
        .nackable(true);
        let mut direct = self.rtc.direct_api();
        direct.stream_tx_by_mid(self.send_video, Some(rid.into())).unwrap().write_rtp(write);
    }

    /// Sends one screen packet with id `picture`, starting a key frame if `key`.
    pub fn send_screen(&mut self, key: bool, picture: u16, body: &[u8]) {
        self.send_screen_in(key, picture, vp8(key, picture, body));
    }

    /// [`Client::send_screen`] in temporal layer `tier`.
    pub fn send_screen_tier(&mut self, key: bool, picture: u16, tier: u8, body: &[u8]) {
        self.send_screen_in(key, picture, vp8_tier(key, picture, tier, body));
    }

    fn send_screen_in(&mut self, _key: bool, picture: u16, payload: Vec<u8>) {
        let Some(mid) = self.send_screen else { panic!("this client has no screen line") };
        let pt = self.pt(Codec::Vp8);
        let seq = self.screen_seq;
        self.screen_seq += 1;
        let write = RtpWrite::new(
            pt,
            SeqNo::from(seq),
            (u32::from(picture)).wrapping_mul(18_000),
            Instant::now(),
            payload,
        )
        .marker(true)
        .nackable(true);
        let mut direct = self.rtc.direct_api();
        direct.stream_tx_by_mid(mid, None).unwrap().write_rtp(write);
    }

    /// Sends a data channel message to the relay.
    pub fn say(&mut self, message: &[u8]) -> bool {
        let Some(id) = self.channel else { return false };
        self.rtc.channel(id).is_some_and(|mut c| c.write(true, message).is_ok())
    }

    /// Certificate fingerprint of this connection.
    pub fn fingerprint(&self) -> [u8; 32] {
        fingerprint_of_offer(&self.offer).unwrap()
    }

    /// Sends a renewal ticket on the data channel.
    pub fn renew_with(&mut self, ticket: &[u8]) -> bool {
        let mut message = vec![quorum_relay::view::RENEW];
        message.extend_from_slice(ticket);
        self.say(&message)
    }

    /// Joins room `room` with a ticket; returns the status.
    pub fn join(&mut self, relay: &Harness, room: [u8; 16], id: u8) -> u16 {
        let fingerprint = fingerprint_of_offer(&self.offer).unwrap();
        let ticket = ticket_text(room, fingerprint, id, RELAY);
        self.join_with(relay, &ticket)
    }

    pub fn join_with(&mut self, relay: &Harness, ticket: &str) -> u16 {
        let (status, body) =
            relay.post(Some(&format!("Quorum-Ticket {ticket}")), self.offer.as_bytes());
        if status != 200 {
            eprintln!("refused {status}; counters:\n{}", relay.metrics().render());
        }
        if status == 200 {
            let answer = SdpAnswer::from_sdp_string(std::str::from_utf8(&body).unwrap()).unwrap();
            self.rtc.sdp_api().accept_answer(self.pending.take().unwrap(), answer).unwrap();
        }
        status
    }

    pub fn pt(&self, codec: Codec) -> str0m::media::Pt {
        self.rtc.codec_config().find(|p| p.spec().codec == codec).unwrap().pt()
    }

    /// Sends one `kind` packet identifying sender and content; a picture is a single-layer VP8 key
    /// frame.
    pub fn send(&mut self, kind: MediaKind, payload: Vec<u8>) {
        let payload = match kind {
            MediaKind::Video => {
                let picture = (self.next_seq[1] & 0x7fff) as u16;
                vp8(true, picture, &payload)
            }
            MediaKind::Audio => payload,
        };
        let (mid, codec, at, step) = match kind {
            MediaKind::Audio => (self.send_audio, Codec::Opus, 0, 960),
            MediaKind::Video => (self.send_video, Codec::Vp8, 1, 3_000),
        };
        let pt = self.pt(codec);
        let seq = self.next_seq[at];
        self.next_seq[at] += 1;
        let write = RtpWrite::new(
            pt,
            SeqNo::from(seq),
            (seq as u32).wrapping_mul(step),
            Instant::now(),
            payload,
        )
        .marker(true)
        .nackable(kind == MediaKind::Video);
        let mut direct = self.rtc.direct_api();
        direct.stream_tx_by_mid(mid, None).unwrap().write_rtp(write);
    }

    pub fn slot_of(&self, mid: Mid) -> Option<(usize, MediaKind)> {
        if Some(mid) == self.receive_screen {
            return Some((SCREEN, MediaKind::Video));
        }
        self.slots.iter().enumerate().find_map(|(at, (a, v))| {
            if *a == mid {
                Some((at, MediaKind::Audio))
            } else if *v == mid {
                Some((at, MediaKind::Video))
            } else {
                None
            }
        })
    }

    /// Sends and processes all pending output.
    pub fn poll(&mut self, relay: &[SocketAddr]) -> Instant {
        let mut next = Instant::now() + Duration::from_millis(20);
        loop {
            match self.rtc.poll_output() {
                Ok(Output::Transmit(t)) => {
                    let _ = relay;
                    let _ = self.socket.send_to(&t.contents, t.destination);
                }
                Ok(Output::Timeout(at)) => {
                    next = next.min(at);
                    break;
                }
                Ok(Output::Event(Event::Connected)) => self.connected = true,
                Ok(Output::Event(Event::RtpPacket(p))) => {
                    let mid = self.rtc.direct_api().stream_rx(&p.header.ssrc).map(|s| s.mid());
                    if std::env::var_os("DEBUG_CLIENT").is_some() {
                        eprintln!(
                            "client rtp ssrc {:?} mid {:?} pt {:?}",
                            p.header.ssrc, mid, p.header.payload_type
                        );
                    }
                    if let Some((slot, kind)) = mid.and_then(|m| self.slot_of(m)) {
                        let raw = p.payload.to_vec();
                        let payload =
                            if kind == MediaKind::Video { vp8_body(&raw) } else { raw.clone() };
                        self.received.push(Received {
                            slot,
                            kind,
                            seq: *p.seq_no,
                            timestamp: p.header.timestamp,
                            ssrc: p.header.ssrc,
                            payload,
                            raw,
                        });
                    }
                }
                Ok(Output::Event(Event::KeyframeRequest(_))) => self.key_frame_requests += 1,
                Ok(Output::Event(Event::ChannelOpen(id, _))) if Some(id) == self.channel => {
                    self.channel_open = true;
                }
                Ok(Output::Event(Event::ChannelData(data))) if Some(data.id) == self.channel => {
                    self.told.push(data.data);
                }
                Ok(Output::Event(e)) => {
                    if std::env::var_os("DEBUG_CLIENT").is_some() {
                        eprintln!("client event {e:?}");
                    }
                }
                Err(_) => break,
            }
        }
        next
    }

    pub fn pump(&mut self, relay: &[SocketAddr]) {
        let mut buffer = [0u8; 2_048];
        while let Ok((n, source)) = self.socket.recv_from(&mut buffer) {
            self.bytes_in += n;
            if let Ok(receive) = Receive::new(Protocol::Udp, source, self.local, &buffer[..n]) {
                let _ = self.rtc.handle_input(Input::Receive(Instant::now(), receive));
            }
            // In the library's RTP mode one input yields at most one packet, which the next would
            // replace.
            self.poll(relay);
        }
        let _ = self.rtc.handle_input(Input::Timeout(Instant::now()));
        self.poll(relay);
    }
}

/// Runs the clients for `term`.
pub fn run(clients: &mut [&mut Client], relay: &Harness, term: Duration) {
    let udp: Vec<SocketAddr> = relay.relay.udp().to_vec();
    let end = Instant::now() + term;
    while Instant::now() < end {
        for client in clients.iter_mut() {
            client.pump(&udp);
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Runs until `done` holds; false if `term` passes first.
pub fn run_until(
    clients: &mut [&mut Client],
    relay: &Harness,
    term: Duration,
    done: impl Fn(&[&mut Client]) -> bool,
) -> bool {
    let udp: Vec<SocketAddr> = relay.relay.udp().to_vec();
    let end = Instant::now() + term;
    while Instant::now() < end {
        for client in clients.iter_mut() {
            client.pump(&udp);
        }
        if done(clients) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    false
}
