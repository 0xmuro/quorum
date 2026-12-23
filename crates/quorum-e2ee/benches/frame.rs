// SPDX-License-Identifier: AGPL-3.0-only
//! Per-frame throughput by size, against the `sframe` crate. `cargo bench -p quorum-e2ee`. Compare
//! runs on one machine only.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::panic,
    reason = "a test reports failure by panicking; the workspace lints still bind the library"
)]

use divan::counter::BytesCount;
use divan::{Bencher, black_box};
use quorum_e2ee::mls::{EpochSecret, Keyring};
use quorum_e2ee::{CipherSuite, FrameKey, MAX_SEAL_OVERHEAD, MediaKind, TAG_LEN};
use sframe::CipherSuite as Reference;
use sframe::frame::{EncryptedFrameView, FrameCounter, MediaFrameView};
use sframe::key::{DecryptionKey, EncryptionKey};
use std::convert::Infallible;

fn main() {
    divan::main();
}

const SIZES: [usize; 4] = [100, 1_000, 10_000, 100_000];
const BASE: &[u8] = b"a base key both ends hold";
const METADATA: &[u8] = b"codec bytes";
const COUNTER: u64 = 1_000_000;

fn ours_encrypt(bencher: Bencher, suite: CipherSuite, size: usize) {
    let key = FrameKey::derive(suite, 42, BASE).unwrap();
    let header_len = key.header_len(COUNTER);
    bencher
        .counter(BytesCount::new(size))
        .with_inputs(|| vec![0xABu8; header_len + size + TAG_LEN])
        .bench_local_refs(|frame| {
            key.encrypt_in_place(black_box(COUNTER), METADATA, frame, size).unwrap()
        });
}

fn ours_decrypt(bencher: Bencher, suite: CipherSuite, size: usize) {
    let key = FrameKey::derive(suite, 42, BASE).unwrap();
    let header_len = key.header_len(COUNTER);
    let mut sealed = vec![0xABu8; header_len + size + TAG_LEN];
    key.encrypt_in_place(COUNTER, METADATA, &mut sealed, size).unwrap();
    bencher
        .counter(BytesCount::new(size))
        .with_inputs(|| sealed.clone())
        .bench_local_refs(|frame| key.decrypt_in_place(METADATA, frame).unwrap().counter);
}

#[divan::bench(args = SIZES)]
fn gcm128_encrypt(bencher: Bencher, size: usize) {
    ours_encrypt(bencher, CipherSuite::AesGcm128Sha256, size);
}

#[divan::bench(args = SIZES)]
fn gcm128_decrypt(bencher: Bencher, size: usize) {
    ours_decrypt(bencher, CipherSuite::AesGcm128Sha256, size);
}

#[divan::bench(args = SIZES)]
fn gcm256_encrypt(bencher: Bencher, size: usize) {
    ours_encrypt(bencher, CipherSuite::AesGcm256Sha512, size);
}

#[divan::bench(args = SIZES)]
fn gcm256_decrypt(bencher: Bencher, size: usize) {
    ours_decrypt(bencher, CipherSuite::AesGcm256Sha512, size);
}

/// Key setup: round keys and base key hash, once per key.
#[divan::bench]
fn derive_gcm128_key(bencher: Bencher) {
    bencher.bench(|| {
        FrameKey::derive(CipherSuite::AesGcm128Sha256, black_box(42), black_box(BASE)).unwrap()
    });
}

struct Fixed(u64);

impl FrameCounter for Fixed {
    type Error = Infallible;

    fn try_next(&mut self) -> Result<u64, Infallible> {
        Ok(self.0)
    }
}

#[divan::bench(args = SIZES)]
fn reference_gcm128_encrypt(bencher: Bencher, size: usize) {
    let key = EncryptionKey::derive_from(Reference::AesGcm128Sha256, 42u64, BASE).unwrap();
    let payload = vec![0xABu8; size];
    bencher.counter(BytesCount::new(size)).with_inputs(Vec::<u8>::new).bench_local_refs(|buffer| {
        let view = MediaFrameView::with_meta_data(&mut Fixed(COUNTER), &payload, &METADATA);
        view.encrypt_into(&key, buffer).unwrap().sframe_cipher_text().len()
    });
}

#[divan::bench(args = SIZES)]
fn reference_gcm128_decrypt(bencher: Bencher, size: usize) {
    let enc = EncryptionKey::derive_from(Reference::AesGcm128Sha256, 42u64, BASE).unwrap();
    let dec = DecryptionKey::derive_from(Reference::AesGcm128Sha256, 42u64, BASE).unwrap();
    let payload = vec![0xABu8; size];
    let mut sealed = Vec::new();
    let view = MediaFrameView::with_meta_data(&mut Fixed(COUNTER), &payload, &METADATA);
    let bytes = view.encrypt_into(&enc, &mut sealed).unwrap().sframe_cipher_text().to_vec();
    bencher.counter(BytesCount::new(size)).with_inputs(Vec::<u8>::new).bench_local_refs(|buffer| {
        let frame = EncryptedFrameView::try_with_meta_data(&bytes, &METADATA).unwrap();
        frame.decrypt_into(&dec, buffer).unwrap().payload().len()
    });
}

/// The same frames through the keyring of a 3000-member group, adding epoch and stream lookup.
fn ring(own_leaf: u32) -> Keyring {
    let mut ring = Keyring::new(CipherSuite::AesGcm128Sha256);
    ring.install(0, EpochSecret { number: 1, base_key: &[7; 16], own_leaf, highest_leaf: 2_999 })
        .unwrap();
    ring
}

#[divan::bench(args = SIZES)]
fn ring_decrypt(bencher: Bencher, size: usize) {
    let (mut alice, mut bob) = (ring(0), ring(2_999));
    // Fifty known streams, as in a call.
    for context in 0..50u8 {
        let mut frame = vec![0u8; 64];
        let length = alice.encrypt_in_place(context, METADATA, &mut frame, 8).unwrap();
        bob.decrypt_in_place(0, METADATA, &mut frame[..length]).unwrap();
    }
    bencher
        .counter(BytesCount::new(size))
        .with_inputs(|| {
            let at = alice.next_header_len(1).unwrap();
            let mut frame = vec![0xABu8; at + size + TAG_LEN];
            alice.encrypt_in_place(1, METADATA, &mut frame, size).unwrap();
            frame
        })
        .bench_local_values(|mut frame| {
            bob.decrypt_in_place(1, METADATA, &mut frame).unwrap().counter
        });
}

/// One audio frame, 50 a second: 80 bytes (padded) and already full size.
#[divan::bench(args = [80, 160])]
fn seal_audio(bencher: Bencher, size: usize) {
    let mut alice = ring(0);
    bencher
        .with_inputs(|| {
            let mut packet = vec![0xABu8; size + MAX_SEAL_OVERHEAD];
            packet[0] = 0xf8;
            packet
        })
        .bench_local_refs(|packet| alice.seal_media(MediaKind::Opus, packet, size).unwrap());
}
