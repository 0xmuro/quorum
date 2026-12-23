// SPDX-License-Identifier: AGPL-3.0-only
//! The keyring as group members use it, with a fixed base key in place of the MLS exporter;
//! `quorum-mls` tests with a real group.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::panic,
    reason = "a test reports failure by panicking; the workspace lints still bind the library"
)]

use proptest::prelude::*;
use quorum_e2ee::mls::{
    EPOCH_BITS, EpochSecret, KeyIdLayout, Keyring, MAX_PREVIOUS_EPOCHS, MAX_RECEIVERS_PER_EPOCH,
    Opened, PREVIOUS_EPOCH_GRACE_MS,
};
use quorum_e2ee::{CipherSuite, Error, FrameKey, Header, TAG_LEN};

const SUITE: CipherSuite = CipherSuite::AesGcm128Sha256;
const META: &[u8] = b"vp8";

fn base(epoch: u64) -> Vec<u8> {
    (0..SUITE.key_len())
        .map(|i| u8::try_from(epoch % 251).unwrap() ^ u8::try_from(i).unwrap())
        .collect()
}

fn member(own_leaf: u32, epochs: &[u64], highest_leaf: u32) -> Keyring {
    let mut ring = Keyring::new(SUITE);
    for &epoch in epochs {
        install(&mut ring, 0, epoch, own_leaf, highest_leaf);
    }
    ring
}

fn install(ring: &mut Keyring, now: u64, epoch: u64, own_leaf: u32, highest_leaf: u32) {
    let secret = base(epoch);
    ring.install(now, EpochSecret { number: epoch, base_key: &secret, own_leaf, highest_leaf })
        .unwrap();
}

fn seal(ring: &mut Keyring, context: u8, plaintext: &[u8]) -> Vec<u8> {
    let at = ring.next_header_len(context).unwrap();
    let mut frame = vec![0u8; at + plaintext.len() + TAG_LEN];
    frame[at..at + plaintext.len()].copy_from_slice(plaintext);
    let length = ring.encrypt_in_place(context, META, &mut frame, plaintext.len()).unwrap();
    frame.truncate(length);
    frame
}

fn open(ring: &mut Keyring, now: u64, frame: &[u8]) -> Result<(Opened, Vec<u8>), Error> {
    let mut buffer = frame.to_vec();
    let opened = ring.decrypt_in_place(now, META, &mut buffer)?;
    let plaintext = buffer[opened.plaintext.clone()].to_vec();
    Ok((opened, plaintext))
}

#[test]
fn members_hear_each_other_and_learn_who_the_key_id_names() {
    let mut alice = member(0, &[7], 2);
    let mut bob = member(1, &[7], 2);
    let mut carol = member(2, &[7], 2);
    let frame = seal(&mut alice, 1, b"hello");
    for listener in [&mut bob, &mut carol] {
        let (opened, plaintext) = open(listener, 0, &frame).unwrap();
        assert_eq!(plaintext, b"hello");
        assert_eq!((opened.sender, opened.context, opened.epoch, opened.counter), (0, 1, 7, 0));
    }
    let reply = seal(&mut carol, 0, b"hi");
    assert_eq!(open(&mut alice, 0, &reply).unwrap().0.sender, 2);
}

#[test]
fn every_stream_has_its_own_key_counter_and_replay_window() {
    let mut alice = member(0, &[1], 1);
    let mut bob = member(1, &[1], 1);
    let audio = seal(&mut alice, 0, b"a0");
    // An audio frame made before 500 video frames must still open.
    for _ in 0..500 {
        let video = seal(&mut alice, 1, b"v");
        open(&mut bob, 0, &video).unwrap();
    }
    assert_eq!(open(&mut bob, 0, &audio).unwrap().0.counter, 0);
    assert_eq!(open(&mut bob, 0, &audio), Err(Error::Replay));
    let kids: Vec<u64> = [0u8, 1]
        .iter()
        .map(|&c| Header::decode(&seal(&mut alice, c, b"x")).unwrap().0.kid)
        .collect();
    assert_ne!(kids[0], kids[1]);
    assert_eq!(bob.heard_streams(), 2);
}

