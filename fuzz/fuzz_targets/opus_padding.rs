// SPDX-License-Identifier: AGPL-3.0-only
//! Padding the browser's audio packet before encryption never panics, gives the common size and
//! keeps the meaning to a decoder (RFC 6716 §3.2).
#![no_main]

use libfuzzer_sys::fuzz_target;
use quorum_e2ee::mls::{EpochSecret, Keyring};
use quorum_e2ee::{AUDIO_PACKET_BYTES, CipherSuite, MAX_SEAL_OVERHEAD, MediaKind};

fn ring(own_leaf: u32) -> Keyring {
    let mut ring = Keyring::new(CipherSuite::AesGcm128Sha256);
    let secret = EpochSecret { number: 1, base_key: &[7; 16], own_leaf, highest_leaf: 1 };
    ring.install(0, secret).expect("the first epoch");
    ring
}

/// Configuration and channels, frame count code, frames with lengths and padding, written
/// independently of the code under test.
fn read(packet: &[u8]) -> Option<(u8, u8, &[u8], &[u8])> {
    let shape = packet.first()? >> 2;
    let (count, mut at, mut padding) = match packet[0] & 3 {
        0 => (0x01, 1, 0),
        1 => (0x02, 1, 0),
        2 => (0x82, 1, 0),
        _ => (*packet.get(1)?, 2, 0),
    };
    if packet[0] & 3 == 3 && count & 0x40 != 0 {
        while *packet.get(at)? == 255 {
            padding += 254;
            at += 1;
        }
        padding += usize::from(*packet.get(at)?);
        at += 1;
    }
    let end = packet.len().checked_sub(padding).filter(|end| *end >= at)?;
    Some((shape, count & !0x40, &packet[at..end], &packet[end..]))
}

fuzz_target!(|packet: &[u8]| {
    let mut buffer = packet.to_vec();
    buffer.resize(packet.len() + MAX_SEAL_OVERHEAD, 0);
    let given = read(packet);
    // A packet already of a step size is not examined.
    let whole = !packet.is_empty() && packet.len() % AUDIO_PACKET_BYTES == 0;
    let Ok(sealed) = ring(0).seal_media(MediaKind::Opus, &mut buffer, packet.len()) else {
        assert!(given.is_none(), "an Opus packet was refused");
        return;
    };
    let length = ring(1)
        .open_media(0, MediaKind::Opus, &mut buffer[..sealed])
        .expect("what was sealed opens");
    let received = &buffer[..length];
    // The output size depends only on the input size.
    assert_eq!(length, packet.len().next_multiple_of(AUDIO_PACKET_BYTES));
    if whole {
        assert_eq!(received, packet);
        return;
    }
    let (shape, count, frames, _) = given.expect("only an Opus packet is sent");
    let (padded_shape, padded_count, padded_frames, padding) =
        read(received).expect("an Opus packet");
    assert_eq!((padded_shape, padded_count, padded_frames), (shape, count, frames));
    assert!(padding.iter().all(|byte| *byte == 0));
});
