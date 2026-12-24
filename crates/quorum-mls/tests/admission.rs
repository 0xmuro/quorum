// SPDX-License-Identifier: AGPL-3.0-only
//! Admission rules on real MLS groups with the post-quantum hybrid suite, against a server that
//! controls the network.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::panic,
    reason = "a test reports failure by panicking; the workspace lints still bind the library"
)]

use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use openmls::prelude::tls_codec::{Deserialize as _, Serialize as _};
use openmls::prelude::*;
use openmls::schedule::{ExternalPsk, PreSharedKeyId, Psk};
use openmls_basic_credential::SignatureKeyPair;
use openmls_libcrux_crypto::Provider;
use openmls_traits::OpenMlsProvider;
use quorum_e2ee::mls::Keyring;
use quorum_e2ee::{CipherSuite, MAX_SEAL_OVERHEAD, MediaKind};
use quorum_invite::{Invitation, RANDOM_LEN};
use quorum_mls::admission::{
    self, Applied, CHALLENGE_LEN, CHALLENGE_LIFETIME_MS, Challenges, Error, MAX_OPEN_CHALLENGES,
    SUITE, Said,
};
use quorum_mls::delivery::{self, DeliveryKey};
use quorum_mls::{Member, install_current_epoch};
use quorum_proto::limits::{
    MAX_COMMIT_BYTES, MAX_JOIN_REQUEST_BYTES, MAX_SIGNAL_BYTES, MAX_WELCOME_BYTES,
};

/// A commit by `who` that did only what the fields say.
fn by(who: &Party) -> Applied {
    let by = who.group.as_ref().unwrap().own_leaf_index();
    Applied { by, added: false, renewed: false, excluded: false, removed_us: false }
}

/// A credential type no room member has; the group refuses a commit with it.
#[test]
fn a_package_with_another_kind_of_credential_is_not_taken() {
    let link = invitation(1);
    let mut alice = Party::new("alice");
    alice.create(&link);
    let bob = Party::new("bob");
    let kind = CredentialType::Other(0xf123);
    let credential = CredentialWithKey {
        credential: Credential::new(kind, b"bob".to_vec()),
        signature_key: bob.signer.to_public_vec().into(),
    };
    let capabilities = Capabilities::builder()
        .ciphersuites(vec![SUITE])
        .credentials(vec![CredentialType::Basic, kind])
        .build();
    let package = KeyPackage::builder()
        .leaf_node_capabilities(capabilities)
        .build(SUITE, &bob.provider, &bob.signer, credential)
        .unwrap();
    let challenge = alice.ask();
    let request = admission::seal_request(
        &bob.provider,
        &bob.signer,
        &link,
        &challenge,
        package.key_package(),
    )
    .unwrap();
    assert_eq!(alice.open(&link, &request).unwrap_err(), Error::BadKeyPackage);
}

/// Invitation of room `room`.
fn invitation(room: u8) -> Invitation {
    let mut random = [0; RANDOM_LEN];
    random[..16].fill(room);
    random[16..].fill(room.wrapping_add(100));
    Invitation::new(&random)
}

/// The same room with another invitation secret.
fn other_secret(of: &Invitation, byte: u8) -> Invitation {
    of.replaced([byte; 32].into())
}

struct Party {
    provider: Provider,
    signer: SignatureKeyPair,
    credential: CredentialWithKey,
    group: Option<MlsGroup>,
    challenges: Challenges,
}

impl Party {
    fn new(name: &str) -> Self {
        let provider = Provider::new().unwrap();
        let signer = SignatureKeyPair::new(SUITE.signature_algorithm()).unwrap();
        let credential = CredentialWithKey {
            credential: BasicCredential::new(name.as_bytes().to_vec()).into(),
            signature_key: signer.to_public_vec().into(),
        };
        Self { provider, signer, credential, group: None, challenges: Challenges::new() }
    }

    fn package(&self) -> KeyPackage {
        admission::key_package(&self.provider, &self.signer, self.credential.clone(), false)
            .unwrap()
            .key_package()
            .clone()
    }

    /// A request by this party answering `challenge`.
    fn answer(&self, invitation: &Invitation, challenge: &[u8; CHALLENGE_LEN]) -> Vec<u8> {
        let package = self.package();
        admission::seal_request(&self.provider, &self.signer, invitation, challenge, &package)
            .unwrap()
    }

    /// A challenge from this member.
    fn ask(&mut self) -> [u8; CHALLENGE_LEN] {
        self.challenges.give(&self.provider, 0).unwrap()
    }

    fn open_at(
        &mut self,
        now: u64,
        invitation: &Invitation,
        request: &[u8],
    ) -> Result<KeyPackage, Error> {
        admission::open_request(&self.provider, invitation, &mut self.challenges, now, request)
    }

    fn open(&mut self, invitation: &Invitation, request: &[u8]) -> Result<KeyPackage, Error> {
        self.open_at(0, invitation, request)
    }

    fn create(&mut self, invitation: &Invitation) {
        let group =
            admission::create(&self.provider, &self.signer, self.credential.clone(), invitation)
                .unwrap();
        self.group = Some(group);
    }

    fn group(&mut self) -> &mut MlsGroup {
        self.group.as_mut().unwrap()
    }

    /// Challenges `who`, takes the answer, commits the addition and merges it, as after server
    /// acceptance.
    fn admit(&mut self, invitation: &Invitation, who: &Party) -> Result<(Vec<u8>, Vec<u8>), Error> {
        let challenge = self.ask();
        self.admit_answer(invitation, &who.answer(invitation, &challenge))
    }

    fn admit_answer(
        &mut self,
        invitation: &Invitation,
        request: &[u8],
    ) -> Result<(Vec<u8>, Vec<u8>), Error> {
        let package = self.open(invitation, request)?;
        let group = self.group.as_mut().unwrap();
        let addition = admission::add(&self.provider, &self.signer, group, invitation, package)?;
        group.merge_pending_commit(&self.provider).unwrap();
        Ok((addition.commit, addition.welcome))
    }

    fn join(&mut self, invitation: &Invitation, welcome: &[u8]) -> Result<(), Error> {
        self.group = Some(admission::join(&self.provider, invitation, welcome)?);
        Ok(())
    }

    /// A commit as the delivery service passes it on.
    fn receive(&mut self, invitation: &Invitation, message: &[u8]) -> Result<Applied, Error> {
        let group = self.group.as_mut().unwrap();
        admission::receive_commit(&self.provider, group, invitation, message)
    }

    /// A message from a member.
    fn hear(&mut self, message: &[u8]) -> Result<Said, Error> {
        admission::hear(&self.provider, self.group.as_mut().unwrap(), message)
    }

    fn say(&mut self, bytes: &[u8]) -> Vec<u8> {
        let group = self.group.as_mut().unwrap();
        admission::say(&self.provider, &self.signer, group, bytes).unwrap()
    }

    fn leaf(&mut self) -> LeafNodeIndex {
        self.group().own_leaf_index()
    }

    fn epoch(&mut self) -> u64 {
        self.group().epoch().as_u64()
    }

    /// Removes the member at `leaf` and returns the commit.
    fn remove(&mut self, leaf: LeafNodeIndex) -> Vec<u8> {
        let group = self.group.as_mut().unwrap();
        let change = admission::exclude(&self.provider, &self.signer, group, leaf).unwrap();
        group.merge_pending_commit(&self.provider).unwrap();
        change.commit
    }
}

fn ring(party: &Party) -> Keyring {
    let mut ring = Keyring::new(CipherSuite::AesGcm128Sha256);
    install_current_epoch(&mut ring, party.group.as_ref().unwrap(), party.provider.crypto(), 0)
        .unwrap();
    ring
}

/// Whether `listener` opens a frame `speaker` seals now.
fn hears(listener: &Party, speaker: &Party) -> bool {
    let mut frame = vec![0u8; 6 + MAX_SEAL_OVERHEAD];
    frame[..6].copy_from_slice(b"secret");
    let length = ring(speaker).seal_media(MediaKind::Vp8, &mut frame, 6).unwrap();
    ring(listener).open_media(0, MediaKind::Vp8, &mut frame[..length]) == Ok(6)
}

/// A room with its creator, alice.
fn room(invitation: &Invitation) -> Party {
    let mut alice = Party::new("alice");
    alice.create(invitation);
    alice
}

/// Alice and bob in a room.
fn two(invitation: &Invitation) -> (Party, Party) {
    let mut alice = room(invitation);
    let mut bob = Party::new("bob");
    let (_, welcome) = alice.admit(invitation, &bob).unwrap();
    bob.join(invitation, &welcome).unwrap();
    (alice, bob)
}

