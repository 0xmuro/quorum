// SPDX-License-Identifier: AGPL-3.0-only
//! Invitation link of a room: `/r/<room>#<fragment>`.
//!
//! The fragment never reaches a server. A closed room link also names the organizer's public
//! key, from which the room also follows; only the organizer hosts it.
//!
//! It holds two independent random secrets:
//!
//! * the access secret opens the room at the control server, which learns it; the room id
//!   follows from it, so the server stores nothing to check it;
//! * the invitation secret admits to the conversation and no server sees it. Removing somebody
//!   changes neither: the room starts requiring approval.
//!
//! Nothing here encrypts or prints; `Debug` shows neither secret.

use base64ct::{Base64UrlUnpadded, Encoding};
use core::fmt;
use quorum_proto::RoomId;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

/// Access secret length.
pub const ACCESS_LEN: usize = 16;

/// Invitation secret length.
pub const SECRET_LEN: usize = 32;

/// Random bytes of a new invitation.
pub const RANDOM_LEN: usize = ACCESS_LEN + SECRET_LEN;

/// Organizer public key length.
pub const ORGANIZER_LEN: usize = 32;

const VERSION: u8 = 1;
/// Version of a closed room link: the two secrets, then the organizer's key.
const CLOSED: u8 = 2;
/// Longer fragments are refused unread.
const MAX_FRAGMENT_CHARS: usize = 512;
const ROOM_LABEL: &[u8] = b"quorum room v1";
const CLOSED_ROOM_LABEL: &[u8] = b"quorum room v2";
const HOST_LABEL: &[u8] = b"quorum host v1";

/// Why a fragment is not an invitation. Never quotes the input.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum LinkError {
    /// No fragment.
    #[error("the link carries no invitation")]
    Empty,
    /// Damaged or not an invitation.
    #[error("the invitation in the link is damaged")]
    Malformed,
    /// Written by a newer version.
    #[error("the link is of a version this program does not know")]
    UnknownVersion,
}

/// What a link invites to.
pub struct Invitation {
    access: Zeroizing<[u8; ACCESS_LEN]>,
    secret: Zeroizing<[u8; SECRET_LEN]>,
    organizer: Option<[u8; ORGANIZER_LEN]>,
}

impl fmt::Debug for Invitation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Invitation").field("room", &self.room()).finish_non_exhaustive()
    }
}

impl Invitation {
    /// A new invitation to a new room, from secure random bytes.
    #[must_use]
    pub fn new(random: &[u8; RANDOM_LEN]) -> Self {
        let mut access = Zeroizing::new([0; ACCESS_LEN]);
        let mut secret = Zeroizing::new([0; SECRET_LEN]);
        let (first, rest) = random.split_at(ACCESS_LEN);
        access.copy_from_slice(first);
        secret.copy_from_slice(rest);
        Self { access, secret, organizer: None }
    }

    /// A new invitation to a new closed room, hosted only by the holder of `organizer`'s private
    /// key.
    #[must_use]
    pub fn closed(random: &[u8; RANDOM_LEN], organizer: [u8; ORGANIZER_LEN]) -> Self {
        Self { organizer: Some(organizer), ..Self::new(random) }
    }

    /// Organizer's public key of a closed room link.
    #[must_use]
    pub const fn organizer(&self) -> Option<&[u8; ORGANIZER_LEN]> {
        self.organizer.as_ref()
    }

    /// What the organizer of a closed room signs to prove itself to the server; `None` for an open
    /// room.
    #[must_use]
    pub fn host_message(&self) -> Option<Vec<u8>> {
        self.organizer.map(|_| [HOST_LABEL, self.room().as_bytes()].concat())
    }

    /// Encoded organizer key; empty for an open room.
    fn named(&self) -> &[u8] {
        self.organizer.as_ref().map_or(&[], |key| key)
    }

    /// The same room with another invitation secret, like a non-current link. The program never
    /// replaces a secret.
    #[must_use]
    pub fn replaced(&self, secret: Zeroizing<[u8; SECRET_LEN]>) -> Self {
        Self { access: self.access.clone(), secret, organizer: self.organizer }
    }

    /// Parses a link fragment, with or without `#`.
    ///
    /// # Errors
    ///
    /// [`LinkError`]. Each invitation has exactly one spelling.
    pub fn parse(fragment: &str) -> Result<Self, LinkError> {
        let text = fragment.strip_prefix('#').unwrap_or(fragment);
        if text.is_empty() {
            return Err(LinkError::Empty);
        }
        if text.len() > MAX_FRAGMENT_CHARS {
            return Err(LinkError::Malformed);
        }
        let mut buffer = Zeroizing::new([0; MAX_FRAGMENT_CHARS]);
        let bytes = Base64UrlUnpadded::decode(text, buffer.as_mut_slice())
            .map_err(|_| LinkError::Malformed)?;
        let (&version, rest) = bytes.split_first().ok_or(LinkError::Malformed)?;
        let invitation = match version {
            VERSION => Self::new(rest.try_into().map_err(|_| LinkError::Malformed)?),
            CLOSED => {
                let (random, organizer) =
                    rest.split_at_checked(RANDOM_LEN).ok_or(LinkError::Malformed)?;
                Self::closed(
                    random.try_into().map_err(|_| LinkError::Malformed)?,
                    organizer.try_into().map_err(|_| LinkError::Malformed)?,
                )
            }
            _ => return Err(LinkError::UnknownVersion),
        };
        // Unused bits of the last character would allow a second spelling.
        if invitation.fragment().as_str() == text {
            Ok(invitation)
        } else {
            Err(LinkError::Malformed)
        }
    }

    /// The fragment, without `#`.
    #[must_use]
    pub fn fragment(&self) -> Zeroizing<String> {
        let version = if self.organizer.is_some() { CLOSED } else { VERSION };
        // Built at final size, since a growing buffer would leave copies of the secrets.
        let parts = [&[version][..], self.access.as_slice(), self.secret.as_slice(), self.named()];
        let bytes = Zeroizing::new(parts.concat());
        Zeroizing::new(Base64UrlUnpadded::encode_string(&bytes))
    }

    /// Room of the invitation, derived from the access secret and, if closed, the organizer's key.
    #[must_use]
    pub fn room(&self) -> RoomId {
        let label = if self.organizer.is_some() { CLOSED_ROOM_LABEL } else { ROOM_LABEL };
        let mut hash = Sha256::new().chain_update(label).chain_update(*self.access);
        if let Some(organizer) = &self.organizer {
            hash.update(organizer);
        }
        let digest = hash.finalize();
        let mut room = [0; 16];
        for (to, from) in room.iter_mut().zip(digest.iter()) {
            *to = *from;
        }
        RoomId::from_bytes(room)
    }

    /// What the control server is shown on entry: the access secret and, if closed, the organizer's
    /// key.
    #[must_use]
    pub fn access_pass(&self) -> Zeroizing<String> {
        let bytes = Zeroizing::new([self.access.as_slice(), self.named()].concat());
        Zeroizing::new(Base64UrlUnpadded::encode_string(&bytes))
    }

    /// The invitation secret. Keep the borrow short, as every use risks a leak.
    #[must_use]
    pub fn secret(&self) -> &[u8; SECRET_LEN] {
        &self.secret
    }
}
