// SPDX-License-Identifier: AGPL-3.0-only
//! Any offer text: the certificate read is the same when repeated on every line as Chrome does.
#![no_main]

use libfuzzer_sys::fuzz_target;
use quorum_relay::admission::fingerprint_of_offer;

fuzz_target!(|text: &str| {
    if let Some(shown) = fingerprint_of_offer(text) {
        let hex: Vec<String> = shown.iter().map(|byte| format!("{byte:02X}")).collect();
        let again = format!("a=fingerprint:sha-256 {}\r\n", hex.join(":")).repeat(3);
        assert_eq!(fingerprint_of_offer(&again), Some(shown));
    }
});
