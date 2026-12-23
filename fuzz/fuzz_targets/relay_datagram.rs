// SPDX-License-Identifier: AGPL-3.0-only
//! Stranger datagrams to an admitted connection: ICE checks, DTLS records and RTP- or RTCP-like
//! data. The connection may end, but nothing panics or runs long. RTP and RTCP past SRTP
//! authentication are out of reach without keys (`relay_media` produces the first).
#![no_main]

use libfuzzer_sys::fuzz_target;
use quorum_relay::fuzzing::Peer;

fuzz_target!(|data: &[u8]| {
    let mut peer = Peer::new();
    // Input is split into datagrams, each prefixed by its length (0 ends).
    let mut rest = data;
    while let Some((&length, tail)) = rest.split_first() {
        let length = usize::from(length).min(tail.len());
        let (datagram, tail) = tail.split_at(length);
        peer.datagram(datagram);
        if !peer.is_alive() {
            break;
        }
        rest = tail;
    }
});
