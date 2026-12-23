// SPDX-License-Identifier: AGPL-3.0-only
//! RFC 9605 test vectors (`spec/test-vectors/sframe-rfc9605.json`), covering key derivation, nonce,
//! additional data and header at once.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::panic,
    reason = "a test reports failure by panicking; the workspace lints still bind the library"
)]

use quorum_e2ee::{CipherSuite, Error, FrameKey, Header, MAX_HEADER_LEN, TAG_LEN};
use serde_json::Value;

const VECTORS: &str = include_str!("../../../spec/test-vectors/sframe-rfc9605.json");

fn vectors() -> Value {
    serde_json::from_str(VECTORS).expect("the vector file is JSON")
}

fn hex(value: &Value) -> Vec<u8> {
    let text = value.as_str().expect("a hex string");
    assert_eq!(text.len() % 2, 0);
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).expect("hex"))
        .collect()
}

fn number(value: &Value) -> u64 {
    value.as_u64().expect("a number")
}

/// Vectors of the implemented suites.
fn supported() -> Vec<Value> {
    let all = vectors();
    let list = all["sframe"].as_array().expect("sframe vectors").clone();
    list.into_iter().filter(|v| matches!(number(&v["cipher_suite"]), 4 | 5)).collect()
}

fn suite_of(vector: &Value) -> CipherSuite {
    CipherSuite::from_code(u16::try_from(number(&vector["cipher_suite"])).unwrap()).unwrap()
}

#[test]
fn both_gcm_suites_are_covered() {
    let suites: Vec<u64> = supported().iter().map(|v| number(&v["cipher_suite"])).collect();
    assert_eq!(suites, [4, 5], "the vector file changed or stopped being read");
}

#[test]
fn encrypting_the_published_plaintext_gives_the_published_frame() {
    for vector in supported() {
        let key =
            FrameKey::derive(suite_of(&vector), number(&vector["kid"]), &hex(&vector["base_key"]))
                .unwrap();
        let (counter, plaintext, metadata) =
            (number(&vector["ctr"]), hex(&vector["pt"]), hex(&vector["metadata"]));

        let header_len = key.header_len(counter);
        let mut frame = vec![0u8; header_len + plaintext.len() + TAG_LEN];
        frame[header_len..header_len + plaintext.len()].copy_from_slice(&plaintext);
        let length = key.encrypt_in_place(counter, &metadata, &mut frame, plaintext.len()).unwrap();

        assert_eq!(length, frame.len());
        assert_eq!(frame, hex(&vector["ct"]), "suite {}", number(&vector["cipher_suite"]));
    }
}

#[test]
fn decrypting_the_published_frame_gives_the_published_plaintext() {
    for vector in supported() {
        let key =
            FrameKey::derive(suite_of(&vector), number(&vector["kid"]), &hex(&vector["base_key"]))
                .unwrap();
        let mut frame = hex(&vector["ct"]);
        let opened = key.decrypt_in_place(&hex(&vector["metadata"]), &mut frame).unwrap();
        assert_eq!(opened.counter, number(&vector["ctr"]));
        assert_eq!(&frame[opened.plaintext], hex(&vector["pt"]).as_slice());
    }
}

#[test]
fn a_published_frame_with_other_metadata_or_a_changed_byte_is_refused() {
    for vector in supported() {
        let key =
            FrameKey::derive(suite_of(&vector), number(&vector["kid"]), &hex(&vector["base_key"]))
                .unwrap();
        let frame = hex(&vector["ct"]);
        let metadata = hex(&vector["metadata"]);

        let mut other = metadata.clone();
        other[0] ^= 1;
        assert_eq!(
            key.decrypt_in_place(&other, &mut frame.clone()),
            Err(Error::AuthenticationFailed)
        );
        assert_eq!(key.decrypt_in_place(&[], &mut frame.clone()), Err(Error::AuthenticationFailed));

        // Every frame byte is protected.
        for index in 0..frame.len() {
            let mut damaged = frame.clone();
            damaged[index] ^= 0x01;
            assert!(
                key.decrypt_in_place(&metadata, &mut damaged).is_err(),
                "byte {index} is not protected"
            );
        }
    }
}

#[test]
fn the_published_headers_encode_and_decode() {
    let all = vectors();
    let headers = all["header"].as_array().expect("header vectors");
    assert!(headers.len() >= 289, "only {} header vectors were read", headers.len());
    for vector in headers {
        let (kid, counter, encoded) =
            (number(&vector["kid"]), number(&vector["ctr"]), hex(&vector["encoded"]));
        let mut out = [0u8; MAX_HEADER_LEN];
        let length = Header::new(kid, counter).encode(&mut out).unwrap();
        assert_eq!(&out[..length], encoded.as_slice(), "kid {kid} ctr {counter}");
        assert_eq!(Header::decode(&encoded).unwrap(), (Header::new(kid, counter), encoded.len()));
    }
}

#[test]
fn the_aes_ctr_suites_of_the_rfc_are_refused_by_name() {
    for code in [1u16, 2, 3] {
        assert_eq!(CipherSuite::from_code(code), Err(Error::UnsupportedSuite(code)));
    }
    assert_eq!(CipherSuite::from_code(0), Err(Error::UnsupportedSuite(0)));
    assert_eq!(CipherSuite::from_code(0x0006), Err(Error::UnsupportedSuite(6)));
}