#[test]
fn members_who_hold_the_invitation_get_in_and_hear_each_other() {
    let link = invitation(1);
    let (mut alice, mut bob) = two(&link);
    assert!(hears(&alice, &bob) && hears(&bob, &alice));

    // A third joins and the others follow the commit.
    let mut carol = Party::new("carol");
    let (commit, welcome) = alice.admit(&link, &carol).unwrap();
    assert_eq!(bob.receive(&link, &commit), Ok(Applied { added: true, ..by(&alice) }));
    carol.join(&link, &welcome).unwrap();
    assert!(hears(&carol, &bob) && hears(&bob, &carol) && hears(&alice, &carol));
    assert_eq!(alice.group().group_id().as_slice(), link.room().as_bytes());
}

#[test]
fn a_request_without_the_invitation_is_not_even_added() {
    let link = invitation(1);
    let mut alice = room(&link);
    let server = Party::new("bob");
    let challenge = alice.ask();
    let mut open = |request: &[u8]| alice.open(&link, request).map(|_| ());
    // Another invitation of the room, that of another room, and none.
    let foreign = server.answer(&other_secret(&link, 9), &challenge);
    assert_eq!(open(&foreign), Err(Error::NotInvited));
    assert_eq!(open(&server.answer(&invitation(2), &challenge)), Err(Error::NotInvited));
    let mut bare = server.package().tls_serialize_detached().unwrap();
    assert_eq!(open(&bare), Err(Error::Malformed), "not even whole blocks");
    bare.resize(3 * 1024, 0);
    assert_eq!(open(&bare), Err(Error::NotInvited));
    assert_eq!(open(&[]), Err(Error::Malformed));
    assert_eq!(open(&[0; 1023]), Err(Error::Malformed));
    assert_eq!(open(&[0; 1024]), Err(Error::NotInvited));

    // A genuine request with any part changed.
    let genuine = Party::new("bob").answer(&link, &challenge);
    for at in [0, 11, 12, genuine.len() / 2, genuine.len() - 1] {
        let mut changed = genuine.clone();
        changed[at] ^= 1;
        assert_eq!(open(&changed), Err(Error::NotInvited), "byte {at}");
    }
    assert_eq!(open(&genuine[..genuine.len() - 1]), Err(Error::Malformed));
    assert_eq!(open(&vec![0; MAX_JOIN_REQUEST_BYTES + 1]), Err(Error::TooLarge));
    // None of that spent the challenge.
    assert_eq!(open(&genuine), Ok(()));
}

#[test]
fn a_request_carried_once_admits_nobody_again() {
    let link = invitation(1);
    let (mut alice, mut bob) = two(&link);
    let mut carol = Party::new("carol");
    let challenge = alice.ask();
    let request = carol.answer(&link, &challenge);
    let (commit, welcome) = alice.admit_answer(&link, &request).unwrap();
    bob.receive(&link, &commit).unwrap();
    carol.join(&link, &welcome).unwrap();
    let removal = alice.remove(carol.group().own_leaf_index());
    bob.receive(&link, &removal).unwrap();
    // The server replays the request after the room kept its invitation: it opens but is stale.
    assert_eq!(alice.open(&link, &request).map(|_| ()), Err(Error::Stale));
    let _ = bob.ask();
    assert_eq!(bob.open(&link, &request).map(|_| ()), Err(Error::Stale), "made for alice");
    assert_eq!(alice.group().members().count(), 2);
}

#[test]
fn a_challenge_dies_and_only_so_many_stay_open() {
    let link = invitation(1);
    let mut alice = room(&link);
    let bob = Party::new("bob");
    let challenge = alice.ask();
    let request = bob.answer(&link, &challenge);
    let late = alice.open_at(CHALLENGE_LIFETIME_MS, &link, &request).map(|_| ());
    assert_eq!(late, Err(Error::Stale));
    let challenge = alice.ask();
    let request = bob.answer(&link, &challenge);
    assert!(alice.open_at(CHALLENGE_LIFETIME_MS - 1, &link, &request).is_ok());

    let first = alice.ask();
    let second = alice.ask();
    for _ in 2..=MAX_OPEN_CHALLENGES {
        let _ = alice.ask();
    }
    let dropped = alice.open(&link, &bob.answer(&link, &first)).map(|_| ());
    assert_eq!(dropped, Err(Error::Stale), "the oldest made room");
    assert!(alice.open(&link, &bob.answer(&link, &second)).is_ok());
}

#[test]
fn a_request_does_not_show_who_asks_nor_how_long_the_name_is() {
    let link = invitation(1);
    let name = "a-name-the-server-must-not-see";
    let who = Party::new(name);
    let challenge = [3; CHALLENGE_LEN];
    let request = who.answer(&link, &challenge);
    let package = who.package().tls_serialize_detached().unwrap();
    let holds = |hay: &[u8], needle: &[u8]| hay.windows(needle.len()).any(|w| w == needle);
    assert!(holds(&package, name.as_bytes()), "the key package carries the name");
    assert!(!holds(&request, name.as_bytes()));
    assert!(!holds(&request, &challenge));
    // Two requests with the same name look unrelated.
    assert_ne!(request[..40], who.answer(&link, &challenge)[..40]);
    for length in [1, 40, 300] {
        let other = Party::new(&"n".repeat(length)).answer(&link, &challenge);
        assert_eq!(other.len(), request.len(), "name of {length}");
    }
}

#[test]
fn what_the_server_orders_and_keeps_has_sizes_that_say_little_of_a_name() {
    let sizes = |name: usize| {
        let link = invitation(1);
        let (mut alice, _) = two(&link);
        let (commit, welcome) = alice.admit(&link, &Party::new(&"n".repeat(name))).unwrap();
        assert_eq!(welcome.len() % 4096, 0);
        (commit.len(), welcome.len())
    };
    assert_eq!(sizes(1), sizes(60));
}

#[test]
fn a_request_may_be_exactly_the_limit_and_not_a_byte_more() {
    let link = invitation(1);
    let mut alice = room(&link);
    // A key package grows byte for byte with the name.
    let named = |length: usize| Party::new(&"x".repeat(length));
    let around = 1_000;
    let rest = named(around).package().tls_serialize_detached().unwrap().len() - around;
    // Nonce, challenge, proof of possession and tag surround the key package.
    let fits = MAX_JOIN_REQUEST_BYTES - 12 - 16 - 64 - 16 - rest;
    let challenge = alice.ask();
    let request = named(fits).answer(&link, &challenge);
    assert_eq!(request.len(), MAX_JOIN_REQUEST_BYTES);
    assert!(alice.open(&link, &request).is_ok());
    let who = named(fits + 1);
    let refused =
        admission::seal_request(&who.provider, &who.signer, &link, &challenge, &who.package());
    assert_eq!(refused.map(|_| ()), Err(Error::TooLarge));
}

#[test]
fn what_the_server_orders_and_carries_does_not_name_who_comes() {
    let link = invitation(1);
    let (mut alice, _) = two(&link);
    let name = "a-name-the-server-must-not-see";
    let who = Party::new(name);
    let (commit, welcome) = alice.admit(&link, &who).unwrap();
    for message in [&commit, &welcome] {
        assert!(!message.windows(name.len()).any(|w| w == name.as_bytes()));
    }
    let read = MlsMessageIn::tls_deserialize_exact(&commit).unwrap().extract();
    assert!(matches!(read, MlsMessageBodyIn::PrivateMessage(_)), "the commit is encrypted");
}

#[test]
fn what_opens_but_is_no_usable_key_package_is_refused_and_spends_nothing() {
    let link = invitation(1);
    let mut alice = room(&link);
    let challenge = alice.ask();
    let who = Party::new("bob");
    let build = |suite: Ciphersuite, lifetime: Lifetime| {
        KeyPackage::builder()
            .key_package_lifetime(lifetime)
            .build(suite, &who.provider, &who.signer, who.credential.clone())
            .unwrap()
            .key_package()
            .clone()
    };
    // Correctly sealed by a link holder: a classical suite, an expired package, a lifetime above
    // the limit.
    let classical = Ciphersuite::MLS_128_DHKEMX25519_AES128GCM_SHA256_Ed25519;
    for package in [
        build(classical, Lifetime::default()),
        build(SUITE, Lifetime::init(1, 2)),
        build(SUITE, Lifetime::new(400 * 24 * 60 * 60)),
    ] {
        let request =
            admission::seal_request(&who.provider, &who.signer, &link, &challenge, &package)
                .unwrap();
        assert_eq!(alice.open(&link, &request).map(|_| ()), Err(Error::BadKeyPackage));
    }
    assert!(alice.open(&link, &who.answer(&link, &challenge)).is_ok());
}

