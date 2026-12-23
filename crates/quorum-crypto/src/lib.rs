// SPDX-License-Identifier: AGPL-3.0-only
//! Secret handling and cipher suite policy.
//!
//! This crate implements no cryptographic primitive and never will. Primitives come from
//! audited crates behind its types. It decides which suites are acceptable ([`suite`]) and how
//! secrets live in memory ([`SecretBytes`]).

mod secret;
pub mod suite;

pub use secret::SecretBytes;
