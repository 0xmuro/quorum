// SPDX-License-Identifier: AGPL-3.0-only
//! Reading the connection name of an ICE check never panics, and the result is a slice of a Binding
//! request.
#![no_main]

use libfuzzer_sys::fuzz_target;
use quorum_relay::stun::ufrag_of_binding_request;

fuzz_target!(|data: &[u8]| {
    if let Some(name) = ufrag_of_binding_request(data) {
        assert!(!name.is_empty() && !name.contains(&b':'));
        assert!(data.windows(name.len()).any(|w| w == name));
        assert_eq!(data.get(..2), Some(&[0x00, 0x01][..]));
        assert_eq!(data.get(4..8), Some(&[0x21, 0x12, 0xA4, 0x42][..]));
    }
});
