// SPDX-License-Identifier: AGPL-3.0-only
//! Admission to a room and what a member accepts, modelled in `formal/admission.spthy`.
//!
//! Everything rests on the invitation secret of the link, which no server sees:
//!
//! - A join request is the newcomer's key package sealed under the invitation. Only a holder of
//!   the invitation can make one that opens, and the server does not see who asks. A request
//!   answers a challenge that the admitting member issued, and one admission spends it, so a
//!   replayed request admits no one.
//! - Every commit that adds members mixes the invitation into the key schedule as a pre-shared
//!   key. A newcomer accepts only such a Welcome, and members accept no other adding commit.
//! - Nothing comes from outside the group: no external proposals and no external commits.
//!
//! A link of a closed room names the organizer's key (`formal/organizer.spthy`). A newcomer
//! takes only a Welcome signed by that key, and members take no addition or removal from anyone
//! else.
//!
//! Data carried by the server is padded so that its size reveals little about the names inside.
//!
//! The functions work on a group held by the host. They send and store nothing. A commit is
//! returned unmerged, together with what the delivery service is to be told ([`crate::delivery`]).

use crate::delivery::{self, Submission};
use crate::member::MAX_NAME_CHARS;
use openmls::prelude::tls_codec::{Deserialize as _, Serialize as _};
use openmls::prelude::*;
use openmls::schedule::{ExternalPsk, PreSharedKeyId, Psk};
use openmls_traits::OpenMlsProvider;
use openmls_traits::crypto::OpenMlsCrypto;
use openmls_traits::random::OpenMlsRand;
use openmls_traits::signatures::Signer;
use openmls_traits::storage::StorageProvider as _;
use openmls_traits::types::{AeadType, HashType};
use quorum_invite::{Invitation, SECRET_LEN};
use quorum_proto::limits::{
    MAX_BATCH_MEMBERS, MAX_COMMIT_BYTES, MAX_JOIN_REQUEST_BYTES, MAX_SIGNAL_BYTES,
    MAX_WELCOME_BYTES,
};
use zeroize::Zeroizing;

/// The suite of a room: hybrid key exchange, Ed25519 signatures.
pub const SUITE: Ciphersuite = Ciphersuite::MLS_128_MLKEM768X25519_AES128GCM_SHA256_Ed25519;

const REQUEST_LABEL: &[u8] = b"quorum join request v2";
/// Label of the signature by which a newcomer proves it holds the key it asks to be added with.
const POSSESSION_LABEL: &[u8] = b"quorum possession v1";
const PROOF_LEN: usize = 64;
const PSK_LABEL: &[u8] = b"quorum admission psk v1";
const NAME_LABEL: &[u8] = b"quorum invitation id v1";
const PSK_NAME: &[u8] = b"quorum admission v1";
/// Group context extension with the room settings: a version and one byte of flags, in the private
/// type range. Every member sees the same settings and the server sees none.
const POLICY_TYPE: u16 = 0xf0a1;
const POLICY: ExtensionType = ExtensionType::Unknown(POLICY_TYPE);
const POLICY_VERSION: u8 = 1;
/// Flag: a member must approve every newcomer.
const APPROVAL: u8 = 1;
/// Flag: talk mode, where only the organizer and those in [`SPEAKERS_TYPE`] speak.
const TALK: u8 = 2;
/// Extension with the members given the word: a version, a count, and each signature key with a
/// two-byte length, sorted and without repeats. Present exactly when [`TALK`] is set.
const SPEAKERS_TYPE: u16 = 0xf0a2;
const SPEAKERS: ExtensionType = ExtensionType::Unknown(SPEAKERS_TYPE);
const SPEAKERS_VERSION: u8 = 1;
/// Maximum number of members given the word.
pub const MAX_SPEAKERS: usize = 32;
/// Maximum length of a listed signature key. ML-DSA keys are about 2 KiB.
pub const MAX_SPEAKER_KEY: usize = 2048;
/// Extension type in the private range that a leaf lists to say that its device can make the large
/// commits of a crowd.
const CAPABLE: ExtensionType = ExtensionType::Unknown(0xf0ca);
/// Authenticated data of a commit that only removes members who left, so it is not an exclusion.
const DEPARTED: &[u8] = b"quorum departed v1";
const NONCE_LEN: usize = 12;
const TAG_LEN: usize = 16;
const NAME_LEN: usize = 8;

/// Length of a challenge.
pub const CHALLENGE_LEN: usize = 16;
/// Lifetime of a challenge on the member's monotonic clock.
pub const CHALLENGE_LIFETIME_MS: u64 = 120_000;
/// Maximum number of open challenges, two whole batches. The oldest is dropped first.
pub const MAX_OPEN_CHALLENGES: usize = 2 * MAX_BATCH_MEMBERS;
/// Requests are padded to a multiple of this.
pub const REQUEST_BLOCK: usize = 1024;
/// Welcomes are padded to a multiple of this.
pub const WELCOME_BLOCK: usize = 4096;
/// Group messages, commits included, are padded to a multiple of this.
const MESSAGE_BLOCK: usize = 1024;

/// Why a message was refused or an operation failed. No variant carries content.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// The message is larger than a room allows.
    #[error("the message is larger than a room allows")]
    TooLarge,
    /// The message is malformed.
    #[error("the message is malformed")]
    Malformed,
    /// The request does not open with the invitation, or was altered.
    #[error("the request was not made with the invitation")]
    NotInvited,
    /// The key package is invalid, of another suite, or has too long a lifetime.
    #[error("the key package cannot be used in this room")]
    BadKeyPackage,
    /// The request answers no open challenge: it is old, was answered already, or was made for
    /// another member.
    #[error("the request does not answer an open challenge")]
    Stale,
    /// The Welcome does not include this invitation.
    #[error("the welcome is not bound to the invitation")]
    NotBound,
    /// The Welcome cannot be opened with this invitation and these keys.
    #[error("the welcome cannot be opened")]
    CannotOpen,
    /// The link names an organizer and another member made the Welcome.
    #[error("the welcome is not from the room's organizer")]
    NotFromOrganizer,
    /// The group belongs to another room or suite.
    #[error("the group is not this room's")]
    OtherRoom,
    /// A commit adds members without mixing in the invitation, or mixes in something else.
    #[error("a commit adds members without the invitation")]
    AddWithoutInvitation,
    /// A proposal or a commit from someone who is not a member.
    #[error("a message from outside the group")]
    FromOutside,
    /// A lone proposal, or a change this version does not allow.
    #[error("a change that is not accepted")]
    NotAccepted,
    /// The group refused the message: wrong epoch, bad signature or missing key.
    #[error("the group refused the message")]
    Rejected,
    /// The cryptographic provider failed.
    #[error("the cryptographic provider failed")]
    Provider,
}

