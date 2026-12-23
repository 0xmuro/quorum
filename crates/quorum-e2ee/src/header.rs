// SPDX-License-Identifier: AGPL-3.0-only
//! The SFrame header (RFC 9605 §4.3): config byte, key id, counter, each minimally encoded.
//!
//! ```text
//! config byte:  X  K K K  Y  C C C
//! X = 0: the key id is K (0..=7) and takes no more bytes;  X = 1: it follows in K+1 bytes
//! Y = 0: the counter is C (0..=7) and takes no more bytes;  Y = 1: it follows in C+1 bytes
//! ```
//!
//! Encoding is minimal. Decoding accepts any well-formed length: the header is authenticated, so a
//! longer encoding is a different frame only the key holder can make.

use crate::Error;

/// Longest header: config byte, 8-byte key id and counter.
pub const MAX_HEADER_LEN: usize = 17;

/// Key id and frame counter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    /// Key of the frame.
    pub kid: u64,
    /// Makes the nonce unique under the key.
    pub counter: u64,
}

/// Extra bytes a value needs: none below 8.
const fn extra_bytes(value: u64) -> usize {
    if value < 8 { 0 } else { (8 - value.leading_zeros() / 8) as usize }
}

impl Header {
    /// A header for a key id and counter.
    #[must_use]
    pub const fn new(kid: u64, counter: u64) -> Self {
        Self { kid, counter }
    }

    /// Encoded length.
    #[must_use]
    pub const fn encoded_len(&self) -> usize {
        1 + extra_bytes(self.kid) + extra_bytes(self.counter)
    }

    /// Writes the header to `out` and returns its length.
    ///
    /// # Errors
    ///
    /// [`Error::BufferTooSmall`].
    pub fn encode(&self, out: &mut [u8]) -> Result<usize, Error> {
        let kid_len = extra_bytes(self.kid);
        let ctr_len = extra_bytes(self.counter);
        let total = 1 + kid_len + ctr_len;
        let out = out.get_mut(..total).ok_or(Error::BufferTooSmall)?;
        let (config, rest) = out.split_first_mut().ok_or(Error::BufferTooSmall)?;
        let (kid_bytes, ctr_bytes) = rest.split_at_mut(kid_len);

        let (x, k) = pack(self.kid, kid_len)?;
        let (y, c) = pack(self.counter, ctr_len)?;
        *config = (x << 7) | (k << 4) | (y << 3) | c;
        put_be(kid_bytes, self.kid);
        put_be(ctr_bytes, self.counter);
        Ok(total)
    }

    /// Parses a header from the start of `input`, with its length.
    ///
    /// # Errors
    ///
    /// [`Error::BadHeader`] on truncated input.
    pub fn decode(input: &[u8]) -> Result<(Self, usize), Error> {
        let (&config, rest) = input.split_first().ok_or(Error::BadHeader)?;
        let (kid, after_kid) = read_field(config >> 7 & 1, config >> 4 & 7, rest)?;
        let (counter, after_ctr) = read_field(config >> 3 & 1, config & 7, after_kid)?;
        let consumed = input.len().checked_sub(after_ctr.len()).ok_or(Error::BadHeader)?;
        Ok((Self { kid, counter }, consumed))
    }
}

/// `X`/`K` or `Y`/`C` bits for a value of `extra` bytes.
fn pack(value: u64, extra: usize) -> Result<(u8, u8), Error> {
    if extra == 0 {
        Ok((0, u8::try_from(value).map_err(|_| Error::BadHeader)?))
    } else {
        Ok((1, u8::try_from(extra - 1).map_err(|_| Error::BadHeader)?))
    }
}

/// Writes the low `out.len()` bytes of `value`, big endian.
fn put_be(out: &mut [u8], value: u64) {
    let bytes = value.to_be_bytes();
    let skip = bytes.len().saturating_sub(out.len());
    if let Some(tail) = bytes.get(skip..) {
        out.copy_from_slice(tail);
    }
}

/// Reads one field and returns the rest.
fn read_field(flag: u8, bits: u8, input: &[u8]) -> Result<(u64, &[u8]), Error> {
    if flag == 0 {
        return Ok((u64::from(bits), input));
    }
    let len = usize::from(bits) + 1;
    let (bytes, rest) = input.split_at_checked(len).ok_or(Error::BadHeader)?;
    let value = bytes.iter().fold(0u64, |acc, &byte| (acc << 8) | u64::from(byte));
    Ok((value, rest))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn encoded(kid: u64, counter: u64) -> Vec<u8> {
        let mut out = [0u8; MAX_HEADER_LEN];
        let len = Header::new(kid, counter).encode(&mut out).unwrap();
        out[..len].to_vec()
    }

    #[test]
    fn small_values_share_the_configuration_byte() {
        assert_eq!(encoded(0, 0), [0x00]);
        assert_eq!(encoded(7, 7), [0x77]);
        assert_eq!(encoded(3, 5), [0x35]);
    }

    #[test]
    fn the_rfc_example_encodes_as_published() {
        // Key id 0x0123 and counter 0x4567 take two bytes each.
        assert_eq!(encoded(0x0123, 0x4567), [0x99, 0x01, 0x23, 0x45, 0x67]);
    }

    #[test]
    fn eight_needs_a_byte_and_the_widest_values_need_eight() {
        assert_eq!(encoded(8, 0), [0x80, 0x08]);
        assert_eq!(encoded(u64::MAX, u64::MAX).len(), MAX_HEADER_LEN);
        assert_eq!(Header::new(u64::MAX, u64::MAX).encoded_len(), MAX_HEADER_LEN);
    }

    #[test]
    fn a_longer_spelling_is_read_as_the_same_number() {
        // Counter 5 in two bytes (Y = 1, CLEN = 1).
        let (header, used) = Header::decode(&[0x09, 0x00, 0x05]).unwrap();
        assert_eq!(header, Header::new(0, 5));
        assert_eq!(used, 3);
    }

    #[test]
    fn a_header_that_ends_early_is_refused() {
        assert_eq!(Header::decode(&[]), Err(Error::BadHeader));
        assert_eq!(Header::decode(&[0x99, 0x01, 0x23, 0x45]), Err(Error::BadHeader));
        assert_eq!(Header::decode(&[0xFF]), Err(Error::BadHeader));
    }

    #[test]
    fn a_small_output_buffer_is_refused() {
        let mut out = [0u8; 2];
        assert_eq!(Header::new(0x0123, 0x4567).encode(&mut out), Err(Error::BufferTooSmall));
    }

    proptest! {
        #[test]
        fn encoding_round_trips_and_is_minimal(kid in any::<u64>(), counter in any::<u64>()) {
            let bytes = encoded(kid, counter);
            let (header, used) = Header::decode(&bytes).unwrap();
            prop_assert_eq!(header, Header::new(kid, counter));
            prop_assert_eq!(used, bytes.len());
            prop_assert_eq!(bytes.len(), Header::new(kid, counter).encoded_len());
        }

        #[test]
        fn no_input_makes_the_decoder_panic_and_what_it_reads_is_within_the_input(
            bytes in proptest::collection::vec(any::<u8>(), 0..24),
        ) {
            if let Ok((_, used)) = Header::decode(&bytes) {
                prop_assert!(used >= 1 && used <= bytes.len());
            }
        }
    }
}