/// Adds `package` in a commit that mixes in `psk`, or nothing, as a non-conforming client would.
fn add_by_hand(
    party: &mut Party,
    package: KeyPackage,
    psk: Option<(&[u8], &[u8])>,
) -> (Vec<u8>, Vec<u8>) {
    let id = psk.map(|(name, value)| {
        let id = PreSharedKeyId::new(
            SUITE,
            party.provider.rand(),
            Psk::External(ExternalPsk::new(name.to_vec())),
        )
        .unwrap();
        id.store(&party.provider, value).unwrap();
        id
    });
    let group = party.group.as_mut().unwrap();
    let bundle = group
        .commit_builder()
        .propose_adds(Some(package))
        .propose_psks(id)
        .unwrap()
        .load_psks(party.provider.storage())
        .unwrap()
        .build(party.provider.rand(), party.provider.crypto(), &party.signer, |_| true)
        .unwrap()
        .stage_commit(&party.provider)
        .unwrap();
    let welcome = bundle.to_welcome_msg().unwrap().tls_serialize_detached().unwrap();
    let commit = bundle.into_commit().tls_serialize_detached().unwrap();
    group.merge_pending_commit(&party.provider).unwrap();
    (commit, welcome)
}

#[test]
fn a_room_the_server_made_up_is_refused_by_the_joiner() {
    let link = invitation(1);
    // Without any pre-shared key.
    let mut server = room(&link);
    let mut bob = Party::new("bob");
    let (_, welcome) = add_by_hand(&mut server, bob.package(), None);
    assert_eq!(bob.join(&link, &welcome), Err(Error::NotBound));
    // With a guessed invitation: the name cannot be derived without the secret.
    let guessed = other_secret(&link, 9);
    let mut server = room(&guessed);
    let mut bob = Party::new("bob");
    let (_, welcome) = server.admit(&guessed, &bob).unwrap();
    assert_eq!(bob.join(&link, &welcome), Err(Error::CannotOpen));
    // Another room of the same server, given to a joiner of this one.
    let elsewhere = invitation(2);
    let mut other = room(&elsewhere);
    let mut bob = Party::new("bob");
    let (_, welcome) = other.admit(&elsewhere, &bob).unwrap();
    assert_eq!(bob.join(&link, &welcome), Err(Error::CannotOpen));
    assert!(bob.group.is_none());
}

#[test]
fn a_group_under_another_id_is_not_the_room_even_with_the_invitation() {
    let link = invitation(1);
    // A link holder creates a group that is not the room's.
    let mut holder = Party::new("mallory");
    let group = MlsGroup::new_with_group_id(
        &holder.provider,
        &holder.signer,
        &admission::create_config(),
        GroupId::from_slice(b"somewhere else.."),
        holder.credential.clone(),
    )
    .unwrap();
    holder.group = Some(group);
    let mut bob = Party::new("bob");
    let challenge = holder.ask();
    let package = holder.open(&link, &bob.answer(&link, &challenge)).unwrap();
    let addition = admission::add(
        &holder.provider,
        &holder.signer,
        holder.group.as_mut().unwrap(),
        &link,
        package,
    )
    .unwrap();
    assert_eq!(bob.join(&link, &addition.welcome), Err(Error::OtherRoom));
}

#[test]
fn what_is_not_a_welcome_or_is_too_large_is_refused() {
    let link = invitation(1);
    let (mut alice, _) = two(&link);
    let carol = Party::new("carol");
    let (commit, genuine) = alice.admit(&link, &carol).unwrap();
    let mut dave = Party::new("dave");
    let mut padded_with_something = genuine;
    *padded_with_something.last_mut().unwrap() = 1;
    assert_eq!(dave.join(&link, &padded_with_something), Err(Error::Malformed));
    assert_eq!(dave.join(&link, &commit), Err(Error::Malformed));
    assert_eq!(dave.join(&link, b"junk"), Err(Error::Malformed));
    assert_eq!(dave.join(&link, &vec![0; MAX_WELCOME_BYTES + 1]), Err(Error::TooLarge));
    assert_eq!(dave.join(&link, &vec![0; MAX_WELCOME_BYTES]), Err(Error::Malformed));
    assert_eq!(alice.receive(&link, &vec![0; MAX_COMMIT_BYTES]), Err(Error::Malformed));
    assert_eq!(alice.receive(&link, b"junk"), Err(Error::Malformed));
    assert_eq!(alice.receive(&link, &vec![0; MAX_COMMIT_BYTES + 1]), Err(Error::TooLarge));
}

#[test]
fn members_refuse_a_commit_that_adds_without_the_invitation_and_stay_where_they_are() {
    let link = invitation(1);
    for psk in [None, Some((&b"some other name"[..], &[7u8; 32][..]))] {
        let (mut alice, mut bob) = two(&link);
        let before = bob.epoch();
        let carol = Party::new("carol");
        let (commit, _) = add_by_hand(&mut alice, carol.package(), psk);
        // Bob knows the other key too, so only the rule can refuse.
        if let Some((name, value)) = psk {
            PreSharedKeyId::new(
                SUITE,
                bob.provider.rand(),
                Psk::External(ExternalPsk::new(name.to_vec())),
            )
            .unwrap()
            .store(&bob.provider, value)
            .unwrap();
        }
        assert_eq!(bob.receive(&link, &commit), Err(Error::AddWithoutInvitation), "{psk:?}");
        assert_eq!(bob.epoch(), before);
        assert_eq!(bob.group().members().count(), 2);
    }
}

#[test]
fn nothing_from_outside_the_group_is_taken() {
    let link = invitation(1);
    let (mut alice, _) = two(&link);
    let before = alice.epoch();
    let mallory = Party::new("mallory");
    // An add proposal from a non-member.
    let proposal = JoinProposal::new::<<Provider as OpenMlsProvider>::StorageProvider>(
        mallory.package(),
        alice.group().group_id().clone(),
        alice.group().epoch(),
        &mallory.signer,
    )
    .unwrap()
    .tls_serialize_detached()
    .unwrap();
    // Not a commit, so refused before the group opens it.
    assert_eq!(alice.receive(&link, &proposal), Err(Error::NotAccepted));
    assert_eq!(alice.group().pending_proposals().count(), 0);

    // An external commit made from a group description that should never have been handed out.
    let group = alice.group.as_ref().unwrap();
    let info = group
        .export_group_info(alice.provider.crypto(), &alice.signer, true)
        .unwrap()
        .tls_serialize_detached()
        .unwrap();
    let MlsMessageBodyIn::GroupInfo(info) =
        MlsMessageIn::tls_deserialize_exact(&info).unwrap().extract()
    else {
        panic!("not a group info")
    };
    let (_, bundle) = MlsGroup::external_commit_builder()
        .build_group(&mallory.provider, info, mallory.credential.clone())
        .unwrap()
        .leaf_node_parameters(
            LeafNodeParameters::builder()
                .with_capabilities(
                    Capabilities::builder()
                        .ciphersuites(vec![SUITE])
                        .credentials(vec![CredentialType::Basic])
                        .extensions(vec![ExtensionType::Unknown(0xf0a1)])
                        .build(),
                )
                .build(),
        )
        .load_psks(mallory.provider.storage())
        .unwrap()
        .build(mallory.provider.rand(), mallory.provider.crypto(), &mallory.signer, |_| true)
        .unwrap()
        .finalize(&mallory.provider)
        .unwrap();
    let commit = bundle.into_commit().tls_serialize_detached().unwrap();
    assert_eq!(alice.receive(&link, &commit), Err(Error::FromOutside));
    assert_eq!(alice.epoch(), before);
    assert_eq!(alice.group().members().count(), 2);
}

#[test]
fn a_proposal_of_a_member_on_its_own_is_not_taken() {
    let link = invitation(1);
    let (mut alice, mut bob) = two(&link);
    let provider = &bob.provider;
    let (proposal, _) = bob
        .group
        .as_mut()
        .unwrap()
        .propose_self_update(provider, &bob.signer, LeafNodeParameters::default())
        .unwrap();
    let bytes = proposal.tls_serialize_detached().unwrap();
    assert_eq!(alice.receive(&link, &bytes), Err(Error::NotAccepted));
    assert_eq!(alice.group().pending_proposals().count(), 0);
}

#[test]
fn what_members_say_arrives_once_and_names_who_said_it() {
    let link = invitation(1);
    let (mut alice, mut bob) = two(&link);
    let said = alice.say(b"hello");
    let longer = alice.say(&[7; 600]);
    assert_eq!(said.len(), longer.len(), "padded: the length says little of what is inside");
    assert!(alice.say(&[7; 1500]).len() > said.len());
    let heard = Said { from: alice.leaf(), bytes: b"hello".to_vec() };
    assert_eq!(bob.hear(&said), Ok(heard));
    assert_eq!(bob.hear(&said), Err(Error::Rejected), "not twice");
    // Too long to carry, so refused before it is made.
    let group = alice.group.as_mut().unwrap();
    let long = vec![0; MAX_SIGNAL_BYTES];
    let got = admission::say(&alice.provider, &alice.signer, group, &long);
    assert_eq!(got.map(|_| ()), Err(Error::TooLarge));
    assert_eq!(bob.hear(&vec![0; MAX_SIGNAL_BYTES + 1]).map(|_| ()), Err(Error::TooLarge));
    assert_eq!(bob.hear(&vec![0; MAX_SIGNAL_BYTES]).map(|_| ()), Err(Error::Malformed));
}

