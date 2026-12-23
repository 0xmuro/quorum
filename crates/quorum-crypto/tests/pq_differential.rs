// SPDX-License-Identifier: AGPL-3.0-only
//! Post-quantum primitives in two implementations: `libcrux` (as used by OpenMLS) and `RustCrypto`.
//! Both must match the NIST ACVP answers for ML-KEM and ML-DSA (`spec/test-vectors/acvp-*.json`)
//! and the draft's for X-Wing (`xwing.json`, suites 0x004F and 0x0052), and agree on random input,
//! implicit rejection included.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::panic,
    reason = "a test reports failure by panicking; the workspace lints still bind the library"
)]
#![allow(
    deprecated,
    reason = "ACVP gives expanded keys; RustCrypto prefers seeds and marks this path"
)]

use libcrux_ml_dsa::ml_dsa_44 as lc_dsa;
use libcrux_ml_kem::mlkem768 as lc_kem;
use ml_dsa::{ExpandedSigningKey, MlDsa44, Signature, SigningKey, VerifyingKey};
use ml_kem::ml_kem_768::{Ciphertext, DecapsulationKey, EncapsulationKey};
use ml_kem::{Decapsulate, ExpandedKeyEncoding, KeyExport};
use proptest::prelude::*;
use serde_json::Value;

const KEM_VECTORS: &str = include_str!("../../../spec/test-vectors/acvp-ml-kem-768.json");
const DSA_VECTORS: &str = include_str!("../../../spec/test-vectors/acvp-ml-dsa-44.json");

fn unhex(v: &Value) -> Vec<u8> {
    let s = v.as_str().expect("a hex string");
    assert!(s.len().is_multiple_of(2), "odd hex");
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

fn array<const N: usize>(bytes: &[u8]) -> [u8; N] {
    bytes.try_into().unwrap_or_else(|_| panic!("expected {N} bytes, got {}", bytes.len()))
}

fn cases<'a>(root: &'a Value, group: &str, expected: usize) -> &'a [Value] {
    let list = root[group].as_array().expect("a list");
    // A vector file that lost cases must fail.
    assert_eq!(list.len(), expected, "{group}");
    list
}

// ML-KEM-768.

struct KemKeys {
    ek: Vec<u8>,
    dk: Vec<u8>,
}

fn rc_keygen(seed: [u8; 64]) -> KemKeys {
    let dk = DecapsulationKey::from_seed(seed.into());
    KemKeys { ek: dk.encapsulation_key().to_bytes().to_vec(), dk: dk.to_expanded_bytes().to_vec() }
}

fn lc_keygen(seed: [u8; 64]) -> KemKeys {
    let pair = lc_kem::generate_key_pair(seed);
    KemKeys {
        ek: pair.public_key().as_slice().to_vec(),
        dk: pair.private_key().as_slice().to_vec(),
    }
}

fn rc_encapsulate(ek: &[u8], m: [u8; 32]) -> (Vec<u8>, Vec<u8>) {
    let ek = EncapsulationKey::new(ek.try_into().unwrap()).unwrap();
    let (c, k) = ek.encapsulate_deterministic(&m.into());
    (c.to_vec(), k.to_vec())
}

fn lc_encapsulate(ek: &[u8], m: [u8; 32]) -> (Vec<u8>, Vec<u8>) {
    let ek = lc_kem::MlKem768PublicKey::from(array::<1184>(ek));
    let (c, k) = lc_kem::encapsulate(&ek, m);
    (c.as_slice().to_vec(), k.to_vec())
}

fn rc_decapsulate(dk: &[u8], c: &[u8]) -> Vec<u8> {
    let dk = DecapsulationKey::from_expanded_bytes(dk.try_into().unwrap()).unwrap();
    let c: Ciphertext = c.try_into().unwrap();
    dk.decapsulate(&c).to_vec()
}

fn lc_decapsulate(dk: &[u8], c: &[u8]) -> Vec<u8> {
    let dk = lc_kem::MlKem768PrivateKey::from(array::<2400>(dk));
    let c = lc_kem::MlKem768Ciphertext::from(array::<1088>(c));
    lc_kem::decapsulate(&dk, &c).to_vec()
}

