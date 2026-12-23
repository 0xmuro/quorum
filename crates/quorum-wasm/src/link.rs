// SPDX-License-Identifier: AGPL-3.0-only
//! Invitation links for the page.

use quorum_invite::{LinkError, ORGANIZER_LEN, RANDOM_LEN};
use wasm_bindgen::prelude::*;

/// Problem of a link fragment.
#[wasm_bindgen]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkProblem {
    /// None.
    None,
    /// No invitation.
    Missing,
    /// Damaged.
    Damaged,
    /// Written by a newer version.
    Newer,
}

impl From<LinkError> for LinkProblem {
    fn from(error: LinkError) -> Self {
        match error {
            LinkError::Empty => Self::Missing,
            LinkError::Malformed => Self::Damaged,
            LinkError::UnknownVersion => Self::Newer,
        }
    }
}

/// Problem of `fragment`, with or without `#`.
#[wasm_bindgen(js_name = linkProblem)]
#[must_use]
pub fn link_problem(fragment: &str) -> LinkProblem {
    quorum_invite::Invitation::parse(fragment).err().map_or(LinkProblem::None, LinkProblem::from)
}

/// What a link invites to. Secrets leave only as the server pass and the link fragment.
#[wasm_bindgen]
#[derive(Debug)]
pub struct Invitation(quorum_invite::Invitation);

#[wasm_bindgen]
impl Invitation {
    /// A new room from 48 secure random bytes.
    ///
    /// # Errors
    ///
    /// Another length.
    #[wasm_bindgen(js_name = fromRandom)]
    pub fn from_random(random: &[u8]) -> Result<Invitation, JsError> {
        let random: &[u8; RANDOM_LEN] =
            random.try_into().map_err(|_| JsError::new("an invitation takes 48 random bytes"))?;
        Ok(Self(quorum_invite::Invitation::new(random)))
    }

    /// A new closed room hosted by the holder of the Ed25519 private key of `organizer`.
    ///
    /// # Errors
    ///
    /// Another length of either input.
    #[wasm_bindgen(js_name = closedFromRandom)]
    pub fn closed_from_random(random: &[u8], organizer: &[u8]) -> Result<Invitation, JsError> {
        let random: &[u8; RANDOM_LEN] =
            random.try_into().map_err(|_| JsError::new("an invitation takes 48 random bytes"))?;
        let organizer: [u8; ORGANIZER_LEN] =
            organizer.try_into().map_err(|_| JsError::new("an organizer's key takes 32 bytes"))?;
        Ok(Self(quorum_invite::Invitation::closed(random, organizer)))
    }

    /// Organizer's public key; empty for an open room.
    #[must_use]
    pub fn organizer(&self) -> Option<Vec<u8>> {
        self.0.organizer().map(|key| key.to_vec())
    }

    /// What the organizer signs for the server; empty for an open room.
    #[wasm_bindgen(js_name = hostMessage)]
    #[must_use]
    pub fn host_message(&self) -> Option<Vec<u8>> {
        self.0.host_message()
    }

    /// The invitation of a fragment, if usable; otherwise see [`link_problem`].
    #[must_use]
    pub fn parse(fragment: &str) -> Option<Invitation> {
        quorum_invite::Invitation::parse(fragment).ok().map(Self)
    }

    /// The fragment, without `#`.
    #[must_use]
    pub fn fragment(&self) -> String {
        self.0.fragment().to_string()
    }

    /// Room id.
    #[must_use]
    pub fn room(&self) -> String {
        self.0.room().to_string()
    }

    /// The pass shown to the control server.
    #[wasm_bindgen(js_name = accessPass)]
    #[must_use]
    pub fn access_pass(&self) -> String {
        self.0.access_pass().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_invitation_crosses_the_boundary_and_comes_back() {
        let made = quorum_invite::Invitation::new(&[3; RANDOM_LEN]);
        let read = Invitation::parse(&format!("#{}", *made.fragment()));
        let Some(read) = read else { panic!("not read") };
        assert_eq!(read.room(), made.room().to_string());
        assert_eq!(read.fragment(), *made.fragment());
        assert_eq!(read.access_pass(), *made.access_pass());
        assert_eq!(link_problem(&read.fragment()), LinkProblem::None);
        assert_eq!(link_problem(""), LinkProblem::Missing);
        assert_eq!(link_problem("!!"), LinkProblem::Damaged);
        assert_eq!(link_problem("AwAA"), LinkProblem::Newer);
        assert!(Invitation::parse("!!").is_none());
        assert_eq!((read.organizer(), read.host_message()), (None, None));
        let made = quorum_invite::Invitation::closed(&[3; RANDOM_LEN], [4; ORGANIZER_LEN]);
        let Some(read) = Invitation::parse(&made.fragment()) else { panic!("not read") };
        assert_eq!(read.organizer(), Some(vec![4; ORGANIZER_LEN]));
        assert_eq!(read.host_message(), made.host_message());
    }
}
