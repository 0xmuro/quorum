// SPDX-License-Identifier: AGPL-3.0-only
//! Opening arbitrary network bytes neither panics nor succeeds.
#![no_main]

use libfuzzer_sys::fuzz_target;
use quorum_e2ee::mls::{EpochSecret, Keyring};
use quorum_e2ee::{CipherSuite, MediaKind};

fuzz_target!(|input: (bool, Vec<u8>)| {
    let (video, mut frame) = input;
    let kind = if video { MediaKind::Vp8 } else { MediaKind::Opus };
    let mut ring = Keyring::new(CipherSuite::AesGcm128Sha256);
    if ring.install(0, EpochSecret { number: 1, base_key: &[7; 16], own_leaf: 1, highest_leaf: 3 }).is_ok() {
        // Without the key no frame opens.
        assert!(ring.open_media(0, kind, &mut frame).is_err());
    }
});