/// Only the delivery service moves the group and only members speak in it. Either sent the other
/// way is refused unopened and still works the right way afterwards.
#[test]
fn a_commit_is_not_taken_from_a_member_nor_a_word_from_the_service() {
    let link = invitation(1);
    let (mut alice, mut bob) = two(&link);
    let said = alice.say(b"hello");
    let carol = Party::new("carol");
    let challenge = alice.ask();
    let package = alice.open(&link, &carol.answer(&link, &challenge)).unwrap();
    let group = alice.group.as_mut().unwrap();
    let commit =
        admission::add(&alice.provider, &alice.signer, group, &link, package).unwrap().commit;

    assert_eq!(bob.receive(&link, &said), Err(Error::NotAccepted));
    assert_eq!(bob.hear(&commit), Err(Error::NotAccepted));
    assert!(bob.hear(&said).is_ok());
    assert_eq!(bob.receive(&link, &commit), Ok(Applied { added: true, ..by(&alice) }));
}

#[test]
fn putting_somebody_out_is_told_apart_from_clearing_away_who_dropped_out() {
    let link = invitation(1);
    let (mut alice, mut bob) = two(&link);

    // Bob reloads and returns as a new member; alice removes the old one.
    let mut again = Party::new("bob");
    let challenge = alice.ask();
    let package = alice.open(&link, &again.answer(&link, &challenge)).unwrap();
    let old = bob.leaf();
    let group = alice.group.as_mut().unwrap();
    let addition =
        admission::add_replacing(&alice.provider, &alice.signer, group, &link, package, &[old])
            .unwrap();
    group.merge_pending_commit(&alice.provider).unwrap();
    assert_eq!(
        bob.receive(&link, &addition.commit),
        Ok(Applied { added: true, renewed: true, removed_us: true, ..by(&alice) })
    );
    again.join(&link, &addition.welcome).unwrap();
    assert_eq!(again.group().members().count(), 2, "no ghost is left");
    assert!(hears(&alice, &again) && hears(&again, &alice));

    // Alice removes bob for good.
    let who = again.leaf();
    let group = alice.group.as_mut().unwrap();
    let service = DeliveryKey::current(alice.provider.crypto(), group).unwrap();
    let change = admission::exclude(&alice.provider, &alice.signer, group, who).unwrap();
    let signed = delivery::commit_message(
        link.room(),
        change.delivery.from_epoch,
        &change.delivery.next_key,
        &change.commit,
    );
    assert!(signed_by(service.public(), &signed, &change.delivery.signature));
    group.merge_pending_commit(&alice.provider).unwrap();
    assert_eq!(
        again.receive(&link, &change.commit),
        Ok(Applied { renewed: true, excluded: true, removed_us: true, ..by(&alice) })
    );
    let mut ring = Keyring::new(CipherSuite::AesGcm128Sha256);
    let out = again.group.as_ref().unwrap();
    let got = install_current_epoch(&mut ring, out, again.provider.crypto(), 0);
    assert!(matches!(got, Err(quorum_mls::Error::NotAMember)), "{got:?}");

    // Nobody can remove itself or an absent leaf.
    let mine = alice.leaf();
    let group = alice.group.as_mut().unwrap();
    let got = admission::exclude(&alice.provider, &alice.signer, group, mine).map(|_| ());
    assert_eq!(got, Err(Error::NotAccepted));
    let got = admission::exclude(&alice.provider, &alice.signer, group, who).map(|_| ());
    assert_eq!(got, Err(Error::Rejected));
    let package = Party::new("carol").package();
    let got =
        admission::add_replacing(&alice.provider, &alice.signer, group, &link, package, &[mine]);
    assert_eq!(got.map(|_| ()), Err(Error::NotAccepted));
}

#[test]
fn a_new_key_moves_the_group_on_and_excludes_nobody() {
    let link = invitation(1);
    let (mut alice, mut bob) = two(&link);
    let before = alice.epoch();
    let group = alice.group.as_mut().unwrap();
    let change = admission::refresh(&alice.provider, &alice.signer, group).unwrap();
    assert_eq!(group.epoch().as_u64(), before, "pending until accepted");
    group.merge_pending_commit(&alice.provider).unwrap();
    assert_eq!(bob.receive(&link, &change.commit), Ok(Applied { renewed: true, ..by(&alice) }));
    assert_eq!((alice.epoch(), bob.epoch()), (before + 1, before + 1));
    assert!(hears(&alice, &bob) && hears(&bob, &alice));
}

impl Party {
    /// A copy of everything this member holds in memory, as a thief of the page would have.
    fn thief(&self) -> Party {
        let provider = Provider::new().unwrap();
        let values = self.provider.storage().values.read().unwrap().clone();
        *provider.storage().values.write().unwrap() = values;
        let id = self.group.as_ref().unwrap().group_id().clone();
        let group = MlsGroup::load(provider.storage(), &id).unwrap().unwrap();
        let signer = SignatureKeyPair::new(SUITE.signature_algorithm()).unwrap();
        Party {
            provider,
            signer,
            credential: self.credential.clone(),
            group: Some(group),
            challenges: Challenges::new(),
        }
    }

    /// The epoch secret as this member has it.
    fn authenticator(&self) -> Vec<u8> {
        self.group.as_ref().unwrap().epoch_authenticator().as_slice().to_vec()
    }
}

/// RFC 9420 §16.6: a member's new key protects only that member. A member with a leaked leaf key
/// stays exposed through commits by *others* until it commits, so every member must renew its own
/// key.
#[test]
fn a_leaked_leaf_key_follows_the_others_commits_until_its_owner_renews_it() {
    let link = invitation(1);
    let (mut alice, mut bob) = two(&link);
    let mut thief = bob.thief();

    for _ in 0..3 {
        let group = alice.group.as_mut().unwrap();
        let change = admission::refresh(&alice.provider, &alice.signer, group).unwrap();
        group.merge_pending_commit(&alice.provider).unwrap();
        bob.receive(&link, &change.commit).unwrap();
        thief.receive(&link, &change.commit).unwrap();
        assert_eq!(thief.authenticator(), alice.authenticator(), "the thief still reads the group");
    }

    // Bob renews his key. The thief has only the old state and cannot follow.
    let group = bob.group.as_mut().unwrap();
    let change = admission::refresh(&bob.provider, &bob.signer, group).unwrap();
    group.merge_pending_commit(&bob.provider).unwrap();
    alice.receive(&link, &change.commit).unwrap();
    assert!(thief.receive(&link, &change.commit).is_err(), "not a commit it can open");

    // Alice's next commit keeps the thief out.
    let group = alice.group.as_mut().unwrap();
    let change = admission::refresh(&alice.provider, &alice.signer, group).unwrap();
    group.merge_pending_commit(&alice.provider).unwrap();
    bob.receive(&link, &change.commit).unwrap();
    assert!(thief.receive(&link, &change.commit).is_err());
    assert_ne!(thief.authenticator(), alice.authenticator());
    assert_eq!(bob.authenticator(), alice.authenticator());
}

/// The client's own key signs everything, with no test signer.
#[test]
fn a_room_runs_on_the_clients_own_signing_keys() {
    let link = invitation(1);
    let (ours, theirs) = (Provider::new().unwrap(), Provider::new().unwrap());
    let (alice, bob) = (Member::new(&ours).unwrap(), Member::new(&theirs).unwrap());
    let mut first = admission::create(&ours, &alice, alice.credential(), &link).unwrap();
    let mut challenges = Challenges::new();
    let challenge = challenges.give(&ours, 0).unwrap();
    let package = admission::key_package(&theirs, &bob, bob.credential(), false).unwrap();
    let request =
        admission::seal_request(&theirs, &bob, &link, &challenge, package.key_package()).unwrap();
    let package = admission::open_request(&ours, &link, &mut challenges, 0, &request).unwrap();
    let addition = admission::add(&ours, &alice, &mut first, &link, package).unwrap();
    first.merge_pending_commit(&ours).unwrap();
    let mut second = admission::join(&theirs, &link, &addition.welcome).unwrap();
    let said = admission::say(&theirs, &bob, &mut second, b"in").unwrap();
    assert_eq!(admission::hear(&ours, &mut first, &said).unwrap().bytes, b"in");
    let change = admission::refresh(&theirs, &bob, &mut second).unwrap();
    admission::receive_commit(&ours, &mut first, &link, &change.commit).unwrap();
}