#[test]
fn a_members_own_key_ids_only_encrypt() {
    let mut alice = member(0, &[3], 1);
    let frame = seal(&mut alice, 0, b"mine");
    assert_eq!(open(&mut alice, 0, &frame), Err(Error::OwnFrame));
}

#[test]
fn the_sender_moves_to_the_new_epoch_at_once_and_the_receiver_keeps_the_old_one_for_a_while() {
    let mut alice = member(0, &[1], 1);
    let mut bob = member(1, &[1], 1);
    let late = seal(&mut alice, 0, b"sent before the commit");
    let later = seal(&mut alice, 0, b"also before");
    install(&mut alice, 1_000, 2, 0, 1);
    let new = seal(&mut alice, 0, b"after the commit");
    assert_eq!(Header::decode(&new).unwrap().0.kid & ((1 << EPOCH_BITS) - 1), 2);

    // Before Bob processes the commit the new frame is unknown but stays openable.
    assert_eq!(open(&mut bob, 1_000, &new), Err(Error::UnknownKey));
    install(&mut bob, 1_100, 2, 1, 1);
    assert_eq!(open(&mut bob, 1_100, &new).unwrap().0.epoch, 2);

    let last_moment = 1_100 + PREVIOUS_EPOCH_GRACE_MS - 1;
    assert_eq!(open(&mut bob, last_moment, &late).unwrap().0.epoch, 1);
    assert_eq!(open(&mut bob, last_moment + 1, &later), Err(Error::UnknownKey));
}

#[test]
fn an_epoch_is_only_ever_followed_by_a_newer_one_so_no_counter_starts_again() {
    let mut alice = member(0, &[5], 1);
    let first = seal(&mut alice, 0, b"one");
    for stale in [5, 4, 0] {
        let secret = base(stale);
        let refused = alice.install(
            0,
            EpochSecret { number: stale, base_key: &secret, own_leaf: 0, highest_leaf: 1 },
        );
        assert_eq!(refused, Err(Error::StaleEpoch), "epoch {stale}");
    }
    let second = seal(&mut alice, 0, b"two");
    assert_eq!(Header::decode(&first).unwrap().0.counter, 0);
    assert_eq!(Header::decode(&second).unwrap().0.counter, 1);
}

#[test]
fn a_forgotten_ring_holds_no_key_and_still_refuses_old_epochs() {
    let mut alice = member(0, &[4], 1);
    let mut bob = member(1, &[4], 1);
    let frame = seal(&mut alice, 0, b"before");
    install(&mut bob, 0, 5, 1, 1);
    bob.forget();
    assert_eq!(bob.current_epoch(), None);
    assert_eq!(open(&mut bob, 0, &frame), Err(Error::UnknownKey));
    assert_eq!(bob.next_header_len(0), Err(Error::NoEpoch));
    for stale in [4, 5] {
        let secret = base(stale);
        let refused = bob.install(
            0,
            EpochSecret { number: stale, base_key: &secret, own_leaf: 1, highest_leaf: 1 },
        );
        assert_eq!(refused, Err(Error::StaleEpoch), "epoch {stale}");
    }
    bob.forget(); // twice changes nothing
    let secret = base(5);
    assert_eq!(
        bob.install(0, EpochSecret { number: 5, base_key: &secret, own_leaf: 1, highest_leaf: 1 }),
        Err(Error::StaleEpoch),
    );
    install(&mut bob, 0, 6, 1, 1);
}

