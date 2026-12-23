# Threat model

Quorum is pre-alpha and has not been audited. This page says what it is designed to hold and what
it does not.

## Trust

Trusted: the cryptographic primitives and the operating system's random generator; your own
device; **the application code that runs**, which in a browser is delivered by the server; the
other participants with what they see and hear.

Not trusted with content, membership or settings: the control plane, the relay, the TURN server,
whoever operates or has broken into them, and the network. They can always refuse service.

## What holds

| Promise | By |
|---|---|
| Server and network can neither read nor forge audio, video or shared screens, also with a quantum computer later | MLS with a hybrid X25519 and ML-KEM-768 exchange; SFrame |
| The server cannot add itself or anyone else to a room, or bring back a removed member | the join request is encrypted under the invitation and answers a fresh challenge |
| The server cannot hand a newcomer a room it made up | the invitation is mixed into the group's keys |
| What was said before cannot be opened even if the link leaks afterwards | MLS key schedule |
| A removed member hears nothing that follows | new keys in a new epoch |
| A key and frame counter are never used twice | only newer epochs are installed |
| No silent downgrade | weaker cipher suites are refused; there is no unprotected mode |
| Someone who is not a member cannot move an occupied room on the server | commits are signed with a key of the current epoch |

The key handling, admission and delivery rules are modelled in [Tamarin](../formal). The models
idealise MLS and do not read the code; tests do that.

## Adversaries

| Adversary | Can | Cannot |
|---|---|---|
| Network observer, also one storing traffic for later | see who talks to which server and for how long; infer movement from video packet sizes | read content; read signalling (TLS 1.3 with a hybrid group at the proxy) |
| Hostile or broken server | refuse service, delay or split members; see addresses, times, volumes, number of members, who sends to whom, who is presenting | read content, join, make up a room, change membership or settings |
| **Server that delivers the web page** | replace the code and obtain everything the browser has, the invitation included | **nothing is guaranteed against this** |
| Someone who got the link | ask to join; be let in, visibly, if the meeting admits by link; occupy a place; open an empty room first (with a host key required, only with one) | read what was said before; join unseen |
| Hostile member | hear and record everything; pass the link on; send a media frame in another member's name; stop the room with a bad commit | forge MLS messages of others; bypass rules that every client checks |
| Removed member | keep what they heard; knock again under another name | hear what follows; come back without a member's approval |
| Future quantum computer | forge Ed25519 signatures from inside a room | read recorded traffic; join without the invitation |
| Compromised device | everything on it | out of scope; removing it moves the group to new keys |

## Not promised

- **Protection from the server that serves the page.** There is no signed asset list and no
  reproducible build yet.
- **Identity.** Names are typed by the person joining and nothing verifies them. There are no
  safety numbers.
- **Anonymity or metadata protection.**
- **Availability.** The server and the network can always drop.
- What a participant records with their own screen or microphone.
- Which member sent a given media frame, against other members (RFC 9605, section 7.2).
- The secrecy of the channel used to send the link. An opened link also stays in the browser's
  history of visited pages; pasting it on the start page avoids that.
- Legal compliance of any kind.