/// Effect of an applied commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Applied {
    /// The member that sent it.
    pub by: LeafNodeIndex,
    /// A member was added.
    pub added: bool,
    /// The sender made a new key.
    pub renewed: bool,
    /// A member was excluded: the commit removes without adding and is not marked as removing
    /// departed members ([`clear`]). Every member then replaces the invitation. A removal within an
    /// adding commit only clears a disconnected member.
    pub excluded: bool,
    /// This member is no longer in the group.
    pub removed_us: bool,
}

/// A message of a member.
#[derive(Debug, PartialEq, Eq)]
pub struct Said {
    /// The leaf that signed it.
    pub from: LeafNodeIndex,
    /// Content.
    pub bytes: Vec<u8>,
}

/// A commit without additions, not yet merged.
#[derive(Debug)]
pub struct Change {
    /// Commit for the delivery service to order.
    pub commit: Vec<u8>,
    /// What the delivery service is told of the commit.
    pub delivery: Submission,
}

/// A commit that adds a member, not yet merged.
#[derive(Debug)]
pub struct Addition {
    /// Commit for the delivery service to order.
    pub commit: Vec<u8>,
    /// Welcome for the newcomer once the commit is accepted; sign it with `delivery.next`.
    pub welcome: Vec<u8>,
    /// What the delivery service is told of the commit.
    pub delivery: Submission,
}

/// Open challenges of a member, kept in memory only.
#[derive(Debug, Default)]
pub struct Challenges {
    open: Vec<([u8; CHALLENGE_LEN], u64)>,
}

impl Challenges {
    /// Creates an empty set.
    #[must_use]
    pub const fn new() -> Self {
        Self { open: Vec::new() }
    }

    /// Issues a challenge for a newcomer. It need not be secret.
    ///
    /// # Errors
    ///
    /// [`Error::Provider`].
    pub fn give<P: OpenMlsProvider>(
        &mut self,
        provider: &P,
        now_ms: u64,
    ) -> Result<[u8; CHALLENGE_LEN], Error> {
        let random = provider.rand().random_array().map_err(|_| Error::Provider)?;
        // The oldest challenge expires first, so it can be dropped without reading the clock.
        if self.open.len() >= MAX_OPEN_CHALLENGES {
            self.open.remove(0);
        }
        self.open.push((random, now_ms.saturating_add(CHALLENGE_LIFETIME_MS)));
        Ok(random)
    }

    /// Spends the challenge if it is open.
    fn spend(&mut self, now_ms: u64, challenge: &[u8]) -> bool {
        let found = self.open.iter().position(|(open, until)| *until > now_ms && open == challenge);
        found.map(|at| self.open.remove(at)).is_some()
    }
}

/// `length` rounded up to whole blocks.
const fn in_blocks(length: usize, block: usize) -> usize {
    length.div_ceil(block) * block
}

/// Group configuration of every room.
#[must_use]
pub fn create_config() -> MlsGroupCreateConfig {
    create_config_builder().build()
}

fn create_config_builder() -> MlsGroupCreateConfigBuilder {
    MlsGroupCreateConfig::builder()
        .ciphersuite(SUITE)
        .padding_size(MESSAGE_BLOCK)
        // Handshake messages are encrypted too, so the delivery service does not see who is added
        // or removed.
        .wire_format_policy(PURE_CIPHERTEXT_WIRE_FORMAT_POLICY)
        // The ratchet tree travels inside the encrypted Welcome, so the service learns nothing of
        // it.
        .use_ratchet_tree_extension(true)
}

/// Creates the group of the room of `invitation` with the creator as its only member.
///
/// # Errors
///
/// [`Error::Provider`].
pub fn create<P: OpenMlsProvider>(
    provider: &P,
    signer: &impl Signer,
    credential: CredentialWithKey,
    invitation: &Invitation,
) -> Result<MlsGroup, Error> {
    create_as(provider, signer, credential, invitation, false)
}

/// Leaf capabilities: the room settings and, for a `capable` device, the large commits of a crowd.
fn leaf_capabilities(capable: bool) -> Capabilities {
    let extensions = [POLICY, SPEAKERS].into_iter().chain(capable.then_some(CAPABLE)).collect();
    Capabilities::builder()
        .ciphersuites(vec![SUITE])
        .credentials(vec![CredentialType::Basic])
        .extensions(extensions)
        .build()
}

/// Room settings held in the group context.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Settings {
    /// A member must approve whoever comes in.
    approval: bool,
    /// Keys of those given the word, sorted and unique; `None` while everyone speaks.
    speakers: Option<Vec<Vec<u8>>>,
}

/// Encodes the settings and marks their types as required, so that no one joins without reading
/// them. Each value has one encoding.
fn settings_extensions(settings: &Settings) -> Result<Extensions<GroupContext>, Error> {
    let talk = settings.speakers.is_some();
    let flags = if settings.approval { APPROVAL } else { 0 } | if talk { TALK } else { 0 };
    let required: &[ExtensionType] = if talk { &[POLICY, SPEAKERS] } else { &[POLICY] };
    let mut list = vec![
        Extension::RequiredCapabilities(RequiredCapabilitiesExtension::new(required, &[], &[])),
        Extension::Unknown(POLICY_TYPE, UnknownExtension(vec![POLICY_VERSION, flags])),
    ];
    if let Some(keys) = &settings.speakers {
        let mut bytes =
            vec![SPEAKERS_VERSION, u8::try_from(keys.len()).map_err(|_| Error::NotAccepted)?];
        for key in keys {
            let length = u16::try_from(key.len()).map_err(|_| Error::NotAccepted)?;
            bytes.extend_from_slice(&length.to_be_bytes());
            bytes.extend_from_slice(key);
        }
        list.push(Extension::Unknown(SPEAKERS_TYPE, UnknownExtension(bytes)));
    }
    Extensions::from_vec(list).map_err(|_| Error::Provider)
}

fn policy(approval: bool) -> Result<Extensions<GroupContext>, Error> {
    settings_extensions(&Settings { approval, speakers: None })
}

/// Parses the speakers list; `None` for any other encoding.
fn read_speakers(bytes: &[u8]) -> Option<Vec<Vec<u8>>> {
    let (&version, rest) = bytes.split_first()?;
    let (&count, mut rest) = rest.split_first()?;
    if version != SPEAKERS_VERSION || usize::from(count) > MAX_SPEAKERS {
        return None;
    }
    let mut keys = Vec::with_capacity(usize::from(count));
    for _ in 0..count {
        let (length, after) = rest.split_first_chunk::<2>()?;
        let length = usize::from(u16::from_be_bytes(*length));
        if length == 0 || length > MAX_SPEAKER_KEY || after.len() < length {
            return None;
        }
        let (key, after) = after.split_at(length);
        keys.push(key.to_vec());
        rest = after;
    }
    rest.is_empty().then_some(keys)
}

