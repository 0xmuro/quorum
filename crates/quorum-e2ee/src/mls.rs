// SPDX-License-Identifier: AGPL-3.0-only
//! SFrame keys that follow an MLS group (RFC 9605 §5.2).
//!
//! This module uses no MLS library: the host exports the epoch's base key (`MLS-Exporter("SFrame
//! 1.0 Base Key", "", Nk)`) and installs it. Time is an argument.
//!
//! The [`Keyring`] owns senders and receivers, so it rules out the mistakes that break AES-GCM: an
//! epoch is installed only if newer than the last, a sender lives and dies with its epoch (its
//! counter never restarts), and a member's own key id never decrypts.
//!
//! Allocation happens on installing an epoch and on the first frame of a new sender; frames of
//! known streams allocate nothing (`tests/no_alloc.rs`).

use crate::{CipherSuite, Error, FrameKey, Header, Receiver, Sender};
use std::collections::BTreeMap;
use zeroize::Zeroizing;

/// MLS exporter label of an epoch's base key, with an empty context (RFC 9605 §5.2).
pub const EXPORTER_LABEL: &str = "SFrame 1.0 Base Key";

/// Low epoch bits carried in a key id (`E` in the RFC).
pub const EPOCH_BITS: u32 = 4;

/// Time a replaced epoch still opens frames, for frames in flight and commit delay. A removed
/// member could inject frames for this long, so it is short.
pub const PREVIOUS_EPOCH_GRACE_MS: u64 = 2_000;

/// Maximum replaced epochs kept.
pub const MAX_PREVIOUS_EPOCHS: usize = 4;

/// Maximum other sender streams remembered per epoch. New ones are refused above it, since evicting
/// one would forget its replay window.
pub const MAX_RECEIVERS_PER_EPOCH: usize = 4096;

const EPOCH_MASK: u64 = (1 << EPOCH_BITS) - 1;
const MAX_BASE_KEY_LEN: usize = 32;

/// Layout of an MLS key id: `context | sender leaf (S bits) | epoch (E bits)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyIdLayout {
    index_bits: u32,
}

/// Fields of a key id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyIdParts {
    /// The sender's stream (audio, video, a layer), chosen by the sender.
    pub context: u64,
    /// Sender's leaf index in the ratchet tree.
    pub sender: u32,
    /// Low [`EPOCH_BITS`] bits of the epoch.
    pub epoch_low: u64,
}

impl KeyIdLayout {
    /// Layout for an epoch whose highest occupied leaf is `highest_leaf`: `S` is the fewest bits
    /// that hold it. All members see the same tree and compute the same layout.
    #[must_use]
    pub const fn for_highest_leaf(highest_leaf: u32) -> Self {
        Self { index_bits: u32::BITS - highest_leaf.leading_zeros() }
    }

    /// `S`, the bits of the sender index.
    #[must_use]
    pub const fn index_bits(self) -> u32 {
        self.index_bits
    }

    /// Key id of `sender`'s stream `context` in `epoch`.
    ///
    /// # Errors
    ///
    /// [`Error::KeyIdOutOfRange`] if the sender or context does not fit.
    pub fn key_id(self, context: u64, sender: u32, epoch: u64) -> Result<u64, Error> {
        let shift = self.index_bits + EPOCH_BITS;
        if u64::from(sender) >> self.index_bits != 0 || context >> (u64::BITS - shift) != 0 {
            return Err(Error::KeyIdOutOfRange);
        }
        Ok((context << shift) | (u64::from(sender) << EPOCH_BITS) | (epoch & EPOCH_MASK))
    }

    /// Splits a key id into fields.
    #[must_use]
    pub fn parts(self, key_id: u64) -> KeyIdParts {
        let index_mask = (1u64 << self.index_bits) - 1;
        KeyIdParts {
            context: key_id >> (self.index_bits + EPOCH_BITS),
            // `index_bits` is at most 32, so the masked value fits.
            sender: u32::try_from(key_id >> EPOCH_BITS & index_mask).unwrap_or(u32::MAX),
            epoch_low: key_id & EPOCH_MASK,
        }
    }
}

