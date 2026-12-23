// SPDX-License-Identifier: AGPL-3.0-only
//! The relay: the media threads and the single entry point.
//!
//! `POST /join` with the offer as body and the ticket in `Authorization: Quorum-Ticket` returns the
//! answer. Every refusal is the same 403 with no body; the reason goes to a counter. Checks run
//! cheapest first: the address's attempt rate (before reading the body), the ticket (26 µs, before
//! the offer), the offer's size and shape (before parsing), then in the room's thread the
//! certificate, the library's parse and marking the ticket used.
//!
//! The web side listens on loopback behind the TLS proxy; only media ports face the network.

use std::io;
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::sync::mpsc::{SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::body::to_bytes;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};

use crate::admission::{Gate, Keys};
use crate::limits::{Attempts, REQUEST_MAX_BYTES, Source, check_offer};
use crate::metrics::Metrics;
use crate::shard::{Command, Join, Shard};

/// `Authorization` scheme.
const SCHEME: &str = "Quorum-Ticket ";

/// How long the web side waits for a thread.
const ANSWER_TERM: Duration = Duration::from_secs(5);

/// Maximum joins queued per thread.
const QUEUE: usize = 64;

/// Relay configuration.
#[derive(Clone, Debug)]
pub struct Config {
    /// Relay id that tickets must name.
    pub relay: [u8; 16],
    /// Issuer keys.
    pub keys: Keys,
    /// Media address announced as the only candidate.
    pub announce: IpAddr,
    /// Announced port of the first thread if it differs from the bound one (forwarded); 0 for the
    /// bound one.
    pub announce_port: u16,
    /// Bind address of the media sockets.
    pub bind: IpAddr,
    /// Port of the first thread, with following ports for the others; 0 for any.
    pub udp_port: u16,
    /// Number of threads.
    pub shards: usize,
    /// Take the participant address from the last `X-Forwarded-For` entry, set by the proxy.
    pub trust_proxy: bool,
    /// Attempt burst per address; 0 for [`crate::limits::BURST`].
    pub burst: u32,
}

/// A running relay; [`Relay::router`] is its web side.
#[derive(Debug)]
pub struct Relay {
    app: Arc<App>,
    udp: Vec<SocketAddr>,
}

struct App {
    gate: Arc<Gate>,
    shards: Vec<SyncSender<Command>>,
    attempts: Arc<Mutex<Attempts>>,
    metrics: Arc<Metrics>,
    started: Instant,
    trust_proxy: bool,
}

impl std::fmt::Debug for App {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("App").field("shards", &self.shards.len()).finish_non_exhaustive()
    }
}

impl Relay {
    /// Binds the sockets and starts the threads.
    ///
    /// # Errors
    ///
    /// A socket or thread that cannot be created.
    pub fn start(config: Config) -> io::Result<Self> {
        let metrics = Arc::new(Metrics::default());
        let attempts = Arc::new(Mutex::new(if config.burst == 0 {
            Attempts::new()
        } else {
            Attempts::with_burst(config.burst)
        }));
        let started = Instant::now();
        let gate = Arc::new(Gate::new(config.relay, config.keys));
        let mut senders = Vec::new();
        let mut udp = Vec::new();
        for at in 0..config.shards.max(1) {
            let port = if config.udp_port == 0 {
                0
            } else {
                config.udp_port.saturating_add(u16::try_from(at).unwrap_or(0))
            };
            let socket = UdpSocket::bind(SocketAddr::new(config.bind, port))?;
            let bound = socket.local_addr()?;
            let port = if config.announce_port == 0 {
                bound.port()
            } else {
                config.announce_port.saturating_add(u16::try_from(at).unwrap_or(0))
            };
            let announce = SocketAddr::new(config.announce, port);
            let (sender, commands) = sync_channel(QUEUE);
            let shard = Shard {
                socket,
                announce,
                commands,
                gate: Arc::clone(&gate),
                metrics: Arc::clone(&metrics),
                attempts: Arc::clone(&attempts),
                started,
            };
            thread::Builder::new().name(format!("relay-{at}")).spawn(move || shard.run())?;
            senders.push(sender);
            udp.push(announce);
        }
        let app = Arc::new(App {
            gate,
            shards: senders,
            attempts,
            metrics,
            started,
            trust_proxy: config.trust_proxy,
        });
        Ok(Self { app, udp })
    }

