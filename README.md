# Quorum

**English** · [Русский](README_RU.md)

[![License: AGPL-3.0-only](https://img.shields.io/badge/license-AGPL--3.0--only-blue.svg)](LICENSE)
![Status: pre-alpha](https://img.shields.io/badge/status-pre--alpha-orange.svg)

Self-hosted video meetings in the browser, end-to-end encrypted with MLS and SFrame, with a
post-quantum hybrid key exchange. The server forwards packets and keeps the rooms; it has no keys
to what is said or shown.

**Status: pre-alpha, not audited.** Group calls work, but do not use it for sensitive
conversations yet: see [what it does not protect against](#limits).

![A call of four people](docs/screenshots/call.png)

## What it does

- Calls of up to eight people through its own relay (SFU), in Chrome, Firefox and Safari. Nothing
  to install for those who join.
- Joining by link. There are no accounts.
- Meetings where the organizer lets people in one by one, and removal of a participant.
- Sharing a screen, a window, a tab or a PDF document.
- A talk mode for presentations: the organizer speaks, the others raise a hand.
- English and Russian interface, light and dark theme, phone-sized layout.
- Installation on one Linux host with one command.

| Sharing a document | Before joining |
|---|---|
| ![A shared PDF](docs/screenshots/document.png) | ![The screen before joining](docs/screenshots/prejoin.png) |

| Letting a guest in | On a phone |
|---|---|
| ![The organizer is asked to let a guest in](docs/screenshots/admission.png) | <img src="docs/screenshots/phone.png" alt="The call on a narrow screen" width="240"> |

## How the encryption works

```mermaid
flowchart LR
    A[Browser A] -- "encrypted frames" --> R[Relay]
    R -- "encrypted frames" --> B[Browser B]
    A -. "join, commits, sealed signals" .-> C[Control plane]
    B -.-> C
```

- Participants form an [MLS](https://www.rfc-editor.org/rfc/rfc9420) group. Its key exchange is a
  hybrid of X25519 and ML-KEM-768, so traffic recorded today stays secret unless both are broken.
- Every audio and video frame is encrypted in the sender's browser with
  [SFrame](https://www.rfc-editor.org/rfc/rfc9605), under keys taken from that group. This is a
  second layer inside WebRTC's own transport encryption.
- The invitation lives in the part of the link after `#`, which browsers do not send. Without it
  the server can neither join a room nor make up one that a guest would accept.
- Protocol logic and cryptography are written in Rust and run in the browser as WebAssembly. No
  cryptographic primitive is written here.

More in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) and
[docs/THREAT_MODEL.md](docs/THREAT_MODEL.md).

## Install

You need a Linux host with a public IPv4 address, Docker with Compose and Buildx, and a DNS name
that points to the host.

```sh
git clone https://github.com/0xmuro/quorum
cd quorum
deploy/install.sh call.example.org 203.0.113.10
```

The images are built from the sources on the host, which takes a while the first time and needs
about 3.5 GB of memory (add swap on a small machine) and 5 GB of disk. A certificate is obtained
automatically.

Open these ports (on `ufw`, `sudo deploy/firewall-ufw.sh 203.0.113.10` does it):

| Port | For |
|---|---|
| TCP 80, 443 | the site and the certificate |
| UDP and TCP 3478 | TURN |
| UDP 3480 and up, one per CPU core, at most 8 | media of calls |

Then make a **host key**. Only someone who has one can open a new room; guests join by link
without it.

```sh
deploy/founder-key.sh add alice    # printed once
```

Open the site, press **Create meeting**, then **Join**, choose **I am the host**, paste the key,
and send the link to the others.

Updates, other proxies, several relays and clustering: [deploy/README.md](deploy/README.md).

## Limits

- **The server delivers the web page.** A server that is compromised or hostile can deliver
  different code and read everything. Reproducible builds and signed assets are not there yet.
- **Nobody's identity is verified.** Anyone who has the link can ask to join under any name. There
  are no safety numbers to compare.
- **Metadata is visible to the server:** who connects, from where, when, for how long, and the
  sizes of video packets, which follow movement in the picture.
- A participant can record what they see and hear, and the frame format does not stop one
  participant from sending a frame in another's name.
- Group calls do not work on networks that block UDP.
- Safari has been seen to show only some of the videos in a group call.
- Phones are barely tested. Firefox 115 ESR cannot take part.
- It depends on pre-1.0 cryptographic libraries (OpenMLS, libcrux), and the MLS cipher suite it
  uses is still a draft.
- No external security audit.

## Build and test

Needs the Rust toolchain of `rust-toolchain.toml`, Elixir 1.19 with OTP 29, Node 22.17 or newer
and `protoc`.

```sh
./scripts/check-all.sh --offline   # every gate that needs no network
```

To run it on your own machine (calls of two; larger calls also need the relay, see
[deploy/README.md](deploy/README.md)):

```sh
(cd control && mix deps.get && mix phx.server)    # signalling on 127.0.0.1:4000
./scripts/build-wasm.sh --install-tool            # the WebAssembly modules
(cd apps/web && npm ci && npm run dev)            # the page on http://localhost:5173
```

## Repository

| Folder | What is in it |
|---|---|
| [`crates/`](crates) | Rust: protocol, invitation links, cipher-suite policy, MLS and SFrame, the client core, its WebAssembly bindings, the relay, the static file server |
| [`control/`](control) | Elixir/Phoenix control plane: rooms, signalling, MLS delivery service |
| [`apps/web/`](apps/web) | SvelteKit web client, built into static files |
| [`deploy/`](deploy) | Containers, installation and proxy configuration |
| [`formal/`](formal) | Tamarin models of the key handling and of admission |
| [`fuzz/`](fuzz) | Fuzz targets for everything parsed from outside |
| [`proto/`](proto), [`spec/`](spec) | Wire contracts and shared test vectors |

"Quorum" is a working name.

## Security and contributing

Report vulnerabilities privately: [SECURITY.md](SECURITY.md). Read
[CONTRIBUTING.md](CONTRIBUTING.md) before you open a pull request.

## License

[AGPL-3.0-only](LICENSE). If you run a modified version as a network service, the licence requires
you to offer its source to the users of that service.
