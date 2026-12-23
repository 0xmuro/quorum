// SPDX-License-Identifier: AGPL-3.0-only
//! Real browser offers (`spec/test-vectors/offers.json`): the relay reads each certificate and
//! admits a ticket naming it. Chrome and Safari write a fingerprint in every media section, Firefox
//! one before the first.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::panic,
    reason = "a test reports failure by panicking; the workspace lints still bind the library"
)]

use ed25519_dalek::{Signer, SigningKey};
use quorum_proto::RoomId;
use quorum_proto::ticket::Ticket;
use quorum_relay::admission::{Admission, Keys, fingerprint_of_offer};

const OFFERS: &str = include_str!("../../../spec/test-vectors/offers.json");

/// The first `a=fingerprint:sha-256` line, parsed independently.
fn first_fingerprint(sdp: &str) -> [u8; 32] {
    let line = sdp.lines().find(|line| line.starts_with("a=fingerprint:sha-256 ")).expect("a line");
    let hex = line.rsplit(' ').next().expect("the value");
    let bytes: Vec<u8> =
        hex.split(':').map(|pair| u8::from_str_radix(pair, 16).expect("hexadecimal")).collect();
    bytes.try_into().expect("32 bytes")
}

#[test]
fn the_offer_of_every_real_browser_is_read_and_admitted() {
    let file: serde_json::Value = serde_json::from_str(OFFERS).expect("the file is JSON");
    let browsers = file["browsers"].as_array().expect("browsers");
    let names: Vec<&str> =
        browsers.iter().map(|b| b["browser"].as_str().expect("a name")).collect();
    assert_eq!(names, ["chrome", "firefox", "safari"], "a browser is missing from the file");

    let key = SigningKey::from_bytes(&[5; 32]);
    let relay = [0x11; 16];
    for (at, browser) in browsers.iter().enumerate() {
        let name = names[at];
        let sdp = browser["sdp"].as_str().expect("an offer");
        let lines = sdp.lines().filter(|line| line.starts_with("a=fingerprint:")).count();
        assert!(lines >= 1, "{name}: no certificate line");
        let expected = first_fingerprint(sdp);
        assert_eq!(
            fingerprint_of_offer(sdp),
            Some(expected),
            "{name}: the certificate of the offer"
        );

        let ticket = Ticket {
            key_id: 1,
            relay,
            room: RoomId::from_bytes([7; 16]),
            fingerprint: expected,
            issued_at: 1_800_000_000,
            lifetime: 30,
            id: [u8::try_from(at).unwrap() + 1; 16],
        };
        let wire = ticket.encode(&key.sign(&ticket.signed_message()).to_bytes());
        let mut admission =
            Admission::new(relay, Keys::new().with(1, key.verifying_key().to_bytes()));
        assert!(
            admission.admit(&wire, sdp, 1_800_000_000).is_ok(),
            "{name}: a ticket for its certificate"
        );
    }
    // Firefox: one line before all media sections.
    let firefox = browsers[1]["sdp"].as_str().expect("an offer");
    let first_section = firefox.find("\nm=").expect("a section");
    assert_eq!(firefox.matches("a=fingerprint:").count(), 1);
    assert!(
        firefox.find("a=fingerprint:").expect("a line") < first_section,
        "Firefox: the line is not at the head"
    );
}
