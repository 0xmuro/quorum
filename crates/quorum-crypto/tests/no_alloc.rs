// SPDX-License-Identifier: AGPL-3.0-only
//! Join and frame paths do not allocate; the last test proves the counter counts.

use quorum_crypto::SecretBytes;
use quorum_crypto::suite::{
    CLASSICAL, HYBRID_KEM_ED25519, HYBRID_KEM_ML_DSA, ML_KEM_ED25519, Policy, negotiate,
};
use quorum_test_alloc::{CountingAllocator, count};
use std::hint::black_box;

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

#[test]
fn choosing_a_suite_does_not_allocate() {
    let offered = [CLASSICAL, ML_KEM_ED25519, HYBRID_KEM_ED25519, HYBRID_KEM_ML_DSA];
    for policy in [Policy::HybridKem, Policy::HybridKemPqSignature, Policy::Any] {
        let (chosen, allocations) = count(|| negotiate(black_box(&offered), black_box(policy)));
        assert!(chosen.is_ok());
        assert_eq!(allocations, 0, "negotiate allocated under {policy:?}");
    }
}

#[test]
fn a_refusal_does_not_allocate_either() {
    let (chosen, allocations) = count(|| negotiate(black_box(&[CLASSICAL]), Policy::default()));
    assert!(chosen.is_err());
    assert_eq!(allocations, 0);
}

#[test]
fn comparing_secrets_does_not_allocate() {
    let a = SecretBytes::new(vec![7; 32]);
    let b = SecretBytes::new(vec![7; 32]);
    let (equal, allocations) = count(|| black_box(&a) == black_box(&b));
    assert!(equal);
    assert_eq!(allocations, 0);
    let (exposed, allocations) = count(|| black_box(&a).expose().len());
    assert_eq!(exposed, 32);
    assert_eq!(allocations, 0);
}

#[test]
fn the_counter_sees_an_allocation_when_there_is_one() {
    let (boxed, allocations) = count(|| black_box(Box::new([0u8; 64])));
    assert_eq!(boxed.len(), 64);
    assert!(allocations >= 1, "the counter did not notice a Box::new");
    let (grown, allocations) = count(|| {
        let mut v: Vec<u8> = Vec::new();
        v.extend_from_slice(black_box(&[1, 2, 3]));
        v
    });
    assert_eq!(grown.len(), 3);
    assert!(allocations >= 1, "the counter did not notice a Vec growing");
}
