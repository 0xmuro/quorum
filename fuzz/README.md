# Fuzzing

A workspace of its own. Needs a nightly Rust no older than `rust-version` in the main
`Cargo.toml` (choose one with `QUORUM_FUZZ_TOOLCHAIN`) and `cargo install cargo-fuzz`.

```sh
scripts/fuzz.sh [seconds] [target...]
scripts/fuzz.sh --replay              # only what was saved before: fast
```

Every parser of outside data has a target. Corpora and crashes are not committed.

| Target | Parses |
|---|---|
| `room_id` | text form of a room identifier |
| `description` | another side's connection description, as the core rewrites it |
| `invitation` | the fragment of an invitation link |
| `admission` | join requests, Welcomes and commits, raw and altered |
| `room_message` | bytes from another member and what is sealed in the group |
| `speakers` | the list of who may speak |
| `media_frame` | a protected frame from the network |
| `opus_padding` | an audio packet before encryption |
| `ticket` | a relay ticket |
| `offer_fingerprint` | the certificate fingerprint in an offer |
| `relay_offer` | any offer through the relay's limits and parser |
| `relay_datagram` | datagrams on an admitted connection |
| `relay_stun_name` | the connection name in an ICE check |
| `relay_view` | what a page tells the relay it shows |
| `relay_vp8_head` | the clear head of a VP8 frame |
