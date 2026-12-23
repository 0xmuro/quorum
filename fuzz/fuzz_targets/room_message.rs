// SPDX-License-Identifier: AGPL-3.0-only
//! Member messages and sealed content: reading never panics and accepts only the single encoding.
#![no_main]

use libfuzzer_sys::fuzz_target;
use quorum_room::wire::{Letter, Passed};

fuzz_target!(|data: &[u8]| {
    if let Ok(passed) = Passed::decode(data) {
        assert_eq!(passed.encode(), data);
    }
    if let Ok(letter) = Letter::decode(data) {
        assert_eq!(letter.encode().as_deref(), Some(data));
    }
});
