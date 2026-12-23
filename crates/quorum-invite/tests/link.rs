// SPDX-License-Identifier: AGPL-3.0-only
//! Invitation links against `spec/test-vectors/invitation.json` and properties.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::panic,
    reason = "a test reports failure by panicking; the workspace lints still bind the library"
)]

use proptest::prelude::*;
use quorum_invite::{Invitation, LinkError, RANDOM_LEN, SECRET_LEN};
use serde_json::Value;
use zeroize::Zeroizing;

fn vectors() -> Value {
    serde_json::from_str(include_str!("../../../spec/test-vectors/invitation.json")).unwrap()
}

fn text<'a>(value: &'a Value, field: &str) -> &'a str {
    value[field].as_str().unwrap()
}

#[test]
fn accepted_links_give_the_access_pass_and_the_room_of_the_vectors() {
    let vectors = vectors();
    let accepted = vectors["accepted"].as_array().unwrap();
    // A truncated file must fail.
    assert!(accepted.len() >= 3);
    for case in accepted {
        let fragment = text(case, "fragment");
        for given in [fragment.to_owned(), format!("#{fragment}")] {
            let invitation = Invitation::parse(&given).unwrap();
            assert_eq!(invitation.access_pass().as_str(), text(case, "access"));
            assert_eq!(invitation.room().to_string(), text(case, "room"));
            assert_eq!(invitation.fragment().as_str(), fragment);
        }
    }
}

#[test]
fn refused_links_are_refused_for_the_reason_in_the_vectors() {
    let vectors = vectors();
    let refused = vectors["refused"].as_array().unwrap();
    assert!(refused.len() >= 12);
    for case in refused {
        let expected = match text(case, "why") {
            "empty" => LinkError::Empty,
            "malformed" => LinkError::Malformed,
            "unknown_version" => LinkError::UnknownVersion,
            other => panic!("unknown reason {other}"),
        };
        let got = Invitation::parse(text(case, "fragment")).map(|_| ());
        assert_eq!(got, Err(expected), "{:?}", text(case, "fragment"));
    }
}

#[test]
fn neither_secret_is_ever_printed() {
    let invitation = Invitation::new(&[0x5a; RANDOM_LEN]);
    let printed = format!("{invitation:?}");
    let (fragment, pass) = (invitation.fragment(), invitation.access_pass());
    for secret in [fragment.as_str(), pass.as_str(), "5a5a", "90, 90"] {
        assert!(!printed.contains(secret), "{printed}");
    }
    assert!(
        printed.contains(&invitation.room().to_string()) || printed.contains("RoomId"),
        "{printed}"
    );
    let error = Invitation::parse("secret-looking-text!").map(|_| ()).unwrap_err();
    assert!(!format!("{error} {error:?}").contains("secret-looking"));
}

#[test]
fn a_replaced_invitation_keeps_the_room_and_the_pass() {
    let first = Invitation::new(&[1; RANDOM_LEN]);
    let next = first.replaced(Zeroizing::new([2; SECRET_LEN]));
    assert_eq!(next.room(), first.room());
    assert_eq!(*next.access_pass(), *first.access_pass());
    assert_ne!(next.secret(), first.secret());
    assert_ne!(*next.fragment(), *first.fragment());
}

proptest! {
    #[test]
    fn every_invitation_comes_back_from_its_link(random in proptest::collection::vec(any::<u8>(), RANDOM_LEN)) {
        let random: [u8; RANDOM_LEN] = random.try_into().unwrap();
        let invitation = Invitation::new(&random);
        let read = Invitation::parse(&invitation.fragment()).unwrap();
        prop_assert_eq!(read.secret(), &random[16..]);
        prop_assert_eq!(read.room(), invitation.room());
    }

    #[test]
    fn another_access_secret_is_another_room(a: [u8; 16], b: [u8; 16]) {
        prop_assume!(a != b);
        let of = |access: [u8; 16]| {
            let mut random = [0; RANDOM_LEN];
            random[..16].copy_from_slice(&access);
            Invitation::new(&random).room()
        };
        prop_assert_ne!(of(a), of(b));
    }

    /// An accepted link is its only spelling.
    #[test]
    fn whatever_is_accepted_is_written_back_as_it_came(fragment in "[A-Za-z0-9_\\-#=]{0,80}") {
        if let Ok(read) = Invitation::parse(&fragment) {
            let given = fragment.strip_prefix('#').unwrap_or(&fragment);
            let written = read.fragment();
            prop_assert_eq!(written.as_str(), given);
        }
    }
}

#[test]
fn a_newer_version_is_recognised_up_to_the_length_limit() {
    // "Aw" decodes to a first byte of 3; both lengths are valid base64.
    let read =
        |length: usize| Invitation::parse(&format!("Aw{}", "A".repeat(length - 2))).map(|_| ());
    assert_eq!(read(512), Err(LinkError::UnknownVersion));
    assert_eq!(read(516), Err(LinkError::Malformed));
}

#[test]
fn what_the_organizer_signs_is_what_the_shared_vectors_say() {
    let mut closed = 0;
    for case in vectors()["accepted"].as_array().unwrap() {
        let invitation = Invitation::parse(case["fragment"].as_str().unwrap()).unwrap();
        let Some(expected) = case["host_message"].as_str() else {
            assert_eq!(invitation.host_message(), None);
            continue;
        };
        let message = invitation.host_message().unwrap();
        let hex: String = message.iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(hex, expected);
        closed += 1;
    }
    assert!(closed >= 2, "a file that stops being read must not pass");
}

#[test]
fn a_closed_room_is_another_room_for_another_organizer_and_its_link_says_so() {
    let random = [1; RANDOM_LEN];
    let open = Invitation::new(&random);
    let closed = Invitation::closed(&random, [2; 32]);
    assert_eq!(open.organizer(), None);
    assert_eq!(Invitation::parse(&closed.fragment()).unwrap().organizer(), Some(&[2; 32]));
    assert_ne!(closed.room(), open.room());
    assert_ne!(closed.room(), Invitation::closed(&random, [3; 32]).room());
    assert_ne!(*closed.access_pass(), *open.access_pass());
    assert_eq!(closed.replaced(Zeroizing::new([4; SECRET_LEN])).organizer(), Some(&[2; 32]));
}