#[test]
fn ml_kem_key_generation_gives_the_nist_answers_twice() {
    let root: Value = serde_json::from_str(KEM_VECTORS).unwrap();
    for case in cases(&root, "keyGen", 10) {
        let mut seed = [0u8; 64];
        seed[..32].copy_from_slice(&unhex(&case["d"]));
        seed[32..].copy_from_slice(&unhex(&case["z"]));
        for (who, keys) in [("libcrux", lc_keygen(seed)), ("RustCrypto", rc_keygen(seed))] {
            assert_eq!(keys.ek, unhex(&case["ek"]), "{who} ek, case {}", case["tcId"]);
            assert_eq!(keys.dk, unhex(&case["dk"]), "{who} dk, case {}", case["tcId"]);
        }
    }
}

#[test]
fn ml_kem_encapsulation_gives_the_nist_answers_twice() {
    let root: Value = serde_json::from_str(KEM_VECTORS).unwrap();
    for case in cases(&root, "encapsulation", 10) {
        let (ek, dk) = (unhex(&case["ek"]), unhex(&case["dk"]));
        let m: [u8; 32] = array(&unhex(&case["m"]));
        let expected = (unhex(&case["c"]), unhex(&case["k"]));
        assert_eq!(lc_encapsulate(&ek, m), expected, "libcrux, case {}", case["tcId"]);
        assert_eq!(rc_encapsulate(&ek, m), expected, "RustCrypto, case {}", case["tcId"]);
        assert_eq!(lc_decapsulate(&dk, &expected.0), expected.1);
        assert_eq!(rc_decapsulate(&dk, &expected.0), expected.1);
    }
}

#[test]
fn ml_kem_decapsulation_gives_the_nist_answers_including_implicit_rejection() {
    let root: Value = serde_json::from_str(KEM_VECTORS).unwrap();
    let mut rejected = 0;
    for case in cases(&root, "decapsulation", 10) {
        let (dk, c, k) = (unhex(&case["dk"]), unhex(&case["c"]), unhex(&case["k"]));
        assert_eq!(lc_decapsulate(&dk, &c), k, "libcrux, case {}", case["tcId"]);
        assert_eq!(rc_decapsulate(&dk, &c), k, "RustCrypto, case {}", case["tcId"]);
        if case["reason"].as_str().is_some_and(|r| r.contains("modif")) {
            rejected += 1;
        }
    }
    assert!(rejected > 0, "the vectors should include damaged ciphertexts");
}

#[test]
fn ml_kem_key_checks_refuse_what_nist_calls_invalid() {
    let root: Value = serde_json::from_str(KEM_VECTORS).unwrap();
    let mut refused = 0;
    for case in cases(&root, "encapsulationKeyCheck", 10) {
        let ek = unhex(&case["ek"]);
        let valid = case["testPassed"].as_bool().unwrap();
        let lc = <[u8; 1184]>::try_from(ek.as_slice()).is_ok_and(|bytes| {
            lc_kem::validate_public_key(&lc_kem::MlKem768PublicKey::from(bytes))
        });
        let rc = <&[u8; 1184]>::try_from(ek.as_slice())
            .is_ok_and(|bytes| EncapsulationKey::new(&(*bytes).into()).is_ok());
        assert_eq!((lc, rc), (valid, valid), "ek, case {} {}", case["tcId"], case["reason"]);
        refused += usize::from(!valid);
    }
    for case in cases(&root, "decapsulationKeyCheck", 10) {
        let dk = unhex(&case["dk"]);
        let valid = case["testPassed"].as_bool().unwrap();
        // libcrux validates a key with a ciphertext; any of the right size will do.
        let any_ciphertext = lc_kem::MlKem768Ciphertext::from([0u8; 1088]);
        let lc = <[u8; 2400]>::try_from(dk.as_slice()).is_ok_and(|bytes| {
            lc_kem::validate_private_key(&lc_kem::MlKem768PrivateKey::from(bytes), &any_ciphertext)
        });
        let rc = <&[u8; 2400]>::try_from(dk.as_slice())
            .is_ok_and(|bytes| DecapsulationKey::from_expanded_bytes(&(*bytes).into()).is_ok());
        assert_eq!((lc, rc), (valid, valid), "dk, case {} {}", case["tcId"], case["reason"]);
        refused += usize::from(!valid);
    }
    assert!(refused > 0, "the vectors should include invalid keys");
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn ml_kem_both_agree_on_random_input(seed in any::<[u8; 32]>(), z in any::<[u8; 32]>(), m in any::<[u8; 32]>(), at in 0usize..1088, bit in 0u8..8) {
        let mut full = [0u8; 64];
        full[..32].copy_from_slice(&seed);
        full[32..].copy_from_slice(&z);
        let (lc, rc) = (lc_keygen(full), rc_keygen(full));
        prop_assert_eq!(&lc.ek, &rc.ek);
        prop_assert_eq!(&lc.dk, &rc.dk);
        let (c, k) = lc_encapsulate(&lc.ek, m);
        prop_assert_eq!(rc_encapsulate(&rc.ek, m), (c.clone(), k.clone()));
        prop_assert_eq!(&lc_decapsulate(&rc.dk, &c), &k);
        prop_assert_eq!(&rc_decapsulate(&lc.dk, &c), &k);
        // A damaged ciphertext gives both the same other secret (implicit rejection).
        let mut damaged = c;
        damaged[at] ^= 1 << bit;
        let rejected = lc_decapsulate(&lc.dk, &damaged);
        prop_assert_ne!(&rejected, &k);
        prop_assert_eq!(rc_decapsulate(&rc.dk, &damaged), rejected);
    }
}

