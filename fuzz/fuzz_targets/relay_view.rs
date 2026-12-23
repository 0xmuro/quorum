// SPDX-License-Identifier: AGPL-3.0-only
//! Any data channel message is read without panic, and accepted ones keep the shape (version 1,
//! matching count, wishes within the layers).
#![no_main]

use libfuzzer_sys::fuzz_target;
use quorum_relay::fuzzing::takes_wants;

fuzz_target!(|data: &[u8]| {
    if takes_wants(data) {
        assert_eq!(data.first(), Some(&1));
        assert_eq!(data.get(1).map(|n| usize::from(*n) + 2), Some(data.len()));
        assert!(data.iter().skip(2).all(|w| *w <= 3));
    }
});
