// SPDX-License-Identifier: AGPL-3.0-only
//! Any ticket bytes: parsing never panics, parsed bytes write back unchanged, and nothing unsigned
//! by the key is admitted.
#![no_main]

use libfuzzer_sys::fuzz_target;
use quorum_proto::ticket::Ticket;
use quorum_relay::admission::{Admission, Keys};

fuzz_target!(|data: &[u8]| {
    if let Ok((ticket, signature)) = Ticket::decode(data) {
        assert_eq!(ticket.encode(&signature).as_slice(), data, "what is read is written back");
        for now in [0, ticket.issued_at, ticket.expires_at(), u64::MAX] {
            let _ = ticket.moment(now);
        }
    }
    // A foreign key and an empty offer's certificate: always refused.
    let mut admission = Admission::new([0; 16], Keys::new().with(0, [1; 32]));
    assert!(admission.admit(data, "", 0).is_err());
    if let Ok(text) = std::str::from_utf8(data) {
        assert!(admission.admit_text(text, text, 0).is_err());
    }
    assert_eq!(admission.used(), 0);
});
