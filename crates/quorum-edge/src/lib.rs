// SPDX-License-Identifier: AGPL-3.0-only
//! Serves the built web client (`apps/web`) and nothing else.
//!
//! Production runs no Node. Files are served with the client's security headers:
//! Content-Security-Policy, cross-origin isolation (for `SharedArrayBuffer` in the WebAssembly
//! core) and no sniffing, framing or referrer leaks. Prebuilt brotli files
//! (`apps/web/tools/precompress.mjs`) go to clients that accept them; nothing is compressed here.
//! It does not terminate TLS: a proxy (`deploy/Caddyfile`) stands in front of it and the
//! control plane, and it listens on loopback.

mod config;
mod headers;
mod site;

pub use config::{Config, ConfigError};
pub use headers::{Csp, InvalidCsp};
pub use site::app;
