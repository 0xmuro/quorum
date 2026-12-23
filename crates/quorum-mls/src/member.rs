// SPDX-License-Identifier: AGPL-3.0-only
//! A member's signing key for one stay in a room, from the client's own storage rather than
//! OpenMLS's test signer.
//!
//! Ed25519, the suite's signature, from the same implementation as the provider and delivery keys.
//! Nothing verifies identity: the credential name is self-declared. A host keeping the seed lets
//! the member return to an approval room without asking again.

use openmls::prelude::{BasicCredential, CredentialWithKey};
use openmls_traits::OpenMlsProvider;
use openmls_traits::random::OpenMlsRand;
use openmls_traits::signatures::{Signer, SignerError};
use openmls_traits::types::SignatureScheme;
use zeroize::Zeroizing;

/// Maximum name characters kept and shown.
pub(crate) const MAX_NAME_CHARS: usize = 40;
/// Name of an unnamed member.
const NO_NAME: &str = "Guest";

/// A signing key and its credential.
pub struct Member {
    secret: Zeroizing<[u8; 32]>,
    public: [u8; 32],
    name: String,
}

impl core::fmt::Debug for Member {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Member").finish_non_exhaustive()
    }
}

impl Member {
    /// A member keyed from a secret, reusable `seed`, named `name`.
    #[must_use]
    pub fn from_seed(seed: &[u8; 32], name: &str) -> Self {
        let secret = Zeroizing::new(*seed);
        let mut public = [0; 32];
        libcrux_ed25519::secret_to_public(&mut public, &secret);
        let name: String =
            name.trim().chars().filter(|c| !c.is_control()).take(MAX_NAME_CHARS).collect();
        let name = if name.is_empty() { NO_NAME.to_owned() } else { name };
        Self { secret, public, name }
    }

    /// A member with a new key.
    ///
    /// # Errors
    ///
    /// [`crate::admission::Error::Provider`] without randomness.
    pub fn new<P: OpenMlsProvider>(provider: &P) -> Result<Self, crate::admission::Error> {
        let failed = |_| crate::admission::Error::Provider;
        let secret = Zeroizing::new(provider.rand().random_array::<32>().map_err(failed)?);
        Ok(Self::from_seed(&secret, ""))
    }

    /// Public signing key, by which a link names its organizer.
    #[must_use]
    pub const fn public_key(&self) -> &[u8; 32] {
        &self.public
    }

    /// The member's identity in the group.
    #[must_use]
    pub fn credential(&self) -> CredentialWithKey {
        CredentialWithKey {
            credential: BasicCredential::new(self.name.clone().into_bytes()).into(),
            signature_key: self.public.to_vec().into(),
        }
    }
}

impl Signer for Member {
    fn sign(&self, payload: &[u8]) -> Result<Vec<u8>, SignerError> {
        libcrux_ed25519::sign(payload, &self.secret)
            .map(|signature| signature.to_vec())
            .map_err(|_| SignerError::SigningError)
    }

    fn signature_scheme(&self) -> SignatureScheme {
        SignatureScheme::ED25519
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::admission::SUITE;
    use ed25519_dalek::{Signature, Verifier, VerifyingKey};
    use openmls_libcrux_crypto::Provider;

    #[test]
    fn what_a_member_signs_checks_out_in_a_second_implementation() {
        let provider = Provider::new().unwrap();
        let member = Member::new(&provider).unwrap();
        assert_eq!(member.signature_scheme(), SUITE.signature_algorithm());
        let signature = member.sign(b"what is said").unwrap();
        let signature = Signature::from_slice(&signature).unwrap();
        let key = member.credential().signature_key;
        let key: [u8; 32] = key.as_slice().try_into().unwrap();
        let key = VerifyingKey::from_bytes(&key).unwrap();
        assert!(key.verify(b"what is said", &signature).is_ok());
        assert!(key.verify(b"something else", &signature).is_err());
    }

    #[test]
    fn the_same_seed_is_the_same_member_and_a_name_is_bounded() {
        let long = "x".repeat(100);
        let (one, again) =
            (Member::from_seed(&[7; 32], "  Ann\n "), Member::from_seed(&[7; 32], &long));
        assert_eq!(one.public, again.public);
        assert_eq!(one.name, "Ann");
        assert_eq!(again.name.chars().count(), MAX_NAME_CHARS);
    }

    #[test]
    fn every_member_is_another_and_its_key_is_never_printed() {
        let provider = Provider::new().unwrap();
        let (one, other) = (Member::new(&provider).unwrap(), Member::new(&provider).unwrap());
        assert_ne!(one.public, other.public);
        assert_eq!((one.name.as_str(), other.name.as_str()), ("Guest", "Guest"));
        assert_ne!(*one.secret, one.public);
        let printed = format!("{one:?}");
        assert!(printed.starts_with("Member") && !printed.contains('['), "{printed}");
    }
}
