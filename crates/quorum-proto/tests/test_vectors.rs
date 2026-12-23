// SPDX-License-Identifier: AGPL-3.0-only
//! Shared vectors of `spec/test-vectors/` for this crate.

use quorum_proto::RoomId;

const VECTORS: &str = include_str!("../../../spec/test-vectors/room-id.txt");

#[test]
fn room_id_agrees_with_the_shared_vectors() {
    let mut checked = 0usize;
    for line in VECTORS.lines().filter(|line| !line.starts_with('#') && !line.is_empty()) {
        let (kind, text) = line.split_once('\t').expect("a vector line has a tab");
        match kind {
            "valid" => {
                let id: RoomId = text.parse().unwrap_or_else(|_| panic!("valid: {text:?}"));
                assert_eq!(id.to_string(), text, "a valid text prints back unchanged");
            }
            "invalid" => assert!(text.parse::<RoomId>().is_err(), "invalid: {text:?}"),
            other => panic!("unknown vector kind {other:?}"),
        }
        checked += 1;
    }
    // A renamed or empty file must fail.
    assert!(checked >= 15, "only {checked} vectors were read");
}
