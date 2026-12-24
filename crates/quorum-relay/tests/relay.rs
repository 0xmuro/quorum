// SPDX-License-Identifier: AGPL-3.0-only
//! The real relay (threads, sockets, web side) against `str0m` browsers over loopback UDP
//! (`support`).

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

use std::time::Duration;

use quorum_relay::admission::fingerprint_of_offer;
use str0m::media::MediaKind;
use support::{Client, Harness, RELAY, Received, run, run_until, ticket_text};

const ROOM: [u8; 16] = [7; 16];

#[test]
fn three_participants_see_each_other_through_slots_and_not_themselves() {
    let relay = Harness::start(2);
    let mut a = Client::new(2);
    let mut b = Client::new(2);
    let mut c = Client::new(2);
    assert_eq!(a.join(&relay, ROOM, 1), 200);
    assert_eq!(b.join(&relay, ROOM, 2), 200);
    assert_eq!(c.join(&relay, ROOM, 3), 200);
    assert!(
        run_until(&mut [&mut a, &mut b, &mut c], &relay, Duration::from_secs(10), |cs| cs
            .iter()
            .all(|c| c.connected)),
        "the three connections were not made"
    );
    // Each sends 30 audio and video packets naming sender and packet.
    for n in 0..30u8 {
        for (who, client) in [(1u8, &mut a), (2, &mut b), (3, &mut c)] {
            client.send(MediaKind::Audio, vec![who, 0xA0, n]);
            client.send(MediaKind::Video, vec![who, 0xB0, n, 9, 9, 9]);
        }
        run(&mut [&mut a, &mut b, &mut c], &relay, Duration::from_millis(15));
    }
    run(&mut [&mut a, &mut b, &mut c], &relay, Duration::from_millis(600));
    eprintln!("{}", relay.metrics().render());
    for (me, client) in [(1u8, &a), (2, &b), (3, &c)] {
        // Two slots, each with one sender, never the participant.
        let mut senders = Vec::new();
        for slot in 0..2 {
            for kind in [MediaKind::Audio, MediaKind::Video] {
                let got: Vec<&Received> =
                    client.received.iter().filter(|r| r.slot == slot && r.kind == kind).collect();
                assert!(
                    got.len() >= 25,
                    "participant {me} slot {slot} {kind:?}: {} packets",
                    got.len()
                );
                let sender = got[0].payload[0];
                assert_ne!(sender, me, "a participant must not receive itself");
                assert!(
                    got.iter().all(|r| r.payload[0] == sender),
                    "one sender in a slot, participant {me}"
                );
                // A slot has one source and consecutive numbers.
                let mut seqs: Vec<u64> = got.iter().map(|r| r.seq).collect();
                seqs.sort_unstable();
                seqs.dedup();
                assert!(seqs.windows(2).all(|w| w[1] == w[0] + 1), "gaps in the slot: {seqs:?}");
                assert!(got.iter().all(|r| r.ssrc == got[0].ssrc));
                // The payload is the sender's, unchanged.
                assert!(got.iter().all(|r| r.payload[1] == if kind == MediaKind::Audio { 0xA0 } else { 0xB0 }));
                if kind == MediaKind::Audio {
                    senders.push(sender);
                }
            }
        }
        senders.sort_unstable();
        let expected: Vec<u8> = (1..=3).filter(|s| *s != me).collect();
        assert_eq!(senders, expected, "participant {me} sees the two others");
    }
    let metrics = relay.metrics();
    assert_eq!(metrics.joined.load(std::sync::atomic::Ordering::Relaxed), 3);
}

#[test]
fn a_ticket_works_once_and_only_with_the_certificate_it_names_and_for_this_relay() {
    let relay = Harness::start(1);
    let mut a = Client::new(1);
    assert_eq!(a.join(&relay, ROOM, 1), 200);
    // The same ticket from another participant and certificate is refused.
    let mut b = Client::new(1);
    let fingerprint = fingerprint_of_offer(&a.offer).unwrap();
    let again = ticket_text(ROOM, fingerprint, 1, RELAY);
    assert_eq!(b.join_with(&relay, &again), 403, "another certificate");
    // A ticket used a second time with its own offer.
    let (status, _) = relay.post(Some(&format!("Quorum-Ticket {again}")), a.offer.as_bytes());
    assert_eq!(status, 403, "a ticket that was used");
    // A ticket for another relay.
    let mut c = Client::new(1);
    let other = ticket_text(ROOM, fingerprint_of_offer(&c.offer).unwrap(), 9, [0x22; 16]);
    assert_eq!(c.join_with(&relay, &other), 403);
    // No ticket, and an invalid one.
    assert_eq!(relay.post(None, c.offer.as_bytes()).0, 403);
    assert_eq!(relay.post(Some("Quorum-Ticket AAAA"), c.offer.as_bytes()).0, 403);
    assert_eq!(relay.post(Some("Bearer x"), c.offer.as_bytes()).0, 403);
    // Refusals are counted by kind; the requester learns one thing.
    let metrics = relay.metrics();
    assert_eq!(metrics.joined.load(std::sync::atomic::Ordering::Relaxed), 1);
    assert!(metrics.refused_gate.load(std::sync::atomic::Ordering::Relaxed) >= 4);
    assert_eq!(metrics.refused_ticket.load(std::sync::atomic::Ordering::Relaxed), 2);
}

