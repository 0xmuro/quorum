// SPDX-License-Identifier: AGPL-3.0-only
//! A connection lives while its page brings fresh tickets; a removed member gets none and its stay
//! ends with the last one. Real loopback connections (`support`).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::cast_possible_truncation,
    unreachable_pub,
    reason = "a test: a failure is how it reports"
)]

mod support;

use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

use str0m::media::MediaKind;
use support::{Client, Harness, RELAY, run, run_until, text_of, ticket_bytes};

const ROOM: [u8; 16] = [9; 16];

/// Two connected members with channels: `a` with a `lifetime` ticket, `b` with a minute.
fn two(lifetime: u16) -> (Harness, Client, Client) {
    let relay = Harness::start(1);
    let mut a = Client::with(1, &[], true);
    let mut b = Client::with(1, &[], true);
    let short = text_of(&ticket_bytes(ROOM, a.fingerprint(), 1, RELAY, lifetime));
    assert_eq!(a.join_with(&relay, &short), 200);
    assert_eq!(b.join(&relay, ROOM, 2), 200);
    assert!(run_until(&mut [&mut a, &mut b], &relay, Duration::from_secs(10), |cs| cs
        .iter()
        .all(|c| c.connected && c.channel_open)));
    (relay, a, b)
}

/// Runs both for `term` with `a` sending audio throughout.
fn talk(relay: &Harness, a: &mut Client, b: &mut Client, term: Duration) {
    let steps = term.as_millis() / 50;
    for n in 0..steps {
        a.send(MediaKind::Audio, vec![1, 0xA0, (n % 250) as u8]);
        run(&mut [&mut *a, &mut *b], relay, Duration::from_millis(50));
    }
}

#[test]
fn a_stay_whose_last_ticket_runs_out_ends() {
    let (relay, mut a, mut b) = two(2);
    let metrics = relay.metrics();
    talk(&relay, &mut a, &mut b, Duration::from_millis(4_500));
    assert_eq!(metrics.expired.load(Relaxed), 1, "{}", metrics.render());
    assert_eq!(metrics.left.load(Relaxed), 1);
}

#[test]
fn a_stay_renewed_by_a_fresh_ticket_goes_on() {
    let (relay, mut a, mut b) = two(2);
    let metrics = relay.metrics();
    let fresh = ticket_bytes(ROOM, a.fingerprint(), 7, RELAY, 8);
    assert!(a.renew_with(&fresh));
    talk(&relay, &mut a, &mut b, Duration::from_millis(4_500));
    assert_eq!(metrics.renewed.load(Relaxed), 1, "{}", metrics.render());
    assert_eq!(metrics.expired.load(Relaxed), 0);
    // Media from `a` still reaches `b`.
    let before = b.received.len();
    talk(&relay, &mut a, &mut b, Duration::from_millis(500));
    assert!(b.received.len() > before);
}

#[test]
fn a_ticket_of_another_certificate_room_or_relay_forged_or_holding_no_longer_renews_nothing() {
    let (relay, mut a, mut b) = two(9);
    let metrics = relay.metrics();
    let theirs = ticket_bytes(ROOM, b.fingerprint(), 7, RELAY, 30);
    let elsewhere = ticket_bytes([8; 16], a.fingerprint(), 8, RELAY, 30);
    let another_relay = ticket_bytes(ROOM, a.fingerprint(), 9, [0x22; 16], 30);
    let mut forged = ticket_bytes(ROOM, a.fingerprint(), 10, RELAY, 30);
    forged[100] ^= 1;
    let shorter = ticket_bytes(ROOM, a.fingerprint(), 11, RELAY, 3);
    let good = ticket_bytes(ROOM, a.fingerprint(), 12, RELAY, 12);
    // The good ticket resent extends nothing.
    for ticket in [&theirs, &elsewhere, &another_relay, &forged, &shorter, &good, &good] {
        assert!(a.renew_with(ticket));
        talk(&relay, &mut a, &mut b, Duration::from_millis(1_100));
    }
    assert_eq!(metrics.renewed.load(Relaxed), 1, "{}", metrics.render());
    assert_eq!(metrics.renew_refused.load(Relaxed), 6);
    assert_eq!(metrics.expired.load(Relaxed), 0);
    // The one good ticket ran twelve seconds from the start, and the stay ends with it.
    talk(&relay, &mut a, &mut b, Duration::from_millis(6_000));
    assert_eq!(metrics.expired.load(Relaxed), 1, "{}", metrics.render());
}

#[test]
fn a_ticket_brought_sooner_than_a_second_after_the_last_is_not_checked() {
    let (relay, mut a, mut b) = two(4);
    let metrics = relay.metrics();
    let first = ticket_bytes(ROOM, a.fingerprint(), 7, RELAY, 8);
    let second = ticket_bytes(ROOM, a.fingerprint(), 8, RELAY, 30);
    assert!(a.renew_with(&first));
    talk(&relay, &mut a, &mut b, Duration::from_millis(200));
    assert!(a.renew_with(&second));
    talk(&relay, &mut a, &mut b, Duration::from_millis(500));
    assert_eq!(metrics.renewed.load(Relaxed), 1, "{}", metrics.render());
    assert_eq!(metrics.renew_refused.load(Relaxed), 1);
    // The stay follows the first ticket, not the second.
    talk(&relay, &mut a, &mut b, Duration::from_millis(9_000));
    assert_eq!(metrics.expired.load(Relaxed), 1, "{}", metrics.render());
}

/// Frequent renewals do not fill the room's used tickets (`MAX_PER_ROOM`).
#[test]
fn renewals_are_not_counted_among_the_used_tickets_of_the_room() {
    let (relay, mut a, mut b) = two(30);
    let metrics = relay.metrics();
    for (id, lifetime) in [(7, 31), (8, 32), (9, 33)] {
        assert!(a.renew_with(&ticket_bytes(ROOM, a.fingerprint(), id, RELAY, lifetime)));
        talk(&relay, &mut a, &mut b, Duration::from_millis(1_100));
    }
    assert_eq!(metrics.renewed.load(Relaxed), 3, "{}", metrics.render());
    // Counted every ten seconds.
    talk(&relay, &mut a, &mut b, Duration::from_millis(10_500));
    assert_eq!(metrics.used_tickets.load(Relaxed), 2, "the two joins only: {}", metrics.render());
}