// ML-DSA-44.

struct DsaKeys {
    pk: Vec<u8>,
    sk: Vec<u8>,
}

fn rc_dsa_keygen(seed: [u8; 32]) -> DsaKeys {
    let key = SigningKey::<MlDsa44>::from_seed(&seed.into());
    let expanded = key.expanded_key();
    DsaKeys { pk: expanded.verifying_key().encode().to_vec(), sk: expanded.to_expanded().to_vec() }
}

fn lc_dsa_keygen(seed: [u8; 32]) -> DsaKeys {
    let pair = lc_dsa::generate_key_pair(seed);
    DsaKeys { pk: pair.verification_key.as_ref().to_vec(), sk: pair.signing_key.as_ref().to_vec() }
}

fn rc_key(sk: &[u8]) -> ExpandedSigningKey<MlDsa44> {
    ExpandedSigningKey::from_expanded(&sk.try_into().unwrap())
}

fn lc_key(sk: &[u8]) -> lc_dsa::MLDSA44SigningKey {
    lc_dsa::MLDSA44SigningKey::new(array(sk))
}

/// FIPS 204 pure interface: the context precedes the message.
fn rc_sign(sk: &[u8], message: &[u8], context: &[u8], rnd: [u8; 32]) -> Vec<u8> {
    let prefix = [0u8, u8::try_from(context.len()).unwrap()];
    rc_key(sk).sign_internal(&[&prefix, context, message], &rnd.into()).encode().to_vec()
}

fn lc_sign(sk: &[u8], message: &[u8], context: &[u8], rnd: [u8; 32]) -> Vec<u8> {
    lc_dsa::sign(&lc_key(sk), message, context, rnd).unwrap().as_ref().to_vec()
}

fn rc_sign_internal(sk: &[u8], message: &[u8], rnd: [u8; 32]) -> Vec<u8> {
    rc_key(sk).sign_internal(&[message], &rnd.into()).encode().to_vec()
}

fn lc_sign_internal(sk: &[u8], message: &[u8], rnd: [u8; 32]) -> Vec<u8> {
    lc_dsa::sign_internal(&lc_key(sk), message, rnd).unwrap().as_ref().to_vec()
}

fn rc_verifies(pk: &[u8], message: &[u8], context: Option<&[u8]>, signature: &[u8]) -> bool {
    let (Ok(pk), Ok(signature)) = (<[u8; 1312]>::try_from(pk), <[u8; 2420]>::try_from(signature))
    else {
        return false;
    };
    let key = VerifyingKey::<MlDsa44>::decode(&pk.into());
    let Some(signature) = Signature::<MlDsa44>::decode(&signature.into()) else { return false };
    match context {
        Some(context) => key.verify_with_context(message, context, &signature),
        None => key.verify_internal(message, &signature),
    }
}

fn lc_verifies(pk: &[u8], message: &[u8], context: Option<&[u8]>, signature: &[u8]) -> bool {
    let (Ok(pk), Ok(signature)) = (<[u8; 1312]>::try_from(pk), <[u8; 2420]>::try_from(signature))
    else {
        return false;
    };
    let key = lc_dsa::MLDSA44VerificationKey::new(pk);
    let signature = lc_dsa::MLDSA44Signature::new(signature);
    match context {
        Some(context) => lc_dsa::verify(&key, message, context, &signature).is_ok(),
        None => lc_dsa::verify_internal(&key, message, &signature).is_ok(),
    }
}