/// Parses a speakers list, exposed for the fuzz target.
#[doc(hidden)]
#[must_use]
pub fn reads_speakers(bytes: &[u8]) -> Option<Vec<Vec<u8>>> {
    read_speakers(bytes)
}

/// Reads the settings. Unknown settings are refused, so that those of a newer version are never
/// read as weaker ones.
fn read_settings(settings: &Extensions<GroupContext>) -> Result<Settings, Error> {
    let flags = match settings.unknown(POLICY_TYPE) {
        Some(UnknownExtension(bytes)) => match bytes.as_slice() {
            [POLICY_VERSION, flags] => *flags,
            _ => return Err(Error::NotAccepted),
        },
        None => return Err(Error::NotAccepted),
    };
    let speakers = if flags & TALK == 0 {
        None
    } else {
        let Some(UnknownExtension(bytes)) = settings.unknown(SPEAKERS_TYPE) else {
            return Err(Error::NotAccepted);
        };
        Some(read_speakers(bytes).ok_or(Error::NotAccepted)?)
    };
    let read = Settings { approval: flags & APPROVAL != 0, speakers };
    // Only the canonical encoding: sorted and unique.
    let sorted = read.speakers.as_ref().is_none_or(|keys| keys.is_sorted_by(|a, b| a < b));
    if sorted && *settings == settings_extensions(&read)? {
        Ok(read)
    } else {
        Err(Error::NotAccepted)
    }
}

fn read_policy(settings: &Extensions<GroupContext>) -> Result<bool, Error> {
    Ok(read_settings(settings)?.approval)
}

/// Returns the signature keys of those who may speak in talk mode, or `None` while everyone
/// may. The organizer may always speak.
///
/// # Errors
///
/// [`Error::NotAccepted`] for settings this version does not read.
pub fn speakers(group: &MlsGroup) -> Result<Option<Vec<Vec<u8>>>, Error> {
    Ok(read_settings(group.extensions())?.speakers)
}

/// Commits a new speakers list, or `None` to end talk mode. Members accept it only from the
/// organizer of a closed room. The list is sorted and deduplicated. The commit stays pending, as
/// with [`add`].
///
/// # Errors
///
/// [`Error::NotAccepted`] for a list that is too long, holds an empty or too long key, or equals
/// the current one; [`Error::Provider`], [`Error::Rejected`].
pub fn give_word<P: OpenMlsProvider>(
    provider: &P,
    signer: &impl Signer,
    group: &mut MlsGroup,
    speakers: Option<&[Vec<u8>]>,
) -> Result<Change, Error> {
    let approval = read_settings(group.extensions())?.approval;
    let speakers = speakers.map(|keys| {
        let mut keys = keys.to_vec();
        keys.sort();
        keys.dedup();
        keys
    });
    if speakers.as_ref().is_some_and(|keys| {
        keys.len() > MAX_SPEAKERS
            || keys.iter().any(|key| key.is_empty() || key.len() > MAX_SPEAKER_KEY)
    }) {
        return Err(Error::NotAccepted);
    }
    // No change to commit.
    if read_settings(group.extensions())?.speakers == speakers {
        return Err(Error::NotAccepted);
    }
    let bundle = group
        .commit_builder()
        .propose_group_context_extensions(settings_extensions(&Settings { approval, speakers })?)
        .map_err(|_| Error::Rejected)?
        .load_psks(provider.storage())
        .map_err(|_| Error::Provider)?
        .build(provider.rand(), provider.crypto(), signer, |_| true)
        .map_err(|_| Error::Rejected)?
        .stage_commit(provider)
        .map_err(|_| Error::Rejected)?;
    change(provider, group, bundle.into_commit())
}

/// Whether newcomers need a member's approval.
pub fn asks_approval(group: &MlsGroup) -> Result<bool, Error> {
    read_policy(group.extensions())
}

/// Like [`create`], for a creator whose device is `capable` of the large commits of a crowd.
///
/// # Errors
///
/// [`Error::Provider`].
pub fn create_as<P: OpenMlsProvider>(
    provider: &P,
    signer: &impl Signer,
    credential: CredentialWithKey,
    invitation: &Invitation,
    capable: bool,
) -> Result<MlsGroup, Error> {
    let id = GroupId::from_slice(invitation.room().as_bytes());
    let config = create_config_builder()
        .capabilities(leaf_capabilities(capable))
        // A room with an organizer requires approval from the start.
        .with_group_context_extensions(policy(invitation.organizer().is_some())?)
        .build();
    MlsGroup::new_with_group_id(provider, signer, &config, id, credential)
        .map_err(|_| Error::Provider)
}

/// Makes a key package. Its private part stays in the provider's store until a Welcome uses it.
///
/// # Errors
///
/// [`Error::Provider`].
pub fn key_package<P: OpenMlsProvider>(
    provider: &P,
    signer: &impl Signer,
    credential: CredentialWithKey,
    capable: bool,
) -> Result<KeyPackageBundle, Error> {
    KeyPackage::builder()
        .leaf_node_capabilities(leaf_capabilities(capable))
        .build(SUITE, provider, signer, credential)
        .map_err(|_| Error::Provider)
}

/// Leaves of the group, each with whether its device is capable.
pub fn seats(group: &MlsGroup) -> impl Iterator<Item = (LeafNodeIndex, bool)> + '_ {
    group.members().map(|member| {
        let capable = group
            .public_group()
            .leaf(member.index)
            .is_some_and(|leaf| leaf.capabilities().extensions().contains(&CAPABLE));
        (member.index, capable)
    })
}

fn derive<P: OpenMlsProvider>(
    provider: &P,
    invitation: &Invitation,
    label: &[u8],
    length: usize,
) -> Result<Zeroizing<Vec<u8>>, Error> {
    let room = invitation.room();
    let crypto = provider.crypto();
    let key = crypto
        .hkdf_extract(HashType::Sha2_256, room.as_bytes(), invitation.secret())
        .map_err(|_| Error::Provider)?;
    let derived = crypto
        .hkdf_expand(HashType::Sha2_256, key.as_slice(), label, length)
        .map_err(|_| Error::Provider)?;
    Ok(Zeroizing::new(derived.as_slice().to_vec()))
}

fn request_aad(invitation: &Invitation) -> Vec<u8> {
    [REQUEST_LABEL, invitation.room().as_bytes()].concat()
}

/// Data signed to prove possession of the key of `package` for one challenge.
fn possession(invitation: &Invitation, challenge: &[u8], package: &[u8]) -> Vec<u8> {
    [POSSESSION_LABEL, invitation.room().as_bytes(), challenge, package].concat()
}

