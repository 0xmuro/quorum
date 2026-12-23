// SPDX-License-Identifier: AGPL-3.0-only
//! Simulcast layers through the real relay: `str0m` plays a sender of three layers (rids `l`, `m`,
//! `h`) and single-slot viewers with a data channel, over loopback UDP with the real bandwidth
//! estimate.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::cast_possible_truncation,
    clippy::let_underscore_must_use,
    unreachable_pub,
    reason = "a test: a failure is how it reports"
)]

mod support;

use std::time::{Duration, Instant};

use std::sync::atomic::Ordering::Relaxed;
use str0m::channel::ChannelConfig;
use str0m::media::MediaKind;
use support::{Client, Harness, Received, run, run_until, vp8_picture};

/// Relay message byte for a paused slot (`view::Carried::Paused`).
const PAUSED: u8 = 0xff;

const ROOM: [u8; 16] = [9; 16];

/// Packets per frame and bytes per packet of each layer: about 150, 500 and 1 400 kbit/s at 30 fps.
const SHAPE: [(usize, usize); 3] = [(1, 500), (2, 1_000), (5, 1_100)];

/// A sender of three layers and connected viewers.
fn room(pages: usize) -> (Harness, Client, Vec<Client>) {
    let relay = Harness::start(1);
    let mut sender = Client::with(pages, &["l", "m", "h"], true);
    assert_eq!(sender.join(&relay, ROOM, 1), 200);
    let mut others = Vec::new();
    for at in 0..pages {
        let mut page = Client::with(1, &[], true);
        assert_eq!(page.join(&relay, ROOM, 2 + at as u8), 200);
        others.push(page);
    }
    let mut all: Vec<&mut Client> = std::iter::once(&mut sender).chain(others.iter_mut()).collect();
    assert!(
        run_until(&mut all, &relay, Duration::from_secs(10), |cs| cs
            .iter()
            .all(|c| c.connected && c.channel_open)),
        "the connections and their channels were not made"
    );
    (relay, sender, others)
}

/// Sends `seconds` of the three layers at a frame every 33 ms, with key frames at the start, every
/// second and on request, plus audio.
fn send(relay: &Harness, sender: &mut Client, pages: &mut [Client], seconds: u64, frame: &mut u16) {
    send_until(relay, sender, pages, seconds, frame, |_| false);
}

/// [`send`], ending early once `done` holds.
fn send_until(
    relay: &Harness,
    sender: &mut Client,
    pages: &mut [Client],
    seconds: u64,
    frame: &mut u16,
    done: impl Fn(&[Client]) -> bool,
) {
    let until = Instant::now() + Duration::from_secs(seconds);
    let mut asked = sender.key_frame_requests;
    while Instant::now() < until {
        let key = frame.is_multiple_of(30) || sender.key_frame_requests != asked;
        asked = sender.key_frame_requests;
        for (layer, (packets, bytes)) in SHAPE.iter().enumerate() {
            for packet in 0..*packets {
                let mut body = vec![layer as u8; *bytes];
                body[1] = packet as u8;
                sender.send_layer(layer, key && packet == 0, *frame, &body);
            }
        }
        sender.send(MediaKind::Audio, vec![1, 0xA0, *frame as u8]);
        *frame = frame.wrapping_add(1) & 0x7fff;
        let mut all: Vec<&mut Client> =
            std::iter::once(&mut *sender).chain(pages.iter_mut()).collect();
        run(&mut all, relay, Duration::from_millis(33));
        if done(pages) {
            return;
        }
    }
}

fn pictures(page: &Client) -> Vec<&Received> {
    page.received.iter().filter(|r| r.kind == MediaKind::Video).collect()
}

/// Last relay message to a viewer: (own layers wanted, slot 0 content).
fn told(page: &Client) -> Option<(u8, u8)> {
    page.told.last().map(|m| (m[1], m.get(3).copied().unwrap_or(0)))
}

