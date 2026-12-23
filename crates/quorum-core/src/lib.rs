// SPDX-License-Identifier: AGPL-3.0-only
//! The client engine: one state machine for every platform.
//!
//! Sans-IO. It owns no socket, timer or thread and reads no clock. The host feeds [`Input`]s
//! with the time and performs the returned [`Effect`]s, so the same engine runs in WebAssembly,
//! native clients, UniFFI and deterministic simulation (`tests/call.rs`).
//!
//! In a call of two the present member offers and the newcomer answers.
//!
//! Time is a host-supplied, monotonic [`Timestamp`], as `std::time::Instant` is unavailable on
//! `wasm32-unknown-unknown`.

mod description;
mod engine;
pub mod group;
mod link;
mod signal;
mod time;

pub use description::quiet_description;
pub use engine::{
    CONNECT_TIMEOUT_MS, Command, Effect, Engine, Event, HOST_SILENCE_MS, Input, JOIN_TIMEOUT_MS,
    JoinFailure, MAX_ATTEMPTS, Output, PeerFailure, PeerState, Phase, RECOVERY_MS, RETRY_LATER_MS,
    Rejection,
};
pub use link::{MAX_CANDIDATES, Role};
pub use signal::{
    Candidate, ConnectionId, Description, DescriptionKind, MemberId, Negotiation, Signal,
};
pub use time::Timestamp;
