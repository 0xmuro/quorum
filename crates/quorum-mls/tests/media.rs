// SPDX-License-Identifier: AGPL-3.0-only
//! Media keys from a real post-quantum hybrid MLS group as members join, speak and leave; the
//! `sframe` crate agrees on every derivation.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::panic,
    reason = "a test reports failure by panicking; the workspace lints still bind the library"
)]

use openmls::prelude::tls_codec::{Deserialize as _, Serialize as _};
use openmls::prelude::*;
use openmls_basic_credential::SignatureKeyPair;
use openmls_libcrux_crypto::Provider;
use openmls_traits::types::Ciphersuite;
use quorum_e2ee::mls::{KeyIdLayout, Keyring, Opened, PREVIOUS_EPOCH_GRACE_MS};
use quorum_e2ee::{CipherSuite, Error as Media, Header, TAG_LEN};
use quorum_mls::{Error, install_current_epoch};

const MLS_SUITE: Ciphersuite = Ciphersuite::MLS_128_MLKEM768X25519_AES128GCM_SHA256_Ed25519;
const META: &[u8] = b"vp8";

struct Member {
    provider: Provider,
    signer: SignatureKeyPair,
    credential: CredentialWithKey,
    group: Option<MlsGroup>,
    ring: Keyring,
}

impl Member {
    fn new(name: &str, suite: CipherSuite) -> (Self, KeyPackage) {
        let provider = Provider::default();
        let signer = SignatureKeyPair::new(MLS_SUITE.signature_algorithm()).unwrap();
        let credential = CredentialWithKey {
            credential: BasicCredential::new(name.as_bytes().to_vec()).into(),
            signature_key: signer.to_public_vec().into(),
        };
        let package =
            KeyPackage::builder().build(MLS_SUITE, &provider, &signer, credential.clone()).unwrap();
        let member = Self { provider, signer, credential, group: None, ring: Keyring::new(suite) };
        (member, package.key_package().clone())
    }

    fn group(&mut self) -> &mut MlsGroup {
        self.group.as_mut().unwrap()
    }

    fn install(&mut self, now: u64) -> Result<(), Error> {
        install_current_epoch(
            &mut self.ring,
            self.group.as_ref().unwrap(),
            self.provider.crypto(),
            now,
        )
    }

    fn join(&mut self, welcome: &MlsMessageOut) {
        let bytes = welcome.tls_serialize_detached().unwrap();
        let MlsMessageBodyIn::Welcome(welcome) =
            MlsMessageIn::tls_deserialize_exact(&bytes).unwrap().extract()
        else {
            panic!("not a welcome")
        };
        let staged =
            StagedWelcome::new_from_welcome(&self.provider, config().join_config(), welcome, None)
                .unwrap();
        self.group = Some(staged.into_group(&self.provider).unwrap());
    }

    fn process(&mut self, commit: &MlsMessageOut) {
        let bytes = commit.tls_serialize_detached().unwrap();
        let message = MlsMessageIn::tls_deserialize_exact(&bytes)
            .unwrap()
            .try_into_protocol_message()
            .unwrap();
        let processed =
            self.group.as_mut().unwrap().process_message(&self.provider, message).unwrap();
        let ProcessedMessageContent::StagedCommitMessage(staged) = processed.into_content() else {
            panic!("not a commit")
        };
        self.group.as_mut().unwrap().merge_staged_commit(&self.provider, *staged).unwrap();
    }

    fn add(&mut self, packages: &[KeyPackage]) -> (MlsMessageOut, MlsMessageOut) {
        let group = self.group.as_mut().unwrap();
        let (commit, welcome, _) =
            group.add_members(&self.provider, &self.signer, packages).unwrap();
        group.merge_pending_commit(&self.provider).unwrap();
        (commit, welcome)
    }

    fn remove(&mut self, leaf: u32) -> MlsMessageOut {
        let group = self.group.as_mut().unwrap();
        let (commit, _, _) = group
            .remove_members(&self.provider, &self.signer, &[LeafNodeIndex::new(leaf)])
            .unwrap();
        group.merge_pending_commit(&self.provider).unwrap();
        commit
    }

    fn seal(&mut self, context: u8, plaintext: &[u8]) -> Vec<u8> {
        let at = self.ring.next_header_len(context).unwrap();
        let mut frame = vec![0u8; at + plaintext.len() + TAG_LEN];
        frame[at..at + plaintext.len()].copy_from_slice(plaintext);
        let length =
            self.ring.encrypt_in_place(context, META, &mut frame, plaintext.len()).unwrap();
        frame.truncate(length);
        frame
    }