fn rnd_of(case: &Value) -> [u8; 32] {
    if case["deterministic"].as_bool().unwrap() { [0; 32] } else { array(&unhex(&case["rnd"])) }
}

#[test]
fn ml_dsa_key_generation_gives_the_nist_answers_twice() {
    let root: Value = serde_json::from_str(DSA_VECTORS).unwrap();
    for case in cases(&root, "keyGen", 10) {
        let seed: [u8; 32] = array(&unhex(&case["seed"]));
        for (who, keys) in [("libcrux", lc_dsa_keygen(seed)), ("RustCrypto", rc_dsa_keygen(seed))] {
            assert_eq!(keys.pk, unhex(&case["pk"]), "{who} pk, case {}", case["tcId"]);
            assert_eq!(keys.sk, unhex(&case["sk"]), "{who} sk, case {}", case["tcId"]);
        }
    }
}

#[test]
fn ml_dsa_signing_gives_the_nist_answers_twice() {
    let root: Value = serde_json::from_str(DSA_VECTORS).unwrap();
    for case in cases(&root, "sigGen", 20) {
        let (sk, message) = (unhex(&case["sk"]), unhex(&case["message"]));
        let rnd = rnd_of(case);
        let expected = unhex(&case["signature"]);
        let (lc, rc) = if case["interface"] == "external" {
            let context = unhex(&case["context"]);
            (lc_sign(&sk, &message, &context, rnd), rc_sign(&sk, &message, &context, rnd))
        } else {
            (lc_sign_internal(&sk, &message, rnd), rc_sign_internal(&sk, &message, rnd))
        };
        assert_eq!(lc, expected, "libcrux, case {}", case["tcId"]);
        assert_eq!(rc, expected, "RustCrypto, case {}", case["tcId"]);
    }
}

#[test]
fn ml_dsa_verification_gives_the_nist_verdicts_twice() {
    let root: Value = serde_json::from_str(DSA_VECTORS).unwrap();
    let (mut accepted, mut refused) = (0, 0);
    for case in cases(&root, "sigVer", 30) {
        let (pk, message, signature) =
            (unhex(&case["pk"]), unhex(&case["message"]), unhex(&case["signature"]));
        let context = (case["interface"] == "external").then(|| unhex(&case["context"]));
        let expected = case["testPassed"].as_bool().unwrap();
        let lc = lc_verifies(&pk, &message, context.as_deref(), &signature);
        let rc = rc_verifies(&pk, &message, context.as_deref(), &signature);
        assert_eq!((lc, rc), (expected, expected), "case {} {}", case["tcId"], case["reason"]);
        if expected { accepted += 1 } else { refused += 1 }
    }
    assert!(accepted > 0 && refused > 0, "{accepted} accepted, {refused} refused");
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    #[test]
    fn ml_dsa_both_agree_on_random_input(
        seed in any::<[u8; 32]>(), rnd in any::<[u8; 32]>(),
        message in proptest::collection::vec(any::<u8>(), 0..300),
        context in proptest::collection::vec(any::<u8>(), 0..=255),
        at in 0usize..2420, bit in 0u8..8,
    ) {
        let (lc, rc) = (lc_dsa_keygen(seed), rc_dsa_keygen(seed));
        prop_assert_eq!(&lc.pk, &rc.pk);
        prop_assert_eq!(&lc.sk, &rc.sk);
        let signature = lc_sign(&lc.sk, &message, &context, rnd);
        prop_assert_eq!(&rc_sign(&rc.sk, &message, &context, rnd), &signature);
        prop_assert!(lc_verifies(&rc.pk, &message, Some(&context), &signature));
        prop_assert!(rc_verifies(&lc.pk, &message, Some(&context), &signature));
        let mut damaged = signature.clone();
        damaged[at] ^= 1 << bit;
        prop_assert!(!lc_verifies(&lc.pk, &message, Some(&context), &damaged));
        prop_assert!(!rc_verifies(&rc.pk, &message, Some(&context), &damaged));
        let mut other = message;
        other.push(0);
        prop_assert!(!lc_verifies(&lc.pk, &other, Some(&context), &signature));
        prop_assert!(!rc_verifies(&rc.pk, &other, Some(&context), &signature));
    }
}

// X-Wing (X25519 and ML-KEM-768), suites 0x004F and 0x0052.

const XWING_VECTORS: &str = include_str!("../../../spec/test-vectors/xwing.json");

use libcrux_kem::{Algorithm, Ct, PrivateKey, key_gen_derand};
use x_wing::{DecapsulationKey as XWingSecret, EncapsulationKey as XWingPublic};