/// Seals a key package as a join request answering `challenge`, signed with the package's key.
/// Without the signature a holder of the invitation could ask in another's name with a package it
/// had seen (`formal/admission.spthy`, control `NO_POSSESSION`). Padded to whole blocks.
///
/// # Errors
///
/// [`Error::TooLarge`] for too large a key package; [`Error::Provider`].
pub fn seal_request<P: OpenMlsProvider>(
    provider: &P,
    signer: &impl Signer,
    invitation: &Invitation,
    challenge: &[u8; CHALLENGE_LEN],
    key_package: &KeyPackage,
) -> Result<Vec<u8>, Error> {
    let package = key_package.tls_serialize_detached().map_err(|_| Error::Provider)?;
    let proof =
        signer.sign(&possession(invitation, challenge, &package)).map_err(|_| Error::Provider)?;
    if proof.len() != PROOF_LEN {
        return Err(Error::Provider);
    }
    let fixed = NONCE_LEN + CHALLENGE_LEN + PROOF_LEN + TAG_LEN;
    let length = in_blocks(fixed + package.len(), REQUEST_BLOCK);
    if length > MAX_JOIN_REQUEST_BYTES {
        return Err(Error::TooLarge);
    }
    let mut plain = [&challenge[..], &proof, &package].concat();
    plain.resize(length - NONCE_LEN - TAG_LEN, 0);
    let key = derive(provider, invitation, REQUEST_LABEL, 32)?;
    // Random nonces: a room has too few requests for a repeat to be likely.
    let nonce = provider.rand().random_vec(NONCE_LEN).map_err(|_| Error::Provider)?;
    let sealed = provider
        .crypto()
        .aead_encrypt(AeadType::Aes256Gcm, &key, &plain, &nonce, &request_aad(invitation))
        .map_err(|_| Error::Provider)?;
    Ok([nonce, sealed].concat())
}

/// Opens a join request from a holder of the invitation that answers an open challenge, and spends
/// the challenge.
///
/// # Errors
///
/// [`Error::TooLarge`], [`Error::Malformed`], [`Error::NotInvited`], [`Error::BadKeyPackage`] and
/// [`Error::Stale`].
pub fn open_request<P: OpenMlsProvider>(
    provider: &P,
    invitation: &Invitation,
    challenges: &mut Challenges,
    now_ms: u64,
    request: &[u8],
) -> Result<KeyPackage, Error> {
    if request.len() > MAX_JOIN_REQUEST_BYTES {
        return Err(Error::TooLarge);
    }
    if request.is_empty() || !request.len().is_multiple_of(REQUEST_BLOCK) {
        return Err(Error::Malformed);
    }
    let (nonce, sealed) = request.split_at_checked(NONCE_LEN).ok_or(Error::Malformed)?;
    let key = derive(provider, invitation, REQUEST_LABEL, 32)?;
    let plain = provider
        .crypto()
        .aead_decrypt(AeadType::Aes256Gcm, &key, sealed, nonce, &request_aad(invitation))
        .map_err(|_| Error::NotInvited)?;
    let (challenge, rest) = plain.split_at_checked(CHALLENGE_LEN).ok_or(Error::Malformed)?;
    let (proof, from_package) = rest.split_at_checked(PROOF_LEN).ok_or(Error::Malformed)?;
    let mut rest = from_package;
    let package = KeyPackageIn::tls_deserialize(&mut rest).map_err(|_| Error::Malformed)?;
    let encoded = from_package.get(..from_package.len() - rest.len()).ok_or(Error::Malformed)?;
    if rest.iter().any(|byte| *byte != 0) {
        return Err(Error::Malformed);
    }
    let package = package
        .validate(provider.crypto(), ProtocolVersion::Mls10)
        .map_err(|_| Error::BadKeyPackage)?;
    // RFC 9420, section 7.2: the application bounds the lifetime of a key package. A credential
    // type that some member does not support would block the whole batch.
    if package.ciphersuite() != SUITE
        || !package.life_time().has_acceptable_range()
        || package.leaf_node().credential().credential_type() != CredentialType::Basic
    {
        return Err(Error::BadKeyPackage);
    }
    let key = package.leaf_node().signature_key().as_slice();
    provider
        .crypto()
        .verify_signature(
            SUITE.signature_algorithm(),
            &possession(invitation, challenge, encoded),
            key,
            proof,
        )
        .map_err(|_| Error::BadKeyPackage)?;
    // Checked last, so that only an acceptable request spends the challenge.
    if !challenges.spend(now_ms, challenge) {
        return Err(Error::Stale);
    }
    Ok(package)
}

/// Name of the invitation's pre-shared key. It differs between invitations of a room, so that
/// nothing made with a replaced invitation passes for the current one.
fn psk_name<P: OpenMlsProvider>(provider: &P, invitation: &Invitation) -> Result<Vec<u8>, Error> {
    let id = derive(provider, invitation, NAME_LABEL, NAME_LEN)?;
    Ok([PSK_NAME, invitation.room().as_bytes(), &id].concat())
}

/// Stores the invitation's pre-shared key and returns its identifier with a fresh nonce (RFC 9420,
/// section 8.4).
fn psk<P: OpenMlsProvider>(provider: &P, invitation: &Invitation) -> Result<PreSharedKeyId, Error> {
    let name = psk_name(provider, invitation)?;
    let id = PreSharedKeyId::new(SUITE, provider.rand(), Psk::External(ExternalPsk::new(name)))
        .map_err(|_| Error::Provider)?;
    let value = derive(provider, invitation, PSK_LABEL, SECRET_LEN)?;
    id.store(provider, &value).map_err(|_| Error::Provider)?;
    Ok(id)
}

fn is_ours(id: &PreSharedKeyId, name: &[u8]) -> bool {
    matches!(id.psk(), Psk::External(external) if external.psk_id() == name)
}

/// Commits the addition of an opened request. The commit stays pending: the host merges it when
/// the delivery service accepts it and discards it otherwise.
///
/// # Errors
///
/// [`Error::Rejected`] if the group cannot add the package; [`Error::Provider`].
pub fn add<P: OpenMlsProvider>(
    provider: &P,
    signer: &impl Signer,
    group: &mut MlsGroup,
    invitation: &Invitation,
    key_package: KeyPackage,
) -> Result<Addition, Error> {
    add_replacing(provider, signer, group, invitation, key_package, &[])
}

/// Like [`add`], also removing the disconnected members at `leaving`. The invitation stays; use
/// [`exclude`] to remove a member for good.
///
/// # Errors
///
/// As [`add`]; [`Error::NotAccepted`] to remove the own leaf.
pub fn add_replacing<P: OpenMlsProvider>(
    provider: &P,
    signer: &impl Signer,
    group: &mut MlsGroup,
    invitation: &Invitation,
    key_package: KeyPackage,
    leaving: &[LeafNodeIndex],
) -> Result<Addition, Error> {
    if leaving.contains(&group.own_leaf_index()) {
        return Err(Error::NotAccepted);
    }
    addition(provider, signer, group, invitation, vec![key_package], leaving)
}