#[test]
fn putting_somebody_out_makes_the_room_ask_for_approval_from_then_on() {
    let link = invitation(1);
    let (mut alice, mut bob) = two(&link);
    let mut carol = Party::new("carol");
    let (commit, welcome) = alice.admit(&link, &carol).unwrap();
    bob.receive(&link, &commit).unwrap();
    carol.join(&link, &welcome).unwrap();
    assert_eq!(admission::asks_approval(alice.group()), Ok(false));

    let leaf = carol.group().own_leaf_index();
    let removal = alice.remove(leaf);
    let excluded = Applied { renewed: true, excluded: true, ..by(&alice) };
    assert_eq!(bob.receive(&link, &removal), Ok(excluded));
    assert_eq!(carol.receive(&link, &removal), Ok(Applied { removed_us: true, ..excluded }));
    for party in [&mut alice, &mut bob] {
        assert_eq!(admission::asks_approval(party.group()), Ok(true));
    }
    // The room and link remain; a later member learns that approval is required.
    let mut erin = Party::new("erin");
    let (commit, welcome) = alice.admit(&link, &erin).unwrap();
    bob.receive(&link, &commit).unwrap();
    erin.join(&link, &welcome).unwrap();
    assert_eq!(admission::asks_approval(erin.group()), Ok(true));
    assert!(hears(&alice, &erin) && hears(&erin, &bob));
    // The removed member has no keys of later epochs.
    assert!(!carol.group().is_active());
}

/// A removal must keep approval on, and nothing may turn it off.
#[test]
fn a_removal_without_approval_or_a_change_of_settings_is_refused() {
    let link = invitation(1);
    let (mut alice, mut bob) = two(&link);
    let carol = Party::new("carol");
    let (commit, _) = alice.admit(&link, &carol).unwrap();
    bob.receive(&link, &commit).unwrap();
    let leaf = alice
        .group()
        .members()
        .find(|m| m.signature_key == carol.signer.to_public_vec())
        .unwrap()
        .index;
    let group = alice.group.as_mut().unwrap();
    let (bare, _, _) = group.remove_members(&alice.provider, &alice.signer, &[leaf]).unwrap();
    group.clear_pending_commit(alice.provider.storage()).unwrap();
    let bare = bare.tls_serialize_detached().unwrap();
    assert_eq!(bob.receive(&link, &bare), Err(Error::NotAccepted));

    // Settings change without a removal.
    let settings = Extensions::from_vec(vec![
        Extension::RequiredCapabilities(RequiredCapabilitiesExtension::new(
            &[ExtensionType::Unknown(0xf0a1)],
            &[],
            &[],
        )),
        Extension::Unknown(0xf0a1, UnknownExtension(vec![1, 1])),
    ])
    .unwrap();
    let group = alice.group.as_mut().unwrap();
    let (change, _, _) =
        group.update_group_context_extensions(&alice.provider, settings, &alice.signer).unwrap();
    group.clear_pending_commit(alice.provider.storage()).unwrap();
    let change = change.tls_serialize_detached().unwrap();
    assert_eq!(bob.receive(&link, &change), Err(Error::NotAccepted));

    // A removal carries no other settings: approval off or unknown flags.
    for flags in [0, 3] {
        let settings = Extensions::from_vec(vec![
            Extension::RequiredCapabilities(RequiredCapabilitiesExtension::new(
                &[ExtensionType::Unknown(0xf0a1)],
                &[],
                &[],
            )),
            Extension::Unknown(0xf0a1, UnknownExtension(vec![1, flags])),
        ])
        .unwrap();
        let group = alice.group.as_mut().unwrap();
        let bundle = group
            .commit_builder()
            .propose_removals(Some(leaf))
            .propose_group_context_extensions(settings)
            .unwrap()
            .load_psks(alice.provider.storage())
            .unwrap()
            .build(alice.provider.rand(), alice.provider.crypto(), &alice.signer, |_| true)
            .unwrap()
            .stage_commit(&alice.provider)
            .unwrap();
        let commit = bundle.into_commit().tls_serialize_detached().unwrap();
        group.clear_pending_commit(alice.provider.storage()).unwrap();
        assert_eq!(bob.receive(&link, &commit), Err(Error::NotAccepted), "{flags}");
    }
}

/// Unknown settings of a newer version must not be read as weaker ones.
#[test]
fn a_room_with_settings_this_version_does_not_know_is_not_joined() {
    let link = invitation(1);
    let mut alice = room(&link);
    let settings = Extensions::from_vec(vec![
        Extension::RequiredCapabilities(RequiredCapabilitiesExtension::new(
            &[ExtensionType::Unknown(0xf0a1)],
            &[],
            &[],
        )),
        Extension::Unknown(0xf0a1, UnknownExtension(vec![1, 3])),
    ])
    .unwrap();
    let group = alice.group.as_mut().unwrap();
    group.update_group_context_extensions(&alice.provider, settings, &alice.signer).unwrap();
    group.merge_pending_commit(&alice.provider).unwrap();
    assert_eq!(admission::asks_approval(group), Err(Error::NotAccepted));
    let mut bob = Party::new("bob");
    let (_, welcome) = alice.admit(&link, &bob).unwrap();
    assert_eq!(bob.join(&link, &welcome), Err(Error::NotAccepted));
}

#[test]
fn one_who_still_has_a_leaf_is_coming_back_and_one_put_out_is_not() {
    let link = invitation(1);
    let (mut alice, _bob) = two(&link);
    let carol = Party::new("carol");
    alice.admit(&link, &carol).unwrap();
    // Carol's tab reloads: same key, new package.
    let back = carol.package();
    let leaf = admission::returning(alice.group(), &back).unwrap();
    assert_eq!(admission::name_of(&back), "carol");
    assert_eq!(admission::returning(alice.group(), &Party::new("carol").package()), None);
    let challenge = alice.ask();
    let package = alice.open(&link, &carol.answer(&link, &challenge)).unwrap();
    let group = alice.group.as_mut().unwrap();
    admission::add_replacing(&alice.provider, &alice.signer, group, &link, package, &[leaf])
        .unwrap();
    group.merge_pending_commit(&alice.provider).unwrap();
    let now = admission::returning(alice.group(), &carol.package()).unwrap();
    alice.remove(now);
    assert_eq!(admission::returning(alice.group(), &carol.package()), None);
}

/// Invitation holders see key packages; only the key owner can use one to ask.
#[test]
fn a_request_in_anothers_name_is_refused_and_spends_nothing() {
    let link = invitation(1);
    let mut alice = room(&link);
    let (bob, mallory) = (Party::new("bob"), Party::new("mallory"));
    let challenge = alice.ask();
    let forged = admission::seal_request(
        &mallory.provider,
        &mallory.signer,
        &link,
        &challenge,
        &bob.package(),
    )
    .unwrap();
    assert_eq!(alice.open(&link, &forged).map(|_| ()), Err(Error::BadKeyPackage));
    assert!(alice.open(&link, &bob.answer(&link, &challenge)).is_ok());
}

#[test]
fn a_commit_that_the_server_did_not_accept_leaves_nothing_behind() {
    let link = invitation(1);
    let (mut alice, mut bob) = two(&link);
    let before = alice.epoch();
    let carol = Party::new("carol");
    let challenge = alice.ask();
    let package = alice.open(&link, &carol.answer(&link, &challenge)).unwrap();
    let group = alice.group.as_mut().unwrap();
    admission::add(&alice.provider, &alice.signer, group, &link, package).unwrap();
    assert_eq!(group.epoch().as_u64(), before, "pending until accepted");
    group.clear_pending_commit(alice.provider.storage()).unwrap();
    // Bob's commit won, and alice follows it.
    let dave = Party::new("dave");
    let (commit, _) = bob.admit(&link, &dave).unwrap();
    assert_eq!(alice.receive(&link, &commit), Ok(Applied { added: true, ..by(&bob) }));
    assert_eq!(alice.epoch(), bob.epoch());
}

/// Checks `signature` over `message` against `key` with another implementation.
fn signed_by(key: &[u8; 32], message: &[u8], signature: &[u8; 64]) -> bool {
    VerifyingKey::from_bytes(key)
        .unwrap()
        .verify(message, &Signature::from_bytes(signature))
        .is_ok()
}