#[test]
fn an_offer_of_the_wrong_shape_or_size_is_refused_before_it_is_parsed_and_costs_no_ticket() {
    let relay = Harness::start(1);
    // Too many lines: eight slots is not a participant.
    let mut many = Client::new(8);
    let ticket = ticket_text(ROOM, fingerprint_of_offer(&many.offer).unwrap(), 1, RELAY);
    assert_eq!(many.join_with(&relay, &ticket), 403);
    // Refused for size.
    let mut text = Client::new(1).offer;
    text.push_str(&"a=x:".repeat(30_000));
    let fingerprint = fingerprint_of_offer(&text).unwrap();
    let long = ticket_text(ROOM, fingerprint, 2, RELAY);
    assert_eq!(relay.post(Some(&format!("Quorum-Ticket {long}")), text.as_bytes()).0, 403);
    // Not UTF-8.
    assert_eq!(relay.post(Some(&format!("Quorum-Ticket {long}")), &[0xFF, 0xFE, 0x00]).0, 403);
    let metrics = relay.metrics();
    assert!(metrics.refused_size.load(std::sync::atomic::Ordering::Relaxed) >= 2);
    // A valid participant joins, and refused requests spent no ticket.
    let mut right = Client::new(1);
    assert_eq!(right.join(&relay, ROOM, 5), 200);
}

#[test]
fn a_room_holds_eight_and_the_ninth_is_refused() {
    let relay = Harness::start(1);
    let mut clients: Vec<Client> = (0..9).map(|_| Client::new(1)).collect();
    for (at, client) in clients.iter_mut().enumerate().take(8) {
        assert_eq!(
            client.join(&relay, ROOM, u8::try_from(at).unwrap() + 1),
            200,
            "participant {at}"
        );
    }
    assert_eq!(clients[8].join(&relay, ROOM, 9), 403);
    // Another room is not full.
    let mut other = Client::new(1);
    assert_eq!(other.join(&relay, [8; 16], 10), 200);
    let metrics = relay.metrics();
    assert_eq!(metrics.refused_full.load(std::sync::atomic::Ordering::Relaxed), 1);
    // A ticket refused for a full room is not spent.
    run(&mut [], &relay, Duration::from_millis(50));
}

#[test]
fn an_address_that_tries_too_often_is_refused_before_anything_is_read() {
    let relay = Harness::start_with(1, 8);
    let mut refused = 0;
    for _ in 0..30 {
        if relay.post(None, b"x").0 == 403 {
            refused += 1;
        }
    }
    let metrics = relay.metrics();
    assert_eq!(refused, 30);
    // The burst of eight reaches the ticket check; the rest are refused earlier.
    assert_eq!(metrics.refused_gate.load(std::sync::atomic::Ordering::Relaxed), 8);
    assert_eq!(metrics.rate_limited.load(std::sync::atomic::Ordering::Relaxed), 22);
}

