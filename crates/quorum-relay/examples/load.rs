// SPDX-License-Identifier: AGPL-3.0-only
//! Core cost of a real call through the relay: `n` participants, each sending audio at 50 packets
//! and video at `kbps` and 30 frames a second over loopback UDP, one library client thread each.
//! Only the relay threads' CPU time, read from `/proc`, counts.
//!
//! cargo run --release -p quorum-relay --example load -- [participants] [seconds] [kbps]
//!
//! Linux only. Results apply to the machine they ran on.

#![allow(
    clippy::let_underscore_must_use,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    unreachable_pub,
    reason = "an example that measures: a failure is how it reports"
)]

#[path = "../tests/support/mod.rs"]
mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::thread;
use std::time::{Duration, Instant};

use str0m::media::MediaKind;
use support::{Client, Harness, run_until};

const ROOM: [u8; 16] = [7; 16];
const FPS: u64 = 30;
/// Video packet payload, a little under the path MTU.
const PACKET: usize = 1_100;

fn argument(at: usize, default: u64) -> u64 {
    std::env::args().nth(at).and_then(|v| v.parse().ok()).unwrap_or(default)
}

/// (user, system) ticks of `relay-*` threads.
fn relay_ticks() -> (u64, u64) {
    let mut total = (0, 0);
    let Ok(tasks) = std::fs::read_dir("/proc/self/task") else { return total };
    for task in tasks.flatten() {
        let path = task.path();
        let name = std::fs::read_to_string(path.join("comm")).unwrap_or_default();
        if !name.trim().starts_with("relay-") {
            continue;
        }
        let stat = std::fs::read_to_string(path.join("stat")).unwrap_or_default();
        let after = stat.rsplit_once(')').map_or("", |(_, rest)| rest);
        let fields: Vec<&str> = after.split_whitespace().collect();
        let tick = |at: usize| fields.get(at).and_then(|f| f.parse::<u64>().ok()).unwrap_or(0);
        total.0 += tick(11);
        total.1 += tick(12);
    }
    total
}

fn main() {
    let participants = usize::try_from(argument(1, 8)).unwrap_or(8).clamp(2, 8);
    let seconds = argument(2, 25);
    let kbps = argument(3, 1_000);
    let relay = Harness::start_with(1, 1_000);
    let mut clients: Vec<Client> =
        (0..participants).map(|_| Client::new(participants - 1)).collect();
    for (at, client) in clients.iter_mut().enumerate() {
        assert_eq!(client.join(&relay, ROOM, u8::try_from(at).unwrap_or(0) + 1), 200);
    }
    let mut all: Vec<&mut Client> = clients.iter_mut().collect();
    assert!(run_until(&mut all, &relay, Duration::from_secs(20), |cs| cs
        .iter()
        .all(|c| c.connected)));
    drop(all);

    let stop = Arc::new(AtomicBool::new(false));
    let received = Arc::new(AtomicU64::new(0));
    let udp = relay.relay.udp().to_vec();
    let handles: Vec<_> = clients
        .into_iter()
        .map(|mut client| {
            let (stop, received, udp) = (Arc::clone(&stop), Arc::clone(&received), udp.clone());
            thread::spawn(move || {
                let started = Instant::now();
                let (mut audio_at, mut video_at) = (started, started);
                let frame = usize::try_from(kbps * 125 / FPS).unwrap_or(4_000);
                while !stop.load(Relaxed) {
                    let now = Instant::now();
                    if now >= audio_at {
                        client.send(MediaKind::Audio, vec![0xA0; 80]);
                        audio_at += Duration::from_millis(20);
                    }
                    if now >= video_at {
                        let mut left = frame;
                        while left > 0 {
                            let size = left.min(PACKET);
                            client.send(MediaKind::Video, vec![0x55; size]);
                            left -= size;
                        }
                        video_at += Duration::from_micros(1_000_000 / FPS);
                    }
                    client.pump(&udp);
                    let seen = client.received.len() as u64;
                    if seen > 4_096 {
                        received.fetch_add(seen, Relaxed);
                        client.received.clear();
                    }
                    thread::sleep(Duration::from_micros(500));
                }
                received.fetch_add(client.received.len() as u64, Relaxed);
            })
        })
        .collect();

    // Warm up, then measure.
    thread::sleep(Duration::from_secs(5));
    let (before, ticks_before) = (relay.metrics(), relay_ticks());
    let (in_before, out_before, failed_before) = (
        before.packets_in.load(Relaxed),
        before.packets_forwarded.load(Relaxed),
        before.send_failed.load(Relaxed),
    );
    let window = Instant::now();
    thread::sleep(Duration::from_secs(seconds));
    let elapsed = window.elapsed().as_secs_f64();
    let (now, ticks_now) = (relay.metrics(), relay_ticks());
    let ticks = (ticks_now.0 - ticks_before.0) + (ticks_now.1 - ticks_before.1);
    let cpu = ticks as f64 / 100.0;
    let forwarded = now.packets_forwarded.load(Relaxed) - out_before;
    let came = now.packets_in.load(Relaxed) - in_before;
    let failed = now.send_failed.load(Relaxed) - failed_before;
    stop.store(true, Relaxed);
    for handle in handles {
        let _ = handle.join();
    }
    println!("participants {participants}, {kbps} kbit/s of video each, {seconds} s window");
    println!(
        "packets from participants {came}, forwarded {forwarded} ({:.0} a second)",
        forwarded as f64 / elapsed
    );
    println!(
        "relay processor time {cpu:.2} s (user+system of its thread) = {:.1} % of one core",
        cpu / elapsed * 100.0
    );
    println!(
        "cost of a forwarded packet {:.1} us of processor",
        cpu * 1e6 / forwarded.max(1) as f64
    );
    println!(
        "sends that failed {failed}, packets participants received in all {}",
        received.load(Relaxed)
    );
    println!("counters {}", now.render().replace('\n', " "));
}
