// SPDX-License-Identifier: AGPL-3.0-only
//! Changes made to the peer's description before the browser gets it.
//!
//! A browser sends what the description asks for, treating its format parameters as the receiver's
//! wishes. Two things are asked so that packets do not reveal when a member speaks, although frames
//! are encrypted:
//!
//! * no audio level header, which travels outside the encryption (RFC 6464);
//! * no variable bit rate audio, whose packet size follows the voice (RFC 6562), asked with
//!   `cbr=1` and `usedtx=0` (RFC 7587).
//!
//! Firefox ignores the constant rate, so every audio packet is also padded to one size before
//! encryption (`quorum-e2ee`). Audio is therefore asked in mono just under 32 kbit/s, which bounds
//! the encoder to that size.
//!
//! Firefox before 160 also writes feedback and format lines for formats the application left out
//! (Mozilla bug 1909443, still in ESR), and Chrome and Safari reject such descriptions. Lines about
//! a payload type the media line does not list are dropped.
//!
//! Only these lines change; the browser parses the description, not the engine.

/// Header extensions carrying packet loudness.
const LEVELS: [&str; 2] =
    ["urn:ietf:params:rtp-hdrext:ssrc-audio-level", "urn:ietf:params:rtp-hdrext:csrc-audio-level"];

/// Opus parameters this side sets.
const OURS: [&str; 4] = ["cbr", "usedtx", "stereo", "maxaveragebitrate"];
/// Matches `AUDIO_PACKET_BYTES` of `quorum-e2ee`; change both together. Just below 32 000 because
/// the encoder allows whole steps of 8 000: 32 000 gives 200 bytes a packet, below it 160.
const CONSTANT: &str = "cbr=1;usedtx=0;stereo=0;maxaveragebitrate=31999";

/// The description as the browser may have it. Idempotent.
#[must_use]
pub fn quiet_description(sdp: &str) -> String {
    let mut quiet = String::with_capacity(sdp.len() + 64);
    let mut section = Vec::new();
    for line in sdp.split_inclusive('\n') {
        // Payload types are meaningful only within their media section.
        if line.starts_with("m=") {
            write_section(&mut quiet, &section);
            section.clear();
        }
        section.push(line);
    }
    write_section(&mut quiet, &section);
    quiet
}

/// Splits a line from its ending.
fn split_ending(line: &str) -> (&str, &str) {
    let text = line.trim_end_matches(['\r', '\n']);
    (text, line.strip_prefix(text).unwrap_or_default())
}

/// Bit of a payload type, a 7-bit number (RFC 3550).
fn bit(payload_type: &str) -> u128 {
    payload_type.parse::<u8>().ok().filter(|n| *n < 128).map_or(0, |n| 1 << n)
}

/// Payload type a line names as Opus, as text and bit.
fn opus_of(text: &str) -> Option<(&str, u128)> {
    let (payload_type, format) = text.strip_prefix("a=rtpmap:")?.split_once(' ')?;
    let name = format.split('/').next().unwrap_or_default();
    let of = bit(payload_type);
    (of != 0 && name.eq_ignore_ascii_case("opus")).then_some((payload_type, of))
}

/// Payload type and parameters of a format parameter line.
fn parameters_of(text: &str) -> Option<(&str, &str)> {
    let rest = text.strip_prefix("a=fmtp:")?;
    Some(rest.split_once(' ').unwrap_or((rest, "")))
}

/// Payload types listed on a media line, as bits; `None` for other lines.
fn listed_on(text: &str) -> Option<u128> {
    let formats = text.strip_prefix("m=")?.split_ascii_whitespace().skip(3);
    Some(formats.fold(0, |all, format| all | bit(format)))
}

/// Whether a line refers to an unlisted payload type. `*` and non-payload-types are left to the
/// browser.
fn speaks_of_another(text: &str, listed: u128) -> bool {
    let about = text.strip_prefix("a=rtcp-fb:").or_else(|| text.strip_prefix("a=fmtp:"));
    let of = about.and_then(|rest| rest.split(' ').next()).map_or(0, bit);
    of & !listed != 0
}

