// SPDX-License-Identifier: AGPL-3.0-only
//! Entry points of the fuzz targets (`fuzz/`) into the relay's parsers of untrusted input. Only
//! with feature `fuzzing`; not an API.

use std::net::SocketAddr;
use std::time::Instant;

use str0m::Rtc;
use str0m::media::{Direction, MediaKind};
use str0m::{Candidate, crypto::from_feature_flags};

use crate::engine::{Link, Packet, Sink};

const RELAY: &str = "127.0.0.1:3480";
const PEER: &str = "127.0.0.1:40000";

fn address(text: &str) -> SocketAddr {
    text.parse().unwrap_or_else(|_| SocketAddr::from(([127, 0, 0, 1], 9)))
}

/// A browser-like participant offer with `slots` slots, from the library's client side.
#[must_use]
pub fn sample_offer(slots: usize) -> String {
    from_feature_flags().install_process_default();
    let mut rtc = Rtc::builder()
        .set_rtp_mode(true)
        .clear_codecs()
        .enable_opus(true, false)
        .enable_vp8(true)
        .build(Instant::now());
    if let Ok(candidate) = Candidate::host(address(PEER), "udp") {
        rtc.add_local_candidate(candidate);
    }
    let mut api = rtc.sdp_api();
    api.add_media(MediaKind::Audio, Direction::SendOnly, None, None, None);
    api.add_media(MediaKind::Video, Direction::SendOnly, None, None, None);
    for _ in 0..slots {
        api.add_media(MediaKind::Audio, Direction::RecvOnly, None, None, None);
        api.add_media(MediaKind::Video, Direction::RecvOnly, None, None, None);
    }
    api.apply().map(|(offer, _)| offer.to_sdp_string()).unwrap_or_default()
}

/// Whether the text is accepted as a participant offer; never panics.
#[must_use]
pub fn takes_offer(text: &str) -> bool {
    from_feature_flags().install_process_default();
    Link::accept(text, address(RELAY), Instant::now()).is_ok()
}

struct Count(usize);

impl Sink for Count {
    fn transmit(&mut self, _: SocketAddr, _: &[u8]) {
        self.0 += 1;
    }
    fn packet(&mut self, _: Packet) {
        self.0 += 1;
    }
    fn key_frame(&mut self, _: u8) {
        self.0 += 1;
    }
    fn connected(&mut self) {
        self.0 += 1;
    }
    fn estimate(&mut self, _: u64) {
        self.0 += 1;
    }
    fn view(&mut self, _: &[u8]) {
        self.0 += 1;
    }
    fn channel_refused(&mut self) {
        self.0 += 1;
    }
}

/// Whether a picture payload starts a key frame; never panics.
#[must_use]
pub fn reads_head(payload: &[u8]) -> bool {
    let _ = crate::engine::read_screen(payload);
    crate::engine::read_head(0, payload).0.key
}

/// Whether a page's data channel message is accepted; never panics.
#[must_use]
pub fn takes_wants(message: &[u8]) -> bool {
    crate::view::read_wants(message).is_some()
}

/// An admitted connection to feed untrusted data.
#[derive(Debug)]
pub struct Peer {
    link: Link,
}

impl Default for Peer {
    fn default() -> Self {
        Self::new()
    }
}

impl Peer {
    /// A connection for an offer of two slots.
    ///
    /// # Panics
    ///
    /// If the library rejects its own offer, a broken build.
    #[must_use]
    pub fn new() -> Self {
        from_feature_flags().install_process_default();
        let accepted = Link::accept(&sample_offer(2), address(RELAY), Instant::now());
        match accepted {
            Ok((link, _, _)) => Self { link },
            #[allow(
                clippy::panic,
                reason = "a library that refuses its own offer is a broken build, for the fuzz targets to say"
            )]
            Err(error) => panic!("the offer of the library's own client was refused: {error}"),
        }
    }

    /// Whether it is alive; a bad datagram ends it.
    #[must_use]
    pub fn is_alive(&self) -> bool {
        self.link.is_alive()
    }

    /// Feeds a datagram from `source`.
    pub fn datagram(&mut self, data: &[u8]) -> usize {
        let (source, local, now) = (address(PEER), address(RELAY), Instant::now());
        let mut count = Count(0);
        if self.link.accepts(source, local, data) {
            self.link.receive(now, source, local, data);
        }
        self.link.tick(now);
        self.link.poll(&mut count);
        count.0
    }
}
