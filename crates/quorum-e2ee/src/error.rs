// SPDX-License-Identifier: AGPL-3.0-only
//! Frame operation errors. No variant carries content or key material.

/// Why a frame could not be encrypted or decrypted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// Suite not implemented; only the two AES-GCM suites are.
    #[error("cipher suite {0:#06x} is not supported")]
    UnsupportedSuite(u16),
    /// Malformed header.
    #[error("the frame header is malformed")]
    BadHeader,
    /// Shorter than header and tag.
    #[error("the frame is too short")]
    FrameTooShort,
    /// The buffer cannot hold the result.
    #[error("the buffer is too small for the frame")]
    BufferTooSmall,
    /// Metadata longer than [`crate::MAX_METADATA_LEN`].
    #[error("the metadata is too long")]
    MetadataTooLong,
    /// The frame names another key id.
    #[error("the frame is for a different key id")]
    WrongKeyId,
    /// Tag verification failed, deliberately without a reason.
    #[error("the frame failed authentication")]
    AuthenticationFailed,
    /// Counter already accepted.
    #[error("the frame counter was already seen")]
    Replay,
    /// Counter older than the replay window.
    #[error("the frame counter is older than the replay window")]
    TooOld,
    /// All counters used; a new key is needed.
    #[error("the frame counter is exhausted")]
    CounterExhausted,
    /// Key derivation failed.
    #[error("the key could not be derived")]
    KeyDerivation,
    /// Sender or context does not fit the key id.
    #[error("the sender or context does not fit the key id")]
    KeyIdOutOfRange,
    /// No epoch installed.
    #[error("no epoch is installed")]
    NoEpoch,
    /// The epoch is not newer, so counters could repeat.
    #[error("the epoch is not newer than the installed one")]
    StaleEpoch,
    /// No installed epoch has this key; its commit may still arrive.
    #[error("there is no key for this key id")]
    UnknownKey,
    /// An own key id; those keys only encrypt.
    #[error("the frame carries this member's own key id")]
    OwnFrame,
    /// Not an Opus packet, so it cannot be padded.
    #[error("the audio frame is not an Opus packet")]
    NotOpus,
    /// Larger than a call frame.
    #[error("the frame is too long")]
    FrameTooLong,
    /// Authenticates as another stream than it arrived on.
    #[error("the frame belongs to another stream")]
    WrongStream,
    /// Sender limit of the epoch reached.
    #[error("too many senders in this epoch")]
    TooManySenders,
}