#[test]
fn a_slot_starts_at_the_lowest_layer_and_climbs_as_the_bandwidth_shows_itself() {
    let (relay, mut sender, mut pages) = room(1);
    let mut frame = 0;
    // Each of two steps up needs three plans with headroom, and the top one a probe that may fail
    // once (`allocate`): over eight seconds on a loaded machine.
    let highest = |pages: &[Client]| {
        pictures(&pages[0]).iter().rev().take(60).filter(|r| r.payload[0] == 2).count() == 60
    };
    send_until(&relay, &mut sender, &mut pages, 25, &mut frame, highest);
    send(&relay, &mut sender, &mut pages, 1, &mut frame);
    eprintln!("{}", relay.metrics().render());
    let got = pictures(&pages[0]);
    assert!(!got.is_empty(), "no picture came");
    assert_eq!(got[0].payload[0], 0, "the first picture is of the lowest layer");
    let layers: Vec<u8> = got.iter().map(|r| r.payload[0]).collect();
    assert_eq!(*layers.last().unwrap(), 2, "it ends at the highest layer: {layers:?}");
    // One stream to the browser: slot sequence numbers have no gap or step back, and the picture id
    // rises by at most one, across layer changes.
    for pair in got.windows(2) {
        assert_eq!(pair[1].seq, pair[0].seq + 1, "a gap in the slot");
        let step = vp8_picture(&pair[1].raw).wrapping_sub(vp8_picture(&pair[0].raw)) & 0x7fff;
        assert!(step <= 1, "the picture id jumped by {step}");
    }
    // Layers change only at a key frame of the new layer.
    for pair in got.windows(2) {
        if pair[1].payload[0] != pair[0].payload[0] {
            assert_eq!(pair[1].raw[4] & 1, 0, "a change of layer not at a key frame");
        }
    }
    assert!(relay.metrics().layer_switches.load(std::sync::atomic::Ordering::Relaxed) >= 2);
    assert_eq!(told(&pages[0]).map(|t| t.1), Some(3), "the page is told it has the highest layer");
    assert_eq!(told(&sender).map(|t| t.0), Some(0b111), "a tile that said nothing may need all");
}

#[test]
fn a_page_that_wants_small_pictures_gets_the_lowest_layer_and_its_sender_hears_so() {
    let (relay, mut sender, mut pages) = room(2);
    let mut frame = 0;
    // Viewer 0 shows a small tile, viewer 1 a large one.
    assert!(pages[0].say(&[2, 1, 1, 0xff]));
    // The large tile climbs as the estimate rises, which on a loaded machine takes more than six
    // sends.
    let large_at_top =
        |pages: &[Client]| pictures(&pages[1]).last().is_some_and(|r| r.payload[0] == 2);
    send_until(&relay, &mut sender, &mut pages, 25, &mut frame, large_at_top);
    let small: Vec<u8> = pictures(&pages[0]).iter().map(|r| r.payload[0]).collect();
    let large: Vec<u8> = pictures(&pages[1]).iter().map(|r| r.payload[0]).collect();
    assert!(!small.is_empty() && small.iter().all(|l| *l == 0), "the small tile: {small:?}");
    assert_eq!(*large.last().unwrap(), 2);
    assert_eq!(told(&pages[0]).map(|t| t.1), Some(1));
    assert_eq!(told(&sender).map(|t| t.0), Some(0b111), "the large tile needs all three");
}

#[test]
fn when_every_tile_is_small_the_sender_is_told_to_send_the_lowest_layer_only() {
    let (relay, mut sender, mut pages) = room(2);
    let mut frame = 0;
    assert!(pages[0].say(&[2, 1, 1, 0xff]));
    assert!(pages[1].say(&[2, 1, 1, 0xff]));
    send(&relay, &mut sender, &mut pages, 2, &mut frame);
    assert_eq!(told(&sender).map(|t| t.0), Some(0b001));
    // A tile grows, so the middle layer is needed again.
    assert!(pages[1].say(&[2, 1, 2, 0xff]));
    send(&relay, &mut sender, &mut pages, 1, &mut frame);
    assert_eq!(told(&sender).map(|t| t.0), Some(0b011));
}

