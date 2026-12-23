// SPDX-License-Identifier: AGPL-3.0-only
//! Media keys from MLS (RFC 9605 §5.2): installs the group's epoch export into the SFrame
//! [`Keyring`]. The group belongs to the host; nothing here creates, stores or sends.
//!
//! The host calls [`install_current_epoch`] after creating or joining a group and after each merged
//! commit.

pub mod admission;
pub mod delivery;
mod member;

pub use member::Member;

use openmls::group::MlsGroup;
use openmls_traits::crypto::OpenMlsCrypto;
use quorum_e2ee::mls::{EXPORTER_LABEL, EpochSecret, Keyring};
use zeroize::Zeroizing;

/// Why the epoch could not be installed.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// No longer a member; the keyring was emptied.
    #[error("this member is no longer in the group")]
    NotAMember,
    /// The exporter failed.
    #[error("the group's exporter failed")]
    Export,
    /// The keyring refused the epoch.
    #[error(transparent)]
    Media(#[from] quorum_e2ee::Error),
}

/// Installs the base key of the current epoch into `ring`. A non-member gets [`Error::NotAMember`]
/// and an emptied ring, so it cannot keep using keys others have left.
///
/// # Errors
///
/// [`Error::NotAMember`], [`Error::Export`], or [`Error::Media`] with
/// [`quorum_e2ee::Error::StaleEpoch`] if this or a newer epoch is installed.
pub fn install_current_epoch(
    ring: &mut Keyring,
    group: &MlsGroup,
    crypto: &impl OpenMlsCrypto,
    now_ms: u64,
) -> Result<(), Error> {
    if !group.is_active() {
        ring.forget();
        return Err(Error::NotAMember);
    }
    let exported = group
        .export_secret(crypto, EXPORTER_LABEL, &[], ring.suite().key_len())
        .map_err(|_| Error::Export)?;
    let base_key = Zeroizing::new(exported.as_slice().to_vec());
    // Every member sees the same tree and highest leaf.
    let highest_leaf = group.members().map(|m| m.index.u32()).max().ok_or(Error::NotAMember)?;
    ring.install(
        now_ms,
        EpochSecret {
            number: group.epoch().as_u64(),
            base_key: &base_key,
            own_leaf: group.own_leaf_index().u32(),
            highest_leaf,
        },
    )?;
    Ok(())
}
