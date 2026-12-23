// SPDX-License-Identifier: AGPL-3.0-only
//! Reading any link fragment neither panics nor yields a second spelling.
#![no_main]

use libfuzzer_sys::fuzz_target;
use quorum_invite::Invitation;

fuzz_target!(|fragment: &str| {
    if let Ok(read) = Invitation::parse(fragment) {
        assert_eq!(read.fragment().as_str(), fragment.strip_prefix('#').unwrap_or(fragment));
    }
});
