// SPDX-License-Identifier: AGPL-3.0-only
//! Identifiers and protocol versions shared by all components.
//!
//! No I/O or clock, allocating only for `String` formatting; built for server, native and
//! WebAssembly. Parsers of outside input here have fuzz targets (`fuzz/`) and test vectors
//! (`spec/`).

pub mod limits;
mod room_id;
pub mod ticket;
mod version;

pub use room_id::{ParseRoomIdError, RoomId};
pub use version::{ProtocolVersion, VersionRange};