#[test]
fn a_page_that_hides_a_tile_gets_its_sound_and_no_picture() {
    let (relay, mut sender, mut pages) = room(1);
    let mut frame = 0;
    send(&relay, &mut sender, &mut pages, 2, &mut frame);
    assert!(pages[0].say(&[2, 1, 0, 0xff]));
    send(&relay, &mut sender, &mut pages, 1, &mut frame);
    let pictures_before = pictures(&pages[0]).len();
    let sound_before = pages[0].received.iter().filter(|r| r.kind == MediaKind::Audio).count();
    send(&relay, &mut sender, &mut pages, 2, &mut frame);
    assert_eq!(pictures(&pages[0]).len(), pictures_before, "a picture came for a hidden tile");
    let sound = pages[0].received.iter().filter(|r| r.kind == MediaKind::Audio).count();
    assert!(sound > sound_before + 40, "the sound stopped: {sound_before} -> {sound}");
    assert_eq!(told(&pages[0]).map(|t| t.1), Some(0));
    assert_eq!(told(&sender).map(|t| t.0), Some(0), "nobody wants a layer of it");
}

#[test]
fn an_offer_whose_layers_have_other_names_is_refused() {
    let relay = Harness::start(1);
    let mut stranger = Client::with(1, &["x", "y"], false);
    assert_ne!(stranger.join(&relay, ROOM, 1), 200);
    assert_eq!(relay.metrics().refused_shape.load(std::sync::atomic::Ordering::Relaxed), 1);
}

#[test]
fn a_page_with_every_slot_three_layers_and_its_channel_is_let_in() {
    let relay = Harness::start(1);
    let mut full = Client::with(quorum_relay::router::SLOTS, &["l", "m", "h"], true);
    assert_eq!(full.offer.matches("\nm=").count() + usize::from(full.offer.starts_with("m=")), 17);
    assert_eq!(full.join(&relay, ROOM, 1), 200);
}

/// Messages since `from` reporting the first slot paused.
fn said_paused(page: &Client, from: usize) -> usize {
    page.told.iter().skip(from).filter(|m| m.get(3) == Some(&PAUSED)).count()
}

#[test]
fn a_tile_shown_again_comes_back_at_once_and_is_never_said_to_be_paused() {
    let (relay, mut sender, mut pages) = room(1);
    let mut frame = 0;
    send(&relay, &mut sender, &mut pages, 2, &mut frame);
    assert!(pages[0].say(&[2, 1, 0, 0xff]));
    send(&relay, &mut sender, &mut pages, 1, &mut frame);
    let hidden = pictures(&pages[0]).len();
    let from = pages[0].told.len();
    // The tab is visible again with ample bandwidth.
    assert!(pages[0].say(&[2, 1, 3, 0xff]));
    let shown = Instant::now();
    send_until(&relay, &mut sender, &mut pages, 5, &mut frame, |p| pictures(&p[0]).len() > hidden);
    let back = shown.elapsed();
    send(&relay, &mut sender, &mut pages, 1, &mut frame);
    eprintln!("the picture came back in {back:?}");
    assert!(pictures(&pages[0]).len() > hidden, "the picture did not come back");
    assert_eq!(said_paused(&pages[0], from), 0, "the page was told its tile is paused");
}

