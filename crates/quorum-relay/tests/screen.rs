// SPDX-License-Identifier: AGPL-3.0-only
//! Screen sharing through the real relay: `str0m` browsers with the page's two screen lines and
//! data channel, over loopback UDP.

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

use str0m::media::MediaKind;
use support::{Client, Harness, Received, SCREEN, run, run_until, vp8_picture};

const ROOM: [u8; 16] = [7; 16];

/// A page's wishes: every slot in full and the screen of `screen`'s sender, or none.
fn wants(slots: u8, screen: Option<u8>) -> Vec<u8> {
    let mut message = vec![2, slots];
    message.extend(std::iter::repeat_n(3, usize::from(slots)));
    message.push(screen.unwrap_or(0xff));
    message
}

/// A connected presenter and two pages with screen lines. The presenter joins first, so it is slot
/// 0 for both.
fn room() -> (Harness, Client, Vec<Client>) {
    let relay = Harness::start(1);
    let mut presenter = Client::shaped(2, &[], true, true);
    assert_eq!(presenter.join(&relay, ROOM, 1), 200);
    let mut pages = Vec::new();
    for at in 0..2u8 {
        let mut page = Client::shaped(2, &[], true, true);
        assert_eq!(page.join(&relay, ROOM, 2 + at), 200);
        pages.push(page);
    }
    let mut all: Vec<&mut Client> =
        std::iter::once(&mut presenter).chain(pages.iter_mut()).collect();
    assert!(
        run_until(&mut all, &relay, Duration::from_secs(10), |cs| cs
            .iter()
            .all(|c| c.connected && c.channel_open)),
        "the connections and their channels were not made"
    );
    (relay, presenter, pages)
}

/// `seconds` of audio, video and screen at a frame every 33 ms, with screen key frames at start,
/// every second and on request.
fn share(
    relay: &Harness,
    presenter: &mut Client,
    pages: &mut [Client],
    seconds: u64,
    frame: &mut u16,
) {
    let until = Instant::now() + Duration::from_secs(seconds);
    let mut asked = presenter.key_frame_requests;
    while Instant::now() < until {
        let key = frame.is_multiple_of(30) || presenter.key_frame_requests != asked;
        asked = presenter.key_frame_requests;
        presenter.send(MediaKind::Audio, vec![1, 0xA0, *frame as u8]);
        presenter.send(MediaKind::Video, vec![0xCA, *frame as u8]);
        presenter.send_screen(key, *frame, &[0x5C, *frame as u8, 0, 0, 0, 0, 0, 0, 0, 0]);
        *frame = frame.wrapping_add(1) & 0x7fff;
        let mut all: Vec<&mut Client> =
            std::iter::once(&mut *presenter).chain(pages.iter_mut()).collect();
        run(&mut all, relay, Duration::from_millis(33));
    }
}

fn screens(page: &Client) -> Vec<&Received> {
    page.received.iter().filter(|r| r.slot == SCREEN).collect()
}

#[test]
fn a_page_gets_the_screen_of_the_sender_it_names_from_a_key_frame_and_no_other_page_does() {
    let (relay, mut presenter, mut pages) = room();
    let mut frame = 1;
    assert!(pages[0].say(&wants(2, Some(0))));
    assert!(pages[1].say(&wants(2, None)));
    let asked_before = presenter.key_frame_requests;
    share(&relay, &mut presenter, &mut pages, 4, &mut frame);
    let got = screens(&pages[0]);
    assert!(got.len() > 30, "the screen did not come: {} packets", got.len());
    assert_eq!(got[0].raw[4] & 1, 0, "the screen line started at a frame that is not a key frame");
    assert!(got.iter().all(|r| r.payload[0] == 0x5C), "something else came on the screen line");
    for pair in got.windows(2) {
        assert_eq!(pair[1].seq, pair[0].seq + 1, "a gap on the screen line");
    }
    assert!(screens(&pages[1]).is_empty(), "a page that named no screen got one");
    assert!(
        presenter.key_frame_requests > asked_before,
        "nobody asked the presenter for a key frame"
    );
    assert!(screens(&presenter).is_empty(), "the presenter got its own screen back");
}

