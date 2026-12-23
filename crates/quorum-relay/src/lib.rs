// SPDX-License-Identifier: AGPL-3.0-only
//! The Quorum relay.
//!
//! [`admission`] checks a ticket (signature, relay, term, certificate, single use) before
//! anything of the participant is parsed, and [`limits`] bounds what is examined. [`router`] (slots
//! and numbering) and [`allocate`] (picture layers) decide forwarding without I/O or clock. One
//! module names the packet library, and [`server`] runs the threads.

pub mod admission;
pub mod allocate;
mod engine;
#[cfg(feature = "fuzzing")]
#[doc(hidden)]
pub mod fuzzing;
pub mod limits;
pub mod metrics;
pub mod router;
pub mod server;
mod shard;
pub mod stun;
pub mod view;

pub use engine::Refused;
pub use shard::Denied;