fn offers_a_level(text: &str) -> bool {
    text.starts_with("a=extmap:")
        && text.split_ascii_whitespace().skip(1).any(|word| LEVELS.contains(&word))
}

fn write_section(quiet: &mut String, lines: &[&str]) {
    let listed = lines.first().and_then(|line| listed_on(split_ending(line).0));
    let listed = listed.unwrap_or(u128::MAX);
    let mut opus = 0;
    let mut with_parameters = 0;
    for line in lines {
        let (text, _) = split_ending(line);
        opus |= opus_of(text).map_or(0, |(_, of)| of & listed);
        with_parameters |= parameters_of(text).map_or(0, |(payload_type, _)| bit(payload_type));
    }
    let mut bare = opus & !with_parameters;
    for line in lines {
        let (text, ending) = split_ending(line);
        if offers_a_level(text) || speaks_of_another(text, listed) {
            continue;
        }
        match parameters_of(text) {
            Some((payload_type, parameters)) if bit(payload_type) & opus != 0 => {
                quiet.push_str("a=fmtp:");
                quiet.push_str(payload_type);
                quiet.push(' ');
                for parameter in parameters.split(';').map(str::trim_ascii).filter(|p| kept(p)) {
                    quiet.push_str(parameter);
                    quiet.push(';');
                }
                quiet.push_str(CONSTANT);
                quiet.push_str(ending);
            }
            _ => {
                quiet.push_str(line);
                if let Some((payload_type, of)) = opus_of(text).filter(|(_, of)| of & bare != 0) {
                    // Opus without parameters gets its own line after its name.
                    bare &= !of;
                    let newline = if ending.ends_with('\n') { "" } else { "\r\n" };
                    for part in [newline, "a=fmtp:", payload_type, " ", CONSTANT, ending] {
                        quiet.push_str(part);
                    }
                }
            }
        }
    }
}

