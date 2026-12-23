# Architecture

Quorum is built so that its server does not have to be trusted with the content of a call. This
page says what the parts are and how they fit. What is and is not protected is in
[THREAT_MODEL.md](THREAT_MODEL.md).

## Parts

```text
 browser: Svelte interface, WebAssembly core, room worker (MLS, SFrame)
      |                      |                          |
      | signalling           | media                    | files
      v                      v                          v
 control plane          relay (SFU)                quorum-edge
 Elixir/Phoenix         Rust, str0m                Rust, axum
 rooms, delivery        forwards sealed packets    serves the built client
      \______ signed, single-use tickets _____/
```

A proxy (Caddy in the reference setup) terminates TLS in front of all three. A TURN server
(eturnal) helps participants whose networks do not let them reach the relay's address directly.

| Part | Where |
|---|---|
| Wire identifiers and versions | `crates/quorum-proto` |
| Invitation links | `crates/quorum-invite` |
| Cipher-suite policy, secret handling | `crates/quorum-crypto` |
| SFrame (RFC 9605), no allocation, no `unsafe` | `crates/quorum-e2ee` |
| Keys from an MLS group, admission, delivery signatures | `crates/quorum-mls` |
| A member's stay in a room, as a state machine without I/O | `crates/quorum-room` |
| The call, as a state machine without I/O | `crates/quorum-core` |
| WebAssembly bindings for the page and for the room worker | `crates/quorum-wasm`, `crates/quorum-wasm-room` |
| Relay | `crates/quorum-relay` |
| Static files with strict security headers | `crates/quorum-edge` |
| Control plane | `control/` |
| Web client | `apps/web/` |

The core crates do no I/O and read no clock: the host passes input and time in and carries out the
actions they return. The same code runs in WebAssembly and in tests that simulate a network.

## Invitation links

A link is `/r/<room>#<fragment>`. The fragment holds two secrets:

- **access** to the room on the server, sent only as a pass in a request header;
- the **invitation**, which never leaves the browser.

The page removes the fragment from the address bar and from the tab's history. The browser's own
history of visited pages still keeps a link that was opened.

## Joining a room

The control plane keeps one process per room. It orders the group's commits (the MLS delivery
service) and passes opaque bytes between members.

- A newcomer's request is encrypted under the invitation and answers a fresh challenge. The
  invitation is also mixed into the group's keys, so a server that does not have it cannot
  produce a room the newcomer accepts.
- A commit is accepted only with a signature by a key derived from the current epoch, so someone
  who only holds the link, or was removed, cannot move an occupied room.
- In a meeting where people are let in manually, the organizer's public key is named by the link
  and only the organizer can admit.
- After a removal the room asks for approval of every newcomer.
- Where the operator requires it (the default in production), only the holder of a host key can
  open a new room.

## Media

Each browser encrypts every encoded frame with SFrame before it is packetized
(`RTCRtpScriptTransform`, in a worker) and decrypts it after reassembly. Each sender has its own
key and counter in each epoch. A new epoch is used for sending at once, and frames under the old
one are accepted for two more seconds.

Only Opus and VP8 are negotiated. Audio frames are padded to one size before encryption, and a
muted microphone sends silence, so that packet sizes do not show when someone speaks.

## Cipher suites

`crates/quorum-crypto` is the one place that decides what may be used. A suite not in its table is
refused, and the peer's order of preference does not matter, so a peer cannot talk the choice
down.

| Level | Requires |
|---|---|
| `HybridKem` (default) | X25519 combined with ML-KEM-768; any listed signature |
| `HybridKemPqSignature` | the same, and ML-DSA signatures |

Rooms use `MLS_128_MLKEM768X25519_AES128GCM_SHA256_Ed25519` (`0x004F`). The two levels exist
because the urgency differs: traffic recorded today could be decrypted by a future quantum
computer, while forging a signature needs that computer at the time of the forgery. The code
points come from an IETF draft and will change with it. MLS has no hybrid signature.

## Relay

The relay receives one WebRTC connection per participant and forwards packets without the media
keys. It chooses a simulcast layer for each receiver from the estimated bandwidth and the size of
the picture on that receiver's screen, using the headers and the few bytes of each frame that stay
clear.

It admits a connection only with a ticket: a record signed with Ed25519 by the control plane,
bound to the room, to this relay and to the client's DTLS certificate, short-lived and single-use.
The page renews it during the call, and a removed member gets no new one.

Calls of two can run without a relay; the installation script always sets one up.

## Control plane at scale

Several control plane nodes can form an Erlang cluster (over TLS only). Each room lives on one node
with a standby copy on another, so losing a node does not end the call. Rooms are spread over the
configured relays. All memory a node gives to rooms is bounded.

## Web client

SvelteKit is used only to build static files; no JavaScript runs on the server. The page is served
under a content security policy without `'unsafe-inline'` or `'unsafe-eval'`, with Trusted Types,
and it loads nothing from other hosts. Keys stay in the room worker.

A PDF that is shared is parsed and drawn only in the presenter's browser, in separate workers; the
others receive an encrypted picture of the page.

## Quality

Fuzz targets for every parser, property tests, simulations with real MLS groups, shared test
vectors between Rust and Elixir, a second implementation to compare SFrame and the post-quantum
primitives against, and [Tamarin models](../formal) of the media keys, of admission and of the
delivery service.