/// Adds a batch of newcomers in one commit without a path, so its size grows with the batch and
/// not with the group, and one Welcome serves them all. Capable newcomers come first, so that each
/// knows from its place whether to heal the batch ([`join_batch`]). A package whose key is already
/// in the group or the batch is left out. Pending, as with [`add`].
///
/// # Errors
///
/// [`Error::TooLarge`] for more than a batch; [`Error::NotAccepted`] if nothing is left to add;
/// [`Error::Rejected`] if the group cannot commit; [`Error::Provider`].
pub fn add_batch<P: OpenMlsProvider>(
    provider: &P,
    signer: &impl Signer,
    group: &mut MlsGroup,
    invitation: &Invitation,
    packages: Vec<KeyPackage>,
) -> Result<Addition, Error> {
    if packages.len() > MAX_BATCH_MEMBERS {
        return Err(Error::TooLarge);
    }
    // One repeated key would make the group refuse the whole commit. The library exposes keys only
    // encoded, and equal keys encode equally.
    let mut signatures: Vec<Vec<u8>> = group.members().map(|member| member.signature_key).collect();
    let mut keys = Vec::new();
    for member in group.members() {
        let leaf = group.public_group().leaf(member.index).ok_or(Error::Provider)?;
        keys.push(leaf.encryption_key().tls_serialize_detached().map_err(|_| Error::Provider)?);
    }
    let mut batch = Vec::with_capacity(packages.len());
    for package in packages {
        let signature = package.leaf_node().signature_key().as_slice().to_vec();
        let key = package.leaf_node().encryption_key().tls_serialize_detached();
        let init = package.hpke_init_key().tls_serialize_detached();
        let (Ok(key), Ok(init)) = (key, init) else { return Err(Error::Provider) };
        if !signatures.contains(&signature)
            && !keys.contains(&key)
            && !keys.contains(&init)
            && key != init
        {
            signatures.push(signature);
            keys.extend([key, init]);
            batch.push(package);
        }
    }
    if batch.is_empty() {
        return Err(Error::NotAccepted);
    }
    batch
        .sort_by_key(|package| !package.leaf_node().capabilities().extensions().contains(&CAPABLE));
    addition(provider, signer, group, invitation, batch, &[])
}

fn addition<P: OpenMlsProvider>(
    provider: &P,
    signer: &impl Signer,
    group: &mut MlsGroup,
    invitation: &Invitation,
    packages: Vec<KeyPackage>,
    leaving: &[LeafNodeIndex],
) -> Result<Addition, Error> {
    let psk = psk(provider, invitation)?;
    let bundle = group
        .commit_builder()
        .propose_removals(leaving.iter().copied())
        .propose_adds(packages)
        .propose_psks(Some(psk))
        .map_err(|_| Error::Rejected)?
        .load_psks(provider.storage())
        .map_err(|_| Error::Provider)?
        .build(provider.rand(), provider.crypto(), signer, |_| true)
        .map_err(|_| Error::Rejected)?
        .stage_commit(provider)
        .map_err(|_| Error::Rejected)?;
    let mut welcome = bundle
        .to_welcome_msg()
        .ok_or(Error::Rejected)?
        .tls_serialize_detached()
        .map_err(|_| Error::Provider)?;
    // The Welcome holds every member's name, so its size is padded.
    welcome.resize(in_blocks(welcome.len(), WELCOME_BLOCK), 0);
    let commit = bundle.into_commit().tls_serialize_detached().map_err(|_| Error::Provider)?;
    let delivery =
        delivery::submission(provider.crypto(), group, &commit).map_err(|_| Error::Provider)?;
    Ok(Addition { commit, welcome, delivery })
}

/// Removes the member at `who`, adding none, and turns on approval. The room and link stay.
/// Pending, as with [`add`].
///
/// # Errors
///
/// [`Error::NotAccepted`] for the own leaf; [`Error::Rejected`] if there is no such member;
/// [`Error::Provider`].
pub fn exclude<P: OpenMlsProvider>(
    provider: &P,
    signer: &impl Signer,
    group: &mut MlsGroup,
    who: LeafNodeIndex,
) -> Result<Change, Error> {
    if who == group.own_leaf_index() {
        return Err(Error::NotAccepted);
    }
    if group.member_at(who).is_none() {
        return Err(Error::Rejected);
    }
    // The excluded member loses the word.
    let gone_key = group.member_at(who).map(|member| member.signature_key);
    let kept = settings_extensions(&Settings {
        approval: true,
        speakers: read_settings(group.extensions())?
            .speakers
            .map(|keys| keys.into_iter().filter(|key| Some(key) != gone_key.as_ref()).collect()),
    })?;
    let bundle = group
        .commit_builder()
        .propose_removals(Some(who))
        .propose_group_context_extensions(kept)
        .map_err(|_| Error::Rejected)?
        .load_psks(provider.storage())
        .map_err(|_| Error::Provider)?
        .build(provider.rand(), provider.crypto(), signer, |_| true)
        .map_err(|_| Error::Rejected)?
        .stage_commit(provider)
        .map_err(|_| Error::Rejected)?;
    change(provider, group, bundle.into_commit())
}

/// Removes the members at `departed`, who left the call and could read on until removed. It is not
/// an exclusion: the invitation stays, and the commit says so in its authenticated data. Pending,
/// as with [`add`].
///
/// # Errors
///
/// [`Error::NotAccepted`] for the own leaf; [`Error::Rejected`] if none is a member;
/// [`Error::Provider`].
pub fn clear<P: OpenMlsProvider>(
    provider: &P,
    signer: &impl Signer,
    group: &mut MlsGroup,
    departed: &[LeafNodeIndex],
) -> Result<Change, Error> {
    if departed.contains(&group.own_leaf_index()) {
        return Err(Error::NotAccepted);
    }
    let there: Vec<_> =
        departed.iter().copied().filter(|leaf| group.member_at(*leaf).is_some()).collect();
    if there.is_empty() {
        return Err(Error::Rejected);
    }
    let bundle = group
        .commit_builder()
        .propose_removals(there)
        .with_aad(DEPARTED.to_vec())
        .load_psks(provider.storage())
        .map_err(|_| Error::Provider)?
        .build(provider.rand(), provider.crypto(), signer, |_| true)
        .map_err(|_| Error::Rejected)?
        .stage_commit(provider)
        .map_err(|_| Error::Rejected)?;
    change(provider, group, bundle.into_commit())
}

/// Makes a new own key and starts a new epoch, so that a leaked key stops being useful (RFC 9420).
/// Pending, as with [`add`].
///
/// # Errors
///
/// [`Error::Rejected`] if the group cannot commit now; [`Error::Provider`].
pub fn refresh<P: OpenMlsProvider>(
    provider: &P,
    signer: &impl Signer,
    group: &mut MlsGroup,
) -> Result<Change, Error> {
    let bundle = group
        .commit_builder()
        .force_self_update(true)
        .load_psks(provider.storage())
        .map_err(|_| Error::Provider)?
        .build(provider.rand(), provider.crypto(), signer, |_| true)
        .map_err(|_| Error::Rejected)?
        .stage_commit(provider)
        .map_err(|_| Error::Rejected)?;
    change(provider, group, bundle.into_commit())
}

