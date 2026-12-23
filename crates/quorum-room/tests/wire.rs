// SPDX-License-Identifier: AGPL-3.0-only
//! Messages between members: shared vectors and a single encoding each.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::panic,
    reason = "a test reports failure by panicking; the workspace lints still bind the library"
)]

use proptest::prelude::*;
use quorum_core::{Candidate, Description, DescriptionKind, MemberId, Negotiation, Signal};
use quorum_proto::limits::{
    MAX_CANDIDATE_BYTES, MAX_JOIN_REQUEST_BYTES, MAX_MID_BYTES, MAX_SDP_BYTES, MAX_SIGNAL_BYTES,
};
use quorum_room::wire::{Letter, Malformed, Passed, Words};
use serde_json::Value;

fn vectors() -> Value {
    serde_json::from_str(include_str!("../../../spec/test-vectors/room-messages.json")).unwrap()
}

fn cases<'a>(vectors: &'a Value, name: &str, at_least: usize) -> &'a [Value] {
    let cases = vectors[name].as_array().unwrap();
    assert!(cases.len() >= at_least, "{name}: a file that stops being read must not pass");
    cases
}

fn bytes(value: &Value) -> Vec<u8> {
    let text = value.as_str().unwrap();
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap())
        .collect()
}

#[test]
fn the_outer_layer_is_as_the_vectors_say() {
    let vectors = vectors();
    for case in cases(&vectors, "passed", 8) {
        let encoded = bytes(&case["bytes"]);
        let body = if case["body"].is_null() { Vec::new() } else { bytes(&case["body"]) };
        let expected = match case["kind"].as_str().unwrap() {
            "ask" => Passed::Ask,
            "challenge" => Passed::Challenge(body.as_slice().try_into().unwrap()),
            "request" => Passed::Request(&body),
            "welcome" => Passed::Welcome(body.as_slice().try_into().unwrap()),
            "refused" => Passed::Refused,
            "group" => Passed::Group(&body),
            "waiting" => Passed::Waiting,
            "declined" => Passed::Declined,
            other => panic!("unknown kind {other}"),
        };
        assert_eq!(Passed::decode(&encoded), Ok(expected), "{}", case["name"]);
        assert_eq!(expected.encode(), encoded, "{}", case["name"]);
    }
    for case in cases(&vectors, "passed_refused", 16) {
        assert_eq!(Passed::decode(&bytes(&case["bytes"])), Err(Malformed), "{}", case["name"]);
    }
}

#[test]
fn what_is_sealed_is_as_the_vectors_say() {
    let vectors = vectors();
    for case in cases(&vectors, "letters", 7) {
        let number = |field: &str| u32::try_from(case[field].as_u64().unwrap()).unwrap();
        let text = || case["text"].as_str().unwrap().to_owned();
        let signal = |signal| Words::Signal(Negotiation::new(number("negotiation")), signal);
        let words = match case["words"].as_str().unwrap() {
            "joined" => Words::Joined,
            "hand up" => Words::Hand(true),
            "hand down" => Words::Hand(false),
            kind @ ("offer" | "answer") => {
                let kind =
                    if kind == "offer" { DescriptionKind::Offer } else { DescriptionKind::Answer };
                signal(Signal::Description(Description { kind, sdp: text() }))
            }
            "candidate" => signal(Signal::Candidate(Candidate {
                candidate: text(),
                mid: case["mid"].as_str().map(str::to_owned),
                line: case["line"].as_u64().map(|line| u16::try_from(line).unwrap()),
            })),
            other => panic!("unknown words {other}"),
        };
        let (from, to) = (MemberId::new(number("from")), MemberId::new(number("to")));
        let expected = Letter { from, to, words };
        let encoded = bytes(&case["bytes"]);
        assert_eq!(Letter::decode(&encoded), Ok(expected.clone()), "{}", case["name"]);
        assert_eq!(expected.encode(), Some(encoded), "{}", case["name"]);
    }
    for case in cases(&vectors, "letters_refused", 18) {
        assert_eq!(Letter::decode(&bytes(&case["bytes"])), Err(Malformed), "{}", case["name"]);
    }
}

fn letter(words: Words) -> Letter {
    Letter { from: MemberId::new(1), to: MemberId::new(2), words }
}

fn description(length: usize) -> Words {
    let sdp = "s".repeat(length);
    Words::Signal(
        Negotiation::new(1),
        Signal::Description(Description { kind: DescriptionKind::Offer, sdp }),
    )
}

fn candidate(length: usize, mid: usize) -> Words {
    let candidate =
        Candidate { candidate: "c".repeat(length), mid: Some("m".repeat(mid)), line: Some(1) };
    Words::Signal(Negotiation::new(1), Signal::Candidate(candidate))
}

#[test]
fn the_largest_of_each_is_carried_and_nothing_larger() {
    for (fits, over) in [
        (description(MAX_SDP_BYTES), description(MAX_SDP_BYTES + 1)),
        (candidate(MAX_CANDIDATE_BYTES, 0), candidate(MAX_CANDIDATE_BYTES + 1, 0)),
        (candidate(1, MAX_MID_BYTES), candidate(1, MAX_MID_BYTES + 1)),
    ] {
        let encoded = letter(fits.clone()).encode().unwrap();
        assert_eq!(Letter::decode(&encoded), Ok(letter(fits)));
        assert_eq!(letter(over).encode(), None);
    }
    // Built elsewhere past the limit: refused on read.
    let mut long = letter(description(MAX_SDP_BYTES)).encode().unwrap();
    long.push(b's');
    assert_eq!(Letter::decode(&long), Err(Malformed));
    let mut long = letter(candidate(MAX_CANDIDATE_BYTES, 0)).encode().unwrap();
    long.push(b'c');
    assert_eq!(Letter::decode(&long), Err(Malformed));

    for (limit, kind) in [(MAX_JOIN_REQUEST_BYTES, 3), (MAX_SIGNAL_BYTES, 6)] {
        let mut passed = vec![1, kind];
        passed.resize(2 + limit, 0);
        assert!(Passed::decode(&passed).is_ok(), "kind {kind}");
        passed.push(0);
        assert_eq!(Passed::decode(&passed), Err(Malformed), "kind {kind}");
    }
}

proptest! {
    #[test]
    fn whatever_is_read_has_this_encoding_and_no_other(data in proptest::collection::vec(any::<u8>(), 0..80)) {
        if let Ok(passed) = Passed::decode(&data) {
            prop_assert_eq!(passed.encode(), data.clone());
        }
        if let Ok(letter) = Letter::decode(&data) {
            prop_assert_eq!(letter.encode(), Some(data));
        }
    }

    /// Near-valid input that random bytes rarely reach.
    #[test]
    fn near_a_letter_too(rest in proptest::collection::vec(0u8..8, 0..24), kind in 1u8..5) {
        let data = [&[1, 0, 0, 0, 1, 0, 0, 0, 2, kind][..], &rest].concat();
        if let Ok(letter) = Letter::decode(&data) {
            prop_assert_eq!(letter.encode(), Some(data));
        }
    }
}