    /// Media address of each thread.
    #[must_use]
    pub fn udp(&self) -> &[SocketAddr] {
        &self.udp
    }

    /// Counters.
    #[must_use]
    pub fn metrics(&self) -> Arc<Metrics> {
        Arc::clone(&self.app.metrics)
    }

    /// The web side. Serve with `into_make_service_with_connect_info::<SocketAddr>()`.
    pub fn router(&self) -> Router {
        Router::new()
            .route("/join", post(join))
            .route("/metrics", get(metrics))
            .with_state(Arc::clone(&self.app))
    }
}

fn unix_seconds() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn refuse() -> Response {
    (StatusCode::FORBIDDEN, [(header::CACHE_CONTROL, "no-store")]).into_response()
}

async fn metrics(State(app): State<Arc<App>>) -> Response {
    (StatusCode::OK, [(header::CONTENT_TYPE, "text/plain")], app.metrics.render()).into_response()
}

/// Requester address: the peer's, or behind the proxy the one the proxy saw.
fn source_of(app: &App, peer: SocketAddr, headers: &HeaderMap) -> Source {
    if app.trust_proxy {
        let forwarded = headers
            .get("x-forwarded-for")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.rsplit(',').next())
            .and_then(|v| v.trim().parse::<IpAddr>().ok());
        if let Some(address) = forwarded {
            return Source::from(address);
        }
    }
    Source::from(peer.ip())
}

/// Thread of a room, by the first four random bytes of its id.
fn shard_of(app: &App, room: &[u8; 16]) -> usize {
    let head = u32::from_be_bytes([room[0], room[1], room[2], room[3]]);
    usize::try_from(head).unwrap_or(0) % app.shards.len().max(1)
}

async fn join(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    request: Request,
) -> Response {
    let counters = &app.metrics;
    let now_ms = u64::try_from(app.started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let source = source_of(&app, peer, request.headers());
    // 1. Attempt rate, before anything is read.
    let allowed =
        app.attempts.lock().map(|mut attempts| attempts.allow(source, now_ms)).unwrap_or(false);
    if !allowed {
        counters.rate_limited.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        return refuse();
    }
    // 2. The ticket, before the offer is read.
    let ticket = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix(SCHEME))
        .map(str::to_owned);
    let Some(ticket) = ticket else {
        counters.refused_gate.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        return refuse();
    };
    let Ok(verified) = app.gate.verify_text(&ticket, unix_seconds()) else {
        counters.refused_gate.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        return refuse();
    };
    // 3. The body within its limit, then its size and shape.
    let Ok(body) = to_bytes(request.into_body(), REQUEST_MAX_BYTES).await else {
        counters.refused_size.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        return refuse();
    };
    let Ok(offer) = String::from_utf8(body.to_vec()) else {
        counters.refused_size.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        return refuse();
    };
    if check_offer(&offer).is_err() {
        counters.refused_size.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        return refuse();
    }
    // 4. The room's thread does the rest.
    let (reply, answer) = tokio::sync::oneshot::channel();
    let at = shard_of(&app, verified.room.as_bytes());
    let Some(thread) = app.shards.get(at) else { return refuse() };
    match thread.try_send(Command::Join(Join { ticket: verified, offer, source, reply })) {
        Ok(()) => {}
        Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => return refuse(),
    }
    match tokio::time::timeout(ANSWER_TERM, answer).await {
        Ok(Ok(Ok(sdp))) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "application/sdp"), (header::CACHE_CONTROL, "no-store")],
            sdp,
        )
            .into_response(),
        _ => refuse(),
    }
}
