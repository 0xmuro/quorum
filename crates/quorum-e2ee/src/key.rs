// SPDX-License-Identifier: AGPL-3.0-only
//! Keys, and encryption and decryption of one frame.
//!
//! Key derivation and frame protection allocate nothing: the expanded cipher lives in [`FrameKey`],
//! the nonce and additional data on the stack.

use crate::replay::ReplayWindow;
use crate::{Error, Header, MAX_HEADER_LEN};
use aes_gcm::aead::{Nonce, Tag};
use aes_gcm::{AeadInOut, Aes128Gcm, Aes256Gcm, KeyInit};
use core::ops::Range;
use hkdf::Hkdf;
use sha2::{Sha256, Sha512};
use zeroize::Zeroizing;

/// Authentication tag length at the end of each frame.
pub const TAG_LEN: usize = 16;

/// Maximum metadata length; it is copied to the stack next to the header.
pub const MAX_METADATA_LEN: usize = 256;

const NONCE_LEN: usize = 12;
const AAD_CAPACITY: usize = MAX_HEADER_LEN + MAX_METADATA_LEN;
// The additional data buffer is exactly a header and the longest metadata. The assertion also makes
// a mutation of the expression fail to compile.
const _: () = assert!(AAD_CAPACITY == 17 + 256);
const LABEL: &[u8] = b"SFrame 1.0 Secret ";

/// RFC 9605 §4.5 cipher suites implemented here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CipherSuite {
    /// `AES_128_GCM_SHA256_128` (code point `0x0004`).
    AesGcm128Sha256,
    /// `AES_256_GCM_SHA512_128` (code point `0x0005`).
    AesGcm256Sha512,
}

impl CipherSuite {
    /// Wire code point.
    #[must_use]
    pub const fn code(self) -> u16 {
        match self {
            Self::AesGcm128Sha256 => 0x0004,
            Self::AesGcm256Sha512 => 0x0005,
        }
    }

    /// AEAD key length, also the length of the MLS-exported base key (`Nk`).
    #[must_use]
    pub const fn key_len(self) -> usize {
        match self {
            Self::AesGcm128Sha256 => 16,
            Self::AesGcm256Sha512 => 32,
        }
    }

    /// Parses a code point.
    ///
    /// # Errors
    ///
    /// [`Error::UnsupportedSuite`] for any other value, including the RFC's AES-CTR suites.
    pub const fn from_code(code: u16) -> Result<Self, Error> {
        match code {
            0x0004 => Ok(Self::AesGcm128Sha256),
            0x0005 => Ok(Self::AesGcm256Sha512),
            other => Err(Error::UnsupportedSuite(other)),
        }
    }
}

/// Expanded cipher, so round keys are computed once per key.
enum Cipher {
    Aes128(Aes128Gcm),
    Aes256(Aes256Gcm),
}

/// Key of one key id; encrypts and decrypts its frames. Zeroized on drop.
pub struct FrameKey {
    suite: CipherSuite,
    kid: u64,
    cipher: Cipher,
    salt: Zeroizing<[u8; NONCE_LEN]>,
}

impl core::fmt::Debug for FrameKey {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("FrameKey")
            .field("suite", &self.suite)
            .field("kid", &self.kid)
            .finish_non_exhaustive()
    }
}

/// Derived key and salt, zeroized on drop.
type Derived<const KEY: usize> = (Zeroizing<[u8; KEY]>, Zeroizing<[u8; NONCE_LEN]>);

/// HKDF-Extract with an empty salt, then Expand to key and salt (RFC 9605 §4.4.2).
fn expand<const KEY: usize>(
    suite: CipherSuite,
    kid: u64,
    base_key: &[u8],
) -> Result<Derived<KEY>, Error> {
    let mut key = Zeroizing::new([0u8; KEY]);
    let mut salt = Zeroizing::new([0u8; NONCE_LEN]);
    let kid = kid.to_be_bytes();
    let suite_code = suite.code().to_be_bytes();
    let key_info: [&[u8]; 4] = [LABEL, b"key ", &kid, &suite_code];
    let salt_info: [&[u8]; 4] = [LABEL, b"salt ", &kid, &suite_code];
    match suite {
        CipherSuite::AesGcm128Sha256 => {
            let hkdf = Hkdf::<Sha256>::new(Some(&[]), base_key);
            hkdf.expand_multi_info(&key_info, key.as_mut_slice())
                .map_err(|_| Error::KeyDerivation)?;
            hkdf.expand_multi_info(&salt_info, salt.as_mut_slice())
                .map_err(|_| Error::KeyDerivation)?;
        }
        CipherSuite::AesGcm256Sha512 => {
            let hkdf = Hkdf::<Sha512>::new(Some(&[]), base_key);
            hkdf.expand_multi_info(&key_info, key.as_mut_slice())
                .map_err(|_| Error::KeyDerivation)?;
            hkdf.expand_multi_info(&salt_info, salt.as_mut_slice())
                .map_err(|_| Error::KeyDerivation)?;
        }
    }
    Ok((key, salt))
}

