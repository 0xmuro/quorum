// SPDX-License-Identifier: AGPL-3.0-only
//! Any offer: size and shape limits and library parsing never panic, accepted offers are
//! participant shaped, and oversized ones never reach the library.
#![no_main]

use libfuzzer_sys::fuzz_target;
use quorum_relay::fuzzing::takes_offer;
use quorum_relay::limits::check_offer;

fuzz_target!(|text: &str| {
    // As in `POST /join`, only what passes the limits reaches the library.
    if check_offer(text).is_ok() {
        takes_offer(text);
    }
});
