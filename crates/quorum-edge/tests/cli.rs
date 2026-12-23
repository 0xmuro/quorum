// SPDX-License-Identifier: AGPL-3.0-only
//! Messages and exit codes of a misconfigured program.

#![allow(
    clippy::expect_used,
    reason = "a test reports failure by panicking; the workspace lints still bind the program"
)]

use std::process::Command;

fn edge() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_quorum-edge"));
    command.env_clear();
    command
}

#[test]
fn without_a_web_root_it_refuses_to_start_and_says_what_is_missing() {
    let output = edge().output().expect("the binary runs");
    assert_eq!(output.status.code(), Some(2));
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(said.contains("QUORUM_WEB_ROOT"), "{said}");
}

#[test]
fn a_listen_address_that_is_not_one_is_refused_with_its_own_message() {
    let output = edge()
        .env("QUORUM_WEB_ROOT", "/nonexistent")
        .env("QUORUM_EDGE_LISTEN", "not-an-address")
        .output()
        .expect("the binary runs");
    assert_eq!(output.status.code(), Some(2));
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(said.contains("QUORUM_EDGE_LISTEN"), "{said}");
}

#[test]
fn an_address_that_is_already_taken_ends_with_status_1() {
    let taken = std::net::TcpListener::bind("127.0.0.1:0").expect("a free port");
    let address = taken.local_addr().expect("its address");
    let output = edge()
        .env("QUORUM_WEB_ROOT", "/nonexistent")
        .env("QUORUM_EDGE_LISTEN", address.to_string())
        .output()
        .expect("the binary runs");
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("cannot listen"));
}