impl FrameKey {
    /// Derives the key of `kid` from the shared `base_key` of the MLS exporter (RFC 9605 §4.4.2).
    ///
    /// # Errors
    ///
    /// [`Error::KeyDerivation`] if derivation fails.
    pub fn derive(suite: CipherSuite, kid: u64, base_key: &[u8]) -> Result<Self, Error> {
        let cipher = match suite {
            CipherSuite::AesGcm128Sha256 => {
                let (key, salt) = expand::<16>(suite, kid, base_key)?;
                let cipher =
                    Aes128Gcm::new_from_slice(key.as_slice()).map_err(|_| Error::KeyDerivation)?;
                (Cipher::Aes128(cipher), salt)
            }
            CipherSuite::AesGcm256Sha512 => {
                let (key, salt) = expand::<32>(suite, kid, base_key)?;
                let cipher =
                    Aes256Gcm::new_from_slice(key.as_slice()).map_err(|_| Error::KeyDerivation)?;
                (Cipher::Aes256(cipher), salt)
            }
        };
        Ok(Self { suite, kid, cipher: cipher.0, salt: cipher.1 })
    }

    /// Key id of this key.
    #[must_use]
    pub const fn kid(&self) -> u64 {
        self.kid
    }

    /// Cipher suite.
    #[must_use]
    pub const fn suite(&self) -> CipherSuite {
        self.suite
    }

    /// Header length for `counter`: the offset of the plaintext passed to
    /// [`FrameKey::encrypt_in_place`].
    #[must_use]
    pub const fn header_len(&self, counter: u64) -> usize {
        Header::new(self.kid, counter).encoded_len()
    }

    /// Salt XOR right-aligned counter (RFC 9605 §4.4.3).
    fn nonce(&self, counter: u64) -> [u8; NONCE_LEN] {
        let mut nonce = *self.salt;
        for (slot, byte) in nonce.iter_mut().rev().zip(counter.to_le_bytes()) {
            *slot ^= byte;
        }
        nonce
    }

    /// Header and metadata concatenated: the AEAD additional data.
    fn aad<'a>(
        header: &Header,
        metadata: &[u8],
        buffer: &'a mut [u8; AAD_CAPACITY],
    ) -> Result<&'a [u8], Error> {
        if metadata.len() > MAX_METADATA_LEN {
            return Err(Error::MetadataTooLong);
        }
        let header_len = header.encode(buffer)?;
        let total = header_len + metadata.len();
        buffer.get_mut(header_len..total).ok_or(Error::MetadataTooLong)?.copy_from_slice(metadata);
        buffer.get(..total).ok_or(Error::MetadataTooLong)
    }

    /// Encrypts a frame in place.
    ///
    /// The plaintext of `plaintext_len` bytes must start at [`FrameKey::header_len`]. The header is
    /// written before it and the tag after; returns the frame length. `metadata` is authenticated,
    /// not sent. A counter must never repeat for a key; [`Sender`] counts for the caller.
    ///
    /// # Errors
    ///
    /// [`Error::BufferTooSmall`], [`Error::MetadataTooLong`], or [`Error::AuthenticationFailed`] if
    /// the cipher refuses.
    pub fn encrypt_in_place(
        &self,
        counter: u64,
        metadata: &[u8],
        frame: &mut [u8],
        plaintext_len: usize,
    ) -> Result<usize, Error> {
        let header = Header::new(self.kid, counter);
        let header_len = header.encoded_len();
        let body_end = header_len.checked_add(plaintext_len).ok_or(Error::BufferTooSmall)?;
        let total = body_end.checked_add(TAG_LEN).ok_or(Error::BufferTooSmall)?;
        let frame = frame.get_mut(..total).ok_or(Error::BufferTooSmall)?;

        let mut aad_buffer = [0u8; AAD_CAPACITY];
        let aad = Self::aad(&header, metadata, &mut aad_buffer)?;
        let (head, rest) = frame.split_at_mut(header_len);
        head.copy_from_slice(aad.get(..header_len).ok_or(Error::BufferTooSmall)?);
        let (body, tag_out) = rest.split_at_mut(plaintext_len);

        let nonce = self.nonce(counter);
        let tag = match &self.cipher {
            Cipher::Aes128(cipher) => seal(cipher, &nonce, aad, body)?,
            Cipher::Aes256(cipher) => seal(cipher, &nonce, aad, body)?,
        };
        tag_out.copy_from_slice(&tag);
        Ok(total)
    }

    /// Decrypts a frame in place and returns where the plaintext is.
    ///
    /// # Errors
    ///
    /// [`Error::BadHeader`], [`Error::FrameTooShort`], [`Error::WrongKeyId`],
    /// [`Error::MetadataTooLong`], or [`Error::AuthenticationFailed`] for a tag that does not
    /// verify. On error the plaintext must not be used.
    pub fn decrypt_in_place(&self, metadata: &[u8], frame: &mut [u8]) -> Result<Decrypted, Error> {
        let (header, header_len) = Header::decode(frame)?;
        if header.kid != self.kid {
            return Err(Error::WrongKeyId);
        }
        let body_end = frame.len().checked_sub(TAG_LEN).ok_or(Error::FrameTooShort)?;
        if body_end < header_len {
            return Err(Error::FrameTooShort);
        }
        if metadata.len() > MAX_METADATA_LEN {
            return Err(Error::MetadataTooLong);
        }

        // The header bytes exactly as received are authenticated.
        let mut aad = [0u8; AAD_CAPACITY];
        let head = frame.get(..header_len).ok_or(Error::BadHeader)?;
        aad.get_mut(..header_len).ok_or(Error::BadHeader)?.copy_from_slice(head);
        let aad_len = header_len + metadata.len();
        aad.get_mut(header_len..aad_len).ok_or(Error::MetadataTooLong)?.copy_from_slice(metadata);
        let aad = aad.get(..aad_len).ok_or(Error::MetadataTooLong)?;

        let (front, tag) = frame.split_at_mut(body_end);
        let body = front.get_mut(header_len..).ok_or(Error::FrameTooShort)?;
        let nonce = self.nonce(header.counter);
        match &self.cipher {
            Cipher::Aes128(cipher) => open(cipher, &nonce, aad, body, tag)?,
            Cipher::Aes256(cipher) => open(cipher, &nonce, aad, body, tag)?,
        }
        Ok(Decrypted { plaintext: header_len..body_end, counter: header.counter })
    }
}