/// Whether a peer's Opus parameter is kept.
fn kept(parameter: &str) -> bool {
    let name = parameter.split('=').next().unwrap_or_default().trim_ascii();
    !parameter.is_empty() && !OURS.iter().any(|ours| name.eq_ignore_ascii_case(ours))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// A shortened Chrome 158 audio offer.
    const OFFER: &str = "v=0\r\n\
        o=- 1 2 IN IP4 127.0.0.1\r\n\
        m=audio 9 UDP/TLS/RTP/SAVPF 111\r\n\
        a=extmap:1 urn:ietf:params:rtp-hdrext:ssrc-audio-level\r\n\
        a=extmap:2 http://www.webrtc.org/experiments/rtp-hdrext/abs-send-time\r\n\
        a=extmap:3/sendonly urn:ietf:params:rtp-hdrext:csrc-audio-level vad=on\r\n\
        a=rtpmap:111 opus/48000/2\r\n\
        a=rtcp-fb:111 transport-cc\r\n\
        a=fmtp:111 minptime=10; useinbandfec=1;CBR=0;usedtx=1; Stereo=1;sprop-stereo=1;maxaveragebitrate=510000\r\n\
        m=video 9 UDP/TLS/RTP/SAVPF 111 96\r\n\
        a=rtpmap:111 VP8/90000\r\n\
        a=fmtp:111 max-fr=30\r\n";

    #[test]
    fn no_level_is_offered_and_the_sound_is_asked_for_at_one_rate() {
        let expected = "v=0\r\n\
            o=- 1 2 IN IP4 127.0.0.1\r\n\
            m=audio 9 UDP/TLS/RTP/SAVPF 111\r\n\
            a=extmap:2 http://www.webrtc.org/experiments/rtp-hdrext/abs-send-time\r\n\
            a=rtpmap:111 opus/48000/2\r\n\
            a=rtcp-fb:111 transport-cc\r\n\
            a=fmtp:111 minptime=10;useinbandfec=1;sprop-stereo=1;cbr=1;usedtx=0;stereo=0;maxaveragebitrate=31999\r\n\
            m=video 9 UDP/TLS/RTP/SAVPF 111 96\r\n\
            a=rtpmap:111 VP8/90000\r\n\
            a=fmtp:111 max-fr=30\r\n";
        assert_eq!(quiet_description(OFFER), expected, "the same number names video elsewhere");
    }

    #[test]
    fn sound_without_parameters_gets_them() {
        for (given, expected) in [
            (
                "m=audio 9 X 109\r\na=rtpmap:109 Opus/48000/2\r\na=sendrecv\r\n",
                "m=audio 9 X 109\r\na=rtpmap:109 Opus/48000/2\r\na=fmtp:109 cbr=1;usedtx=0;stereo=0;maxaveragebitrate=31999\r\na=sendrecv\r\n",
            ),
            (
                "m=audio 9 X 0\na=rtpmap:0 opus/48000/2",
                "m=audio 9 X 0\na=rtpmap:0 opus/48000/2\r\na=fmtp:0 cbr=1;usedtx=0;stereo=0;maxaveragebitrate=31999",
            ),
            (
                "a=rtpmap:127 opus/48000/2\n",
                "a=rtpmap:127 opus/48000/2\na=fmtp:127 cbr=1;usedtx=0;stereo=0;maxaveragebitrate=31999\n",
            ),
            (
                "a=fmtp:5\r\na=rtpmap:5 opus\r\n",
                "a=fmtp:5 cbr=1;usedtx=0;stereo=0;maxaveragebitrate=31999\r\na=rtpmap:5 opus\r\n",
            ),
            // Two Opus types, one bare, and a repeated name.
            (
                "a=rtpmap:1 opus\r\na=rtpmap:2 opus\r\na=fmtp:2 x=1\r\n",
                "a=rtpmap:1 opus\r\na=fmtp:1 cbr=1;usedtx=0;stereo=0;maxaveragebitrate=31999\r\na=rtpmap:2 opus\r\na=fmtp:2 x=1;cbr=1;usedtx=0;stereo=0;maxaveragebitrate=31999\r\n",
            ),
            (
                "a=rtpmap:1 opus\r\na=rtpmap:1 opus\r\n",
                "a=rtpmap:1 opus\r\na=fmtp:1 cbr=1;usedtx=0;stereo=0;maxaveragebitrate=31999\r\na=rtpmap:1 opus\r\n",
            ),
        ] {
            assert_eq!(quiet_description(given), expected, "{given:?}");
        }
    }

    #[test]
    fn what_is_not_ours_to_say_stays_byte_for_byte() {
        for given in [
            "",
            "x",
            "v=0\r\nm=video 9 X 96\r\na=rtpmap:96 VP8/90000\r\n",
            // Not a payload type and not a level.
            "a=rtpmap:128 opus/48000/2\r\na=rtpmap:x opus\r\na=extmap:1 urn:ietf:params:rtp-hdrext:toffset\r\n",
            "a=candidate:1 1 udp 1 urn:ietf:params:rtp-hdrext:ssrc-audio-level 1 typ host\r\n",
        ] {
            assert_eq!(quiet_description(given), given, "{given:?}");
        }
    }

    /// Modelled on a Firefox 153 ESR offer limited to Opus, VP8 and RTX, with feedback lines for
    /// omitted formats 121 and 99 (Mozilla bug 1909443). The format line for 121, the wildcard and
    /// the name of 99 are added.
    #[test]
    fn what_is_said_about_a_format_that_is_not_listed_is_left_out() {
        let offer = "m=video 9 UDP/TLS/RTP/SAVPF 120 124\r\n\
            a=fmtp:120 max-fs=12288;max-fr=60\r\n\
            a=fmtp:124 apt=120\r\n\
            a=fmtp:121 max-fs=12288;max-fr=60\r\n\
            a=rtcp-fb:120 nack\r\n\
            a=rtcp-fb:120 nack pli\r\n\
            a=rtcp-fb:121 nack\r\n\
            a=rtcp-fb:99 ccm fir\r\n\
            a=rtcp-fb:* transport-cc\r\n\
            a=rtpmap:120 VP8/90000\r\n\
            a=rtpmap:124 rtx/90000\r\n\
            a=rtpmap:99 H264/90000\r\n";
        let expected = "m=video 9 UDP/TLS/RTP/SAVPF 120 124\r\n\
            a=fmtp:120 max-fs=12288;max-fr=60\r\n\
            a=fmtp:124 apt=120\r\n\
            a=rtcp-fb:120 nack\r\n\
            a=rtcp-fb:120 nack pli\r\n\
            a=rtcp-fb:* transport-cc\r\n\
            a=rtpmap:120 VP8/90000\r\n\
            a=rtpmap:124 rtx/90000\r\n\
            a=rtpmap:99 H264/90000\r\n";
        assert_eq!(quiet_description(offer), expected);
    }

    #[test]
    fn what_is_listed_is_judged_by_the_media_line_of_the_section() {
        for (given, expected) in [
            // 111 is listed for audio, not video.
            (
                "m=audio 9 X 111\r\na=rtcp-fb:111 transport-cc\r\nm=video 9 X 96\r\na=rtcp-fb:111 nack\r\na=rtcp-fb:96 nack\r\n",
                "m=audio 9 X 111\r\na=rtcp-fb:111 transport-cc\r\nm=video 9 X 96\r\na=rtcp-fb:96 nack\r\n",
            ),
            // Unlisted Opus gets no added parameters.
            (
                "m=audio 9 X 109\r\na=rtpmap:111 opus/48000/2\r\na=fmtp:111 stereo=1\r\n",
                "m=audio 9 X 109\r\na=rtpmap:111 opus/48000/2\r\n",
            ),
            // A repeated number is still listed.
            (
                "m=audio 9 X 111 111\r\na=rtcp-fb:111 transport-cc\r\n",
                "m=audio 9 X 111 111\r\na=rtcp-fb:111 transport-cc\r\n",
            ),
            // Not a payload type, left to the browser.
            (
                "m=audio 9 X 0\r\na=fmtp:x a=1\r\na=rtcp-fb:200 nack\r\n",
                "m=audio 9 X 0\r\na=fmtp:x a=1\r\na=rtcp-fb:200 nack\r\n",
            ),
        ] {
            assert_eq!(quiet_description(given), expected, "{given:?}");
        }
    }

    /// Whether any media section line refers to an unlisted payload type, written independently of
    /// the code under test.
    fn speaks_of_the_unlisted(sdp: &str) -> bool {
        let mut listed: Option<Vec<u8>> = None;
        sdp.lines().any(|line| {
            if let Some(media) = line.strip_prefix("m=") {
                let formats = media.split_whitespace().skip(3);
                listed = Some(formats.filter_map(|f| f.parse().ok()).collect());
            }
            let about = line.strip_prefix("a=fmtp:").or_else(|| line.strip_prefix("a=rtcp-fb:"));
            let number = about.and_then(|rest| rest.split(' ').next()?.parse::<u8>().ok());
            matches!((&listed, number), (Some(listed), Some(n)) if n < 128 && !listed.contains(&n))
        })
    }

    /// Lines to combine at random.
    fn line() -> impl Strategy<Value = String> {
        prop_oneof![
            "m=(audio|video) 9 X (0|96|111)",
            "a=rtpmap:(0|96|111|128) (opus|OPUS|VP8)/48000",
            "a=fmtp:(0|96|111) [a-z=;0-9 ]{0,24}",
            "a=fmtp:(0|111) (cbr|usedtx|stereo|maxaveragebitrate)=[01];x=1",
            "a=rtcp-fb:(0|96|111|\\*) nack",
            "a=extmap:[0-9]{1,2} urn:ietf:params:rtp-hdrext:(ssrc-audio-level|toffset|csrc-audio-level)",
            "[ -~]{0,30}",
        ]
    }

    proptest! {
        #[test]
        fn doing_it_again_changes_nothing_and_no_level_survives(
            lines in proptest::collection::vec(line(), 0..24),
            ending in prop_oneof![Just("\r\n"), Just("\n")],
            closed: bool,
        ) {
            let mut sdp = lines.join(ending);
            if closed { sdp.push_str(ending); }
            let once = quiet_description(&sdp);
            prop_assert_eq!(&quiet_description(&once), &once);
            prop_assert!(!once.lines().any(offers_a_level));
            prop_assert!(!speaks_of_the_unlisted(&once));
        }
    }
}