#[test]
fn every_commit_is_signed_for_the_service_with_the_key_of_the_epoch_it_leaves() {
    let link = invitation(1);
    let (mut alice, mut bob) = two(&link);
    let room = link.room();
    let key = |party: &Party| {
        DeliveryKey::current(party.provider.crypto(), party.group.as_ref().unwrap())
    };
    let before = key(&alice).unwrap();
    assert_eq!(before.public(), key(&bob).unwrap().public(), "every member derives it");

    let mut carol = Party::new("carol");
    let challenge = alice.ask();
    let package = alice.open(&link, &carol.answer(&link, &challenge)).unwrap();
    let group = alice.group.as_mut().unwrap();
    let addition = admission::add(&alice.provider, &alice.signer, group, &link, package).unwrap();
    let told = &addition.delivery;
    assert_eq!(told.from_epoch, group.epoch().as_u64());
    let message = delivery::commit_message(room, told.from_epoch, &told.next_key, &addition.commit);
    assert!(signed_by(before.public(), &message, &told.signature));
    group.merge_pending_commit(&alice.provider).unwrap();

    // Every member of the new epoch, newcomer included, derives the next key.
    bob.receive(&link, &addition.commit).unwrap();
    carol.join(&link, &addition.welcome).unwrap();
    for party in [&alice, &bob, &carol] {
        assert_eq!(*key(party).unwrap().public(), told.next_key);
    }
    assert_ne!(told.next_key, *before.public());

    // A Welcome is stored under the new key.
    let id = [4; 16];
    let epoch = told.from_epoch + 1;
    let signature = told.next.welcome(room, epoch, &id, &addition.welcome).unwrap();
    let message = delivery::welcome_message(room, epoch, &id, &addition.welcome);
    assert!(signed_by(&told.next_key, &message, &signature));

    // A removed member derives nothing of later epochs.
    let leaf = carol.group().own_leaf_index();
    let group = alice.group.as_mut().unwrap();
    let change = admission::exclude(&alice.provider, &alice.signer, group, leaf).unwrap();
    let (commit, removal) = (change.commit, change.delivery);
    group.merge_pending_commit(&alice.provider).unwrap();
    carol.receive(&link, &commit).unwrap();
    assert_eq!(key(&carol).map(|_| ()), Err(delivery::Error::NoEpoch));
    assert_ne!(removal.next_key, told.next_key);
    let group = alice.group.as_ref().unwrap();
    let none = delivery::submission(alice.provider.crypto(), group, &commit);
    assert_eq!(none.map(|_| ()), Err(delivery::Error::NoEpoch), "nothing pending");
}

/// Link of a closed room, naming `organizer`.
fn closed(organizer: &Party) -> Invitation {
    let key = organizer.signer.to_public_vec().try_into().unwrap();
    Invitation::closed(&[1; RANDOM_LEN], key)
}

/// A closed room with organizer alice, bob and carol.
fn closed_three() -> (Invitation, Party, Party, Party) {
    let mut alice = Party::new("alice");
    let link = closed(&alice);
    alice.create(&link);
    let (mut bob, mut carol) = (Party::new("bob"), Party::new("carol"));
    let (_, welcome) = alice.admit(&link, &bob).unwrap();
    bob.join(&link, &welcome).unwrap();
    let (commit, welcome) = alice.admit(&link, &carol).unwrap();
    bob.receive(&link, &commit).unwrap();
    carol.join(&link, &welcome).unwrap();
    (link, alice, bob, carol)
}

#[test]
fn a_closed_room_is_the_one_its_organizer_lets_people_into() {
    let (link, mut alice, mut bob, carol) = closed_three();
    assert_eq!(admission::asks_approval(alice.group()), Ok(true), "it asks from the start");
    assert_eq!(admission::asks_approval(bob.group()), Ok(true));
    assert!(hears(&carol, &alice) && hears(&bob, &carol));

    // Another link holder creates a room of the same name; nobody accepts its Welcome.
    let mut mallory = Party::new("mallory");
    mallory.create(&link);
    let mut dave = Party::new("dave");
    let (_, welcome) = mallory.admit(&link, &dave).unwrap();
    assert_eq!(dave.join(&link, &welcome), Err(Error::NotFromOrganizer));
}

#[test]
fn a_member_of_a_closed_room_lets_nobody_in_and_puts_nobody_out() {
    let (link, mut alice, mut bob, _carol) = closed_three();
    let mut dave = Party::new("dave");
    let (commit, welcome) = bob.admit(&link, &dave).unwrap();
    assert_eq!(alice.receive(&link, &commit), Err(Error::NotAccepted));
    assert_eq!(dave.join(&link, &welcome), Err(Error::NotFromOrganizer));

    let (link, mut alice, mut bob, mut carol) = closed_three();
    let gone = carol.leaf();
    let removal = bob.remove(gone);
    assert_eq!(alice.receive(&link, &removal), Err(Error::NotAccepted));
    assert_eq!(carol.receive(&link, &removal), Err(Error::NotAccepted));

    // Nor by claiming to remove a member who left.
    let (link, mut alice, mut bob, mut carol) = closed_three();
    let gone = carol.leaf();
    let group = bob.group.as_mut().unwrap();
    let change = admission::clear(&bob.provider, &bob.signer, group, &[gone]).unwrap();
    assert_eq!(alice.receive(&link, &change.commit), Err(Error::NotAccepted));
}

#[test]
fn the_organizer_puts_out_and_any_member_renews_its_own_keys() {
    let (link, mut alice, mut bob, mut carol) = closed_three();
    let group = bob.group.as_mut().unwrap();
    let change = admission::refresh(&bob.provider, &bob.signer, group).unwrap();
    group.merge_pending_commit(&bob.provider).unwrap();
    assert!(alice.receive(&link, &change.commit).unwrap().renewed);
    assert!(carol.receive(&link, &change.commit).unwrap().renewed);

    let gone = carol.leaf();
    let removal = alice.remove(gone);
    assert!(bob.receive(&link, &removal).unwrap().excluded);
    assert!(carol.receive(&link, &removal).unwrap().removed_us);
}

/// Talk mode as encoded in the group context, to build encodings no member would. `shuffled` writes
/// the extensions in another order.
fn raw_settings(
    approval: bool,
    speakers: Option<&[Vec<u8>]>,
    shuffled: bool,
) -> Extensions<GroupContext> {
    let flags = u8::from(approval) | if speakers.is_some() { 2 } else { 0 };
    let mut required = vec![ExtensionType::Unknown(0xf0a1)];
    let mut list = vec![
        Extension::RequiredCapabilities(RequiredCapabilitiesExtension::new(&[], &[], &[])),
        Extension::Unknown(0xf0a1, UnknownExtension(vec![1, flags])),
    ];
    if let Some(keys) = speakers {
        required.push(ExtensionType::Unknown(0xf0a2));
        let mut bytes = vec![1, u8::try_from(keys.len()).unwrap()];
        for key in keys {
            bytes.extend_from_slice(&u16::try_from(key.len()).unwrap().to_be_bytes());
            bytes.extend_from_slice(key);
        }
        list.push(Extension::Unknown(0xf0a2, UnknownExtension(bytes)));
    }
    list[0] =
        Extension::RequiredCapabilities(RequiredCapabilitiesExtension::new(&required, &[], &[]));
    if shuffled {
        list.reverse();
    }
    Extensions::from_vec(list).unwrap()
}

fn key_of(party: &Party) -> Vec<u8> {
    party.signer.to_public_vec()
}

/// The organizer changes the speakers with a commit the others apply.
fn give(organizer: &mut Party, speakers: Option<&[Vec<u8>]>) -> Vec<u8> {
    let group = organizer.group.as_mut().unwrap();
    let change =
        admission::give_word(&organizer.provider, &organizer.signer, group, speakers).unwrap();
    group.merge_pending_commit(&organizer.provider).unwrap();
    change.commit
}

#[test]
fn the_organizer_turns_talk_on_gives_and_takes_the_word_and_turns_it_off() {
    let (link, mut alice, mut bob, mut carol) = closed_three();
    for party in [&mut alice, &mut bob, &mut carol] {
        assert_eq!(admission::speakers(party.group()), Ok(None), "everybody speaks at first");
    }
    let (b, c) = (key_of(&bob), key_of(&carol));
    let commit = give(&mut alice, Some(std::slice::from_ref(&b)));
    // A commit that changes group settings carries a path, so the organizer's key is new.
    let renewed = Applied { renewed: true, ..by(&alice) };
    assert_eq!(bob.receive(&link, &commit), Ok(renewed));
    assert_eq!(carol.receive(&link, &commit), Ok(renewed));
    for party in [&mut alice, &mut bob, &mut carol] {
        assert_eq!(admission::speakers(party.group()), Ok(Some(vec![b.clone()])));
    }
    // The list is stored sorted and without duplicates.
    let commit = give(&mut alice, Some(&[c.clone(), b.clone(), c.clone()]));
    bob.receive(&link, &commit).unwrap();
    carol.receive(&link, &commit).unwrap();
    let mut both = vec![b.clone(), c];
    both.sort();
    assert_eq!(admission::speakers(bob.group()), Ok(Some(both)));
    // The floor is withdrawn from one, then all, which ends talk mode.
    let commit = give(&mut alice, Some(&[]));
    bob.receive(&link, &commit).unwrap();
    carol.receive(&link, &commit).unwrap();
    assert_eq!(
        admission::speakers(bob.group()),
        Ok(Some(vec![])),
        "talk on, nobody but the organizer"
    );
    let commit = give(&mut alice, None);
    bob.receive(&link, &commit).unwrap();
    carol.receive(&link, &commit).unwrap();
    assert_eq!(admission::speakers(carol.group()), Ok(None));
    assert_eq!(admission::asks_approval(carol.group()), Ok(true), "the room still asks");
}