/// Values the host exports from the group for one epoch.
#[derive(Clone, Copy)]
pub struct EpochSecret<'a> {
    /// MLS epoch number.
    pub number: u64,
    /// `MLS-Exporter(EXPORTER_LABEL, "", Nk)`, exactly [`CipherSuite::key_len`] bytes.
    pub base_key: &'a [u8],
    /// Own leaf index.
    pub own_leaf: u32,
    /// Highest occupied leaf index.
    pub highest_leaf: u32,
}

impl core::fmt::Debug for EpochSecret<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("EpochSecret")
            .field("number", &self.number)
            .field("own_leaf", &self.own_leaf)
            .field("highest_leaf", &self.highest_leaf)
            .finish_non_exhaustive()
    }
}

/// An opened frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Opened {
    /// Range of the plaintext in the buffer decrypted in place.
    pub plaintext: core::ops::Range<usize>,
    /// Frame counter.
    pub counter: u64,
    /// Epoch of the frame.
    pub epoch: u64,
    /// Leaf index named by the key id. Not proof of the sender: any member can derive any
    /// member's key (RFC 9605 §7.2).
    pub sender: u32,
    /// Sender's stream.
    pub context: u64,
}

struct Epoch {
    number: u64,
    base_key: Zeroizing<[u8; MAX_BASE_KEY_LEN]>,
    base_len: usize,
    layout: KeyIdLayout,
    own_leaf: u32,
    highest_leaf: u32,
    /// Empty once the epoch is replaced: an old epoch never encrypts.
    senders: BTreeMap<u8, Sender>,
    receivers: BTreeMap<u64, Receiver>,
    /// Time a replaced epoch stops opening frames.
    retire_at_ms: u64,
}

impl Epoch {
    fn key(&self, suite: CipherSuite, key_id: u64) -> Result<FrameKey, Error> {
        let base = self.base_key.get(..self.base_len).ok_or(Error::KeyDerivation)?;
        FrameKey::derive(suite, key_id, base)
    }
}

/// Media keys of one member of one group.
pub struct Keyring {
    suite: CipherSuite,
    /// Number of the last epoch before [`Keyring::forget`].
    floor: Option<u64>,
    current: Option<Epoch>,
    /// Replaced epochs within their grace, oldest first.
    previous: Vec<Epoch>,
}

