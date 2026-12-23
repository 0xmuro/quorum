// SPDX-License-Identifier: AGPL-3.0-only
//! The right to advance a room at the delivery service (modelled in `formal/delivery.spthy`).
//!
//! Commits are encrypted, so the service cannot judge them, and link passes are held by non-members
//! too. So each epoch has a signing key that members derive from the group: a commit is
//! accepted only if signed with the key of the epoch it leaves, and the signature names the key of
//! the next. The service holds only public keys and learns that a member of the epoch sent
//! something, not which.
//!
//! The signed bytes are fixed here and in `spec/test-vectors/delivery.json`, which the server also
//! reads.

use openmls::group::MlsGroup;
use openmls_traits::crypto::OpenMlsCrypto;
use quorum_proto::RoomId;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

/// Exporter label of the keys (RFC 9420 §8.5).
const EXPORTER_LABEL: &str = "quorum delivery v1";
const CLAIM: &[u8] = b"quorum claim v1";
const COMMIT: &[u8] = b"quorum commit v1";
const WELCOME: &[u8] = b"quorum welcome v1";
const GATE: &[u8] = b"quorum gate v1";
const TICKET_REQUEST: &[u8] = b"quorum relay ticket request v1";
const PUT_OUT: &[u8] = b"quorum put out v1";

/// Public delivery key length.
pub const PUBLIC_KEY_LEN: usize = 32;

/// Delivery signature length.
pub const SIGNATURE_LEN: usize = 64;

/// Why a delivery key could not be derived or used.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// Not a member of the group (any more), or no pending commit.
    #[error("the group has no such epoch for this member")]
    NoEpoch,
    /// The cryptographic provider failed.
    #[error("the cryptographic provider failed")]
    Provider,
}

/// Delivery key of one epoch.
pub struct DeliveryKey {
    secret: Zeroizing<[u8; 32]>,
    public: [u8; PUBLIC_KEY_LEN],
}

impl core::fmt::Debug for DeliveryKey {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("DeliveryKey").finish_non_exhaustive()
    }
}

/// What the service is told about a commit.
#[derive(Debug)]
pub struct Submission {
    /// Epoch the commit leaves.
    pub from_epoch: u64,
    /// Delivery key of the next epoch.
    pub next_key: [u8; PUBLIC_KEY_LEN],
    /// Signature by the key of the left epoch, over these fields and the commit.
    pub signature: [u8; SIGNATURE_LEN],
    /// Key of the next epoch, for what follows acceptance (a Welcome).
    pub next: DeliveryKey,
}

impl DeliveryKey {
    fn from_exported(secret: &[u8]) -> Result<Self, Error> {
        let secret: [u8; 32] = secret.try_into().map_err(|_| Error::Provider)?;
        let secret = Zeroizing::new(secret);
        let mut public = [0; PUBLIC_KEY_LEN];
        libcrux_ed25519::secret_to_public(&mut public, &secret);
        Ok(Self { secret, public })
    }

    /// Key of the group's current epoch.
    ///
    /// # Errors
    ///
    /// [`Error::NoEpoch`] once out of the group, [`Error::Provider`].
    pub fn current(crypto: &impl OpenMlsCrypto, group: &MlsGroup) -> Result<Self, Error> {
        let room = group.group_id().as_slice();
        let exported =
            group.export_secret(crypto, EXPORTER_LABEL, room, 32).map_err(|_| Error::NoEpoch)?;
        Self::from_exported(exported.as_slice())
    }

    /// Public key, which the service keeps for the epoch.
    #[must_use]
    pub const fn public(&self) -> &[u8; PUBLIC_KEY_LEN] {
        &self.public
    }

    fn sign(&self, message: &[u8]) -> Result<[u8; SIGNATURE_LEN], Error> {
        libcrux_ed25519::sign(message, &self.secret).map_err(|_| Error::Provider)
    }

    /// Claims an unheld room in this epoch.
    ///
    /// # Errors
    ///
    /// [`Error::Provider`].
    pub fn claim(&self, room: RoomId, epoch: u64) -> Result<[u8; SIGNATURE_LEN], Error> {
        self.sign(&claim_message(room, epoch, &self.public))
    }

    /// Asks the service to hold newcomers until a member admits them.
    ///
    /// # Errors
    ///
    /// [`Error::Provider`].
    pub fn gate(&self, room: RoomId, epoch: u64) -> Result<[u8; SIGNATURE_LEN], Error> {
        self.sign(&gate_message(room, epoch))
    }