#[test]
fn a_member_who_is_not_the_organizer_cannot_change_who_speaks() {
    let (link, mut alice, mut bob, mut carol) = closed_three();
    let c = key_of(&carol);
    let group = bob.group.as_mut().unwrap();
    let change = admission::give_word(&bob.provider, &bob.signer, group, Some(&[c])).unwrap();
    assert_eq!(alice.receive(&link, &change.commit), Err(Error::NotAccepted));
    assert_eq!(carol.receive(&link, &change.commit), Err(Error::NotAccepted));
    assert_eq!(admission::speakers(alice.group()), Ok(None));
}

#[test]
fn a_room_without_an_organizer_has_no_talk_mode() {
    let link = invitation(7);
    let (mut alice, mut bob) = two(&link);
    let b = key_of(&bob);
    let group = alice.group.as_mut().unwrap();
    let change = admission::give_word(&alice.provider, &alice.signer, group, Some(&[b])).unwrap();
    assert_eq!(bob.receive(&link, &change.commit), Err(Error::NotAccepted));
}

#[test]
fn who_has_the_word_does_not_travel_in_the_clear() {
    let (_link, mut alice, bob, _carol) = closed_three();
    let b = key_of(&bob);
    assert!(
        bob.package().tls_serialize_detached().unwrap().windows(b.len()).any(|w| w == b.as_slice()),
        "control: a key package does carry the key"
    );
    let group = alice.group.as_mut().unwrap();
    let change =
        admission::give_word(&alice.provider, &alice.signer, group, Some(std::slice::from_ref(&b)))
            .unwrap();
    assert!(!change.commit.windows(b.len()).any(|w| w == b.as_slice()), "the commit shows a key");
}

#[test]
fn an_exclusion_in_a_talk_room_keeps_the_word_as_it_was_and_a_newcomer_sees_it() {
    let (link, mut alice, mut bob, mut carol) = closed_three();
    let b = key_of(&bob);
    let commit = give(&mut alice, Some(std::slice::from_ref(&b)));
    bob.receive(&link, &commit).unwrap();
    carol.receive(&link, &commit).unwrap();

    let mut dave = Party::new("dave");
    let (commit, welcome) = alice.admit(&link, &dave).unwrap();
    bob.receive(&link, &commit).unwrap();
    carol.receive(&link, &commit).unwrap();
    dave.join(&link, &welcome).unwrap();
    assert_eq!(
        admission::speakers(dave.group()),
        Ok(Some(vec![b.clone()])),
        "a newcomer sees who speaks"
    );

    let gone = carol.leaf();
    let removal = alice.remove(gone);
    assert!(bob.receive(&link, &removal).unwrap().excluded);
    assert!(dave.receive(&link, &removal).unwrap().excluded);
    assert_eq!(admission::speakers(bob.group()), Ok(Some(vec![b])));
    assert_eq!(admission::asks_approval(bob.group()), Ok(true));
}

#[test]
fn the_list_is_bounded() {
    let (_link, mut alice, _bob, _carol) = closed_three();
    let group = alice.group.as_mut().unwrap();
    let many: Vec<Vec<u8>> = (0..33u8).map(|n| vec![n; 32]).collect();
    let give = |keys: &[Vec<u8>], group: &mut MlsGroup| {
        admission::give_word(&alice.provider, &alice.signer, group, Some(keys)).map(|_| ())
    };
    assert_eq!(give(&many, group), Err(Error::NotAccepted), "33 speakers");
    assert_eq!(give(&[vec![]], group), Err(Error::NotAccepted), "an empty key");
    assert_eq!(give(&[vec![1; 2049]], group), Err(Error::NotAccepted), "a key that is too long");
}

#[test]
fn the_word_does_not_change_in_a_commit_that_also_lets_in_or_puts_out() {
    let (link, mut alice, mut bob, mut carol) = closed_three();
    let b = key_of(&bob);
    // The organizer removes carol and changes speakers in one commit: members accept only the
    // removal with approval on and the speakers unchanged.
    let gone = carol.leaf();
    let group = alice.group.as_mut().unwrap();
    let bundle = group
        .commit_builder()
        .propose_removals(Some(gone))
        .propose_group_context_extensions(raw_settings(true, Some(&[b]), false))
        .unwrap()
        .load_psks(alice.provider.storage())
        .unwrap()
        .build(alice.provider.rand(), alice.provider.crypto(), &alice.signer, |_| true)
        .unwrap()
        .stage_commit(&alice.provider)
        .unwrap();
    let commit = bundle.into_commit().tls_serialize_detached().unwrap();
    assert_eq!(bob.receive(&link, &commit), Err(Error::NotAccepted));
}

/// A commit of the organizer built from these pieces, as a non-conforming member would.
fn bent(
    organizer: &mut Party,
    removing: Option<LeafNodeIndex>,
    aad: &[u8],
    settings: Extensions<GroupContext>,
) -> Vec<u8> {
    bent_with(organizer, removing, aad, Some(settings))
}

/// [`bent`], with or without settings in the commit.
fn bent_with(
    organizer: &mut Party,
    removing: Option<LeafNodeIndex>,
    aad: &[u8],
    settings: Option<Extensions<GroupContext>>,
) -> Vec<u8> {
    let group = organizer.group.as_mut().unwrap();
    let builder = group.commit_builder();
    let builder = match removing {
        Some(leaf) => builder.propose_removals(Some(leaf)),
        None => builder,
    };
    let builder = builder.with_aad(aad.to_vec());
    let builder = match settings {
        Some(settings) => builder.propose_group_context_extensions(settings).unwrap(),
        None => builder,
    };
    let bundle = builder
        .load_psks(organizer.provider.storage())
        .unwrap()
        .build(organizer.provider.rand(), organizer.provider.crypto(), &organizer.signer, |_| true)
        .unwrap()
        .stage_commit(&organizer.provider)
        .unwrap();
    bundle.into_commit().tls_serialize_detached().unwrap()
}

#[test]
fn who_speaks_does_not_change_in_a_commit_that_clears_away_a_member_who_left() {
    let (link, mut alice, mut bob, mut carol) = closed_three();
    let b = key_of(&bob);
    let gone = carol.leaf();
    let commit =
        bent(&mut alice, Some(gone), b"quorum departed v1", raw_settings(true, Some(&[b]), false));
    assert_eq!(bob.receive(&link, &commit), Err(Error::NotAccepted));
}

#[test]
fn the_organizer_does_not_turn_approval_off_by_the_way_of_giving_the_word() {
    let (link, mut alice, mut bob, _carol) = closed_three();
    let b = key_of(&bob);
    let commit = bent(&mut alice, None, b"", raw_settings(false, Some(&[b]), false));
    assert_eq!(bob.receive(&link, &commit), Err(Error::NotAccepted));
}

#[test]
fn settings_in_any_other_way_of_writing_are_not_taken() {
    let (link, mut alice, mut bob, _carol) = closed_three();
    let b = key_of(&bob);
    let mut keys = vec![vec![9; 32], b];
    keys.sort();
    keys.reverse();
    // Out of order: not an encoding members produce, even from the organizer.
    let commit = bent(&mut alice, None, b"", raw_settings(true, Some(&keys), false));
    assert_eq!(bob.receive(&link, &commit), Err(Error::NotAccepted));
}

#[test]
fn settings_written_in_another_order_of_extensions_are_not_taken_either() {
    let (link, mut alice, mut bob, _carol) = closed_three();
    let b = key_of(&bob);
    let commit = bent(&mut alice, None, b"", raw_settings(true, Some(&[b]), true));
    assert_eq!(bob.receive(&link, &commit), Err(Error::NotAccepted));
}

#[test]
fn control_the_hand_made_settings_are_taken_when_they_are_written_the_way_members_write_them() {
    // Control: shows the refusals above are not caused by the encoding itself.
    let (link, mut alice, mut bob, _carol) = closed_three();
    let b = key_of(&bob);
    let commit =
        bent(&mut alice, None, b"", raw_settings(true, Some(std::slice::from_ref(&b)), false));
    assert!(bob.receive(&link, &commit).is_ok());
    assert_eq!(admission::speakers(bob.group()), Ok(Some(vec![b])));
}

