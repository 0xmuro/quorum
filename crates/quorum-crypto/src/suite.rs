// SPDX-License-Identifier: AGPL-3.0-only
//! Cipher suites and the policy that picks one.
//!
//! The suite is chosen from what both sides offer and what the local policy allows. A suite not
//! in the table is refused, and the strongest acceptable one wins whatever order the peer lists
//! them, so a peer cannot force a downgrade.
//!
//! The code points are the provisional ones of `draft-ietf-mls-pq-ciphersuites` as implemented by
//! OpenMLS 0.10.0-rc.1; `0xF042` is an OpenMLS private code. They change with the draft. AEAD and
//! hash are fixed by each code point.
//!
//! Recorded traffic can be decrypted years later, so a hybrid key exchange is required now,
//! while a post-quantum signature matters only once a quantum forger exists. Hence two policy
//! levels (`docs/ARCHITECTURE.md`, "Cipher suites"). MLS has no hybrid *signature* yet; ML-DSA
//! alone exists.

/// A key exchange mechanism.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kem {
    /// X25519 alone: broken by a quantum computer.
    X25519,
    /// ML-KEM-768 alone: young; a classical break would end secrecy.
    MlKem768,
    /// X25519 and ML-KEM-768: secret while either holds.
    X25519MlKem768,
}

/// A signature mechanism.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signature {
    /// Ed25519: forgeable by a quantum computer.
    Ed25519,
    /// ML-DSA-44 (FIPS 204): post-quantum, young.
    MlDsa44,
}

impl Kem {
    const fn is_hybrid(self) -> bool {
        matches!(self, Self::X25519MlKem768)
    }

    /// 0: quantum breakable; 1: one young post-quantum half; 2: both.
    const fn strength(self) -> u8 {
        match self {
            Self::X25519 => 0,
            Self::MlKem768 => 1,
            Self::X25519MlKem768 => 2,
        }
    }
}

impl Signature {
    const fn is_post_quantum(self) -> bool {
        matches!(self, Self::MlDsa44)
    }
}

/// Wire number of a suite.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SuiteId(pub u16);

/// Key exchange and signature of a group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Suite {
    /// Wire identifier.
    pub id: SuiteId,
    /// Key exchange.
    pub kem: Kem,
    /// Signature.
    pub signature: Signature,
}

/// `MLS_128_MLKEM768X25519_CHACHA20POLY1305_SHA384_MLDSA44`.
pub const HYBRID_KEM_ML_DSA: SuiteId = SuiteId(0x0052);
/// `MLS_128_MLKEM768X25519_AES128GCM_SHA256_Ed25519`.
pub const HYBRID_KEM_ED25519: SuiteId = SuiteId(0x004F);
/// `MLS_128_MLKEM768_AES256GCM_SHA384_Ed25519`: no classical half in the key exchange.
pub const ML_KEM_ED25519: SuiteId = SuiteId(0xF042);
/// `MLS_128_DHKEMX25519_AES128GCM_SHA256_Ed25519`: the MLS baseline, not post-quantum.
pub const CLASSICAL: SuiteId = SuiteId(0x0001);

/// Known suites, strongest first; the first one offered and accepted wins. [`rank`] must not
/// increase down the table.
pub const REGISTRY: [Suite; 4] = [
    Suite { id: HYBRID_KEM_ML_DSA, kem: Kem::X25519MlKem768, signature: Signature::MlDsa44 },
    Suite { id: HYBRID_KEM_ED25519, kem: Kem::X25519MlKem768, signature: Signature::Ed25519 },
    Suite { id: ML_KEM_ED25519, kem: Kem::MlKem768, signature: Signature::Ed25519 },
    Suite { id: CLASSICAL, kem: Kem::X25519, signature: Signature::Ed25519 },
];

/// Ordering strength: the key exchange weighs twice a post-quantum signature, since secrecy of
/// recorded traffic is the urgent property.
#[must_use]
pub const fn rank(suite: &Suite) -> u8 {
    suite.kem.strength() * 2 + suite.signature.is_post_quantum() as u8
}

/// Which suites a deployment accepts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Policy {
    /// Hybrid key exchange with a classical or post-quantum signature. Default until MLS offers a
    /// hybrid post-quantum signature. Protects recorded traffic against a quantum adversary, not
    /// yet authenticity.
    #[default]
    HybridKem,
    /// Hybrid key exchange and a post-quantum signature; the target level.
    HybridKemPqSignature,
    /// Anything in the registry, classical included. For tests and migration measurements; never a
    /// default.
    Any,
}

impl Policy {
    /// Whether the policy allows the suite.
    #[must_use]
    pub const fn accepts(self, suite: &Suite) -> bool {
        match self {
            Self::HybridKem => suite.kem.is_hybrid(),
            Self::HybridKemPqSignature => {
                suite.kem.is_hybrid() && suite.signature.is_post_quantum()
            }
            Self::Any => true,
        }
    }
}

/// Why no suite was chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum NegotiationError {
    /// No offered suite is both known and allowed.
    #[error("no cipher suite is acceptable to both sides under the current policy")]
    NoAcceptableSuite,
}

