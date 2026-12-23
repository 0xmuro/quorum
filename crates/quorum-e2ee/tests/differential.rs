// SPDX-License-Identifier: AGPL-3.0-only
//! This crate and the independent `sframe` crate produce the same bytes for the same inputs and
//! open each other's frames.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::panic,
    reason = "a test reports failure by panicking; the workspace lints still bind the library"
)]

use proptest::prelude::*;
use quorum_e2ee::{CipherSuite, FrameKey, TAG_LEN};
use sframe::CipherSuite as Reference;
use sframe::frame::{EncryptedFrameView, FrameCounter, MediaFrameView};
use sframe::key::{DecryptionKey, EncryptionKey};
use std::convert::Infallible;

/// A fixed counter chosen by the test.
struct Fixed(u64);

impl FrameCounter for Fixed {
    type Error = Infallible;

    fn try_next(&mut self) -> Result<u64, Infallible> {
        Ok(self.0)
    }
}

fn pair(suite: CipherSuite) -> (CipherSuite, Reference) {
    match suite {
        CipherSuite::AesGcm128Sha256 => (suite, Reference::AesGcm128Sha256),
        CipherSuite::AesGcm256Sha512 => (suite, Reference::AesGcm256Sha512),
    }
}

fn ours(
    suite: CipherSuite,
    kid: u64,
    base: &[u8],
    counter: u64,
    metadata: &[u8],
    plaintext: &[u8],
) -> Vec<u8> {
    let key = FrameKey::derive(suite, kid, base).unwrap();
    let header_len = key.header_len(counter);
    let mut frame = vec![0u8; header_len + plaintext.len() + TAG_LEN];
    frame[header_len..header_len + plaintext.len()].copy_from_slice(plaintext);
    let length = key.encrypt_in_place(counter, metadata, &mut frame, plaintext.len()).unwrap();
    frame.truncate(length);
    frame
}

fn theirs(
    suite: Reference,
    kid: u64,
    base: &[u8],
    counter: u64,
    metadata: &[u8],
    plaintext: &[u8],
) -> Vec<u8> {
    let key = EncryptionKey::derive_from(suite, kid, base).unwrap();
    let view = MediaFrameView::with_meta_data(&mut Fixed(counter), &plaintext, &metadata);
    let mut buffer = Vec::new();
    view.encrypt_into(&key, &mut buffer).unwrap().sframe_cipher_text().to_vec()
}

fn suites() -> impl Strategy<Value = CipherSuite> {
    prop_oneof![Just(CipherSuite::AesGcm128Sha256), Just(CipherSuite::AesGcm256Sha512)]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn both_make_the_same_frame(
        suite in suites(),
        kid in any::<u64>(),
        counter in any::<u64>(),
        base in proptest::collection::vec(any::<u8>(), 1..64),
        metadata in proptest::collection::vec(any::<u8>(), 0..64),
        plaintext in proptest::collection::vec(any::<u8>(), 0..2048),
    ) {
        let (mine, reference) = pair(suite);
        prop_assert_eq!(
            ours(mine, kid, &base, counter, &metadata, &plaintext),
            theirs(reference, kid, &base, counter, &metadata, &plaintext),
        );
    }

    #[test]
    fn each_opens_what_the_other_made(
        suite in suites(),
        kid in any::<u64>(),
        counter in any::<u64>(),
        base in proptest::collection::vec(any::<u8>(), 1..64),
        metadata in proptest::collection::vec(any::<u8>(), 0..64),
        plaintext in proptest::collection::vec(any::<u8>(), 0..2048),
    ) {
        let (mine, reference) = pair(suite);

        // Sealed by the reference, opened here.
        let mut frame = theirs(reference, kid, &base, counter, &metadata, &plaintext);
        let key = FrameKey::derive(mine, kid, &base).unwrap();
        let opened = key.decrypt_in_place(&metadata, &mut frame).unwrap();
        prop_assert_eq!(&frame[opened.plaintext], plaintext.as_slice());
        prop_assert_eq!(opened.counter, counter);

        // Sealed here, opened by the reference.
        let made = ours(mine, kid, &base, counter, &metadata, &plaintext);
        let view = EncryptedFrameView::try_with_meta_data(&made, &metadata).unwrap();
        let decryption = DecryptionKey::derive_from(reference, kid, &base).unwrap();
        let mut buffer = Vec::new();
        let opened = view.decrypt_into(&decryption, &mut buffer).unwrap();
        prop_assert_eq!(opened.payload(), plaintext.as_slice());
    }
}
