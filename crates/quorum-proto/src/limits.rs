// SPDX-License-Identifier: AGPL-3.0-only
//! Size limits client and server agree on.
//!
//! The values are in `spec/limits.txt`; clients need them at compile time, so they are repeated
//! here and a test keeps them equal. The client checks before sending, as the server only refuses.

/// Maximum MLS commit, in bytes.
pub const MAX_COMMIT_BYTES: usize = 8 * 1024 * 1024;

/// Maximum Welcome, in bytes.
pub const MAX_WELCOME_BYTES: usize = 64 * 1024 * 1024;

/// Maximum signalling socket frame, in bytes.
pub const MAX_FRAME_BYTES: usize = 12 * 1024 * 1024;

/// Maximum relayed SDP, in bytes.
pub const MAX_SDP_BYTES: usize = 64 * 1024;

/// Maximum relayed ICE candidate line, in bytes.
pub const MAX_CANDIDATE_BYTES: usize = 1024;

/// Maximum candidate `mid`, in bytes.
pub const MAX_MID_BYTES: usize = 64;

/// Maximum sealed join request, in bytes.
pub const MAX_JOIN_REQUEST_BYTES: usize = 16 * 1024;

/// Maximum bytes one member passes to another, in bytes.
pub const MAX_SIGNAL_BYTES: usize = 68 * 1024;

/// Maximum newcomers per commit and Welcome.
pub const MAX_BATCH_MEMBERS: usize = 100;

/// Whether a commit of `len` bytes fits.
#[must_use]
pub const fn commit_fits(len: usize) -> bool {
    len <= MAX_COMMIT_BYTES
}

/// Whether a Welcome of `len` bytes fits.
#[must_use]
pub const fn welcome_fits(len: usize) -> bool {
    len <= MAX_WELCOME_BYTES
}

/// Padded base64 length of `len` bytes, as a commit travels; `None` on overflow.
#[must_use]
pub const fn base64_len(len: usize) -> Option<usize> {
    match len.checked_add(2) {
        Some(padded) => (padded / 3).checked_mul(4),
        None => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const SPEC: &str = include_str!("../../../spec/limits.txt");

    fn spec(name: &str) -> usize {
        SPEC.lines()
            .filter(|line| !line.starts_with('#') && !line.is_empty())
            .find_map(|line| {
                let (key, value) = line.split_once(' ')?;
                (key == name).then(|| value.parse().ok()).flatten()
            })
            .unwrap_or_else(|| panic!("{name} is not in spec/limits.txt"))
    }

    #[test]
    fn constants_agree_with_the_shared_spec() {
        assert_eq!(MAX_COMMIT_BYTES, spec("max_commit_bytes"));
        assert_eq!(MAX_WELCOME_BYTES, spec("max_welcome_bytes"));
        assert_eq!(MAX_FRAME_BYTES, spec("max_frame_bytes"));
        assert_eq!(MAX_SDP_BYTES, spec("max_sdp_bytes"));
        assert_eq!(MAX_CANDIDATE_BYTES, spec("max_candidate_bytes"));
        assert_eq!(MAX_MID_BYTES, spec("max_mid_bytes"));
        assert_eq!(MAX_JOIN_REQUEST_BYTES, spec("max_join_request_bytes"));
        assert_eq!(MAX_SIGNAL_BYTES, spec("max_signal_bytes"));
        assert_eq!(MAX_BATCH_MEMBERS, spec("max_batch_members"));
    }

    #[test]
    fn a_maximal_commit_fits_in_a_frame_with_room_for_the_envelope() {
        let encoded = base64_len(MAX_COMMIT_BYTES).expect("no overflow");
        assert!(encoded + 4096 <= MAX_FRAME_BYTES, "{encoded} bytes of base64 leave no room");
    }

    #[test]
    fn the_boundaries_are_inclusive() {
        assert!(commit_fits(MAX_COMMIT_BYTES));
        assert!(!commit_fits(MAX_COMMIT_BYTES + 1));
        assert!(welcome_fits(MAX_WELCOME_BYTES));
        assert!(!welcome_fits(MAX_WELCOME_BYTES + 1));
    }

    #[test]
    fn base64_lengths_are_known_values() {
        for (raw, encoded) in [(0, 0), (1, 4), (2, 4), (3, 4), (4, 8), (30, 40), (31, 44)] {
            assert_eq!(base64_len(raw), Some(encoded), "{raw}");
        }
        assert_eq!(base64_len(usize::MAX), None);
    }

    proptest! {
        #[test]
        fn base64_length_matches_the_definition(len in 0usize..10_000_000) {
            prop_assert_eq!(base64_len(len), Some(len.div_ceil(3) * 4));
        }
    }
}