#[test]
fn nothing_is_installed_from_a_secret_that_does_not_fit() {
    let mut ring = Keyring::new(SUITE);
    let mut frame = [0u8; 64];
    assert_eq!(ring.encrypt_in_place(0, META, &mut frame, 1), Err(Error::NoEpoch));
    assert_eq!(ring.next_header_len(0), Err(Error::NoEpoch));
    let short = [0u8; 15];
    assert_eq!(
        ring.install(0, EpochSecret { number: 1, base_key: &short, own_leaf: 0, highest_leaf: 1 }),
        Err(Error::KeyDerivation),
    );
    let long = [0u8; 32];
    assert_eq!(
        ring.install(0, EpochSecret { number: 1, base_key: &long, own_leaf: 0, highest_leaf: 1 }),
        Err(Error::KeyDerivation),
    );
    let right = base(1);
    assert_eq!(
        ring.install(0, EpochSecret { number: 1, base_key: &right, own_leaf: 2, highest_leaf: 1 }),
        Err(Error::KeyIdOutOfRange),
    );
    assert_eq!(ring.current_epoch(), None);
    // A longer-key suite takes a longer secret.
    let mut wide = Keyring::new(CipherSuite::AesGcm256Sha512);
    wide.install(0, EpochSecret { number: 1, base_key: &long, own_leaf: 0, highest_leaf: 0 })
        .unwrap();
}

#[test]
fn a_new_epoch_with_the_same_low_bits_removes_the_old_one_at_once() {
    let mut alice = member(0, &[1], 1);
    let mut bob = member(1, &[1], 1);
    let old = seal(&mut alice, 0, b"epoch one");
    install(&mut bob, 10, 17, 1, 1); // 17 % 16 == 1
    assert_eq!(open(&mut bob, 11, &old), Err(Error::AuthenticationFailed));
    assert_eq!(bob.current_epoch(), Some(17));
    // The RFC requires the old key to be removed, not shadowed.
    assert!(format!("{bob:?}").contains("previous: []"), "{bob:?}");

    // Only the epoch with the same low bits is removed.
    let mut carol = member(1, &[1, 2], 1);
    install(&mut carol, 10, 18, 1, 1); // 18 % 16 == 2
    assert!(format!("{carol:?}").contains("previous: [1]"), "{carol:?}");
}

#[test]
fn only_so_many_replaced_epochs_are_kept() {
    let mut alice = member(0, &[1], 1);
    let from_one = seal(&mut alice, 0, b"one");
    install(&mut alice, 0, 2, 0, 1);
    let from_two = seal(&mut alice, 0, b"two");
    let mut bob = member(1, &[1], 1);
    let last = u64::try_from(MAX_PREVIOUS_EPOCHS).unwrap() + 2; // 1 is pushed out, 2 is the oldest kept
    for epoch in 2..=last {
        install(&mut bob, 1, epoch, 1, 1);
    }
    assert_eq!(open(&mut bob, 2, &from_one), Err(Error::UnknownKey));
    assert_eq!(open(&mut bob, 2, &from_two).unwrap().1, b"two");
}

#[test]
fn a_sender_beyond_the_tree_is_unknown() {
    // Epoch 2 has leaves 0 and 1 after a removal; the layout still spans two bits.
    let mut bob = member(1, &[2], 2);
    let layout = KeyIdLayout::for_highest_leaf(2);
    let secret = base(2);
    let key = FrameKey::derive(SUITE, layout.key_id(0, 3, 2).unwrap(), &secret).unwrap();
    let mut frame = [0u8; 64];
    let length = key.encrypt_in_place(0, META, &mut frame, 4).unwrap();
    assert_eq!(open(&mut bob, 0, &frame[..length]), Err(Error::UnknownKey));
}

#[test]
fn forged_key_ids_leave_nothing_behind() {
    let mut alice = member(0, &[1], 3);
    let mut bob = member(1, &[1], 3);
    let genuine = seal(&mut alice, 0, b"real");
    for context in 0..200u64 {
        let layout = KeyIdLayout::for_highest_leaf(3);
        let kid = layout.key_id(context, 2, 1).unwrap();
        // A group key id with a body made with another key.
        let wrong = FrameKey::derive(SUITE, kid, b"not the epoch secret").unwrap();
        let mut frame = [0u8; 64];
        let length = wrong.encrypt_in_place(0, META, &mut frame, 4).unwrap();
        assert_eq!(open(&mut bob, 0, &frame[..length]), Err(Error::AuthenticationFailed));
    }
    assert_eq!(bob.heard_streams(), 0);
    open(&mut bob, 0, &genuine).unwrap();
    assert_eq!(bob.heard_streams(), 1);
}