fn change<P: OpenMlsProvider>(
    provider: &P,
    group: &MlsGroup,
    commit: MlsMessageOut,
) -> Result<Change, Error> {
    let commit = commit.tls_serialize_detached().map_err(|_| Error::Provider)?;
    let delivery =
        delivery::submission(provider.crypto(), group, &commit).map_err(|_| Error::Provider)?;
    Ok(Change { commit, delivery })
}

/// Joins with a Welcome that includes the invitation.
///
/// A refused Welcome may have used up its key package: ask again with a new one.
///
/// # Errors
///
/// [`Error::TooLarge`], [`Error::Malformed`], [`Error::CannotOpen`], [`Error::NotBound`],
/// [`Error::NotFromOrganizer`], [`Error::OtherRoom`] and [`Error::Provider`].
pub fn join<P: OpenMlsProvider>(
    provider: &P,
    invitation: &Invitation,
    welcome: &[u8],
) -> Result<MlsGroup, Error> {
    join_batch(provider, invitation, welcome).map(|(group, _)| group)
}

/// Like [`join`], also returning the leaf that made the Welcome.
///
/// # Errors
///
/// As [`join`].
pub fn join_from<P: OpenMlsProvider>(
    provider: &P,
    invitation: &Invitation,
    welcome: &[u8],
) -> Result<(MlsGroup, LeafNodeIndex), Error> {
    join_checked(provider, invitation, welcome).map(|(group, _, sender)| (group, sender))
}

/// Like [`join`], also returning this member's place among those the Welcome admits, from 0. The
/// first of a batch in a crowd heals it. The order is not signed, so whoever carries the Welcome
/// can change who heals.
///
/// # Errors
///
/// As [`join`].
pub fn join_batch<P: OpenMlsProvider>(
    provider: &P,
    invitation: &Invitation,
    welcome: &[u8],
) -> Result<(MlsGroup, usize), Error> {
    join_checked(provider, invitation, welcome).map(|(group, place, _)| (group, place))
}

fn join_checked<P: OpenMlsProvider>(
    provider: &P,
    invitation: &Invitation,
    welcome: &[u8],
) -> Result<(MlsGroup, usize, LeafNodeIndex), Error> {
    if welcome.len() > MAX_WELCOME_BYTES {
        return Err(Error::TooLarge);
    }
    let mut padding = welcome;
    let message = MlsMessageIn::tls_deserialize(&mut padding).map_err(|_| Error::Malformed)?;
    if padding.iter().any(|byte| *byte != 0) {
        return Err(Error::Malformed);
    }
    let MlsMessageBodyIn::Welcome(welcome) = message.extract() else {
        return Err(Error::Malformed);
    };
    // Read before opening the Welcome, which uses up the package.
    let place = welcome
        .secrets()
        .iter()
        .position(|secrets| {
            let stored: Result<Option<KeyPackageBundle>, _> =
                provider.storage().key_package(&secrets.new_member());
            matches!(stored, Ok(Some(_)))
        })
        .ok_or(Error::CannotOpen)?;
    let name = psk(provider, invitation)?;
    let Psk::External(ours) = name.psk() else { return Err(Error::Provider) };
    let config = create_config();
    let opened = ProcessedWelcome::new_from_welcome(provider, config.join_config(), welcome)
        .map_err(|_| Error::CannotOpen)?;
    if !matches!(opened.psks(), [only] if is_ours(only, ours.psk_id())) {
        return Err(Error::NotBound);
    }
    let staged = opened.into_staged_welcome(provider, None).map_err(|_| Error::CannotOpen)?;
    let context = staged.group_context();
    if context.group_id().as_slice() != invitation.room().as_bytes()
        || context.ciphersuite() != SUITE
    {
        return Err(Error::OtherRoom);
    }
    read_policy(context.extensions())?;
    // The library has verified the Welcome's signature against this leaf.
    if let Some(organizer) = invitation.organizer() {
        let sender = staged.welcome_sender().map_err(|_| Error::Provider)?;
        if sender.signature_key().as_slice() != organizer {
            return Err(Error::NotFromOrganizer);
        }
    }
    let sender_leaf = staged.welcome_sender_index();
    let group = staged.into_group(provider).map_err(|_| Error::Provider)?;
    Ok((group, place, sender_leaf))
}

/// Parses a group message of the given content type, before the group processes it.
fn of_content(message: &[u8], content: ContentType) -> Result<ProtocolMessage, Error> {
    let message = MlsMessageIn::tls_deserialize_exact(message)
        .map_err(|_| Error::Malformed)?
        .try_into_protocol_message()
        .map_err(|_| Error::Malformed)?;
    if message.content_type() == content { Ok(message) } else { Err(Error::NotAccepted) }
}

/// Applies a commit from the delivery service if the room rules accept it. A refused commit
/// changes nothing, and other messages are refused.
///
/// # Errors
///
/// [`Error::TooLarge`], [`Error::Malformed`], [`Error::Rejected`], [`Error::FromOutside`],
/// [`Error::AddWithoutInvitation`], [`Error::NotAccepted`] and [`Error::Provider`].
pub fn receive_commit<P: OpenMlsProvider>(
    provider: &P,
    group: &mut MlsGroup,
    invitation: &Invitation,
    message: &[u8],
) -> Result<Applied, Error> {
    if message.len() > MAX_COMMIT_BYTES {
        return Err(Error::TooLarge);
    }
    let message = of_content(message, ContentType::Commit)?;
    let ours = psk(provider, invitation)?;
    let Psk::External(ours) = ours.psk() else { return Err(Error::Provider) };
    let processed = group.process_message(provider, message).map_err(|_| Error::Rejected)?;
    let &Sender::Member(by) = processed.sender() else {
        return Err(Error::FromOutside);
    };
    let departed = match processed.aad() {
        [] => false,
        marked if marked == DEPARTED => true,
        _ => return Err(Error::NotAccepted),
    };
    let ProcessedMessageContent::StagedCommitMessage(commit) = processed.into_content() else {
        return Err(Error::NotAccepted);
    };
    let proposed = check_commit(&commit, ours.psk_id())?;
    let added = commit.add_proposals().next().is_some();
    let removes = commit.remove_proposals().next().is_some();
    // A commit marked as removing departed members does nothing else.
    if departed && (added || !removes) {
        return Err(Error::NotAccepted);
    }
    let excluded = removes && !added && !departed;
    let current = read_settings(group.extensions())?;
    // The speakers list without the removed members.
    let after_removal: Option<Vec<Vec<u8>>> = current.speakers.as_ref().map(|keys| {
        let removed: Vec<Vec<u8>> = commit
            .remove_proposals()
            .filter_map(|queued| group.member_at(queued.remove_proposal().removed()))
            .map(|member| member.signature_key)
            .collect();
        keys.iter().filter(|key| !removed.contains(key)).cloned().collect()
    });
    // Settings change in two ways only: an exclusion turns approval on and keeps the speakers, and
    // the organizer changes the speakers in a commit that does nothing else.
    let by_the_organizer = invitation
        .organizer()
        .is_some_and(|organizer| group.member_at(by).is_some_and(|m| m.signature_key == organizer));
    let allowed = match &proposed {
        None => !excluded || (current.approval && after_removal == current.speakers),
        Some(new) if excluded => new.approval && new.speakers == after_removal,
        Some(new) => !added && !removes && by_the_organizer && new.approval == current.approval,
    };
    if !allowed {
        return Err(Error::NotAccepted);
    }
    // In an organizer's room only the organizer lets in and puts out.
    if let Some(organizer) = invitation.organizer()
        && (added || removes)
        && !group.member_at(by).is_some_and(|member| member.signature_key == organizer)
    {
        return Err(Error::NotAccepted);
    }
    let renewed = commit.update_path_leaf_node().is_some();
    let removed_us = commit.self_removed();
    // A pending commit that lost is void.
    group.clear_pending_commit(provider.storage()).map_err(|_| Error::Provider)?;
    group.merge_staged_commit(provider, *commit).map_err(|_| Error::Provider)?;
    Ok(Applied { by, added, renewed, excluded, removed_us })
}

