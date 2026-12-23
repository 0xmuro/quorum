// SPDX-License-Identifier: AGPL-3.0-only
//! Frames of a browser call: what stays readable and what is refused.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::panic,
    reason = "a test reports failure by panicking; the workspace lints still bind the library"
)]

use proptest::prelude::*;
use quorum_e2ee::mls::{EpochSecret, Keyring};
use quorum_e2ee::{
    AUDIO_PACKET_BYTES, CipherSuite, Error, Header, MAX_MEDIA_FRAME_BYTES, MAX_SEAL_OVERHEAD,
    MediaKind,
};

const SUITE: CipherSuite = CipherSuite::AesGcm128Sha256;

fn ring(own_leaf: u32) -> Keyring {
    let mut ring = Keyring::new(SUITE);
    ring.install(0, EpochSecret { number: 1, base_key: &[7; 16], own_leaf, highest_leaf: 1 })
        .unwrap();
    ring
}

fn seal(ring: &mut Keyring, kind: MediaKind, frame: &[u8]) -> Result<Vec<u8>, Error> {
    let mut buffer = frame.to_vec();
    buffer.resize(frame.len() + MAX_SEAL_OVERHEAD, 0);
    let length = ring.seal_media(kind, &mut buffer, frame.len())?;
    buffer.truncate(length);
    Ok(buffer)
}

fn open(ring: &mut Keyring, kind: MediaKind, sealed: &[u8]) -> Result<Vec<u8>, Error> {
    let mut buffer = sealed.to_vec();
    let length = ring.open_media(0, kind, &mut buffer)?;
    buffer.truncate(length);
    Ok(buffer)
}

/// What the other side gets of an audio packet.
fn through(packet: &[u8]) -> Vec<u8> {
    let sealed = seal(&mut ring(0), MediaKind::Opus, packet).unwrap();
    open(&mut ring(1), MediaKind::Opus, &sealed).unwrap()
}

/// An Opus packet of `len` bytes framed as `code` says (RFC 6716 §3.2): TOC byte of a 20 ms CELT
/// frame, what the code needs, and recognisable bytes.
fn opus(code: u8, len: usize) -> Vec<u8> {
    let mut packet: Vec<u8> = (0..len).map(|i| u8::try_from(i % 251).unwrap()).collect();
    packet[0] = 0xf8 | code;
    if code == 2 {
        // Length of the first of two frames.
        packet[1] = u8::try_from((len - 2) / 2).unwrap_or(251).min(251);
    }
    if code == 3 {
        // One frame, constant rate, no padding.
        packet[1] = 0x01;
    }
    packet
}

/// What a decoder takes from a packet: configuration and channels, frame count code, and frames
/// with lengths. Written from RFC 6716 §3.2, independently of the padding code.
fn meaning(packet: &[u8]) -> (u8, u8, Vec<u8>) {
    let shape = packet[0] >> 2;
    match packet[0] & 3 {
        0 => (shape, 0x01, packet[1..].to_vec()),
        1 => (shape, 0x02, packet[1..].to_vec()),
        2 => (shape, 0x82, packet[1..].to_vec()),
        _ => {
            let count = packet[1];
            let (mut at, mut padding) = (2, 0);
            if count & 0x40 != 0 {
                while packet[at] == 255 {
                    padding += 254;
                    at += 1;
                }
                padding += usize::from(packet[at]);
                at += 1;
            }
            (shape, count & !0x40, packet[at..packet.len() - padding].to_vec())
        }
    }
}

/// Plaintext length inside a sealed audio frame.
fn hidden_len(sealed: &[u8]) -> usize {
    sealed.len() - Header::decode(sealed).unwrap().1 - 16
}

/// A frame whose first byte marks a VP8 key or inter frame, then recognisable bytes.
fn vp8(key_frame: bool, len: usize) -> Vec<u8> {
    let mut frame: Vec<u8> = (0..len).map(|i| u8::try_from(i % 251).unwrap()).collect();
    frame[0] = if key_frame { 0x50 } else { 0x51 };
    frame
}

#[test]
fn a_frame_comes_back_and_only_its_frame_header_stays_readable() {
    let (mut alice, mut bob) = (ring(0), ring(1));
    for (kind, frame, clear) in [
        (MediaKind::Vp8, vp8(true, 400), 10),
        (MediaKind::Vp8, vp8(false, 400), 1),
        (MediaKind::Opus, opus(0, AUDIO_PACKET_BYTES), 0),
    ] {
        let sealed = seal(&mut alice, kind, &frame).unwrap();
        assert_eq!(sealed[..clear], frame[..clear], "{kind:?}");
        let (header, header_len) = Header::decode(&sealed[clear..]).unwrap();
        assert_eq!(header.kid & 0x0f, 1, "the epoch in the key id");
        assert_eq!(sealed.len(), frame.len() + header_len + 16);
        let hidden = &sealed[clear + header_len..sealed.len() - 16];
        assert_ne!(hidden, &frame[clear..], "{kind:?}: the rest is not readable");
        assert_eq!(open(&mut bob, kind, &sealed).unwrap(), frame, "{kind:?}");
    }
}