fn seal<C: AeadInOut>(
    cipher: &C,
    nonce: &[u8; NONCE_LEN],
    aad: &[u8],
    body: &mut [u8],
) -> Result<Tag<C>, Error> {
    let nonce = Nonce::<C>::try_from(nonce.as_slice()).map_err(|_| Error::AuthenticationFailed)?;
    cipher.encrypt_inout_detached(&nonce, aad, body.into()).map_err(|_| Error::AuthenticationFailed)
}

fn open<C: AeadInOut>(
    cipher: &C,
    nonce: &[u8; NONCE_LEN],
    aad: &[u8],
    body: &mut [u8],
    tag: &[u8],
) -> Result<(), Error> {
    let nonce = Nonce::<C>::try_from(nonce.as_slice()).map_err(|_| Error::AuthenticationFailed)?;
    let tag = Tag::<C>::try_from(tag).map_err(|_| Error::FrameTooShort)?;
    cipher
        .decrypt_inout_detached(&nonce, aad, body.into(), &tag)
        .map_err(|_| Error::AuthenticationFailed)
}

/// Plaintext position and counter of a decrypted frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decrypted {
    /// Plaintext range in the buffer.
    pub plaintext: Range<usize>,
    /// Counter of the frame.
    pub counter: u64,
}

/// A [`FrameKey`] with a monotonic counter: the sending side of a key id.
#[derive(Debug)]
pub struct Sender {
    key: FrameKey,
    next: u64,
}

impl Sender {
    /// A sender starting at `first_counter`.
    #[must_use]
    pub const fn new(key: FrameKey, first_counter: u64) -> Self {
        Self { key, next: first_counter }
    }

    /// Header length of the next frame.
    #[must_use]
    pub const fn next_header_len(&self) -> usize {
        self.key.header_len(self.next)
    }

    /// Encrypts the next frame in place (see [`FrameKey::encrypt_in_place`]) and advances the
    /// counter.
    ///
    /// # Errors
    ///
    /// [`Error::CounterExhausted`], or those of [`FrameKey::encrypt_in_place`]. A failed call keeps
    /// the counter.
    pub fn encrypt_in_place(
        &mut self,
        metadata: &[u8],
        frame: &mut [u8],
        plaintext_len: usize,
    ) -> Result<usize, Error> {
        let following = self.next.checked_add(1).ok_or(Error::CounterExhausted)?;
        let length = self.key.encrypt_in_place(self.next, metadata, frame, plaintext_len)?;
        self.next = following;
        Ok(length)
    }
}

/// A [`FrameKey`] with a replay window: the receiving side of a key id.
#[derive(Debug)]
pub struct Receiver {
    key: FrameKey,
    window: ReplayWindow,
}

impl Receiver {
    /// A receiver with an empty window.
    #[must_use]
    pub const fn new(key: FrameKey) -> Self {
        Self { key, window: ReplayWindow::new() }
    }

    /// Decrypts a frame in place, refusing an already accepted counter.
    ///
    /// # Errors
    ///
    /// Those of [`FrameKey::decrypt_in_place`], [`Error::Replay`] or [`Error::TooOld`]. A frame
    /// that fails authentication does not move the window.
    pub fn decrypt_in_place(
        &mut self,
        metadata: &[u8],
        frame: &mut [u8],
    ) -> Result<Decrypted, Error> {
        // A replay is refused before decryption, which is cheaper.
        let (header, _) = Header::decode(frame)?;
        self.window.check(header.counter)?;
        let decrypted = self.key.decrypt_in_place(metadata, frame)?;
        self.window.accept(decrypted.counter);
        Ok(decrypted)
    }
}
