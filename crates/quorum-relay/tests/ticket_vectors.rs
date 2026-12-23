// SPDX-License-Identifier: AGPL-3.0-only
//! `spec/test-vectors/ticket.json` through the relay: each case ends as stated, and the Erlang/OTP
//! issuer signature equals that of `ed25519-dalek` (Ed25519 is deterministic, RFC 8032).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::panic,
    reason = "a test reports failure by panicking; the workspace lints still bind the library"
)]

use ed25519_dalek::{Signer, SigningKey, VerifyingKey};
use quorum_proto::ticket::Ticket;
use quorum_relay::admission::{Admission, Keys, Refusal};

const VECTORS: &str = include_str!("../../../spec/test-vectors/ticket.json");

fn bytes(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).expect("hexadecimal"))
        .collect()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn array<const N: usize>(hex: &str) -> [u8; N] {
    bytes(hex).try_into().expect("the length of the field")
}

/// An offer with `fingerprint` on every media line, like Chrome.
fn offer(fingerprint: &[u8; 32]) -> String {
    let hex: Vec<String> = fingerprint.iter().map(|byte| format!("{byte:02X}")).collect();
    let line =
        format!("m=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=fingerprint:sha-256 {}\r\n", hex.join(":"));
    format!("v=0\r\n{}", line.repeat(16))
}

fn refusal(name: &str) -> Option<Refusal> {
    Some(match name {
        "ok" => return None,
        "malformed" => Refusal::Malformed,
        "unknown_key" => Refusal::UnknownKey,
        "signature" => Refusal::Signature,
        "wrong_relay" => Refusal::WrongRelay,
        "not_yet_valid" => Refusal::NotYetValid,
        "expired" => Refusal::Expired,
        "fingerprint" => Refusal::Fingerprint,
        "replayed" => Refusal::Replayed,
        other => panic!("unknown expectation {other:?}"),
    })
}

#[test]
fn the_relay_agrees_with_the_shared_vectors() {
    let file: serde_json::Value = serde_json::from_str(VECTORS).expect("the file is JSON");
    let relay: [u8; 16] = array(file["relay"].as_str().expect("a relay"));
    let public: [u8; 32] = array(file["public"].as_str().expect("a key"));
    let key_id = u32::try_from(file["key_id"].as_u64().expect("a key id")).expect("fits");
    let cases = file["cases"].as_array().expect("cases");
    for case in cases {
        let name = case["name"].as_str().expect("a name");
        let ticket = bytes(case["ticket"].as_str().expect("a ticket"));
        let now = case["now"].as_u64().expect("a moment");
        let shown: [u8; 32] = array(case["fingerprint"].as_str().expect("a certificate"));
        let mut admission = Admission::new(relay, Keys::new().with(key_id, public));
        if case["used_before"].as_bool() == Some(true) {
            assert!(
                admission.admit(&ticket, &offer(&shown), now - 1).is_ok(),
                "{name}: the first use"
            );
        }
        let got = admission.admit(&ticket, &offer(&shown), now);
        match refusal(case["expect"].as_str().expect("an expectation")) {
            None => {
                let admitted = got.unwrap_or_else(|error| panic!("{name}: refused: {error}"));
                if name == "valid" {
                    assert_eq!(hex(admitted.room.as_bytes()), case["room"].as_str().expect("room"));
                    assert_eq!(hex(&admitted.id), case["id"].as_str().expect("id"));
                    assert_eq!(admitted.expires_at, case["expires_at"].as_u64().expect("term"));
                }
            }
            Some(expected) => assert_eq!(got, Err(expected), "{name}"),
        }
    }
    assert!(cases.len() >= 20, "only {} cases", cases.len());
}

#[test]
fn the_signature_erlang_made_is_the_one_dalek_makes() {
    let file: serde_json::Value = serde_json::from_str(VECTORS).expect("the file is JSON");
    let secret: [u8; 32] = array(file["secret"].as_str().expect("a secret"));
    let signer = SigningKey::from_bytes(&secret);
    assert_eq!(
        signer.verifying_key().to_bytes().as_slice(),
        bytes(file["public"].as_str().expect("a key"))
    );
    let valid = bytes(file["cases"][0]["ticket"].as_str().expect("a ticket"));
    let (ticket, signature) = Ticket::decode(&valid).expect("valid");
    assert_eq!(
        signer.sign(&ticket.signed_message()).to_bytes(),
        signature,
        "OTP and dalek: one signature"
    );
    let verifier =
        VerifyingKey::from_bytes(&array(file["public"].as_str().expect("a key"))).expect("a key");
    assert!(
        verifier
            .verify_strict(
                &ticket.signed_message(),
                &ed25519_dalek::Signature::from_bytes(&signature)
            )
            .is_ok()
    );
}