#[test]
fn changing_any_byte_is_refused_also_a_readable_one() {
    for kind in [MediaKind::Vp8, MediaKind::Opus] {
        for key_frame in [true, false] {
            // A packet of the common size comes back unchanged.
            let len = if kind == MediaKind::Opus { AUDIO_PACKET_BYTES } else { 40 };
            let frame = if kind == MediaKind::Opus { opus(0, len) } else { vp8(key_frame, len) };
            let sealed = seal(&mut ring(0), kind, &frame).unwrap();
            let mut bob = ring(1);
            for at in 0..sealed.len() {
                for bit in [0x01u8, 0x80] {
                    let mut changed = sealed.clone();
                    changed[at] ^= bit;
                    assert!(open(&mut bob, kind, &changed).is_err(), "{kind:?} byte {at}");
                }
            }
            // Refused frames did not consume the counter.
            assert_eq!(open(&mut bob, kind, &sealed).unwrap(), frame);
        }
    }
}

#[test]
fn a_frame_moved_to_another_track_is_refused_and_still_opens_on_its_own() {
    let frame = opus(0, AUDIO_PACKET_BYTES);
    let sealed = seal(&mut ring(0), MediaKind::Opus, &frame).unwrap();
    let mut bob = ring(1);
    assert!(open(&mut bob, MediaKind::Vp8, &sealed).is_err());
    assert_eq!(open(&mut bob, MediaKind::Opus, &sealed).unwrap(), frame);
    assert_eq!(open(&mut bob, MediaKind::Opus, &sealed), Err(Error::Replay));

    // Moved the other way, readable bytes would be taken as a header.
    let video = seal(&mut ring(0), MediaKind::Vp8, &frame).unwrap();
    assert!(open(&mut ring(1), MediaKind::Opus, &video).is_err());
}

#[test]
fn a_stream_mismatch_is_named() {
    // The same readable layout (none), but the key id names the video stream.
    let mut alice = ring(0);
    let mut frame = vec![0u8; 64];
    let at = alice.next_header_len(MediaKind::Vp8.context()).unwrap();
    let length = alice.encrypt_in_place(MediaKind::Vp8.context(), &[], &mut frame, 20).unwrap();
    assert!(at < length);
    frame.truncate(length);
    assert_eq!(open(&mut ring(1), MediaKind::Opus, &frame), Err(Error::WrongStream));
}

#[test]
fn without_a_key_nothing_is_sealed_or_opened() {
    let mut empty = Keyring::new(SUITE);
    let frame = vp8(false, 32);
    assert_eq!(seal(&mut empty, MediaKind::Vp8, &frame), Err(Error::NoEpoch));
    let sealed = seal(&mut ring(0), MediaKind::Vp8, &frame).unwrap();
    assert_eq!(open(&mut empty, MediaKind::Vp8, &sealed), Err(Error::UnknownKey));
}

#[test]
fn short_frames_and_small_buffers_are_refused() {
    let mut alice = ring(0);
    for (frame, ok) in [(vp8(true, 9), false), (vp8(true, 10), true), (vp8(false, 1), true)] {
        assert_eq!(seal(&mut alice, MediaKind::Vp8, &frame).is_ok(), ok, "{}", frame.len());
    }
    assert_eq!(seal(&mut alice, MediaKind::Vp8, &[0x50, 0]), Err(Error::FrameTooShort));
    assert_eq!(seal(&mut alice, MediaKind::Vp8, &[]), Err(Error::FrameTooShort));
    let frame = vp8(false, 20);
    let needed = seal(&mut ring(0), MediaKind::Vp8, &frame).unwrap().len();
    for room in [frame.len() - 1, frame.len(), needed - 1] {
        let mut buffer = frame.clone();
        buffer.resize(room, 0);
        assert_eq!(ring(0).seal_media(MediaKind::Vp8, &mut buffer, 20), Err(Error::BufferTooSmall));
    }
    let mut buffer = frame;
    buffer.resize(needed, 0);
    assert_eq!(ring(0).seal_media(MediaKind::Vp8, &mut buffer, 20), Ok(needed));
}

