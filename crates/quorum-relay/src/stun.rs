// SPDX-License-Identifier: AGPL-3.0-only
//! Reads whom an ICE check is for, without the library (RFC 8489 §5, §14.3; RFC 8445 §7.2.2).
//!
//! One UDP port serves many connections. Media is matched by source address, but first ICE checks
//! come from unknown addresses and only their user name, `our-ufrag:theirs`, identifies the
//! connection. Reading it routes a check to one connection instead of all, which a stranger could
//! otherwise force. The connection still verifies integrity.

const HEADER: usize = 20;
const COOKIE: [u8; 4] = [0x21, 0x12, 0xA4, 0x42];
const BINDING_REQUEST: [u8; 2] = [0x00, 0x01];
const USERNAME: u16 = 0x0006;

/// The `ice-ufrag` a Binding request is for (USERNAME before the colon); `None` otherwise,
/// including truncated or overlong messages.
#[must_use]
pub fn ufrag_of_binding_request(data: &[u8]) -> Option<&[u8]> {
    if data.get(..2)? != BINDING_REQUEST || data.get(4..8)? != COOKIE {
        return None;
    }
    let length = usize::from(u16::from_be_bytes([*data.get(2)?, *data.get(3)?]));
    // Padded to four bytes and exactly as long as the header says.
    if length % 4 != 0 || data.len() != HEADER + length {
        return None;
    }
    let mut at = HEADER;
    while at < data.len() {
        let kind = u16::from_be_bytes([*data.get(at)?, *data.get(at + 1)?]);
        let size = usize::from(u16::from_be_bytes([*data.get(at + 2)?, *data.get(at + 3)?]));
        let value = data.get(at + 4..at + 4 + size)?;
        if kind == USERNAME {
            let end = value.iter().position(|&b| b == b':').unwrap_or(value.len());
            return value.get(..end).filter(|u| !u.is_empty());
        }
        at += 4 + size.div_ceil(4) * 4;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(attributes: &[(u16, &[u8])]) -> Vec<u8> {
        let mut body = Vec::new();
        for (kind, value) in attributes {
            body.extend_from_slice(&kind.to_be_bytes());
            body.extend_from_slice(&u16::try_from(value.len()).unwrap().to_be_bytes());
            body.extend_from_slice(value);
            while body.len() % 4 != 0 {
                body.push(0);
            }
        }
        let mut message = vec![0x00, 0x01];
        message.extend_from_slice(&u16::try_from(body.len()).unwrap().to_be_bytes());
        message.extend_from_slice(&COOKIE);
        message.extend_from_slice(&[7; 12]);
        message.extend_from_slice(&body);
        message
    }

    #[test]
    fn the_name_of_the_connection_is_what_stands_before_the_colon() {
        let message = request(&[(USERNAME, b"abcd:wxyz1")]);
        assert_eq!(ufrag_of_binding_request(&message), Some(&b"abcd"[..]));
        let message = request(&[(0x0024, &[1, 2, 3, 4]), (USERNAME, b"abc:q")]);
        assert_eq!(ufrag_of_binding_request(&message), Some(&b"abc"[..]));
    }

    #[test]
    fn anything_that_is_not_a_complete_binding_request_with_a_name_has_none() {
        assert_eq!(ufrag_of_binding_request(&[]), None);
        assert_eq!(ufrag_of_binding_request(&request(&[])), None);
        assert_eq!(ufrag_of_binding_request(&request(&[(USERNAME, b":x")])), None);
        let message = request(&[(USERNAME, b"abcd:wxyz")]);
        // Truncated, and one byte too long.
        assert_eq!(ufrag_of_binding_request(message.get(..message.len() - 1).unwrap()), None);
        let mut longer = message.clone();
        longer.push(0);
        assert_eq!(ufrag_of_binding_request(&longer), None);
        // Another cookie or message type.
        let mut other = message.clone();
        other[4] ^= 1;
        assert_eq!(ufrag_of_binding_request(&other), None);
        let mut success = message;
        success[1] = 0x01 | 0x01 << 4;
        assert_eq!(ufrag_of_binding_request(&success), None);
        // An attribute longer than the message.
        let mut lying = request(&[(USERNAME, b"abcd:wxyz")]);
        lying[HEADER + 3] = 200;
        assert_eq!(ufrag_of_binding_request(&lying), None);
    }

    #[test]
    fn nothing_panics_on_any_prefix_of_a_message_or_any_flipped_byte() {
        let message = request(&[(0x0006, b"abcd:wxyz"), (0x0024, &[1, 2, 3, 4])]);
        for end in 0..=message.len() {
            std::hint::black_box(ufrag_of_binding_request(message.get(..end).unwrap()));
        }
        for at in 0..message.len() {
            for bit in 0..8 {
                let mut changed = message.clone();
                changed[at] ^= 1 << bit;
                std::hint::black_box(ufrag_of_binding_request(&changed));
            }
        }
    }
}
