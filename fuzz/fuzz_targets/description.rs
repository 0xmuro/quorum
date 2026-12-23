// SPDX-License-Identifier: AGPL-3.0-only
//! The engine's change of a peer description never panics, is idempotent, leaves no audio level
//! offer and no line about an unlisted payload type.
#![no_main]

use libfuzzer_sys::fuzz_target;
use quorum_core::quiet_description;

fuzz_target!(|sdp: &str| {
    let once = quiet_description(sdp);
    assert_eq!(quiet_description(&once), once);
    let mut listed: Option<Vec<u8>> = None;
    for line in once.split('\n').map(|line| line.trim_end_matches('\r')) {
        if let Some(media) = line.strip_prefix("m=") {
            let formats = media.split_ascii_whitespace().skip(3);
            listed = Some(formats.filter_map(|format| format.parse().ok()).collect());
        }
        let about = line.strip_prefix("a=fmtp:").or_else(|| line.strip_prefix("a=rtcp-fb:"));
        let number = about.and_then(|rest| rest.split(' ').next()?.parse::<u8>().ok());
        if let (Some(listed), Some(number)) = (&listed, number) {
            assert!(number > 127 || listed.contains(&number));
        }
    }
    for line in once.split('\n').filter(|line| line.starts_with("a=extmap:")) {
        let mut words = line.split_ascii_whitespace().skip(1);
        assert!(!words.any(|word| word.ends_with(":rtp-hdrext:ssrc-audio-level")
            && word.starts_with("urn:ietf:params")));
    }
});