/// Seals `bytes` as a group message padded to whole blocks.
///
/// # Errors
///
/// [`Error::TooLarge`]; [`Error::Rejected`] while a commit is pending or after removal.
pub fn say<P: OpenMlsProvider>(
    provider: &P,
    signer: &impl Signer,
    group: &mut MlsGroup,
    bytes: &[u8],
) -> Result<Vec<u8>, Error> {
    let message = group.create_message(provider, signer, bytes).map_err(|_| Error::Rejected)?;
    let sealed = message.tls_serialize_detached().map_err(|_| Error::Provider)?;
    if sealed.len() > MAX_SIGNAL_BYTES { Err(Error::TooLarge) } else { Ok(sealed) }
}

/// Opens a message of a member. Commits and proposals are refused: only the delivery service moves
/// the group.
///
/// # Errors
///
/// [`Error::TooLarge`], [`Error::Malformed`], [`Error::NotAccepted`], [`Error::Rejected`] (another
/// epoch, a replay, another group) and [`Error::FromOutside`].
pub fn hear<P: OpenMlsProvider>(
    provider: &P,
    group: &mut MlsGroup,
    message: &[u8],
) -> Result<Said, Error> {
    if message.len() > MAX_SIGNAL_BYTES {
        return Err(Error::TooLarge);
    }
    let message = of_content(message, ContentType::Application)?;
    let processed = group.process_message(provider, message).map_err(|_| Error::Rejected)?;
    let &Sender::Member(from) = processed.sender() else {
        return Err(Error::FromOutside);
    };
    let ProcessedMessageContent::ApplicationMessage(said) = processed.into_content() else {
        return Err(Error::NotAccepted);
    };
    Ok(Said { from, bytes: said.into_bytes() })
}

/// Checks that a commit only adds with the invitation, removes, refreshes keys or changes settings.
/// Returns the proposed settings, if any.
fn check_commit(commit: &StagedCommit, psk_name: &[u8]) -> Result<Option<Settings>, Error> {
    let mut adds = 0usize;
    let mut invited = 0usize;
    let mut settings = None;
    for queued in commit.queued_proposals() {
        match queued.proposal() {
            Proposal::Add(_) => adds += 1,
            Proposal::Update(_) | Proposal::Remove(_) | Proposal::SelfRemove => {}
            Proposal::PreSharedKey(proposal) if is_ours(proposal.psk(), psk_name) => invited += 1,
            Proposal::PreSharedKey(_) => return Err(Error::AddWithoutInvitation),
            Proposal::GroupContextExtensions(proposal) if settings.is_none() => {
                settings = Some(read_settings(proposal.extensions())?);
            }
            _ => return Err(Error::NotAccepted),
        }
    }
    if adds > 0 && invited == 0 { Err(Error::AddWithoutInvitation) } else { Ok(settings) }
}

/// Leaf of a returning member: one that asks with a key that already has a leaf and has proved
/// possession. It needs no approval; an excluded member has no leaf.
#[must_use]
pub fn returning(group: &MlsGroup, package: &KeyPackage) -> Option<LeafNodeIndex> {
    let key = package.leaf_node().signature_key().as_slice();
    let own = group.own_leaf_index();
    group
        .members()
        .find(|member| member.index != own && member.signature_key == key)
        .map(|m| m.index)
}

/// Name from the leaf credential, as the member chose it.
#[must_use]
pub fn name_in(credential: &Credential) -> String {
    BasicCredential::try_from(credential.clone()).map_or_else(
        |_| String::new(),
        |basic| String::from_utf8_lossy(basic.identity()).chars().take(MAX_NAME_CHARS).collect(),
    )
}

