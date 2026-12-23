// SPDX-License-Identifier: AGPL-3.0-only
//! Pads every audio packet of a call to one size before encryption.
//!
//! Encoded packet size follows the voice (RFC 6562) and not every browser keeps a requested
//! constant rate. Opus padding (RFC 6716 §3.2.5) is skipped by the decoder, so the receiver needs
//! nothing. Only the packet layout is read, never frame content.

use core::ops::Range;

use crate::Error;

/// Audio packet size before encryption: the most a browser encoder produces for the engine's
/// settings (`quiet_description` of `quorum-core`), as libwebrtc allows 2 x 20 ms x (bit rate / 8
/// 000 rounded down, + 1) bytes. Longer packets are padded to the next multiple.
pub const AUDIO_PACKET_BYTES: usize = 160;

/// Padding bit of the code 3 frame count byte; the bit above marks variable rate, the six below
/// count frames.
const PADDED: u8 = 0x40;
/// TOC bits for the frame count code; 3 means a count byte.
const CODE: u8 = 0x03;
/// Code 2 as a frame count byte: variable rate, two frames.
const TWO_OF_THEIR_OWN: u8 = 0x82;

/// Pads the Opus packet in `buffer[..len]` to a multiple of [`AUDIO_PACKET_BYTES`] and returns its
/// length; a packet already of such a length is unchanged.
pub(crate) fn pad(buffer: &mut [u8], len: usize) -> Result<usize, Error> {
    let packet = buffer.get(..len).ok_or(Error::BufferTooSmall)?;
    let toc = *packet.first().ok_or(Error::FrameTooShort)?;
    if len.is_multiple_of(AUDIO_PACKET_BYTES) {
        return Ok(len);
    }
    // Frame count byte of the padded packet and position of the frames with lengths: every code is
    // a case of code 3 (RFC 6716 §3.2.2 to §3.2.5).
    let (count, frames) = match toc & CODE {
        0 => (1, 1..len),
        1 => (2, 1..len),
        2 => (TWO_OF_THEIR_OWN, 1..len),
        _ => without_padding(packet)?,
    };
    // The size depends only on the incoming length: existing padding is replaced and does not
    // shrink the result.
    let total = len.next_multiple_of(AUDIO_PACKET_BYTES);
    if buffer.len() < total {
        return Err(Error::BufferTooSmall);
    }
    // After TOC, count byte and frames the rest is padding length bytes and zeros; if one byte
    // short, the count byte fills it.
    let added = total.checked_sub(frames.len() + 2).ok_or(Error::BufferTooSmall)?;
    // Each length byte accounts for itself and at most 254 zeros.
    let length_bytes = added.div_ceil(255);
    let start = 2 + length_bytes;
    let end = start + frames.len();
    buffer.copy_within(frames, start);
    // The padding bit of `count` is clear, so adding it sets it.
    let head = [toc | CODE, count + if added > 0 { PADDED } else { 0 }];
    buffer.get_mut(..2).ok_or(Error::BufferTooSmall)?.copy_from_slice(&head);
    if let Some((last, full)) = buffer.get_mut(2..start).and_then(<[u8]>::split_last_mut) {
        let zeros = added - length_bytes;
        *last = u8::try_from(zeros - 254 * full.len()).map_err(|_| Error::BufferTooSmall)?;
        full.fill(255);
    }
    buffer.get_mut(end..total).ok_or(Error::BufferTooSmall)?.fill(0);
    Ok(total)
}

/// For a code 3 packet: the count byte without the padding bit and the frames with lengths,
/// excluding padding.
fn without_padding(packet: &[u8]) -> Result<(u8, Range<usize>), Error> {
    let [_, count, after @ ..] = packet else { return Err(Error::NotOpus) };
    let mut frames = 2..packet.len();
    if count & PADDED != 0 {
        // Length bytes end at the first not equal to 255; each 255 stands for 254 padding bytes.
        let full = after.iter().position(|&byte| byte != 255).ok_or(Error::NotOpus)?;
        let last = usize::from(*after.get(full).ok_or(Error::NotOpus)?);
        let padding = full.saturating_mul(254).saturating_add(last);
        frames.start += full + 1;
        let end = frames.end.checked_sub(padding).filter(|end| *end >= frames.start);
        frames.end = end.ok_or(Error::NotOpus)?;
    }
    Ok((count & !PADDED, frames))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_buffer_of_exactly_the_padded_size_is_enough() {
        let mut buffer = [0; AUDIO_PACKET_BYTES];
        buffer[0] = 0xf8;
        assert_eq!(pad(&mut buffer, 1), Ok(AUDIO_PACKET_BYTES));
        let mut buffer = [0; AUDIO_PACKET_BYTES - 1];
        buffer[0] = 0xf8;
        assert_eq!(pad(&mut buffer, 1), Err(Error::BufferTooSmall));
    }
}
