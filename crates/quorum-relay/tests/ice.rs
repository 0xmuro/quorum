// SPDX-License-Identifier: AGPL-3.0-only
//! The relay's ICE behaviour: it starts no checks, so a participant cannot aim it at an address,
//! and does not declare itself lite, so browsers nominate at once instead of a second later.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    reason = "a test: a failure is how it reports"
)]

mod support;

use std::net::{SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use str0m::{Input, Output};
use support::{Client, Harness};

const ROOM: [u8; 16] = [7; 16];

/// Longer than the library's check retries (250, 500, 1000, 2000 ms) and the relay's 10 s silence
/// limit.
const LISTEN: Duration = Duration::from_secs(12);

/// The participant's first ICE check and its target.
fn first_check(client: &mut Client) -> (SocketAddr, Vec<u8>) {
    let end = Instant::now() + Duration::from_secs(5);
    client.rtc.handle_input(Input::Timeout(Instant::now())).unwrap();
    while Instant::now() < end {
        match client.rtc.poll_output().unwrap() {
            Output::Transmit(t) => return (t.destination, t.contents.to_vec()),
            Output::Timeout(at) => {
                std::thread::sleep(at.saturating_duration_since(Instant::now()));
                client.rtc.handle_input(Input::Timeout(Instant::now())).unwrap();
            }
            Output::Event(_) => {}
        }
    }
    panic!("the participant sent no check");
}

fn datagrams_at(socket: &UdpSocket, term: Duration) -> usize {
    socket.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
    let end = Instant::now() + term;
    let mut buffer = [0u8; 2_048];
    let mut count = 0;
    while Instant::now() < end {
        if socket.recv_from(&mut buffer).is_ok() {
            count += 1;
        }
    }
    count
}

#[test]
fn an_address_that_sent_one_check_gets_one_answer_and_nothing_more() {
    let relay = Harness::start(1);
    let mut a = Client::new(1);
    assert_eq!(a.join(&relay, ROOM, 1), 200);
    let (to, check) = first_check(&mut a);
    // Like a forged source, which never speaks again.
    let other = UdpSocket::bind("127.0.0.1:0").unwrap();
    other.send_to(&check, to).unwrap();
    assert_eq!(datagrams_at(&other, LISTEN), 1);
}

#[test]
fn an_address_named_in_the_offer_is_sent_nothing() {
    let relay = Harness::start(1);
    let named = UdpSocket::bind("127.0.0.1:0").unwrap();
    let port = named.local_addr().unwrap().port();
    let mut a = Client::new(1);
    let line = format!("a=candidate:9 1 udp 2130706431 127.0.0.1 {port} typ host\r\n");
    let at = a.offer.find("a=ice-ufrag:").unwrap();
    a.offer.insert_str(at, &line);
    assert_eq!(a.join(&relay, ROOM, 1), 200);
    assert_eq!(datagrams_at(&named, LISTEN), 0);
}

#[test]
fn the_answer_does_not_call_the_relay_lite() {
    let relay = Harness::start(1);
    let a = Client::new(1);
    let ticket = support::ticket_text(ROOM, a.fingerprint(), 1, support::RELAY);
    let (status, body) = relay.post(Some(&format!("Quorum-Ticket {ticket}")), a.offer.as_bytes());
    assert_eq!(status, 200);
    let answer = String::from_utf8(body).unwrap();
    assert!(answer.contains("a=candidate:"), "the answer names the relay's address");
    assert!(!answer.contains("a=ice-lite"));
}