/// Name from the key package, as the member chose it.
#[must_use]
pub fn name_of(package: &KeyPackage) -> String {
    let credential = BasicCredential::try_from(package.leaf_node().credential().clone());
    credential.map_or_else(
        |_| String::new(),
        |basic| String::from_utf8_lossy(basic.identity()).chars().take(MAX_NAME_CHARS).collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use aes_gcm::aead::{Aead, Payload};
    use aes_gcm::{Aes256Gcm, KeyInit};
    use hkdf::Hkdf;
    use openmls_basic_credential::SignatureKeyPair;
    use openmls_libcrux_crypto::Provider;
    use quorum_invite::RANDOM_LEN;
    use sha2::Sha256;

    /// The derivations from the invitation match a second implementation.
    #[test]
    fn the_derivations_agree_with_a_second_implementation() {
        let provider = Provider::new().unwrap();
        let mut random = [0; RANDOM_LEN];
        for (i, byte) in random.iter_mut().enumerate() {
            *byte = u8::try_from(i * 5 % 256).unwrap();
        }
        let invitation = Invitation::new(&random);
        for (label, length) in [(REQUEST_LABEL, 32), (PSK_LABEL, 32), (NAME_LABEL, NAME_LEN)] {
            let ours = derive(&provider, &invitation, label, length).unwrap();
            let mut theirs = vec![0; length];
            Hkdf::<Sha256>::new(Some(invitation.room().as_bytes()), invitation.secret())
                .expand(label, &mut theirs)
                .unwrap();
            assert_eq!(*ours, theirs, "{}", String::from_utf8_lossy(label));
        }
        let [request, psk, name] = [REQUEST_LABEL, PSK_LABEL, NAME_LABEL]
            .map(|l| derive(&provider, &invitation, l, 32).unwrap());
        assert!(*request != *psk && *psk != *name && *request != *name, "labels separate the keys");
    }

    /// The speakers change only in a commit that does nothing else.
    #[test]
    fn the_word_is_not_given_in_a_commit_that_also_adds_a_member() {
        let party = |name: &str| {
            let provider = Provider::new().unwrap();
            let signer = SignatureKeyPair::new(SUITE.signature_algorithm()).unwrap();
            let credential = CredentialWithKey {
                credential: BasicCredential::new(name.as_bytes().to_vec()).into(),
                signature_key: signer.to_public_vec().into(),
            };
            (provider, signer, credential)
        };
        let (alice_p, alice_s, alice_c) = party("alice");
        let (bob_p, bob_s, bob_c) = party("bob");
        let (_, carol_s, carol_c) = party("carol");
        let link =
            Invitation::closed(&[1; RANDOM_LEN], alice_s.to_public_vec().try_into().unwrap());
        let mut alice = create(&alice_p, &alice_s, alice_c, &link).unwrap();
        let bob_package = key_package(&bob_p, &bob_s, bob_c, false).unwrap().key_package().clone();
        let addition = add(&alice_p, &alice_s, &mut alice, &link, bob_package).unwrap();
        alice.merge_pending_commit(&alice_p).unwrap();
        let mut bob = join(&bob_p, &link, &addition.welcome).unwrap();

        // The organizer lets carol in with the invitation, and in the same commit gives bob the word.
        let carol_package =
            key_package(&alice_p, &carol_s, carol_c, false).unwrap().key_package().clone();
        let kept = Settings { approval: true, speakers: Some(vec![bob_s.to_public_vec()]) };
        let bundle = alice
            .commit_builder()
            .propose_adds(Some(carol_package))
            .propose_psks(Some(psk(&alice_p, &link).unwrap()))
            .unwrap()
            .propose_group_context_extensions(settings_extensions(&kept).unwrap())
            .unwrap()
            .load_psks(alice_p.storage())
            .unwrap()
            .build(alice_p.rand(), alice_p.crypto(), &alice_s, |_| true)
            .unwrap()
            .stage_commit(&alice_p)
            .unwrap();
        let commit = bundle.into_commit().tls_serialize_detached().unwrap();
        assert_eq!(
            receive_commit(&bob_p, &mut bob, &link, &commit).unwrap_err(),
            Error::NotAccepted
        );
    }

    /// The name of the pre-shared key identifies a replaced invitation.
    #[test]
    fn the_pre_shared_key_has_another_name_for_another_invitation_of_the_room() {
        let provider = Provider::new().unwrap();
        let one = Invitation::new(&[3; RANDOM_LEN]);
        let other = one.replaced([4; SECRET_LEN].into());
        let name = |of| psk_name(&provider, of).unwrap();
        assert_ne!(name(&one), name(&other));
        assert_eq!(name(&one), name(&one));
    }

    /// The wire form of a request matches a second implementation, so that sealing and opening
    /// cannot change together unnoticed.
    #[test]
    fn a_request_opens_with_a_second_implementation() {
        let provider = Provider::new().unwrap();
        let invitation = Invitation::new(&[3; RANDOM_LEN]);
        let signer = SignatureKeyPair::new(SUITE.signature_algorithm()).unwrap();
        let credential = CredentialWithKey {
            credential: BasicCredential::new(b"bob".to_vec()).into(),
            signature_key: signer.to_public_vec().into(),
        };
        let package = KeyPackage::builder().build(SUITE, &provider, &signer, credential).unwrap();
        let challenge = [8; CHALLENGE_LEN];
        let request =
            seal_request(&provider, &signer, &invitation, &challenge, package.key_package())
                .unwrap();

        let room = invitation.room();
        let mut key = [0; 32];
        Hkdf::<Sha256>::new(Some(room.as_bytes()), invitation.secret())
            .expand(b"quorum join request v2", &mut key)
            .unwrap();
        let aad = [&b"quorum join request v2"[..], room.as_bytes()].concat();
        let (nonce, sealed) = request.split_at(12);
        let nonce: [u8; 12] = nonce.try_into().unwrap();
        let plain = Aes256Gcm::new(&key.into())
            .decrypt(&nonce.into(), Payload { msg: sealed, aad: &aad })
            .unwrap();
        let encoded = package.key_package().tls_serialize_detached().unwrap();
        let (said, rest) = plain.split_at(16);
        let (proof, rest) = rest.split_at(64);
        assert_eq!(said, &challenge[..]);
        let (inside, padding) = rest.split_at(encoded.len());
        assert_eq!(inside, encoded);
        assert!(padding.iter().all(|byte| *byte == 0));
        assert_eq!(request.len() % 1024, 0);
        // Proof checked by the second implementation.
        let signed = [&b"quorum possession v1"[..], room.as_bytes(), &challenge, &encoded].concat();
        let key: [u8; 32] = signer.to_public_vec().try_into().unwrap();
        let key = ed25519_dalek::VerifyingKey::from_bytes(&key).unwrap();
        let proof = ed25519_dalek::Signature::from_slice(proof).unwrap();
        assert!(ed25519_dalek::Verifier::verify(&key, &signed, &proof).is_ok());
    }

    /// A proof holds for one challenge only.
    #[test]
    fn a_proof_made_for_one_challenge_does_not_serve_another() {
        let provider = Provider::new().unwrap();
        let invitation = Invitation::new(&[3; RANDOM_LEN]);
        let signer = SignatureKeyPair::new(SUITE.signature_algorithm()).unwrap();
        let credential = CredentialWithKey {
            credential: BasicCredential::new(b"bob".to_vec()).into(),
            signature_key: signer.to_public_vec().into(),
        };
        let package = key_package(&provider, &signer, credential, false).unwrap();
        let mut challenges = Challenges::new();
        let first = challenges.give(&provider, 0).unwrap();
        let second = challenges.give(&provider, 0).unwrap();
        let request =
            seal_request(&provider, &signer, &invitation, &first, package.key_package()).unwrap();

        let key = derive(&provider, &invitation, REQUEST_LABEL, 32).unwrap();
        let aad = request_aad(&invitation);
        let (nonce, sealed) = request.split_at(NONCE_LEN);
        let mut plain =
            provider.crypto().aead_decrypt(AeadType::Aes256Gcm, &key, sealed, nonce, &aad).unwrap();
        plain[..CHALLENGE_LEN].copy_from_slice(&second);
        let resealed =
            provider.crypto().aead_encrypt(AeadType::Aes256Gcm, &key, &plain, nonce, &aad).unwrap();
        let again = [nonce, &resealed].concat();
        let got = open_request(&provider, &invitation, &mut challenges, 0, &again);
        assert_eq!(got.map(|_| ()), Err(Error::BadKeyPackage));
        assert!(open_request(&provider, &invitation, &mut challenges, 0, &request).is_ok());
    }
}