impl core::fmt::Debug for Keyring {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Keyring")
            .field("suite", &self.suite)
            .field("current", &self.current_epoch())
            .field("previous", &self.previous.iter().map(|e| e.number).collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl Keyring {
    /// An empty keyring for `suite`.
    #[must_use]
    pub const fn new(suite: CipherSuite) -> Self {
        Self { suite, floor: None, current: None, previous: Vec::new() }
    }

    /// Suite of the room.
    #[must_use]
    pub const fn suite(&self) -> CipherSuite {
        self.suite
    }

    /// Number of the installed epoch.
    #[must_use]
    pub fn current_epoch(&self) -> Option<u64> {
        self.current.as_ref().map(|e| e.number)
    }

    /// Number of other sender streams heard in the current epoch.
    #[must_use]
    pub fn heard_streams(&self) -> usize {
        self.current.as_ref().map_or(0, |e| e.receivers.len())
    }

    /// Installs the next epoch. Encryption uses only it from now on; the replaced epoch keeps
    /// opening frames for [`PREVIOUS_EPOCH_GRACE_MS`].
    ///
    /// # Errors
    ///
    /// [`Error::StaleEpoch`] unless `secret.number` is greater than the installed one,
    /// [`Error::KeyDerivation`] for a base key of the wrong length, [`Error::KeyIdOutOfRange`] if
    /// the own leaf is above the highest.
    pub fn install(&mut self, now_ms: u64, secret: EpochSecret<'_>) -> Result<(), Error> {
        if self.current_epoch().max(self.floor).is_some_and(|last| secret.number <= last) {
            return Err(Error::StaleEpoch);
        }
        if secret.base_key.len() != self.suite.key_len() {
            return Err(Error::KeyDerivation);
        }
        if secret.own_leaf > secret.highest_leaf {
            return Err(Error::KeyIdOutOfRange);
        }
        let mut base_key = Zeroizing::new([0u8; MAX_BASE_KEY_LEN]);
        base_key
            .get_mut(..secret.base_key.len())
            .ok_or(Error::KeyDerivation)?
            .copy_from_slice(secret.base_key);
        let next = Epoch {
            number: secret.number,
            base_key,
            base_len: secret.base_key.len(),
            layout: KeyIdLayout::for_highest_leaf(secret.highest_leaf),
            own_leaf: secret.own_leaf,
            highest_leaf: secret.highest_leaf,
            senders: BTreeMap::new(),
            receivers: BTreeMap::new(),
            retire_at_ms: u64::MAX,
        };
        if let Some(mut replaced) = self.current.replace(next) {
            replaced.senders.clear();
            replaced.retire_at_ms = now_ms.saturating_add(PREVIOUS_EPOCH_GRACE_MS);
            self.previous.push(replaced);
        }
        // RFC 9605 §5.2: an old epoch with the same low bits MUST be removed.
        self.previous.retain(|e| e.number & EPOCH_MASK != secret.number & EPOCH_MASK);
        let surplus = self.previous.len().saturating_sub(MAX_PREVIOUS_EPOCHS);
        self.previous.drain(..surplus);
        self.expire(now_ms);
        Ok(())
    }

    /// Drops every key when the member leaves or is removed. Nothing is encrypted or decrypted
    /// until a newer epoch is installed; the last epoch number is kept so no old one can return.
    pub fn forget(&mut self) {
        self.floor = self.floor.max(self.current_epoch());
        self.current = None;
        self.previous.clear();
    }

    /// Drops replaced epochs past their grace. [`Keyring::decrypt_in_place`] does this; a host that
    /// receives nothing calls it to drop the keys.
    pub fn expire(&mut self, now_ms: u64) {
        self.previous.retain(|e| e.retire_at_ms > now_ms);
    }

    /// Sender of stream `context` in the current epoch, created on first use.
    fn sender(&mut self, context: u8) -> Result<&mut Sender, Error> {
        let suite = self.suite;
        let epoch = self.current.as_mut().ok_or(Error::NoEpoch)?;
        if !epoch.senders.contains_key(&context) {
            let key_id = epoch.layout.key_id(u64::from(context), epoch.own_leaf, epoch.number)?;
            let sender = Sender::new(epoch.key(suite, key_id)?, 0);
            epoch.senders.insert(context, sender);
        }
        epoch.senders.get_mut(&context).ok_or(Error::NoEpoch)
    }

    /// Offset at which the plaintext of the next frame of `context` must start in its buffer.
    ///
    /// # Errors
    ///
    /// [`Error::NoEpoch`] before the first [`Keyring::install`].
    pub fn next_header_len(&mut self, context: u8) -> Result<usize, Error> {
        Ok(self.sender(context)?.next_header_len())
    }

    /// Encrypts the next frame of `context` in place and returns its length (see
    /// [`FrameKey::encrypt_in_place`]).
    ///
    /// # Errors
    ///
    /// [`Error::NoEpoch`] and those of [`Sender::encrypt_in_place`].
    pub fn encrypt_in_place(
        &mut self,
        context: u8,
        metadata: &[u8],
        frame: &mut [u8],
        plaintext_len: usize,
    ) -> Result<usize, Error> {
        self.sender(context)?.encrypt_in_place(metadata, frame, plaintext_len)
    }

    /// Opens another member's frame in place.
    ///
    /// # Errors
    ///
    /// [`Error::UnknownKey`] if no installed epoch explains the key id (the commit may still be on
    /// its way), [`Error::OwnFrame`] for an own key id, [`Error::TooManySenders`] and those of
    /// [`Receiver::decrypt_in_place`]. A failed frame leaves no key behind.
    pub fn decrypt_in_place(
        &mut self,
        now_ms: u64,
        metadata: &[u8],
        frame: &mut [u8],
    ) -> Result<Opened, Error> {
        self.open_stream(now_ms, None, metadata, frame)
    }

    /// [`Keyring::decrypt_in_place`] for a frame received on stream `expected`: a key id naming
    /// another stream is refused before decryption, so a moved frame does not consume its
    /// counter.
    pub(crate) fn open_stream(
        &mut self,
        now_ms: u64,
        expected: Option<u8>,
        metadata: &[u8],
        frame: &mut [u8],
    ) -> Result<Opened, Error> {
        self.expire(now_ms);
        let (header, _) = Header::decode(frame)?;
        let key_id = header.kid;
        let suite = self.suite;
        let matches = |e: &Epoch| e.number & EPOCH_MASK == key_id & EPOCH_MASK;
        let epoch = match &mut self.current {
            Some(current) if matches(current) => current,
            _ => self.previous.iter_mut().rev().find(|e| matches(e)).ok_or(Error::UnknownKey)?,
        };
        let parts = epoch.layout.parts(key_id);
        if parts.sender > epoch.highest_leaf {
            return Err(Error::UnknownKey);
        }
        if parts.sender == epoch.own_leaf {
            return Err(Error::OwnFrame);
        }
        if expected.is_some_and(|context| u64::from(context) != parts.context) {
            return Err(Error::WrongStream);
        }
        let decrypted = if let Some(receiver) = epoch.receivers.get_mut(&key_id) {
            receiver.decrypt_in_place(metadata, frame)?
        } else {
            if epoch.receivers.len() >= MAX_RECEIVERS_PER_EPOCH {
                return Err(Error::TooManySenders);
            }
            // Stored only if the frame authenticates, so forged key ids cannot fill memory.
            let mut receiver = Receiver::new(epoch.key(suite, key_id)?);
            let decrypted = receiver.decrypt_in_place(metadata, frame)?;
            epoch.receivers.insert(key_id, receiver);
            decrypted
        };
        Ok(Opened {
            plaintext: decrypted.plaintext,
            counter: decrypted.counter,
            epoch: epoch.number,
            sender: parts.sender,
            context: parts.context,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// RFC 9605, figure 9: E = 4, S = 6 (64 members).
    #[test]
    fn the_key_ids_of_the_rfc_figure() {
        let layout = KeyIdLayout::for_highest_leaf(63);
        assert_eq!(layout.index_bits(), 6);
        for (epoch, sender, context, expected) in [
            (14u64, 3u32, 0u64, 0x3e),
            (14, 20, 0, 0x14e),
            (16, 2, 2, 0x820),
            (16, 2, 3, 0xc20),
            (17, 33, 0, 0x211),
            (17, 51, 0, 0x331),
        ] {
            assert_eq!(
                layout.key_id(context, sender, epoch),
                Ok(expected),
                "epoch {epoch} sender {sender}"
            );
            let parts = layout.parts(expected);
            assert_eq!(
                (parts.context, parts.sender, parts.epoch_low),
                (context, sender, epoch % 16)
            );
        }
    }

    #[test]
    fn the_index_gets_just_enough_bits() {
        for (highest, bits) in
            [(0, 0), (1, 1), (2, 2), (3, 2), (4, 3), (63, 6), (64, 7), (2999, 12), (u32::MAX, 32)]
        {
            assert_eq!(
                KeyIdLayout::for_highest_leaf(highest).index_bits(),
                bits,
                "highest leaf {highest}"
            );
        }
    }

    #[test]
    fn what_does_not_fit_is_refused() {
        let layout = KeyIdLayout::for_highest_leaf(5); // S = 3
        assert_eq!(layout.key_id(0, 8, 0), Err(Error::KeyIdOutOfRange));
        assert!(layout.key_id(0, 7, 0).is_ok());
        let widest = (1u64 << (64 - 7)) - 1;
        assert_eq!(layout.key_id(widest, 7, 15), Ok(u64::MAX));
        assert_eq!(layout.key_id(widest + 1, 0, 0), Err(Error::KeyIdOutOfRange));
        let alone = KeyIdLayout::for_highest_leaf(0); // S = 0: the only leaf is 0
        assert_eq!(alone.key_id(1, 0, 3), Ok(0x13));
        assert_eq!(alone.key_id(0, 1, 0), Err(Error::KeyIdOutOfRange));
    }

    proptest! {
        #[test]
        fn a_key_id_comes_apart_into_what_made_it(
            highest in any::<u32>(), sender_seed in any::<u32>(), context_seed in any::<u64>(), epoch in any::<u64>(),
        ) {
            let layout = KeyIdLayout::for_highest_leaf(highest);
            let sender = if highest == u32::MAX { sender_seed } else { sender_seed % (highest + 1) };
            let context = context_seed >> (layout.index_bits() + EPOCH_BITS);
            let parts = layout.parts(layout.key_id(context, sender, epoch).unwrap());
            prop_assert_eq!(parts, KeyIdParts { context, sender, epoch_low: epoch % 16 });
        }
    }
}