#[test]
fn an_epoch_remembers_a_bounded_number_of_streams_and_evicts_none() {
    let secret = base(1);
    let layout = KeyIdLayout::for_highest_leaf(1);
    let mut bob = member(1, &[1], 1);
    let frame_of = |context: u64, counter: u64| {
        let key = FrameKey::derive(SUITE, layout.key_id(context, 0, 1).unwrap(), &secret).unwrap();
        let mut frame = [0u8; 64];
        let length = key.encrypt_in_place(counter, META, &mut frame, 4).unwrap();
        frame[..length].to_vec()
    };
    let limit = u64::try_from(MAX_RECEIVERS_PER_EPOCH).unwrap();
    for context in 0..limit {
        open(&mut bob, 0, &frame_of(context, 0)).unwrap();
    }
    assert_eq!(open(&mut bob, 0, &frame_of(limit, 0)), Err(Error::TooManySenders));
    // The first stream keeps its replay window.
    assert_eq!(open(&mut bob, 0, &frame_of(0, 0)), Err(Error::Replay));
    open(&mut bob, 0, &frame_of(0, 1)).unwrap();
}

#[test]
fn the_debug_output_shows_no_secret() {
    let secret = base(9);
    let wrapped = EpochSecret { number: 9, base_key: &secret, own_leaf: 0, highest_leaf: 1 };
    let mut ring = Keyring::new(SUITE);
    ring.install(0, wrapped).unwrap();
    ring.install(1, EpochSecret { number: 10, base_key: &base(10), own_leaf: 0, highest_leaf: 1 })
        .unwrap();
    let ring_shown = format!("{ring:?}");
    assert!(
        ring_shown.contains("current: Some(10)") && ring_shown.contains("previous: [9]"),
        "{ring_shown}"
    );
    let secret_shown = format!("{wrapped:?}");
    assert!(
        secret_shown.starts_with("EpochSecret") && secret_shown.contains("number: 9"),
        "{secret_shown}"
    );
    for shown in [ring_shown, secret_shown] {
        assert!(!shown.contains("base_key") && !shown.contains(&format!("{secret:?}")), "{shown}");
    }
}

// The second implementation.

mod reference {
    use super::*;
    use sframe::CipherSuite as Reference;
    use sframe::frame::{EncryptedFrameView, FrameCounter, MediaFrameView};
    use sframe::key::{DecryptionKey, EncryptionKey};
    use sframe::mls::{MlsKeyId, MlsKeyIdBitRange};
    use std::convert::Infallible;

    struct Fixed(u64);

    impl FrameCounter for Fixed {
        type Error = Infallible;

