// SPDX-License-Identifier: AGPL-3.0-only
//! Secret bytes with redacted `Debug`, zeroizing drop and constant-time comparison.

use constant_time_eq::constant_time_eq;
use std::fmt;
use zeroize::Zeroizing;

/// Keys, tokens and shared secrets.
///
/// Deliberately no `Clone`, `Display`, `Serialize` or `AsRef<[u8]>`: every copy goes through the
/// searchable [`SecretBytes::expose`]. Memory is zeroized on drop, which does not stop other
/// copies by compiler or OS.
pub struct SecretBytes(Zeroizing<Vec<u8>>);

impl SecretBytes {
    /// Takes ownership of a `Vec` nothing else holds.
    #[must_use]
    pub fn new(bytes: Vec<u8>) -> Self {
        Self(Zeroizing::new(bytes))
    }

    /// The secret. Keep the borrow short, as every use risks a leak.
    #[must_use]
    pub fn expose(&self) -> &[u8] {
        &self.0
    }

    /// Length in bytes.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl PartialEq for SecretBytes {
    /// Constant time in content; lengths are not secret. Verified by timing on x86 and Apple
    /// silicon.
    fn eq(&self, other: &Self) -> bool {
        constant_time_eq(&self.0, &other.0)
    }
}

impl Eq for SecretBytes {}

impl fmt::Debug for SecretBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretBytes(<redacted>)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_never_shows_the_bytes_or_their_number() {
        let secret = SecretBytes::new(vec![0x41; 32]);
        let shown = format!("{secret:?} {secret:#?}");
        assert!(!shown.contains("41") && !shown.contains("65") && !shown.contains("32"));
        assert!(shown.contains("redacted"));
    }

    #[test]
    fn equal_content_is_equal_and_different_content_is_not() {
        let a = SecretBytes::new(vec![1, 2, 3]);
        assert!(a == SecretBytes::new(vec![1, 2, 3]));
        assert!(a != SecretBytes::new(vec![1, 2, 4]));
        assert!(a != SecretBytes::new(vec![1, 2]));
    }

    #[test]
    fn a_difference_anywhere_is_a_difference() {
        // Lengths around the comparison block sizes.
        for length in [1usize, 15, 16, 17, 31, 32, 33, 48, 63, 64, 65, 200] {
            let secret = SecretBytes::new(vec![0x5A; length]);
            assert!(secret == SecretBytes::new(vec![0x5A; length]), "{length}");
            for at in 0..length {
                let mut other = vec![0x5A; length];
                other[at] ^= 0x80;
                assert!(secret != SecretBytes::new(other), "{length} at {at}");
            }
        }
    }

    #[test]
    fn exposes_what_it_was_given() {
        let secret = SecretBytes::new(vec![9, 8, 7]);
        assert_eq!(secret.expose(), &[9, 8, 7]);
        assert_eq!(secret.len(), 3);
        assert!(!secret.is_empty());
        assert!(SecretBytes::new(Vec::new()).is_empty());
    }
}