#[test]
fn an_exclusion_takes_the_word_of_the_one_put_out_and_it_does_not_come_back_with_it() {
    let (link, mut alice, mut bob, mut carol) = closed_three();
    let (b, c) = (key_of(&bob), key_of(&carol));
    let commit = give(&mut alice, Some(&[b.clone(), c]));
    bob.receive(&link, &commit).unwrap();
    carol.receive(&link, &commit).unwrap();
    let gone = carol.leaf();
    let removal = alice.remove(gone);
    assert!(bob.receive(&link, &removal).unwrap().excluded);
    assert_eq!(
        admission::speakers(alice.group()),
        Ok(Some(vec![b.clone()])),
        "the organizer's own view"
    );
    assert_eq!(
        admission::speakers(bob.group()),
        Ok(Some(vec![b])),
        "carol still holds the word of the room"
    );
}

#[test]
fn an_exclusion_that_leaves_the_word_with_the_one_put_out_is_not_taken() {
    let (link, mut alice, mut bob, mut carol) = closed_three();
    let (b, c) = (key_of(&bob), key_of(&carol));
    let mut both = vec![b, c];
    both.sort();
    let commit = give(&mut alice, Some(&both));
    bob.receive(&link, &commit).unwrap();
    carol.receive(&link, &commit).unwrap();
    let gone = carol.leaf();
    // Removal with the list unchanged, and removal without settings.
    let kept = bent(&mut alice, Some(gone), b"", raw_settings(true, Some(&both), false));
    assert_eq!(
        bob.receive(&link, &kept),
        Err(Error::NotAccepted),
        "the word stayed with the excluded"
    );
}

#[test]
fn a_commit_that_gives_the_word_as_it_already_was_is_taken_and_harms_nobody() {
    let (link, mut alice, mut bob, _carol) = closed_three();
    let b = key_of(&bob);
    let commit = give(&mut alice, Some(std::slice::from_ref(&b)));
    bob.receive(&link, &commit).unwrap();
    let again =
        bent(&mut alice, None, b"", raw_settings(true, Some(std::slice::from_ref(&b)), false));
    assert!(bob.receive(&link, &again).is_ok(), "the organizer's own repeat broke a stay");
    assert_eq!(admission::speakers(bob.group()), Ok(Some(vec![b])));
}

/// A closed room with organizer alice and `guests` others, all caught up.
fn closed_room_of(guests: usize) -> (Invitation, Party, Vec<Party>) {
    let mut alice = Party::new("alice");
    let link = closed(&alice);
    alice.create(&link);
    let mut others: Vec<Party> = Vec::new();
    for at in 0..guests {
        let mut guest = Party::new(&format!("guest{at}"));
        let (commit, welcome) = alice.admit(&link, &guest).unwrap();
        for other in &mut others {
            other.receive(&link, &commit).unwrap();
        }
        guest.join(&link, &welcome).unwrap();
        others.push(guest);
    }
    (link, alice, others)
}

/// Welcome for one more guest and a plain refresh commit, both unmerged.
fn welcome_and_refresh_sizes(link: &Invitation, alice: &mut Party) -> (usize, usize) {
    let probe = Party::new("probe");
    let challenge = alice.ask();
    let request = probe.answer(link, &challenge);
    let package = alice.open(link, &request).unwrap();
    let group = alice.group.as_mut().unwrap();
    let addition = admission::add(&alice.provider, &alice.signer, group, link, package).unwrap();
    group.clear_pending_commit(alice.provider.storage()).unwrap();
    let change = admission::refresh(&alice.provider, &alice.signer, group).unwrap();
    group.clear_pending_commit(alice.provider.storage()).unwrap();
    (addition.welcome.len(), change.commit.len())
}

/// Cost of talk mode in a room of seven as the eighth joins: the increase of the Welcome and of the
/// speaker commit must stay within the limits.
#[test]
fn the_list_of_those_given_the_word_costs_little_in_a_welcome_and_in_a_commit_of_a_room_of_eight() {
    let (link_a, mut plain, _kept) = closed_room_of(6);
    let (without, refresh) = welcome_and_refresh_sizes(&link_a, &mut plain);
    let (link_b, mut talk, mut guests) = closed_room_of(6);
    let keys: Vec<Vec<u8>> = guests.iter().map(key_of).collect();
    let group = talk.group.as_mut().unwrap();
    let change = admission::give_word(&talk.provider, &talk.signer, group, Some(&keys)).unwrap();
    group.merge_pending_commit(&talk.provider).unwrap();
    for guest in &mut guests {
        guest.receive(&link_b, &change.commit).unwrap();
    }
    let word = change.commit.len();
    let (with, _) = welcome_and_refresh_sizes(&link_b, &mut talk);
    eprintln!(
        "MEASURED welcome without list {without}, with list of 6 {with}; commit that gives the word {word}, a plain key refresh {refresh}"
    );
    // The Welcome is padded to `WELCOME_BLOCK`; the list may cost at most one block.
    assert!(with <= without + 4096, "the Welcome grew by {} bytes", with - without);
    assert!(
        word <= refresh + 2048,
        "the commit of the word is {} bytes more than a key refresh",
        word - refresh
    );
    assert!(with <= MAX_WELCOME_BYTES);
}

#[test]
fn an_exclusion_with_no_settings_in_it_does_not_leave_the_word_with_the_one_put_out_either() {
    let (link, mut alice, mut bob, mut carol) = closed_three();
    let (b, c) = (key_of(&bob), key_of(&carol));
    let mut both = vec![b, c];
    both.sort();
    let commit = give(&mut alice, Some(&both));
    bob.receive(&link, &commit).unwrap();
    carol.receive(&link, &commit).unwrap();
    let gone = carol.leaf();
    let bare = bent_with(&mut alice, Some(gone), b"", None);
    assert_eq!(bob.receive(&link, &bare), Err(Error::NotAccepted));
}

/// A speakers list as written in the group context.
fn listed(version: u8, keys: &[Vec<u8>]) -> Vec<u8> {
    let mut bytes = vec![version, u8::try_from(keys.len()).unwrap()];
    for key in keys {
        bytes.extend_from_slice(&u16::try_from(key.len()).unwrap().to_be_bytes());
        bytes.extend_from_slice(key);
    }
    bytes
}

#[test]
fn a_speakers_list_is_read_up_to_its_limits_and_not_past_them() {
    let reads = |keys: &[Vec<u8>]| admission::reads_speakers(&listed(1, keys));
    let two = vec![vec![7; 32], vec![8]];
    assert_eq!(reads(&two), Some(two.clone()));
    assert_eq!(reads(&[]), Some(vec![]));
    assert_eq!(admission::reads_speakers(&listed(2, &two)), None, "another version");

    let most: Vec<Vec<u8>> = (0..32u8).map(|n| vec![n; 4]).collect();
    assert_eq!(reads(&most), Some(most.clone()));
    let too_many: Vec<Vec<u8>> = (0..33u8).map(|n| vec![n; 4]).collect();
    assert_eq!(reads(&too_many), None);

    let longest = vec![vec![1; 2048]];
    assert_eq!(reads(&longest), Some(longest.clone()));
    assert_eq!(reads(&[vec![1; 2049]]), None, "a key that is too long");
    assert_eq!(reads(&[vec![]]), None, "an empty key");

    let cut = listed(1, &two);
    assert_eq!(admission::reads_speakers(&cut[..cut.len() - 1]), None, "cut short");
}

#[test]
fn the_word_is_given_up_to_the_limits_of_the_list() {
    let (_link, mut alice, _bob, _carol) = closed_three();
    let most: Vec<Vec<u8>> = (0..32u8).map(|n| vec![n; 32]).collect();
    for keys in [most, vec![vec![1; 2048]]] {
        let group = alice.group.as_mut().unwrap();
        admission::give_word(&alice.provider, &alice.signer, group, Some(&keys)).unwrap();
        group.clear_pending_commit(alice.provider.storage()).unwrap();
    }
}

#[test]
fn a_speakers_list_that_names_a_key_twice_is_not_taken() {
    let (link, mut alice, mut bob, _carol) = closed_three();
    let b = key_of(&bob);
    let twice = [b.clone(), b];
    let commit = bent(&mut alice, None, b"", raw_settings(true, Some(&twice), false));
    assert_eq!(bob.receive(&link, &commit), Err(Error::NotAccepted));
}

#[test]
fn the_name_in_a_credential_is_the_one_given_cut_to_its_limit() {
    let name = |name: &str| admission::name_in(&BasicCredential::new(name.into()).into());
    assert_eq!(name("alice"), "alice");
    assert_eq!(name(&"a".repeat(41)), "a".repeat(40));
    let other = Credential::new(CredentialType::Other(0xf123), b"bob".to_vec());
    assert_eq!(admission::name_in(&other), "");
}