#[test]
fn a_frame_larger_than_a_call_has_is_refused() {
    let largest = vp8(false, MAX_MEDIA_FRAME_BYTES);
    let sealed = seal(&mut ring(0), MediaKind::Vp8, &largest).unwrap();
    assert_eq!(open(&mut ring(1), MediaKind::Vp8, &sealed).unwrap(), largest);
    let over = vp8(false, MAX_MEDIA_FRAME_BYTES + 1);
    assert_eq!(seal(&mut ring(0), MediaKind::Vp8, &over), Err(Error::FrameTooLong));
    // The largest sealed size is examined, then refused for its content.
    let junk = vec![1u8; MAX_MEDIA_FRAME_BYTES + MAX_SEAL_OVERHEAD + 1];
    assert_eq!(open(&mut ring(1), MediaKind::Vp8, &junk), Err(Error::FrameTooLong));
    let largest = &junk[1..];
    assert!(
        matches!(open(&mut ring(1), MediaKind::Vp8, largest), Err(e) if e != Error::FrameTooLong)
    );
}

#[test]
fn the_sizes_are_the_ones_decided() {
    // Frames up to 4 MiB; fixed audio packet size; SFrame header of at most 1 + 8 + 8 bytes and a
    // tag.
    assert_eq!(MAX_MEDIA_FRAME_BYTES, 4_194_304);
    assert_eq!(AUDIO_PACKET_BYTES, 160);
    assert_eq!(MAX_SEAL_OVERHEAD, 160 + 17 + 16);
}

#[test]
fn kinds_keep_their_numbers() {
    // The context is on the wire in the key id.
    assert_eq!(MediaKind::Opus.context(), 0);
    assert_eq!(MediaKind::Vp8.context(), 1);
}

#[test]
fn every_audio_packet_is_encrypted_at_one_size() {
    // Firefox sends 3 bytes for silence; its encoder gets room for at most 160.
    for code in 0..4u8 {
        for len in [1, 2, 3, 35, 80, 131, 141, 157, 158, 159, 160] {
            // Code 1 has two equal frames; codes 2 and 3 have a second byte.
            if (code == 1 && len % 2 == 0) || (code >= 2 && len < 2) {
                continue;
            }
            let packet = opus(code, len);
            let sealed = seal(&mut ring(0), MediaKind::Opus, &packet).unwrap();
            assert_eq!(hidden_len(&sealed), 160, "code {code}, {len} bytes");
            let received = open(&mut ring(1), MediaKind::Opus, &sealed).unwrap();
            assert_eq!(meaning(&received), meaning(&packet), "code {code}, {len} bytes");
        }
    }
}

#[test]
fn the_padding_is_the_one_opus_defines() {
    // Silence: one-frame code 3 packet with the padding flag and 155 zeros.
    let mut expected = vec![0xfb, 0x41, 155, 0xff, 0xfe];
    expected.resize(160, 0);
    assert_eq!(through(&[0xf8, 0xff, 0xfe]), expected);
    // One byte short: the frame count byte fills it, with no padding.
    let packet = opus(0, 159);
    let received = through(&packet);
    assert_eq!(received[..2], [0xfb, 0x01]);
    assert_eq!(received[2..], packet[1..]);
    // Two bytes short: padding without zeros.
    let packet = opus(0, 158);
    let received = through(&packet);
    assert_eq!(received[..3], [0xfb, 0x41, 0]);
    assert_eq!(received[3..], packet[1..]);
    // Already that size: unchanged.
    assert_eq!(through(&opus(0, 160)), opus(0, 160));
    // Longer than the encoder should make: the next size step, never the packet's own size.
    for (len, step) in [(161, 320), (319, 320), (320, 320), (321, 480), (1_275, 1_280)] {
        assert_eq!(through(&opus(0, len)).len(), step, "{len}");
    }
}

#[test]
fn padding_a_packet_already_had_is_replaced() {
    // As a constant-rate encoder makes them: a 3-byte frame and 74 bytes of padding.
    let mut packet = vec![0xfb, 0x41, 74, 9, 8, 7];
    packet.resize(80, 0);
    let mut expected = vec![0xfb, 0x41, 154, 9, 8, 7];
    expected.resize(160, 0);
    assert_eq!(through(&packet), expected);
}

