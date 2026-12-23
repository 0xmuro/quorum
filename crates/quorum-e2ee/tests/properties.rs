// SPDX-License-Identifier: AGPL-3.0-only
//! For any key, counter, metadata and plaintext, a frame opens exactly once to its plaintext and
//! nothing else opens.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::panic,
    reason = "a test reports failure by panicking; the workspace lints still bind the library"
)]

use proptest::prelude::*;
use quorum_e2ee::{CipherSuite, Error, FrameKey, MAX_METADATA_LEN, Receiver, Sender, TAG_LEN};

const BASE: &[u8] = b"a base key both ends hold";

fn suites() -> impl Strategy<Value = CipherSuite> {
    prop_oneof![Just(CipherSuite::AesGcm128Sha256), Just(CipherSuite::AesGcm256Sha512)]
}

fn seal(key: &FrameKey, counter: u64, metadata: &[u8], plaintext: &[u8]) -> Vec<u8> {
    let header_len = key.header_len(counter);
    let mut frame = vec![0u8; header_len + plaintext.len() + TAG_LEN];
    frame[header_len..header_len + plaintext.len()].copy_from_slice(plaintext);
    let length = key.encrypt_in_place(counter, metadata, &mut frame, plaintext.len()).unwrap();
    frame.truncate(length);
    frame
}

proptest! {
    #[test]
    fn a_frame_opens_to_what_was_put_in(
        suite in suites(),
        kid in any::<u64>(),
        counter in any::<u64>(),
        metadata in proptest::collection::vec(any::<u8>(), 0..=MAX_METADATA_LEN),
        plaintext in proptest::collection::vec(any::<u8>(), 0..4096),
    ) {
        let key = FrameKey::derive(suite, kid, BASE).unwrap();
        let mut frame = seal(&key, counter, &metadata, &plaintext);
        prop_assert_eq!(frame.len(), key.header_len(counter) + plaintext.len() + TAG_LEN);
        let opened = key.decrypt_in_place(&metadata, &mut frame).unwrap();
        prop_assert_eq!(opened.counter, counter);
        prop_assert_eq!(&frame[opened.plaintext], plaintext.as_slice());
    }

    #[test]
    fn any_changed_byte_makes_the_frame_unopenable(
        suite in suites(),
        counter in any::<u64>(),
        plaintext in proptest::collection::vec(any::<u8>(), 0..300),
        position in any::<prop::sample::Index>(),
        flip in 1u8..=255,
    ) {
        let key = FrameKey::derive(suite, 7, BASE).unwrap();
        let mut frame = seal(&key, counter, b"meta", &plaintext);
        let at = position.index(frame.len());
        frame[at] ^= flip;
        prop_assert!(key.decrypt_in_place(b"meta", &mut frame).is_err());
    }

    #[test]
    fn a_wrong_key_or_wrong_metadata_never_opens(
        suite in suites(),
        counter in any::<u64>(),
        plaintext in proptest::collection::vec(any::<u8>(), 0..300),
        other_base in proptest::collection::vec(any::<u8>(), 1..40),
    ) {
        prop_assume!(other_base != BASE);
        let key = FrameKey::derive(suite, 7, BASE).unwrap();
        let mut frame = seal(&key, counter, b"meta", &plaintext);
        let stranger = FrameKey::derive(suite, 7, &other_base).unwrap();
        prop_assert_eq!(stranger.decrypt_in_place(b"meta", &mut frame.clone()), Err(Error::AuthenticationFailed));
        prop_assert_eq!(key.decrypt_in_place(b"other", &mut frame), Err(Error::AuthenticationFailed));
    }

    #[test]
    fn no_input_makes_decryption_panic(
        suite in suites(),
        bytes in proptest::collection::vec(any::<u8>(), 0..200),
    ) {
        let key = FrameKey::derive(suite, 1, BASE).unwrap();
        let mut frame = bytes;
        // Random bytes are refused without panic.
        prop_assert!(key.decrypt_in_place(b"", &mut frame).is_err());
    }
}

#[test]
fn a_frame_for_another_key_id_is_named_as_such() {
    let sender = FrameKey::derive(CipherSuite::AesGcm128Sha256, 1, BASE).unwrap();
    let receiver = FrameKey::derive(CipherSuite::AesGcm128Sha256, 2, BASE).unwrap();
    let mut frame = seal(&sender, 5, b"", b"hello");
    assert_eq!(receiver.decrypt_in_place(b"", &mut frame), Err(Error::WrongKeyId));
}

#[test]
fn short_frames_and_small_buffers_are_refused_not_trusted() {
    let key = FrameKey::derive(CipherSuite::AesGcm128Sha256, 3, BASE).unwrap();
    for length in 0..(1 + TAG_LEN) {
        assert!(key.decrypt_in_place(b"", &mut vec![0u8; length]).is_err(), "length {length}");
    }
    let mut small = vec![0u8; key.header_len(1) + 4 + TAG_LEN - 1];
    assert_eq!(key.encrypt_in_place(1, b"", &mut small, 4), Err(Error::BufferTooSmall));
    assert_eq!(key.encrypt_in_place(1, b"", &mut small, usize::MAX), Err(Error::BufferTooSmall));
}