        fn try_next(&mut self) -> Result<u64, Infallible> {
            Ok(self.0)
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn both_lay_out_the_key_id_the_same_way(
            highest in 0u32..100_000, sender_seed in any::<u32>(), context_seed in any::<u64>(), epoch in any::<u64>(),
        ) {
            let layout = KeyIdLayout::for_highest_leaf(highest);
            let sender = sender_seed % (highest + 1);
            // The reference allows E + S up to 63 bits; keep the context within the rest.
            let context = context_seed >> (layout.index_bits() + EPOCH_BITS);
            let range = MlsKeyIdBitRange::new(u8::try_from(EPOCH_BITS).unwrap(), u8::try_from(layout.index_bits()).unwrap());
            let theirs = MlsKeyId::try_new(context, epoch, u64::from(sender), range).unwrap();
            prop_assert_eq!(layout.key_id(context, sender, epoch).unwrap(), u64::from(theirs));
        }

        #[test]
        fn each_opens_the_others_frames_through_the_ring(
            highest in 1u32..5_000, epoch in 1u64..1_000, context in 0u8..4,
            plaintext in proptest::collection::vec(any::<u8>(), 0..600),
        ) {
            let sender = highest; // the last leaf speaks, leaf 0 listens
            let layout = KeyIdLayout::for_highest_leaf(highest);
            let kid = layout.key_id(u64::from(context), sender, epoch).unwrap();
            let secret = base(epoch);

            // Sealed by the reference, opened by this keyring.
            let key = EncryptionKey::derive_from(Reference::AesGcm128Sha256, kid, &secret).unwrap();
            let view = MediaFrameView::with_meta_data(&mut Fixed(0), &plaintext, &META);
            let mut buffer = Vec::new();
            let made = view.encrypt_into(&key, &mut buffer).unwrap().sframe_cipher_text().to_vec();
            let mut listener = member(0, &[epoch], highest);
            let (opened, read) = open(&mut listener, 0, &made).unwrap();
            prop_assert_eq!((opened.sender, opened.context, read), (sender, u64::from(context), plaintext.clone()));

            // Sealed by this keyring, opened by the reference.
            let mut speaker = member(sender, &[epoch], highest);
            let ours = seal(&mut speaker, context, &plaintext);
            let decryption = DecryptionKey::derive_from(Reference::AesGcm128Sha256, kid, &secret).unwrap();
            let view = EncryptedFrameView::try_with_meta_data(&ours, &META).unwrap();
            let mut out = Vec::new();
            prop_assert_eq!(view.decrypt_into(&decryption, &mut out).unwrap().payload(), plaintext.as_slice());
        }
    }
}

// Properties.

#[derive(Clone, Debug)]
enum Step {
    Commit,
    Send(u8),
    Deliver(usize),
    Wait(u64),
}

fn steps() -> impl Strategy<Value = Vec<Step>> {
    prop::collection::vec(
        prop_oneof![
            2 => Just(Step::Commit),
            5 => (0u8..3).prop_map(Step::Send),
            5 => (0usize..64).prop_map(Step::Deliver),
            2 => (0u64..1_500).prop_map(Step::Wait),
        ],
        1..120,
    )
}

proptest! {
    /// Bob processes each commit at once; frames arrive in any order and repeatedly. A frame opens
    /// exactly when its epoch is held and it was not opened before.
    #[test]
    fn a_frame_opens_exactly_while_its_epoch_is_held_and_only_once(plan in steps()) {
        let mut now = 0u64;
        let mut alice = member(0, &[1], 1);
        let mut bob = member(1, &[1], 1);
        let mut epoch = 1u64;
        // (epoch, replacement time) of each epoch Bob had.
        let mut replaced: Vec<(u64, u64)> = Vec::new();
        let mut sent: Vec<(u64, Vec<u8>, bool)> = Vec::new();
        for step in plan {
            match step {
                Step::Commit => {
                    replaced.push((epoch, now));
                    epoch += 1;
                    install(&mut alice, now, epoch, 0, 1);
                    install(&mut bob, now, epoch, 1, 1);
                }
                Step::Send(context) => sent.push((epoch, seal(&mut alice, context, b"x"), false)),
                Step::Wait(ms) => now += ms,
                Step::Deliver(which) => {
                    if sent.is_empty() {
                        continue;
                    }
                    let index = which % sent.len();
                    let (of, frame, opened_before) = sent[index].clone();
                    let recent: Vec<u64> = replaced.iter().rev().take(MAX_PREVIOUS_EPOCHS)
                        .filter(|(_, at)| at + PREVIOUS_EPOCH_GRACE_MS > now)
                        .map(|(e, _)| *e).collect();
                    let held = of == epoch || recent.contains(&of);
                    let outcome = open(&mut bob, now, &frame);
                    if held && !opened_before {
                        // Delivery may fall behind the replay window.
                        prop_assert!(matches!(outcome, Ok(_) | Err(Error::TooOld)), "{:?}", outcome);
                        sent[index].2 = outcome.is_ok();
                    } else if held {
                        prop_assert!(matches!(outcome, Err(Error::Replay | Error::TooOld)), "{:?}", outcome);
                    } else {
                        prop_assert!(outcome.is_err());
                    }
                }
            }
        }
    }
}