    fn open(&mut self, now: u64, frame: &[u8]) -> Result<(Opened, Vec<u8>), Media> {
        let mut buffer = frame.to_vec();
        let opened = self.ring.decrypt_in_place(now, META, &mut buffer)?;
        let plaintext = buffer[opened.plaintext.clone()].to_vec();
        Ok((opened, plaintext))
    }
}

fn config() -> MlsGroupCreateConfig {
    MlsGroupCreateConfig::builder().ciphersuite(MLS_SUITE).use_ratchet_tree_extension(true).build()
}

/// A group of `names` with media epochs installed; the first created it.
fn group_of(names: &[&str], suite: CipherSuite) -> Vec<Member> {
    let (mut founder, _) = Member::new(names[0], suite);
    founder.group = Some(
        MlsGroup::new(&founder.provider, &founder.signer, &config(), founder.credential.clone())
            .unwrap(),
    );
    let (mut others, packages): (Vec<_>, Vec<_>) =
        names[1..].iter().map(|name| Member::new(name, suite)).unzip();
    let (_, welcome) = founder.add(&packages);
    for other in &mut others {
        other.join(&welcome);
    }
    let mut members = vec![founder];
    members.append(&mut others);
    for member in &mut members {
        member.install(0).unwrap();
    }
    members
}

#[test]
fn members_of_a_real_group_hear_each_other() {
    for suite in [CipherSuite::AesGcm128Sha256, CipherSuite::AesGcm256Sha512] {
        let mut members = group_of(&["alice", "bob", "carol"], suite);
        for speaker in 0..3 {
            let said = format!("from {speaker}");
            let frame = members[speaker].seal(1, said.as_bytes());
            for listener in (0..3).filter(|&l| l != speaker) {
                let (opened, plaintext) = members[listener].open(0, &frame).unwrap();
                assert_eq!(plaintext, said.as_bytes());
                assert_eq!(opened.sender, u32::try_from(speaker).unwrap());
                assert_eq!(opened.epoch, 1);
            }
        }
    }
}

#[test]
fn a_removed_member_hears_nothing_said_afterwards_and_loses_its_keys() {
    let mut members = group_of(&["alice", "bob", "carol"], CipherSuite::AesGcm128Sha256);
    let [alice, bob, carol] = members.as_mut_slice() else { panic!() };
    let before = carol.seal(0, b"carol, before");
    // A hostile client's second keyring with the same epoch.
    let mut kept = Keyring::new(CipherSuite::AesGcm128Sha256);
    install_current_epoch(&mut kept, carol.group.as_ref().unwrap(), carol.provider.crypto(), 0)
        .unwrap();

    let commit = alice.remove(2);
    bob.process(&commit);
    carol.process(&commit);
    alice.install(1_000).unwrap();
    bob.install(1_000).unwrap();
    assert!(matches!(carol.install(1_000), Err(Error::NotAMember)));
    assert_eq!(carol.ring.current_epoch(), None);
    assert_eq!(carol.ring.next_header_len(0), Err(Media::NoEpoch));

    let after = alice.seal(0, b"after carol");
    let mut copy = after.clone();
    assert_eq!(kept.decrypt_in_place(1_001, META, &mut copy), Err(Media::UnknownKey));
    assert_eq!(bob.open(1_001, &after).unwrap().1, b"after carol");

    // Old-key frames are accepted only within the grace.
    let slipped = {
        let at = kept.next_header_len(0).unwrap();
        let mut frame = vec![0u8; at + 4 + TAG_LEN];
        let length = kept.encrypt_in_place(0, META, &mut frame, 4).unwrap();
        frame.truncate(length);
        frame
    };
    assert_eq!(bob.open(1_000 + PREVIOUS_EPOCH_GRACE_MS - 1, &before).unwrap().1, b"carol, before");
    assert_eq!(bob.open(1_000 + PREVIOUS_EPOCH_GRACE_MS, &slipped), Err(Media::UnknownKey));
}

#[test]
fn the_same_epoch_is_never_installed_twice() {
    let mut members = group_of(&["alice", "bob"], CipherSuite::AesGcm128Sha256);
    assert!(matches!(members[0].install(5), Err(Error::Media(Media::StaleEpoch))));
}