#[test]
fn a_page_that_names_no_screen_any_more_gets_none() {
    let (relay, mut presenter, mut pages) = room();
    let mut frame = 1;
    assert!(pages[0].say(&wants(2, Some(0))));
    share(&relay, &mut presenter, &mut pages, 3, &mut frame);
    assert!(!screens(&pages[0]).is_empty());
    assert!(pages[0].say(&wants(2, None)));
    share(&relay, &mut presenter, &mut pages, 1, &mut frame);
    let before = screens(&pages[0]).len();
    share(&relay, &mut presenter, &mut pages, 2, &mut frame);
    assert_eq!(screens(&pages[0]).len(), before, "the screen still came");
}

#[test]
fn a_page_that_names_a_sender_without_a_screen_gets_nothing_of_another() {
    let (relay, mut presenter, mut pages) = room();
    let mut frame = 1;
    // Page 1 names page 0, which shows nothing.
    assert!(pages[1].say(&wants(2, Some(1))));
    share(&relay, &mut presenter, &mut pages, 3, &mut frame);
    assert!(
        screens(&pages[1]).is_empty(),
        "the presenter's screen came to a page that named another"
    );
}

#[test]
fn a_page_with_every_slot_three_layers_its_channel_and_a_screen_is_let_in_with_nineteen_lines() {
    let relay = Harness::start(1);
    let mut full = Client::shaped(quorum_relay::router::SLOTS, &["l", "m", "h"], true, true);
    assert_eq!(full.offer.matches("\nm=").count() + usize::from(full.offer.starts_with("m=")), 19);
    assert_eq!(full.join(&relay, ROOM, 1), 200);
}

#[test]
fn a_page_gets_only_the_screen_of_the_sender_it_names_when_two_send() {
    let (relay, mut presenter, mut pages) = room();
    // Page 0 also sends a screen, which should not happen (the server allows one presenter). Page 1
    // names page 0 and gets only that screen.
    assert!(pages[1].say(&wants(2, Some(1))));
    let until = Instant::now() + Duration::from_secs(4);
    let mut frame: u16 = 1;
    let mut asked = (presenter.key_frame_requests, pages[0].key_frame_requests);
    while Instant::now() < until {
        let key = frame.is_multiple_of(30)
            || presenter.key_frame_requests != asked.0
            || pages[0].key_frame_requests != asked.1;
        asked = (presenter.key_frame_requests, pages[0].key_frame_requests);
        presenter.send_screen(key, frame, &[0x5C, frame as u8, 0, 0, 0, 0, 0, 0, 0, 0]);
        pages[0].send_screen(key, frame, &[0x5D, frame as u8, 0, 0, 0, 0, 0, 0, 0, 0]);
        frame = frame.wrapping_add(1) & 0x7fff;
        let mut all: Vec<&mut Client> =
            std::iter::once(&mut presenter).chain(pages.iter_mut()).collect();
        run(&mut all, &relay, Duration::from_millis(33));
    }
    let got = screens(&pages[1]);
    assert!(got.len() > 30, "the screen it named did not come: {} packets", got.len());
    assert!(got.iter().all(|r| r.payload[0] == 0x5D), "a screen it did not name came");
}

#[test]
fn a_screen_that_goes_quiet_and_comes_back_starts_again_at_a_key_frame_and_is_never_said_to_be_paused()
 {
    let (relay, mut presenter, mut pages) = room();
    let mut frame = 1;
    assert!(pages[0].say(&wants(2, Some(0))));
    share(&relay, &mut presenter, &mut pages, 3, &mut frame);
    let before = screens(&pages[0]).len();
    assert!(before > 30, "the screen did not come");
    let last = screens(&pages[0])[before - 1].seq;
    // A static screen may send nothing: four seconds of audio only.
    let until = Instant::now() + Duration::from_secs(4);
    while Instant::now() < until {
        presenter.send(MediaKind::Audio, vec![1, 0xA0, frame as u8]);
        frame = frame.wrapping_add(1) & 0x7fff;
        let mut all: Vec<&mut Client> =
            std::iter::once(&mut presenter).chain(pages.iter_mut()).collect();
        run(&mut all, &relay, Duration::from_millis(33));
    }
    share(&relay, &mut presenter, &mut pages, 3, &mut frame);
    let got = screens(&pages[0]);
    let again = &got[before..];
    assert!(again.len() > 30, "the screen did not come back: {} packets", again.len());
    assert_eq!(again[0].raw[4] & 1, 0, "it came back at a frame that is not a key frame");
    assert_eq!(again[0].seq, last + 1, "the numbers of the line did not go on");
    let paused = pages[0].told.iter().filter(|m| m.last() == Some(&0xff)).count();
    assert_eq!(paused, 0, "the page was told its screen is paused");
}