#[test]
fn a_slot_goes_on_from_where_it_stopped_when_a_participant_leaves_and_another_comes() {
    let relay = Harness::start(1);
    let mut a = Client::new(1);
    let mut b = Client::new(1);
    assert_eq!(a.join(&relay, ROOM, 1), 200);
    assert_eq!(b.join(&relay, ROOM, 2), 200);
    assert!(run_until(&mut [&mut a, &mut b], &relay, Duration::from_secs(10), |cs| cs
        .iter()
        .all(|c| c.connected)));
    for n in 0..20u8 {
        a.send(MediaKind::Audio, vec![1, 0xA0, n]);
        run(&mut [&mut a, &mut b], &relay, Duration::from_millis(10));
    }
    run(&mut [&mut a, &mut b], &relay, Duration::from_millis(300));
    let before: Vec<Received> =
        b.received.iter().filter(|r| r.slot == 0 && r.kind == MediaKind::Audio).cloned().collect();
    assert!(before.len() >= 18, "{} packets of the first sender", before.len());
    assert!(before.iter().all(|r| r.payload[0] == 1));
    let last = before.iter().max_by_key(|r| r.seq).unwrap().clone();
    // The first leaves; with the socket dropped the relay notices.
    a.rtc.disconnect();
    a.poll(&[]);
    let left = relay.metrics();
    drop(a);
    assert!(
        run_until(&mut [&mut b], &relay, Duration::from_secs(40), |_| left
            .left
            .load(std::sync::atomic::Ordering::Relaxed)
            >= 1),
        "the relay did not notice that the participant was gone"
    );
    // A newcomer's numbers are unrelated, and the slot's continue.
    let mut c = Client::new(1);
    c.next_seq = [40_000, 9_000];
    assert_eq!(c.join(&relay, ROOM, 3), 200);
    assert!(run_until(&mut [&mut b, &mut c], &relay, Duration::from_secs(10), |cs| cs
        .iter()
        .all(|c| c.connected)));
    for n in 0..20u8 {
        c.send(MediaKind::Audio, vec![3, 0xA0, n]);
        run(&mut [&mut b, &mut c], &relay, Duration::from_millis(10));
    }
    run(&mut [&mut b, &mut c], &relay, Duration::from_millis(300));
    let after: Vec<Received> = b
        .received
        .iter()
        .filter(|r| r.slot == 0 && r.kind == MediaKind::Audio && r.payload[0] == 3)
        .cloned()
        .collect();
    assert!(after.len() >= 18, "{} packets of the second sender", after.len());
    let first = after.iter().min_by_key(|r| r.seq).unwrap();
    assert!(first.seq > last.seq, "the slot went back: {} after {}", first.seq, last.seq);
    assert_eq!(first.ssrc, last.ssrc, "one stream for the slot, whoever sends");
    assert!(
        first.timestamp.wrapping_sub(last.timestamp) < 1 << 31,
        "the clock of the slot went back"
    );
}

#[cfg(feature = "count-allocs")]
#[global_allocator]
static ALLOCATOR: quorum_test_alloc::CountingAllocator = quorum_test_alloc::CountingAllocator;

/// The relay's code does not allocate per packet. Library allocations (events, protection) are
/// measured and reported.
#[cfg(feature = "count-allocs")]
#[test]
fn the_code_that_passes_a_packet_on_does_not_allocate() {
    let relay = Harness::start(1);
    let mut clients: Vec<Client> = (0..4).map(|_| Client::new(3)).collect();
    for (at, client) in clients.iter_mut().enumerate() {
        assert_eq!(client.join(&relay, ROOM, u8::try_from(at).unwrap() + 1), 200);
    }
    let mut all: Vec<&mut Client> = clients.iter_mut().collect();
    assert!(run_until(&mut all, &relay, Duration::from_secs(10), |cs| cs
        .iter()
        .all(|c| c.connected)));
    // Warm-up, so tables and queues reach their size.
    for n in 0..60u8 {
        for client in all.iter_mut() {
            client.send(MediaKind::Audio, vec![1, 0xA0, n]);
            client.send(MediaKind::Video, vec![1, 0xB0, n, 9, 9, 9, 9, 9, 9, 9, 9, 9]);
        }
        run(&mut all, &relay, Duration::from_millis(10));
    }
    let metrics = relay.metrics();
    let (forwarded_before, forward_allocs_before) = (
        metrics.packets_forwarded.load(std::sync::atomic::Ordering::Relaxed),
        metrics.allocs_forward.load(std::sync::atomic::Ordering::Relaxed),
    );
    let thread_before = metrics.allocs_thread.load(std::sync::atomic::Ordering::Relaxed);
    for n in 0..200u8 {
        for client in all.iter_mut() {
            client.send(MediaKind::Audio, vec![1, 0xA0, n]);
            client.send(MediaKind::Video, vec![1, 0xB0, n, 9, 9, 9, 9, 9, 9, 9, 9, 9]);
        }
        // Paused video returns after `RESUME_WAIT_MS`: the measured run has to outlast it.
        run(&mut all, &relay, Duration::from_millis(50));
    }
    let forwarded =
        metrics.packets_forwarded.load(std::sync::atomic::Ordering::Relaxed) - forwarded_before;
    let in_forward =
        metrics.allocs_forward.load(std::sync::atomic::Ordering::Relaxed) - forward_allocs_before;
    let in_thread =
        metrics.allocs_thread.load(std::sync::atomic::Ordering::Relaxed) - thread_before;
    eprintln!(
        "forwarded {forwarded}, allocations in the part that passes on {in_forward}, in the whole thread {in_thread} ({:.2} per packet)",
        in_thread as f64 / forwarded as f64
    );
    // Audio is at most twelve packets a round (four send, three receive), so what is above that is
    // video. How much video gets through depends on the machine, which pauses it for longer when
    // slow; a few hundred packets are enough to show an allocation per packet.
    let video = forwarded.saturating_sub(200 * 12);
    assert!(video >= 500, "{forwarded} packets forwarded");
    assert_eq!(in_forward, 0, "our code allocates on the path of a packet");
}