#[test]
fn a_picture_whose_sender_stopped_it_comes_back_with_it_and_is_never_said_to_be_paused() {
    let (relay, mut sender, mut pages) = room(1);
    let mut frame = 0;
    send(&relay, &mut sender, &mut pages, 2, &mut frame);
    let from = pages[0].told.len();
    // Camera off for two seconds: audio only.
    let until = Instant::now() + Duration::from_secs(2);
    while Instant::now() < until {
        sender.send(MediaKind::Audio, vec![1, 0xA0, frame as u8]);
        frame = frame.wrapping_add(1) & 0x7fff;
        let mut all: Vec<&mut Client> =
            std::iter::once(&mut sender).chain(pages.iter_mut()).collect();
        run(&mut all, &relay, Duration::from_millis(33));
    }
    let off = pictures(&pages[0]).len();
    let on = Instant::now();
    send_until(&relay, &mut sender, &mut pages, 8, &mut frame, |p| pictures(&p[0]).len() > off);
    let back = on.elapsed();
    send(&relay, &mut sender, &mut pages, 1, &mut frame);
    eprintln!("the picture came back in {back:?}");
    assert!(pictures(&pages[0]).len() > off, "the picture did not come back");
    assert!(back < Duration::from_secs(3), "it came back after {back:?}");
    assert_eq!(said_paused(&pages[0], from), 0, "the page was told its tile is paused");
}

/// A page that opens an unknown channel (`label`) is not the page: the connection ends, freeing the
/// library streams it could take (up to 65 535).
fn another_channel_ends_the_connection(label: &str) {
    let (relay, mut sender, mut pages) = room(1);
    let mut frame = 0;
    send(&relay, &mut sender, &mut pages, 1, &mut frame);
    assert!(!pictures(&pages[0]).is_empty());
    let config = ChannelConfig { label: label.into(), ..ChannelConfig::default() };
    let _ = pages[0].rtc.direct_api().create_data_channel(config);
    send(&relay, &mut sender, &mut pages, 2, &mut frame);
    let before = pictures(&pages[0]).len();
    send(&relay, &mut sender, &mut pages, 1, &mut frame);
    assert_eq!(pictures(&pages[0]).len(), before, "pictures still come");
    assert_eq!(relay.metrics().channels_refused.load(Relaxed), 1);
}

#[test]
fn a_page_that_opens_a_channel_of_another_name_loses_its_connection() {
    another_channel_ends_the_connection("other");
}

#[test]
fn a_page_that_opens_its_channel_twice_loses_its_connection() {
    another_channel_ends_the_connection("quorum-view");
}

/// While a slot waits for a higher layer it gets only its current media: the relay sets no padding
/// floor, which overflowed queues on shared links.
#[test]
fn a_slot_that_waits_for_a_higher_layer_is_not_padded_up_to_it() {
    let (relay, mut sender, mut pages) = room(1);
    // The viewer wants at most the middle layer (about 1 Mbit/s over 120 kbit/s of the lowest), so
    // a floor would stand out from the library's probes.
    assert!(pages[0].say(&[2, 1, 2, 0xff]));
    let before = pages[0].bytes_in;
    let mut frame = 0u16;
    let until = Instant::now() + Duration::from_secs(25);
    let mut asked = sender.key_frame_requests;
    while !pictures(&pages[0]).iter().any(|r| r.payload[0] == 1) {
        assert!(Instant::now() < until, "the middle layer never came");
        let key = frame.is_multiple_of(30) || sender.key_frame_requests != asked;
        asked = sender.key_frame_requests;
        for (layer, (packets, bytes)) in [(1usize, 500usize), (4, 1_100)].iter().enumerate() {
            for packet in 0..*packets {
                let mut body = vec![layer as u8; *bytes];
                body[1] = packet as u8;
                sender.send_layer(layer, key && packet == 0, frame, &body);
            }
        }
        sender.send(MediaKind::Audio, vec![1, 0xA0, frame as u8]);
        frame += 1;
        run(&mut [&mut sender, &mut pages[0]], &relay, Duration::from_millis(33));
    }
    let came = pages[0].bytes_in - before;
    // Each packet carries about 60 bytes of headers and tag.
    let media: usize = pages[0].received.iter().map(|r| r.raw.len() + 60).sum();
    let beside = came.saturating_sub(media);
    eprintln!("came {came} B, media {media} B, beside {beside} B");
    assert!(beside < 100_000, "{beside} bytes beside the media: padded up to the layer waited for");
}
