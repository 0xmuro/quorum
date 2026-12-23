// SPDX-License-Identifier: AGPL-3.0-only
#![no_main]

use libfuzzer_sys::fuzz_target;
use quorum_proto::RoomId;

// The parser never panics, and accepted text prints back unchanged.
fuzz_target!(|data: &[u8]| {
    if let Ok(text) = std::str::from_utf8(data) {
        if let Ok(id) = text.parse::<RoomId>() {
            assert_eq!(id.to_string(), text);
        }
    }
});
