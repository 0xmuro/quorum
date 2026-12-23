// SPDX-License-Identifier: AGPL-3.0-only
//! Protection of one encoded frame of a browser call.
//!
//! `clear bytes | SFrame header | ciphertext | tag`. Only the leading video bytes that the
//! depacketiser reads stay clear; they are the SFrame *metadata* of RFC 9605, authenticated with
//! the frame.
//!
//! Audio is first padded to one size for all audio frames of a call.
//!
//! Only formats verified to survive a browser's packetiser are supported: Opus and VP8. A host that
//! negotiated another must not send.

use crate::{AUDIO_PACKET_BYTES, Error, MAX_HEADER_LEN, TAG_LEN, mls::Keyring, opus};

/// Maximum encoded frame sealed or opened; a 4K key frame is well under half.
pub const MAX_MEDIA_FRAME_BYTES: usize = 4 * 1024 * 1024;

/// Maximum growth of a sealed frame: audio padding, SFrame header and tag.
pub const MAX_SEAL_OVERHEAD: usize = AUDIO_PACKET_BYTES + MAX_HEADER_LEN + TAG_LEN;

/// A VP8 key frame keeps tag, start code and dimensions clear (RFC 6386 §9.1) for the depacketiser.
const VP8_KEY_FRAME_CLEAR: usize = 10;
/// An inter frame keeps only its type byte.
const VP8_INTER_FRAME_CLEAR: usize = 1;

/// Frame kind. Each is a stream with its own key and counter (the key id context).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKind {
    /// Opus audio; nothing stays clear.
    Opus,
    /// VP8 video.
    Vp8,
}

impl MediaKind {
    /// Key id context of this kind. Part of the protocol; never renumbered.
    #[must_use]
    pub const fn context(self) -> u8 {
        match self {
            Self::Opus => 0,
            Self::Vp8 => 1,
        }
    }

    /// Number of leading bytes of `frame` that stay clear, derived from clear bytes so the receiver
    /// agrees.
    ///
    /// # Errors
    ///
    /// [`Error::FrameTooShort`] for video without a full frame header.
    pub fn clear_len(self, frame: &[u8]) -> Result<usize, Error> {
        match self {
            Self::Opus => Ok(0),
            Self::Vp8 => {
                // The low bit of the first byte is 0 for a key frame.
                let first = frame.first().ok_or(Error::FrameTooShort)?;
                let clear =
                    if first & 1 == 0 { VP8_KEY_FRAME_CLEAR } else { VP8_INTER_FRAME_CLEAR };
                if frame.len() < clear { Err(Error::FrameTooShort) } else { Ok(clear) }
            }
        }
    }
}

impl Keyring {
    /// Protects `buffer[..len]` in place and returns the new length; the buffer needs
    /// [`MAX_SEAL_OVERHEAD`] spare bytes. Opus is padded first, so the receiver opens the padded
    /// packet, which decodes to the same audio.
    ///
    /// After an error the buffer may still hold plaintext, which must not be sent.
    ///
    /// # Errors
    ///
    /// [`Error::NoEpoch`], [`Error::FrameTooShort`], [`Error::NotOpus`], [`Error::FrameTooLong`]
    /// above [`MAX_MEDIA_FRAME_BYTES`], [`Error::BufferTooSmall`] and those of
    /// [`Keyring::encrypt_in_place`].
    pub fn seal_media(
        &mut self,
        kind: MediaKind,
        buffer: &mut [u8],
        len: usize,
    ) -> Result<usize, Error> {
        if len > MAX_MEDIA_FRAME_BYTES {
            return Err(Error::FrameTooLong);
        }
        let len = match kind {
            MediaKind::Opus => opus::pad(buffer, len)?,
            MediaKind::Vp8 => len,
        };
        let clear = kind.clear_len(buffer.get(..len).ok_or(Error::BufferTooSmall)?)?;
        let context = kind.context();
        let header = self.next_header_len(context)?;
        let hidden = len.checked_sub(clear).ok_or(Error::FrameTooShort)?;
        let total = len.checked_add(header + TAG_LEN).ok_or(Error::BufferTooSmall)?;
        if buffer.len() < total {
            return Err(Error::BufferTooSmall);
        }
        buffer.copy_within(clear..len, clear + header);
        let (readable, rest) = buffer.split_at_mut_checked(clear).ok_or(Error::BufferTooSmall)?;
        let sealed = self.encrypt_in_place(context, readable, rest, hidden)?;
        Ok(clear + sealed)
    }

    /// Opens a protected frame of a `kind` stream, restores it at the start of `frame` and returns
    /// its length.
    ///
    /// # Errors
    ///
    /// [`Error::WrongStream`], [`Error::FrameTooShort`], [`Error::FrameTooLong`] and those of
    /// [`Keyring::decrypt_in_place`]. After an error nothing may be played.
    pub fn open_media(
        &mut self,
        now_ms: u64,
        kind: MediaKind,
        frame: &mut [u8],
    ) -> Result<usize, Error> {
        self.open_media_from(now_ms, kind, frame).map(|(length, _)| length)
    }

    /// [`Keyring::open_media`], also returning the sender leaf named by the key id. Not proof of
    /// the sender (RFC 9605 §7.2), but what a group receiver relies on.
    ///
    /// # Errors
    ///
    /// As [`Keyring::open_media`].
    pub fn open_media_from(
        &mut self,
        now_ms: u64,
        kind: MediaKind,
        frame: &mut [u8],
    ) -> Result<(usize, u32), Error> {
        if frame.len() > MAX_MEDIA_FRAME_BYTES + MAX_SEAL_OVERHEAD {
            return Err(Error::FrameTooLong);
        }
        let clear = kind.clear_len(frame)?;
        let (readable, rest) = frame.split_at_mut_checked(clear).ok_or(Error::FrameTooShort)?;
        let opened = self.open_stream(now_ms, Some(kind.context()), readable, rest)?;
        let length = opened.plaintext.len();
        let from = clear + opened.plaintext.start;
        frame.copy_within(from..from + length, clear);
        Ok((clear + length, opened.sender))
    }
}