/// A presenter that just started: one screen key frame, then none, as while a request is in flight.
fn start_showing(relay: &Harness, presenter: &mut Client, pages: &mut [Client]) {
    for picture in 1..30u16 {
        presenter.send(MediaKind::Audio, vec![1, 0xA0, picture as u8]);
        presenter.send_screen(picture == 1, picture, &[0x5C, picture as u8, 0, 0, 0, 0, 0, 0]);
        let mut all: Vec<&mut Client> =
            std::iter::once(&mut *presenter).chain(pages.iter_mut()).collect();
        run(&mut all, relay, Duration::from_millis(33));
    }
}

/// A page names the screen, the presenter starts `wait` later, and the page gets the first key
/// frame.
fn first_key_frame_after(wait: Duration) {
    let (relay, mut presenter, mut pages) = room();
    assert!(pages[0].say(&wants(2, Some(0))));
    let mut all: Vec<&mut Client> =
        std::iter::once(&mut presenter).chain(pages.iter_mut()).collect();
    run(&mut all, &relay, wait);
    start_showing(&relay, &mut presenter, &mut pages);
    let got = screens(&pages[0]);
    assert!(got.len() >= 29, "the first key frame was lost: {} of 29 frames came", got.len());
    assert_eq!(got[0].raw[4] & 1, 0, "the line did not start at a key frame");
    assert!(screens(&pages[1]).is_empty(), "a page that named no screen got one");
}

#[test]
fn the_first_key_frame_of_a_screen_reaches_a_page_that_has_just_named_it() {
    // Sooner than the 500 ms plan period.
    first_key_frame_after(Duration::from_millis(100));
}

#[test]
fn the_first_key_frame_of_a_screen_reaches_a_page_that_named_it_some_plans_ago() {
    first_key_frame_after(Duration::from_millis(1_200));
}

/// `seconds` of an `L1T3` screen: tiers 0, 2, 1, 2 repeating, a key frame every 32 frames, a frame
/// every 33 ms.
fn share_in_tiers(relay: &Harness, presenter: &mut Client, pages: &mut [Client], seconds: u64) {
    let until = Instant::now() + Duration::from_secs(seconds);
    let mut frame = 0u16;
    while Instant::now() < until {
        let tier = [0, 2, 1, 2][usize::from(frame) % 4];
        presenter.send_screen_tier(
            frame.is_multiple_of(32),
            frame,
            tier,
            &[0x5C, frame as u8, 0, 0, 0, 0, 0, 0],
        );
        frame += 1;
        let mut all: Vec<&mut Client> =
            std::iter::once(&mut *presenter).chain(pages.iter_mut()).collect();
        run(&mut all, relay, Duration::from_millis(33));
    }
}

#[test]
fn a_screen_in_three_tiers_goes_whole_to_a_page_whose_line_has_room() {
    let (relay, mut presenter, mut pages) = room();
    assert!(pages[0].say(&wants(2, Some(0))));
    share_in_tiers(&relay, &mut presenter, &mut pages, 4);
    let got = screens(&pages[0]);
    assert!(got.len() > 60, "the screen did not come: {} packets", got.len());
    for pair in got.windows(2) {
        assert_eq!(pair[1].seq, pair[0].seq + 1, "a gap on the screen line");
        assert_eq!(
            vp8_picture(&pair[1].raw),
            vp8_picture(&pair[0].raw) + 1,
            "a frame of a tier was left out of a line that had room"
        );
    }
}