/// Picks the suite for a connection or group: the first entry of [`REGISTRY`] that `offered` (in
/// any order) contains and the policy accepts.
///
/// # Errors
///
/// [`NegotiationError::NoAcceptableSuite`] when none qualifies. The caller must close the
/// connection: retrying with a weaker policy on the peer's request is the downgrade this prevents.
pub fn negotiate(offered: &[SuiteId], policy: Policy) -> Result<Suite, NegotiationError> {
    REGISTRY
        .iter()
        .find(|suite| policy.accepts(suite) && offered.contains(&suite.id))
        .copied()
        .ok_or(NegotiationError::NoAcceptableSuite)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn id_of(offered: &[SuiteId], policy: Policy) -> Result<SuiteId, NegotiationError> {
        negotiate(offered, policy).map(|suite| suite.id)
    }

    #[test]
    fn the_default_policy_requires_a_hybrid_key_exchange() {
        assert_eq!(Policy::default(), Policy::HybridKem);
    }

    #[test]
    fn a_peer_that_offers_only_classical_is_refused_by_default() {
        assert_eq!(
            id_of(&[CLASSICAL], Policy::default()),
            Err(NegotiationError::NoAcceptableSuite)
        );
    }

    #[test]
    fn a_peer_that_offers_a_key_exchange_without_the_classical_half_is_refused_by_default() {
        assert_eq!(
            id_of(&[ML_KEM_ED25519], Policy::default()),
            Err(NegotiationError::NoAcceptableSuite)
        );
    }

    #[test]
    fn a_hybrid_key_exchange_with_a_classical_signature_is_accepted_by_default() {
        assert_eq!(id_of(&[HYBRID_KEM_ED25519], Policy::default()), Ok(HYBRID_KEM_ED25519));
    }

    #[test]
    fn the_strongest_suite_wins_whatever_order_the_peer_lists() {
        let strong_first = [HYBRID_KEM_ML_DSA, HYBRID_KEM_ED25519, ML_KEM_ED25519, CLASSICAL];
        let strong_last = [CLASSICAL, ML_KEM_ED25519, HYBRID_KEM_ED25519, HYBRID_KEM_ML_DSA];
        for offered in [strong_first, strong_last] {
            assert_eq!(id_of(&offered, Policy::default()), Ok(HYBRID_KEM_ML_DSA));
        }
    }

    #[test]
    fn the_target_level_refuses_a_classical_signature() {
        let policy = Policy::HybridKemPqSignature;
        assert_eq!(id_of(&[HYBRID_KEM_ED25519], policy), Err(NegotiationError::NoAcceptableSuite));
        assert_eq!(id_of(&[HYBRID_KEM_ED25519, HYBRID_KEM_ML_DSA], policy), Ok(HYBRID_KEM_ML_DSA));
    }

    #[test]
    fn unknown_and_empty_offers_are_refused_even_by_the_most_permissive_policy() {
        assert!(negotiate(&[], Policy::Any).is_err());
        assert!(negotiate(&[SuiteId(0), SuiteId(0xFFFF), SuiteId(0x0003)], Policy::Any).is_err());
    }

    #[test]
    fn the_permissive_policy_really_permits() {
        assert_eq!(id_of(&[CLASSICAL], Policy::Any), Ok(CLASSICAL));
        assert_eq!(id_of(&[ML_KEM_ED25519], Policy::Any), Ok(ML_KEM_ED25519));
    }

    #[test]
    fn a_hybrid_key_exchange_outranks_a_post_quantum_signature() {
        // What `rank` stands for, independent of the registry: a hybrid key exchange with a
        // classical signature ranks above a single-algorithm exchange with ML-DSA.
        let hybrid_classical =
            Suite { id: SuiteId(1), kem: Kem::X25519MlKem768, signature: Signature::Ed25519 };
        let single_pq_signature =
            Suite { id: SuiteId(2), kem: Kem::MlKem768, signature: Signature::MlDsa44 };
        let classical_pq_signature =
            Suite { id: SuiteId(3), kem: Kem::X25519, signature: Signature::MlDsa44 };
        assert!(rank(&hybrid_classical) > rank(&single_pq_signature));
        assert!(rank(&single_pq_signature) > rank(&classical_pq_signature));
        // A post-quantum signature still counts at equal key exchange.
        let hybrid_pq = Suite { signature: Signature::MlDsa44, ..hybrid_classical };
        assert!(rank(&hybrid_pq) > rank(&hybrid_classical));
    }

    #[test]
    fn the_registry_is_ordered_strongest_first_and_has_unique_ids() {
        for (i, a) in REGISTRY.iter().enumerate() {
            for b in &REGISTRY[i + 1..] {
                assert_ne!(a.id, b.id);
                assert!(rank(a) > rank(b), "{:?} must be stronger than {:?}", a.id, b.id);
            }
        }
    }

    proptest! {
        /// For any peer input, the default policy never yields a suite without a hybrid key
        /// exchange and always yields the strongest acceptable offered one.
        #[test]
        fn the_default_policy_yields_the_strongest_acceptable_offer_and_nothing_weaker_than_hybrid(
            noise in proptest::collection::vec(any::<u16>().prop_map(SuiteId), 0..12),
            known in proptest::collection::vec(0usize..4, 0..8),
        ) {
            let mut offered = noise;
            offered.extend(known.iter().map(|&i| REGISTRY[i].id));
            let chosen = negotiate(&offered, Policy::default());
            let best = REGISTRY
                .iter()
                .filter(|s| offered.contains(&s.id) && Policy::default().accepts(s))
                .map(rank)
                .max();
            match (chosen, best) {
                (Ok(suite), Some(best)) => {
                    prop_assert!(suite.kem.is_hybrid());
                    prop_assert!(offered.contains(&suite.id));
                    prop_assert_eq!(rank(&suite), best);
                }
                (Err(_), None) => {}
                (chosen, best) => prop_assert!(false, "mismatch: {chosen:?} vs {best:?}"),
            }
        }

        /// A stricter policy never accepts what a looser one refuses.
        #[test]
        fn policies_are_nested(index in 0usize..4) {
            let suite = &REGISTRY[index];
            if Policy::HybridKemPqSignature.accepts(suite) {
                prop_assert!(Policy::HybridKem.accepts(suite));
            }
            if Policy::HybridKem.accepts(suite) {
                prop_assert!(Policy::Any.accepts(suite));
            }
        }
    }
}