struct Sealed {
    ciphertext: Vec<u8>,
    secret: Vec<u8>,
}

fn lc_xwing_public(seed: [u8; 32]) -> (PrivateKey, libcrux_kem::PublicKey) {
    key_gen_derand(Algorithm::XWingKemDraft06, &seed).unwrap()
}

fn lc_xwing_seal(public: &[u8], randomness: [u8; 64]) -> Sealed {
    let key = libcrux_kem::PublicKey::decode(Algorithm::XWingKemDraft06, public).unwrap();
    let (secret, ciphertext) = key.encapsulate_derand(&randomness).unwrap();
    Sealed { ciphertext: ciphertext.encode(), secret: secret.encode() }
}

fn lc_xwing_open(seed: [u8; 32], ciphertext: &[u8]) -> Vec<u8> {
    let (private, _) = lc_xwing_public(seed);
    Ct::decode(Algorithm::XWingKemDraft06, ciphertext)
        .unwrap()
        .decapsulate(&private)
        .unwrap()
        .encode()
}

fn rc_xwing_public(seed: [u8; 32]) -> Vec<u8> {
    use x_wing::Decapsulator as _;
    XWingSecret::from(seed).encapsulation_key().to_bytes().to_vec()
}

fn rc_xwing_seal(public: &[u8], randomness: [u8; 64]) -> Sealed {
    let key = XWingPublic::try_from(public).unwrap();
    let (ciphertext, secret) = key.encapsulate_deterministic(&randomness.into());
    Sealed { ciphertext: ciphertext.to_vec(), secret: secret.to_vec() }
}

fn rc_xwing_open(seed: [u8; 32], ciphertext: &[u8]) -> Vec<u8> {
    XWingSecret::from(seed).decapsulate(ciphertext.try_into().unwrap()).to_vec()
}

#[test]
fn x_wing_gives_the_answers_of_the_draft_twice() {
    let root: Value = serde_json::from_str(XWING_VECTORS).unwrap();
    for case in cases(&root, "cases", 3) {
        let seed: [u8; 32] = array(&unhex(&case["sk"]));
        let randomness: [u8; 64] = array(&unhex(&case["eseed"]));
        let (public, ciphertext, secret) =
            (unhex(&case["pk"]), unhex(&case["ct"]), unhex(&case["ss"]));
        assert_eq!(lc_xwing_public(seed).1.encode(), public, "libcrux public key");
        assert_eq!(rc_xwing_public(seed), public, "RustCrypto public key");
        for (who, sealed) in [
            ("libcrux", lc_xwing_seal(&public, randomness)),
            ("RustCrypto", rc_xwing_seal(&public, randomness)),
        ] {
            assert_eq!(sealed.ciphertext, ciphertext, "{who} ciphertext");
            assert_eq!(sealed.secret, secret, "{who} secret");
        }
        assert_eq!(lc_xwing_open(seed, &ciphertext), secret, "libcrux opens");
        assert_eq!(rc_xwing_open(seed, &ciphertext), secret, "RustCrypto opens");
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn x_wing_both_agree_on_random_input(seed in any::<[u8; 32]>(), left in any::<[u8; 32]>(), right in any::<[u8; 32]>(), at in 0usize..1120, bit in 0u8..8) {
        let mut randomness = [0u8; 64];
        randomness[..32].copy_from_slice(&left);
        randomness[32..].copy_from_slice(&right);
        let public = rc_xwing_public(seed);
        prop_assert_eq!(&lc_xwing_public(seed).1.encode(), &public);
        let sealed = lc_xwing_seal(&public, randomness);
        let other = rc_xwing_seal(&public, randomness);
        prop_assert_eq!(&sealed.ciphertext, &other.ciphertext);
        prop_assert_eq!(&sealed.secret, &other.secret);
        prop_assert_eq!(&lc_xwing_open(seed, &other.ciphertext), &sealed.secret);
        prop_assert_eq!(&rc_xwing_open(seed, &sealed.ciphertext), &sealed.secret);
        // A damaged ciphertext gives both the same other secret.
        let mut damaged = sealed.ciphertext;
        damaged[at] ^= 1 << bit;
        let rejected = lc_xwing_open(seed, &damaged);
        prop_assert_ne!(&rejected, &sealed.secret);
        prop_assert_eq!(rc_xwing_open(seed, &damaged), rejected);
    }
}
