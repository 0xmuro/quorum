// SPDX-License-Identifier: AGPL-3.0-only
//! A member's stay in a room: the sans-IO machine that joins the call's MLS group, admits others,
//! advances the group at the delivery service and seals member messages, plus the format the server
//! carries.

pub mod room;
pub mod wire;

pub use room::{
    ADMISSION_TIMEOUT_MS, ASK_EVERY_MS, Answer, BEACON_MS, Failure, GROUP_MAX, KNOCK_TIMEOUT_MS,
    Output, QUIET_BEFORE_REKEY_MS, REKEY_AFTER_MS, Room, Seat,
};
