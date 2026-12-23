// SPDX-License-Identifier: AGPL-3.0-only
//! The frame path and key derivation allocate nothing, shown with a counting allocator; the last
//! test shows that it counts.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::panic,
    reason = "a test reports failure by panicking; the workspace lints still bind the library"
)]

use quorum_e2ee::{CipherSuite, FrameKey, Header, MAX_HEADER_LEN, Receiver, Sender, TAG_LEN};
use quorum_test_alloc::{CountingAllocator, count};
use std::hint::black_box;

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

const SUITES: [CipherSuite; 2] = [CipherSuite::AesGcm128Sha256, CipherSuite::AesGcm256Sha512];
const BASE: &[u8] = b"a base key both ends hold";

#[test]
fn deriving_a_key_does_not_allocate() {
    for suite in SUITES {
        let (key, allocations) =
            count(|| FrameKey::derive(black_box(suite), black_box(77), black_box(BASE)));
        assert!(key.is_ok());
        assert_eq!(allocations, 0, "{suite:?}");
    }
}

#[test]
fn encrypting_and_decrypting_a_frame_do_not_allocate() {
    for suite in SUITES {
        let key = FrameKey::derive(suite, 77, BASE).unwrap();
        let metadata = [1u8, 2, 3, 4];
        for size in [0usize, 1, 100, 1_000, 50_000] {
            let header_len = key.header_len(1_000_000);
            let mut frame = vec![0u8; header_len + size + TAG_LEN];
            frame[header_len..header_len + size].fill(0xAB);

            let (length, allocations) = count(|| {
                key.encrypt_in_place(black_box(1_000_000), black_box(&metadata), &mut frame, size)
            });
            assert_eq!(length.unwrap(), frame.len());
            assert_eq!(allocations, 0, "encrypt {suite:?} {size}");

            let (opened, allocations) =
                count(|| key.decrypt_in_place(black_box(&metadata), &mut frame));
            assert_eq!(opened.unwrap().plaintext.len(), size);
            assert_eq!(allocations, 0, "decrypt {suite:?} {size}");
        }
    }
}

#[test]
fn the_sender_and_the_receiver_do_not_allocate_either() {
    let mut sender =
        Sender::new(FrameKey::derive(CipherSuite::AesGcm128Sha256, 5, BASE).unwrap(), 0);
    let mut receiver =
        Receiver::new(FrameKey::derive(CipherSuite::AesGcm128Sha256, 5, BASE).unwrap());
    let mut frame = vec![0u8; MAX_HEADER_LEN + 200 + TAG_LEN];
    for _ in 0..50 {
        let header_len = sender.next_header_len();
        let ((), allocations) = count(|| {
            let length = sender.encrypt_in_place(b"m", &mut frame, 100).unwrap();
            assert_eq!(length, header_len + 100 + TAG_LEN);
        });
        assert_eq!(allocations, 0);
        let (opened, allocations) =
            count(|| receiver.decrypt_in_place(b"m", &mut frame[..header_len + 100 + TAG_LEN]));
        assert!(opened.is_ok());
        assert_eq!(allocations, 0);
    }
}

#[test]
fn refusing_a_frame_does_not_allocate() {
    let key = FrameKey::derive(CipherSuite::AesGcm128Sha256, 5, BASE).unwrap();
    let mut garbage = vec![0x5Au8; 64];
    let (result, allocations) = count(|| key.decrypt_in_place(b"", &mut garbage));
    assert!(result.is_err());
    assert_eq!(allocations, 0);
}

#[test]
fn the_header_does_not_allocate() {
    let mut out = [0u8; MAX_HEADER_LEN];
    let (encoded, allocations) =
        count(|| Header::new(black_box(u64::MAX), black_box(300)).encode(&mut out));
    assert!(encoded.is_ok());
    assert_eq!(allocations, 0);
    let (decoded, allocations) = count(|| Header::decode(black_box(&out)));
    assert!(decoded.is_ok());
    assert_eq!(allocations, 0);
}

