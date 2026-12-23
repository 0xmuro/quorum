// SPDX-License-Identifier: AGPL-3.0-only
//! SFrame ([RFC 9605]): end-to-end encryption of media frames.
//!
//! Frames allocate nothing. Keys are derived on the stack, additional data is built in a fixed
//! buffer and frames are processed *in place* in the caller's buffer. Only the [`mls`] keyring
//! allocates, on a new epoch or sender (`tests/no_alloc.rs`). No `unsafe`.
//!
//! Built from audited primitives (RustCrypto AES-GCM and HKDF) and checked against the RFC vectors
//! (`spec/test-vectors/sframe-rfc9605.json`), a second implementation (`sframe`) on random input
//! and tamper properties. Only the two AES-GCM suites of the browser path exist; AES-CTR-HMAC
//! suites are refused.
//!
//! Wire layout: `header | ciphertext | 16-byte tag`, the header carrying key id and counter. Caller
//! *metadata* (codec bytes a relay must read) is authenticated but not sent.
//!
//! [RFC 9605]: https://www.rfc-editor.org/rfc/rfc9605.html

mod error;
mod header;
mod key;
mod media;
pub mod mls;
mod opus;
mod replay;

pub use error::Error;
pub use header::{Header, MAX_HEADER_LEN};
pub use key::{CipherSuite, Decrypted, FrameKey, MAX_METADATA_LEN, Receiver, Sender, TAG_LEN};
pub use media::{MAX_MEDIA_FRAME_BYTES, MAX_SEAL_OVERHEAD, MediaKind};
pub use opus::AUDIO_PACKET_BYTES;
pub use replay::ReplayWindow;
