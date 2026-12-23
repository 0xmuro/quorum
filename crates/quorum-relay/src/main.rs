// SPDX-License-Identifier: AGPL-3.0-only
//! Relay program, configured by environment like the control plane (`deploy/README.md`). No secret
//! is a file argument and none is printed.
//!
//! - `QUORUM_RELAY_ID`: 32 hex digits that tickets must name.
//! - `QUORUM_RELAY_KEYS`: issuer public keys, `number:64 hex digits`, comma separated (two during
//!   rotation).
//! - `QUORUM_RELAY_ANNOUNCE`: public address participants send media to.
//! - `QUORUM_RELAY_BIND` (default `0.0.0.0`), `QUORUM_RELAY_UDP_PORT` (default 3480, one port per
//!   thread), `QUORUM_RELAY_SHARDS` (default: cores, at most 8).
//! - `QUORUM_RELAY_ANNOUNCE_PORT` (default: the bound port): port participants use when another
//!   machine forwards it.
//! - `QUORUM_RELAY_HTTP` (default `127.0.0.1:8480`): `/join` behind the proxy.
//! - `QUORUM_RELAY_TRUST_PROXY=1`: take participant addresses from `X-Forwarded-For`.

use std::net::{IpAddr, SocketAddr};
use std::process::ExitCode;

use quorum_relay::admission::Keys;
use quorum_relay::server::{Config, Relay};

fn hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    if text.len() != N * 2 {
        return None;
    }
    let mut out = [0u8; N];
    for (at, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(text.get(at * 2..at * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

fn config() -> Result<(Config, SocketAddr), String> {
    let var = |name: &str| std::env::var(name).map_err(|_| format!("{name} is not set"));
    let relay = hex::<16>(&var("QUORUM_RELAY_ID")?)
        .ok_or("QUORUM_RELAY_ID is not 32 hexadecimal digits")?;
    let mut keys = Keys::new();
    for item in var("QUORUM_RELAY_KEYS")?.split(',') {
        let (number, key) = item.split_once(':').ok_or("QUORUM_RELAY_KEYS: number:key")?;
        let number: u32 = number.trim().parse().map_err(|_| "QUORUM_RELAY_KEYS: the number")?;
        let key =
            hex::<32>(key.trim()).ok_or("QUORUM_RELAY_KEYS: a key is 64 hexadecimal digits")?;
        keys = keys.with(number, key);
    }
    let announce: IpAddr = var("QUORUM_RELAY_ANNOUNCE")?
        .parse()
        .map_err(|_| "QUORUM_RELAY_ANNOUNCE is not an address")?;
    let bind: IpAddr = std::env::var("QUORUM_RELAY_BIND")
        .unwrap_or_else(|_| "0.0.0.0".into())
        .parse()
        .map_err(|_| "QUORUM_RELAY_BIND is not an address")?;
    let udp_port: u16 = std::env::var("QUORUM_RELAY_UDP_PORT")
        .unwrap_or_else(|_| "3480".into())
        .parse()
        .map_err(|_| "QUORUM_RELAY_UDP_PORT")?;
    let cores = std::thread::available_parallelism().map_or(1, usize::from).min(8);
    let shards: usize = std::env::var("QUORUM_RELAY_SHARDS")
        .ok()
        .map_or(Ok(cores), |v| v.parse())
        .map_err(|_| "QUORUM_RELAY_SHARDS")?;
    let http: SocketAddr = std::env::var("QUORUM_RELAY_HTTP")
        .unwrap_or_else(|_| "127.0.0.1:8480".into())
        .parse()
        .map_err(|_| "QUORUM_RELAY_HTTP")?;
    let announce_port: u16 = std::env::var("QUORUM_RELAY_ANNOUNCE_PORT")
        .ok()
        .map_or(Ok(0), |v| v.parse())
        .map_err(|_| "QUORUM_RELAY_ANNOUNCE_PORT")?;
    let trust_proxy = std::env::var("QUORUM_RELAY_TRUST_PROXY").is_ok_and(|v| v == "1");
    Ok((
        Config {
            relay,
            keys,
            announce,
            announce_port,
            bind,
            udp_port,
            shards,
            trust_proxy,
            burst: 0,
        },
        http,
    ))
}

#[tokio::main]
async fn main() -> ExitCode {
    // Panics report only their location, as library messages may contain participant data.
    std::panic::set_hook(Box::new(|info| {
        let place =
            info.location().map_or_else(String::new, |l| format!("{}:{}", l.file(), l.line()));
        eprintln!("quorum-relay: a panic at {place}");
    }));
    let (config, http) = match config() {
        Ok(ok) => ok,
        Err(error) => {
            eprintln!("quorum-relay: {error}");
            return ExitCode::from(2);
        }
    };
    let relay = match Relay::start(config) {
        Ok(relay) => relay,
        Err(error) => {
            eprintln!("quorum-relay: cannot start: {error}");
            return ExitCode::FAILURE;
        }
    };
    let listener = match tokio::net::TcpListener::bind(http).await {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("quorum-relay: cannot listen on {http}: {error}");
            return ExitCode::FAILURE;
        }
    };
    eprintln!("quorum-relay: web on {http}, media on {:?}", relay.udp());
    let served =
        axum::serve(listener, relay.router().into_make_service_with_connect_info::<SocketAddr>())
            .await;
    match served {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("quorum-relay: {error}");
            ExitCode::FAILURE
        }
    }
}