#[test]
fn a_tree_with_a_gap_and_a_refilled_leaf_works() {
    let mut members =
        group_of(&["alice", "bob", "carol", "dave", "erin"], CipherSuite::AesGcm128Sha256);
    // Removing bob (leaf 1) leaves a gap; the highest leaf stays 4.
    let commit = members[0].remove(1);
    for member in members.iter_mut().skip(2) {
        member.process(&commit);
    }
    for (index, member) in members.iter_mut().enumerate() {
        if index != 1 {
            member.install(10).unwrap();
        }
    }
    let frame = members[4].seal(0, b"erin, leaf four");
    assert_eq!(members[0].open(10, &frame).unwrap().0.sender, 4);

    // A newcomer takes the free leaf and all compute the same layout.
    let (mut frank, package) = Member::new("frank", CipherSuite::AesGcm128Sha256);
    let (commit, welcome) = members[0].add(&[package]);
    for member in members.iter_mut().skip(2) {
        member.process(&commit);
    }
    frank.join(&welcome);
    frank.install(20).unwrap();
    for (index, member) in members.iter_mut().enumerate() {
        if index != 1 {
            member.install(20).unwrap();
        }
    }
    assert_eq!(frank.group().own_leaf_index().u32(), 1);
    let frame = frank.seal(0, b"frank, leaf one");
    for listener in [0, 2, 3, 4] {
        assert_eq!(members[listener].open(20, &frame).unwrap().0.sender, 1);
    }
}

// The second implementation.

mod reference {
    use super::*;
    use sframe::CipherSuite as Reference;
    use sframe::frame::{EncryptedFrameView, FrameCounter, MediaFrameView};
    use sframe::key::{DecryptionKey, EncryptionKey};
    use sframe::mls::{MlsExporter, MlsKeyId, MlsKeyIdBitRange};
    use std::convert::Infallible;

    struct Exporter<'a>(&'a Member);

    impl MlsExporter for Exporter<'_> {
        type BaseKey = Vec<u8>;
        type Error = std::fmt::Error;

        fn export_secret(
            &self,
            label: &str,
            context: &[u8],
            length: usize,
        ) -> Result<Vec<u8>, Self::Error> {
            let group = self.0.group.as_ref().ok_or(std::fmt::Error)?;
            group
                .export_secret(self.0.provider.crypto(), label, context, length)
                .map(|secret| secret.as_slice().to_vec())
                .map_err(|_| std::fmt::Error)
        }
    }

    struct Zero;

    impl FrameCounter for Zero {
        type Error = Infallible;

        fn try_next(&mut self) -> Result<u64, Infallible> {
            Ok(0)
        }
    }

    #[test]
    fn both_derive_the_same_keys_from_the_group_and_open_each_others_frames() {
        for (ours, theirs) in [
            (CipherSuite::AesGcm128Sha256, Reference::AesGcm128Sha256),
            (CipherSuite::AesGcm256Sha512, Reference::AesGcm256Sha512),
        ] {
            let mut members = group_of(&["alice", "bob", "carol"], ours);
            let layout = KeyIdLayout::for_highest_leaf(2);
            let range = MlsKeyIdBitRange::new(4, u8::try_from(layout.index_bits()).unwrap());

            // Sealed by the reference as bob (leaf 1), opened by alice.
            let kid = MlsKeyId::try_new(3u64, 1u64, 1u64, range).unwrap();
            let key = EncryptionKey::derive_from_mls(theirs, &Exporter(&members[1]), kid).unwrap();
            let payload = b"by the reference".to_vec();
            let view = MediaFrameView::with_meta_data(&mut Zero, &payload, &META);
            let mut buffer = Vec::new();
            let made = view.encrypt_into(&key, &mut buffer).unwrap().sframe_cipher_text().to_vec();
            let (opened, read) = members[0].open(0, &made).unwrap();
            assert_eq!(
                (opened.sender, opened.context, read.as_slice()),
                (1, 3, payload.as_slice())
            );

            // Sealed by carol, opened by the reference as alice.
            let ours_frame = members[2].seal(1, b"by the ring");
            let (header, _) = Header::decode(&ours_frame).unwrap();
            let kid = MlsKeyId::try_new(1u64, 1u64, 2u64, range).unwrap();
            assert_eq!(header.kid, u64::from(kid));
            let key = DecryptionKey::derive_from_mls(theirs, &Exporter(&members[0]), kid).unwrap();
            let view = EncryptedFrameView::try_with_meta_data(&ours_frame, &META).unwrap();
            let mut out = Vec::new();
            assert_eq!(view.decrypt_into(&key, &mut out).unwrap().payload(), b"by the ring");
        }
    }
}