#[test]
fn a_packet_never_gets_smaller_than_the_encoder_made_it() {
    // 263 bytes: a 3-byte frame and 254 + 2 padding bytes, not necessarily zero. A size chosen from
    // the frames would reveal what the constant rate hid.
    let mut packet = vec![0xfb, 0x41, 255, 2, 9, 8, 7];
    packet.resize(packet.len() + 256, 0xaa);
    // Padding over 254 bytes needs a second length byte: 254 + 59 zeros.
    let mut expected = vec![0xfb, 0x41, 255, 59, 9, 8, 7];
    expected.resize(320, 0);
    assert_eq!(through(&packet), expected);
    // Own padding at the edges of one, two and three length bytes.
    for (len, lengths) in
        [(210, &[204][..]), (260, &[254]), (261, &[255, 0]), (599, &[255, 255, 83])]
    {
        let mut packet = vec![0xfb, 0x41];
        packet.extend(lengths);
        packet.extend([9, 8, 7]);
        packet.resize(len, 0);
        let received = through(&packet);
        assert_eq!(received.len(), len.next_multiple_of(160), "{len}");
        assert_eq!(meaning(&received), meaning(&packet), "{len}");
    }
}

#[test]
fn what_is_not_an_opus_packet_is_not_sent() {
    assert_eq!(seal(&mut ring(0), MediaKind::Opus, &[]), Err(Error::FrameTooShort));
    for bad in [
        &[0xfb][..],         // code 3 without its frame count byte
        &[0xfb, 0x41],       // padded, without the length of the padding
        &[0xfb, 0x41, 1],    // more padding than there is packet
        &[0xfb, 0x41, 2, 9], //
        &[0xfb, 0x41, 255],  // the length of the padding does not end
    ] {
        assert_eq!(seal(&mut ring(0), MediaKind::Opus, bad), Err(Error::NotOpus), "{bad:?}");
    }
    // No frames and no padding zeros is still a packet.
    assert_eq!(through(&[0xfb, 0x41, 0]).len(), 160);
}

#[test]
fn padding_needs_room_in_the_buffer() {
    let packet = [0xf8, 0xff, 0xfe];
    let needed = seal(&mut ring(0), MediaKind::Opus, &packet).unwrap().len();
    for room in [packet.len(), 159, needed - 1] {
        let mut buffer = packet.to_vec();
        buffer.resize(room, 0);
        let sealed = ring(0).seal_media(MediaKind::Opus, &mut buffer, packet.len());
        assert_eq!(sealed, Err(Error::BufferTooSmall), "{room}");
    }
    let mut buffer = packet.to_vec();
    buffer.resize(needed, 0);
    assert_eq!(ring(0).seal_media(MediaKind::Opus, &mut buffer, packet.len()), Ok(needed));
}

/// Packets of every code, some with own padding or longer than the common size.
fn any_opus_packet() -> impl Strategy<Value = Vec<u8>> {
    let frames = proptest::collection::vec(any::<u8>(), 0..450);
    (0u8..64, 0u8..4, frames, any::<bool>(), 1u8..49, proptest::option::of(0usize..600)).prop_map(
        |(shape, code, frames, variable, count, padding)| {
            let mut packet = vec![shape << 2 | code];
            if code == 3 {
                packet.push(u8::from(variable) << 7 | u8::from(padding.is_some()) << 6 | count);
                if let Some(padding) = padding {
                    packet.resize(packet.len() + padding / 255, 255);
                    packet.push(u8::try_from(padding % 255).unwrap());
                }
            }
            packet.extend(&frames);
            if let (3, Some(padding)) = (code, padding) {
                packet.resize(packet.len() + padding / 255 * 254 + padding % 255, 0);
            }
            packet
        },
    )
}

proptest! {
    #[test]
    fn any_audio_packet_means_the_same_at_the_other_end(packet in any_opus_packet()) {
        let received = through(&packet);
        // The output size depends only on the input size.
        prop_assert_eq!(received.len(), packet.len().next_multiple_of(AUDIO_PACKET_BYTES));
        prop_assert_eq!(meaning(&received), meaning(&packet));
        // Padding a padded packet changes nothing.
        prop_assert_eq!(through(&received), received);
    }

    #[test]
    fn any_video_frame_comes_back(frame in proptest::collection::vec(any::<u8>(), 10..2_000)) {
        let kind = MediaKind::Vp8;
        let (mut alice, mut bob) = (ring(0), ring(1));
        let sealed = seal(&mut alice, kind, &frame).unwrap();
        prop_assert!(sealed.len() <= frame.len() + MAX_SEAL_OVERHEAD);
        prop_assert_eq!(open(&mut bob, kind, &sealed).unwrap(), frame);
    }

    #[test]
    fn no_input_makes_opening_panic(frame in proptest::collection::vec(any::<u8>(), 0..200), video: bool) {
        let kind = if video { MediaKind::Vp8 } else { MediaKind::Opus };
        prop_assert!(open(&mut ring(1), kind, &frame).is_err());
    }
}
