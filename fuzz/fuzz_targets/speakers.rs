// SPDX-License-Identifier: AGPL-3.0-only
//! The speaker list of the group context (`quorum_mls::admission`) from any bytes: no panic, and
//! accepted lists are within bounds.
#![no_main]

use libfuzzer_sys::fuzz_target;
use quorum_mls::admission::{MAX_SPEAKER_KEY, MAX_SPEAKERS, reads_speakers};

fuzz_target!(|data: &[u8]| {
    if let Some(keys) = reads_speakers(data) {
        assert!(keys.len() <= MAX_SPEAKERS);
        assert!(keys.iter().all(|key| !key.is_empty() && key.len() <= MAX_SPEAKER_KEY));
    }
});