    /// Requests a relay ticket for the connection with certificate SHA-256 `fingerprint`; only a
    /// member of the epoch can sign it.
    ///
    /// # Errors
    ///
    /// [`Error::Provider`].
    pub fn relay_ticket(
        &self,
        room: RoomId,
        epoch: u64,
        fingerprint: &[u8; 32],
    ) -> Result<[u8; SIGNATURE_LEN], Error> {
        self.sign(&ticket_request_message(room, epoch, fingerprint))
    }

    /// Asks the service to remove server member `member`, already removed from the group. Only a
    /// member of the epoch can sign it, which the removed one no longer is.
    ///
    /// # Errors
    ///
    /// [`Error::Provider`].
    pub fn put_out(
        &self,
        room: RoomId,
        epoch: u64,
        member: u32,
    ) -> Result<[u8; SIGNATURE_LEN], Error> {
        self.sign(&put_out_message(room, epoch, member))
    }

    /// Signs a Welcome stored with the service.
    ///
    /// # Errors
    ///
    /// [`Error::Provider`].
    pub fn welcome(
        &self,
        room: RoomId,
        epoch: u64,
        welcome_id: &[u8; 16],
        welcome: &[u8],
    ) -> Result<[u8; SIGNATURE_LEN], Error> {
        self.sign(&welcome_message(room, epoch, welcome_id, welcome))
    }
}

/// What the service is told about the pending commit of `group`; call before merging.
///
/// # Errors
///
/// [`Error::NoEpoch`] without a pending commit or if it removes this member, [`Error::Provider`].
pub fn submission(
    crypto: &impl OpenMlsCrypto,
    group: &MlsGroup,
    commit: &[u8],
) -> Result<Submission, Error> {
    let pending = group.pending_commit().ok_or(Error::NoEpoch)?;
    let room_bytes = group.group_id().as_slice();
    let room = RoomId::from_bytes(room_bytes.try_into().map_err(|_| Error::NoEpoch)?);
    let exported = pending
        .export_secret(crypto, EXPORTER_LABEL, room_bytes, 32)
        .map_err(|_| Error::NoEpoch)?;
    let next = DeliveryKey::from_exported(exported.as_slice())?;
    let now = DeliveryKey::current(crypto, group)?;
    let from_epoch = group.epoch().as_u64();
    let signature = now.sign(&commit_message(room, from_epoch, &next.public, commit))?;
    Ok(Submission { from_epoch, next_key: next.public, signature, next })
}

/// Signed bytes of a room claim.
#[must_use]
pub fn claim_message(room: RoomId, epoch: u64, key: &[u8; PUBLIC_KEY_LEN]) -> Vec<u8> {
    [CLAIM, room.as_bytes(), &epoch.to_be_bytes(), key].concat()
}

/// Signed bytes of a commit submission.
#[must_use]
pub fn commit_message(
    room: RoomId,
    from_epoch: u64,
    next_key: &[u8; PUBLIC_KEY_LEN],
    commit: &[u8],
) -> Vec<u8> {
    let digest = Sha256::digest(commit);
    [COMMIT, room.as_bytes(), &from_epoch.to_be_bytes(), next_key, &digest].concat()
}

/// Signed bytes of a request to hold newcomers.
#[must_use]
pub fn gate_message(room: RoomId, epoch: u64) -> Vec<u8> {
    [GATE, room.as_bytes(), &epoch.to_be_bytes()].concat()
}

/// Signed bytes of a relay ticket request: room, epoch and certificate.
#[must_use]
pub fn ticket_request_message(room: RoomId, epoch: u64, fingerprint: &[u8; 32]) -> Vec<u8> {
    [TICKET_REQUEST, room.as_bytes(), &epoch.to_be_bytes(), fingerprint].concat()
}

/// Signed bytes of a member removal request: room, epoch and server member number.
#[must_use]
pub fn put_out_message(room: RoomId, epoch: u64, member: u32) -> Vec<u8> {
    [PUT_OUT, room.as_bytes(), &epoch.to_be_bytes(), &member.to_be_bytes()].concat()
}