#[test]
fn the_counter_sees_an_allocation_when_there_is_one() {
    let (boxed, allocations) = count(|| black_box(Box::new([0u8; 32])));
    assert_eq!(boxed.len(), 32);
    assert!(allocations >= 1);
}

#[test]
fn the_key_ring_allocates_nothing_once_the_streams_are_known() {
    use quorum_e2ee::mls::{EpochSecret, Keyring};
    for suite in SUITES {
        let secret = vec![7u8; suite.key_len()];
        let ring = |own_leaf| {
            let mut ring = Keyring::new(suite);
            ring.install(
                0,
                EpochSecret { number: 1, base_key: &secret, own_leaf, highest_leaf: 2_999 },
            )
            .unwrap();
            ring
        };
        let (mut alice, mut bob) = (ring(0), ring(2_999));
        let mut frame = [0u8; 2_048];
        let send = |alice: &mut Keyring, frame: &mut [u8]| {
            let at = alice.next_header_len(1).unwrap();
            frame[at..at + 1_000].fill(0xCD);
            alice.encrypt_in_place(1, &[1, 2, 3], frame, 1_000).unwrap()
        };
        // The first frame of a stream creates sender and receiver.
        let length = send(&mut alice, &mut frame);
        bob.decrypt_in_place(1, &[1, 2, 3], &mut frame[..length]).unwrap();
        for round in 0..300u64 {
            let (length, made) = count(|| send(&mut alice, &mut frame));
            assert_eq!(made, 0, "encrypt {suite:?} round {round}");
            let (opened, made) =
                count(|| bob.decrypt_in_place(2 + round, &[1, 2, 3], &mut frame[..length]));
            assert!(opened.is_ok());
            assert_eq!(made, 0, "decrypt {suite:?} round {round}");
        }
        // A replaced epoch within grace costs nothing either.
        let length = send(&mut alice, &mut frame);
        bob.install(
            1_000,
            EpochSecret { number: 2, base_key: &secret, own_leaf: 2_999, highest_leaf: 2_999 },
        )
        .unwrap();
        let (opened, made) =
            count(|| bob.decrypt_in_place(1_001, &[1, 2, 3], &mut frame[..length]));
        assert_eq!(opened.map(|o| o.epoch), Ok(1));
        assert_eq!(made, 0, "decrypt from the replaced epoch {suite:?}");
    }
}

#[test]
fn sealing_and_opening_media_frames_do_not_allocate_after_the_first() {
    use quorum_e2ee::mls::{EpochSecret, Keyring};
    use quorum_e2ee::{MAX_SEAL_OVERHEAD, MediaKind};

    let secret =
        |own_leaf| EpochSecret { number: 1, base_key: &[7; 16], own_leaf, highest_leaf: 1 };
    let mut alice = Keyring::new(CipherSuite::AesGcm128Sha256);
    let mut bob = Keyring::new(CipherSuite::AesGcm128Sha256);
    alice.install(0, secret(0)).unwrap();
    bob.install(0, secret(1)).unwrap();
    for kind in [MediaKind::Opus, MediaKind::Vp8] {
        // Short of an audio size multiple, so it is padded.
        let padded =
            if kind == MediaKind::Opus { 4_990_usize.next_multiple_of(160) } else { 4_990 };
        let mut buffer = vec![0x51u8; 4_990 + MAX_SEAL_OVERHEAD];
        let mut turn = |alice: &mut Keyring, bob: &mut Keyring| {
            // A VP8 inter frame or a one-frame Opus packet.
            buffer[0] = if kind == MediaKind::Opus { 0x50 } else { 0x51 };
            let sealed = alice.seal_media(kind, &mut buffer, 4_990).unwrap();
            assert_eq!(bob.open_media(0, kind, &mut buffer[..sealed]), Ok(padded));
        };
        turn(&mut alice, &mut bob); // the first frame of a stream makes its key
        let ((), allocations) = count(|| {
            for _ in 0..10 {
                turn(&mut alice, &mut bob);
            }
        });
        assert_eq!(allocations, 0, "{kind:?}");
    }
}