#[test]
fn metadata_over_the_limit_is_refused_and_exactly_the_limit_is_accepted() {
    let key = FrameKey::derive(CipherSuite::AesGcm128Sha256, 3, BASE).unwrap();
    let mut frame = vec![0u8; 64];
    assert_eq!(
        key.encrypt_in_place(1, &vec![0u8; MAX_METADATA_LEN + 1], &mut frame, 0),
        Err(Error::MetadataTooLong)
    );
    assert!(key.encrypt_in_place(1, &vec![0u8; MAX_METADATA_LEN], &mut frame, 0).is_ok());
    assert_eq!(
        key.decrypt_in_place(&vec![0u8; MAX_METADATA_LEN + 1], &mut frame),
        Err(Error::MetadataTooLong)
    );
}

#[test]
fn a_sender_counts_and_never_reuses_a_counter() {
    let key = FrameKey::derive(CipherSuite::AesGcm128Sha256, 9, BASE).unwrap();
    let verifier = FrameKey::derive(CipherSuite::AesGcm128Sha256, 9, BASE).unwrap();
    let mut sender = Sender::new(key, 10);
    let mut seen = Vec::new();
    for _ in 0..5 {
        let header_len = sender.next_header_len();
        let mut frame = vec![0u8; header_len + 1 + TAG_LEN];
        frame[header_len] = 42;
        sender.encrypt_in_place(b"", &mut frame, 1).unwrap();
        seen.push(verifier.decrypt_in_place(b"", &mut frame).unwrap().counter);
    }
    assert_eq!(seen, [10, 11, 12, 13, 14]);
}

#[test]
fn a_sender_that_ran_out_of_counters_stops_and_a_failed_frame_does_not_use_one() {
    let key = FrameKey::derive(CipherSuite::AesGcm128Sha256, 9, BASE).unwrap();
    let mut sender = Sender::new(key, u64::MAX - 1);
    let mut frame = vec![0u8; 64];
    // A too small buffer is refused and keeps the counter.
    assert_eq!(sender.encrypt_in_place(b"", &mut frame[..3], 0), Err(Error::BufferTooSmall));
    assert!(sender.encrypt_in_place(b"", &mut frame, 0).is_ok());
    assert_eq!(sender.encrypt_in_place(b"", &mut frame, 0), Err(Error::CounterExhausted));
}

#[test]
fn a_receiver_refuses_a_replayed_frame_and_a_forged_one_does_not_move_the_window() {
    let sending = FrameKey::derive(CipherSuite::AesGcm256Sha512, 4, BASE).unwrap();
    let mut receiver =
        Receiver::new(FrameKey::derive(CipherSuite::AesGcm256Sha512, 4, BASE).unwrap());

    let mut frame = seal(&sending, 100, b"", b"fresh");
    assert!(receiver.decrypt_in_place(b"", &mut frame.clone()).is_ok());
    assert_eq!(receiver.decrypt_in_place(b"", &mut frame), Err(Error::Replay));

    // A forged high counter must not age out genuine frames.
    let mut forged = seal(&sending, 1_000_000, b"", b"forged");
    let last = forged.len() - 1;
    forged[last] ^= 1;
    assert_eq!(receiver.decrypt_in_place(b"", &mut forged), Err(Error::AuthenticationFailed));
    assert!(receiver.decrypt_in_place(b"", &mut seal(&sending, 101, b"", b"next")).is_ok());
}

#[test]
fn a_key_names_its_id_and_suite_and_its_debug_output_never_shows_key_material() {
    let key = FrameKey::derive(CipherSuite::AesGcm256Sha512, 424_242, BASE).unwrap();
    assert_eq!(key.kid(), 424_242);
    assert_eq!(key.suite(), CipherSuite::AesGcm256Sha512);
    let shown = format!("{key:?}");
    assert!(
        shown.contains("FrameKey") && shown.contains("424242") && shown.contains("AesGcm256Sha512"),
        "{shown}"
    );
    // No byte of the base key or anything derived from it.
    assert!(
        !shown.contains("a base key") && !shown.contains("salt") && !shown.contains("cipher"),
        "{shown}"
    );
    let sender = format!(
        "{:?}",
        Sender::new(FrameKey::derive(CipherSuite::AesGcm128Sha256, 1, BASE).unwrap(), 0)
    );
    let receiver = format!(
        "{:?}",
        Receiver::new(FrameKey::derive(CipherSuite::AesGcm128Sha256, 1, BASE).unwrap())
    );
    for shown in [sender, receiver] {
        assert!(!shown.contains("a base key") && !shown.contains("salt"), "{shown}");
    }
}

#[test]
fn metadata_of_exactly_the_limit_opens_too() {
    let key = FrameKey::derive(CipherSuite::AesGcm128Sha256, 3, BASE).unwrap();
    let metadata = vec![0x5Au8; MAX_METADATA_LEN];
    let mut frame = seal(&key, 9, &metadata, b"payload");
    let opened = key.decrypt_in_place(&metadata, &mut frame).unwrap();
    assert_eq!(&frame[opened.plaintext], b"payload");
}
