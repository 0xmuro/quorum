// SPDX-License-Identifier: AGPL-3.0-only
//! Interface of the web client. Logic lives in `quorum-core`, `quorum-e2ee` and `quorum-proto`;
//! this crate only converts types.
//!
//! The page drives [`Engine`]: it reports events and performs outputs from [`Engine::next_output`].
//! Room secrets, the MLS group and keys live in the room worker's module (`quorum-wasm-room`).

mod call;
mod link;
mod media;

pub use call::{CallPhase, CoreOutput, Engine, Failure, OutputKind, PeerStatus};
pub use link::{Invitation, LinkProblem, link_problem};
pub use media::{SframeReceiver, SframeSender};

use quorum_proto::ProtocolVersion;
use wasm_bindgen::prelude::*;

/// Protocol version of this build.
#[wasm_bindgen(js_name = protocolVersion)]
#[must_use]
pub fn protocol_version() -> u16 {
    ProtocolVersion::CURRENT.get()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exposes_the_protocol_version() {
        assert_eq!(protocol_version(), 0);
    }
}
