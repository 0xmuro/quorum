// SPDX-License-Identifier: AGPL-3.0-only
//! A single SFrame key, for checking the built module against the RFC vectors. Call keys live in
//! the room worker's module (`quorum-wasm-room`).

use quorum_e2ee::{CipherSuite, FrameKey, Receiver, Sender};
use wasm_bindgen::prelude::*;

fn failure(error: quorum_e2ee::Error) -> JsError {
    JsError::new(&error.to_string())
}

/// Sending side of one SFrame key (RFC 9605), used by `js/rfc9605-kat.cjs`.
#[wasm_bindgen]
#[derive(Debug)]
pub struct SframeSender(Sender);

#[wasm_bindgen]
impl SframeSender {
    /// A sender for key id `kid` derived from `base_key`, counting from `first_counter`.
    ///
    /// # Errors
    ///
    /// An unimplemented suite or failed derivation.
    #[wasm_bindgen(constructor)]
    pub fn new(
        suite: u16,
        kid: u64,
        base_key: &[u8],
        first_counter: u64,
    ) -> Result<SframeSender, JsError> {
        let suite = CipherSuite::from_code(suite).map_err(failure)?;
        let key = FrameKey::derive(suite, kid, base_key).map_err(failure)?;
        Ok(Self(Sender::new(key, first_counter)))
    }

    /// Offset of the plaintext in the next frame buffer.
    #[wasm_bindgen(js_name = nextHeaderLen)]
    #[must_use]
    pub fn next_header_len(&self) -> usize {
        self.0.next_header_len()
    }

    /// Encrypts the next frame in place and returns its length.
    ///
    /// # Errors
    ///
    /// Buffer too small, metadata too long or counters exhausted.
    pub fn encrypt(
        &mut self,
        metadata: &[u8],
        frame: &mut [u8],
        plaintext_len: usize,
    ) -> Result<usize, JsError> {
        self.0.encrypt_in_place(metadata, frame, plaintext_len).map_err(failure)
    }
}

/// Receiving side of one SFrame key, with a replay window.
#[wasm_bindgen]
#[derive(Debug)]
pub struct SframeReceiver(Receiver);

#[wasm_bindgen]
impl SframeReceiver {
    /// A receiver for key id `kid` derived from `base_key`.
    ///
    /// # Errors
    ///
    /// An unimplemented suite or failed derivation.
    #[wasm_bindgen(constructor)]
    pub fn new(suite: u16, kid: u64, base_key: &[u8]) -> Result<SframeReceiver, JsError> {
        let suite = CipherSuite::from_code(suite).map_err(failure)?;
        let key = FrameKey::derive(suite, kid, base_key).map_err(failure)?;
        Ok(Self(Receiver::new(key)))
    }

    /// Decrypts in place and returns the plaintext offset; it ends 16 bytes before the frame end.
    ///
    /// # Errors
    ///
    /// The frame fails authentication, is replayed or malformed; no usable plaintext remains.
    pub fn decrypt(&mut self, metadata: &[u8], frame: &mut [u8]) -> Result<usize, JsError> {
        let opened = self.0.decrypt_in_place(metadata, frame).map_err(failure)?;
        Ok(opened.plaintext.start)
    }
}