/// Signed bytes of a stored Welcome.
#[must_use]
pub fn welcome_message(room: RoomId, epoch: u64, welcome_id: &[u8; 16], welcome: &[u8]) -> Vec<u8> {
    let digest = Sha256::digest(welcome);
    [WELCOME, room.as_bytes(), &epoch.to_be_bytes(), welcome_id, &digest].concat()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    use serde_json::Value;

    fn vectors() -> Value {
        serde_json::from_str(include_str!("../../../spec/test-vectors/delivery.json")).unwrap()
    }

    fn bytes(value: &Value, field: &str) -> Vec<u8> {
        let text = value[field].as_str().unwrap().as_bytes();
        let byte = |pair: &[u8]| u8::from_str_radix(core::str::from_utf8(pair).unwrap(), 16);
        text.chunks(2).map(|pair| byte(pair).unwrap()).collect()
    }

    /// One key signs every message kind, and kinds differ only by label prefix, so no label may
    /// begin another.
    #[test]
    fn no_label_begins_another_so_no_kind_of_message_is_another() {
        let labels = [CLAIM, COMMIT, WELCOME, GATE, TICKET_REQUEST, PUT_OUT];
        for (at, one) in labels.iter().enumerate() {
            for (other_at, other) in labels.iter().enumerate() {
                assert!(
                    at == other_at || !other.starts_with(one),
                    "{:?} begins {:?}",
                    String::from_utf8_lossy(one),
                    String::from_utf8_lossy(other)
                );
            }
        }
    }

    /// The shared vectors come from the server's runtime (OTP). This and a third implementation
    /// produce the same keys and signatures, since the server verifies client signatures.
    #[test]
    fn three_implementations_agree_on_keys_and_signatures() {
        let vectors = vectors();
        let cases = vectors["cases"].as_array().unwrap();
        assert!(cases.len() >= 3, "a file that stops being read must not pass");
        for case in cases {
            let secret: [u8; 32] = bytes(case, "secret").try_into().unwrap();
            let key = DeliveryKey::from_exported(&secret).unwrap();
            let theirs = SigningKey::from_bytes(&secret);
            assert_eq!(key.public().to_vec(), bytes(case, "public"));
            assert_eq!(theirs.verifying_key().to_bytes(), *key.public());

            let room = RoomId::from_bytes(bytes(case, "room").try_into().unwrap());
            let epoch = case["epoch"].as_u64().unwrap();
            let next: [u8; 32] = bytes(case, "next_key").try_into().unwrap();
            let id: [u8; 16] = bytes(case, "welcome_id").try_into().unwrap();
            let (commit, welcome) = (bytes(case, "commit"), bytes(case, "welcome"));
            let fingerprint: [u8; 32] = bytes(case, "ticket_fingerprint").try_into().unwrap();
            let ticket_message = ticket_request_message(room, epoch, &fingerprint);
            let out = u32::try_from(case["put_out_member"].as_u64().unwrap()).unwrap();

            for (message, ours, field) in [
                (
                    claim_message(room, epoch, key.public()),
                    key.claim(room, epoch).unwrap(),
                    "claim",
                ),
                (
                    commit_message(room, epoch, &next, &commit),
                    key.sign(&commit_message(room, epoch, &next, &commit)).unwrap(),
                    "commit_signature",
                ),
                (
                    welcome_message(room, epoch, &id, &welcome),
                    key.welcome(room, epoch, &id, &welcome).unwrap(),
                    "welcome_signature",
                ),
                (gate_message(room, epoch), key.gate(room, epoch).unwrap(), "gate_signature"),
                (
                    ticket_message,
                    key.relay_ticket(room, epoch, &fingerprint).unwrap(),
                    "ticket_request_signature",
                ),
                (
                    put_out_message(room, epoch, out),
                    key.put_out(room, epoch, out).unwrap(),
                    "put_out_signature",
                ),
            ] {
                assert_eq!(ours.to_vec(), bytes(case, field), "{field}");
                assert_eq!(theirs.sign(&message).to_bytes(), ours, "{field}");
            }
        }
    }

    #[test]
    fn a_key_is_never_printed() {
        let key = DeliveryKey::from_exported(&[0x5a; 32]).unwrap();
        let printed = format!("{key:?}");
        assert!(printed.starts_with("DeliveryKey"), "{printed}");
        assert!(!printed.contains("5a") && !printed.contains("90"), "{printed}");
        assert!(DeliveryKey::from_exported(&[0; 31]).is_err());
    }
}
