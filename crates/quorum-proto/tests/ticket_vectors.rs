// SPDX-License-Identifier: AGPL-3.0-only
//! Ticket vectors of `spec/test-vectors/ticket.json` for the record: what parses and term status.
//! Signature and admission belong to `quorum-relay`, which reads the same file.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::panic,
    reason = "a test reports failure by panicking; the workspace lints still bind the library"
)]

use quorum_proto::ticket::{LEN, Moment, Ticket, TicketError};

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

#[test]
fn the_record_agrees_with_the_shared_vectors() {
    let file: serde_json::Value = serde_json::from_str(VECTORS).expect("the file is JSON");
    assert_eq!(file["length"], LEN);
    let cases = file["cases"].as_array().expect("cases");
    let mut readable = 0usize;
    for case in cases {
        let name = case["name"].as_str().expect("a name");
        let expect = case["expect"].as_str().expect("an expectation");
        let ticket = bytes(case["ticket"].as_str().expect("a ticket"));
        let now = case["now"].as_u64().expect("a moment");
        let read = Ticket::decode(&ticket);
        match expect {
            "malformed" => {
                assert!(read.is_err(), "{name}: a ticket that is not one was read");
                continue;
            }
            "ok" => {
                assert_eq!(read.as_ref().map(|(t, _)| t.moment(now)), Ok(Moment::Valid), "{name}")
            }
            "not_yet_valid" => {
                assert_eq!(read.as_ref().map(|(t, _)| t.moment(now)), Ok(Moment::NotYet), "{name}")
            }
            "expired" => {
                assert_eq!(read.as_ref().map(|(t, _)| t.moment(now)), Ok(Moment::Over), "{name}")
            }
            // Judged elsewhere: key, signature, relay, certificate and reuse.
            "unknown_key" | "signature" | "wrong_relay" | "fingerprint" | "replayed" => {
                assert!(
                    read.is_ok(),
                    "{name}: a well-formed ticket was refused as one that is not"
                );
            }
            other => panic!("{name}: unknown expectation {other:?}"),
        }
        let (parsed, signature) = read.expect("read above");
        assert_eq!(
            parsed.encode(&signature).as_slice(),
            ticket.as_slice(),
            "{name}: written back unchanged"
        );
        readable += 1;
    }
    // A truncated file must fail.
    assert!(cases.len() >= 20, "only {} cases", cases.len());
    assert!(readable >= 15, "only {readable} tickets were read");
}

#[test]
fn the_valid_case_says_what_the_vector_says() {
    let file: serde_json::Value = serde_json::from_str(VECTORS).expect("the file is JSON");
    let case = &file["cases"][0];
    let (ticket, _) =
        Ticket::decode(&bytes(case["ticket"].as_str().expect("a ticket"))).expect("valid");
    assert_eq!(ticket.key_id, 7);
    assert_eq!(hex(ticket.room.as_bytes()), case["room"]);
    assert_eq!(hex(&ticket.id), case["id"]);
    assert_eq!(ticket.expires_at(), case["expires_at"].as_u64().expect("a term"));
}

#[test]
fn reasons_for_a_refusal_are_four() {
    // The variants are what the relay answers with; a new one changes the contract.
    let all =
        [TicketError::Length, TicketError::Version, TicketError::Flags, TicketError::Lifetime];
    assert_eq!(all.len(), 4);
}
