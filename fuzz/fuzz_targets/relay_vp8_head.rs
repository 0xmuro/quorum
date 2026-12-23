// SPDX-License-Identifier: AGPL-3.0-only
//! Any picture payload parses without panic, and a key frame only starts a frame (S set, partition
//! 0).
#![no_main]

use libfuzzer_sys::fuzz_target;
use quorum_relay::fuzzing::reads_head;

fuzz_target!(|data: &[u8]| {
    if reads_head(data) {
        let first = data.first().copied().unwrap_or(0);
        assert!(first & 0x10 != 0 && first & 0x07 == 0);
    }
});
