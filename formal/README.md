# Formal models

[Tamarin](https://tamarin-prover.com) 1.12.0 with Maude 3.5.1. `formal/check.sh` proves every
model, runs its controls and compares each verdict with the expected one; `formal/check.sh MODEL
LEMMA` works on a single lemma. It takes several minutes and is not part of CI. The last run is in
`last-run.txt`.

A **control** removes one protection from a model and must then find an attack. Without controls a
proof could hold for the wrong reason.

A composition of primitives that no standard describes is modelled before it is written in code.

| Model | Question | Main results |
|---|---|---|
| `media_keys.spthy` | Are media keys derived from MLS safe? | a key and counter are never used twice; content stays secret while its epoch secret does; a removed member learns nothing said afterwards. A member can send a frame in another's name (RFC 9605, section 7.2): a known weakness |
| `admission.spthy` | Who gets into a room, against a hostile server? | what was said cannot be opened even if the link leaks later; a newcomer is in the real room with its real settings unless the invitation leaked; a request is accepted once; after a removal nobody is admitted without approval |
| `delivery.spthy` | Who can move a room on an honest server, against anyone with the link and every removed member? | only a member of the current epoch can; only one gets a relay ticket or removes another. The first holder of the link can take an empty room: a stated limit |
| `organizer.spthy` | Who leads a meeting where people are let in manually? | a guest ends up in the organizer's group unless the organizer's key is stolen; only the organizer takes an empty room |

## What the models do not say

- MLS, TreeKEM and signatures are idealised.
- Time windows, the replay window, key identifiers, cipher suites, roles, settings locks and the
  DTLS handshake are not modelled.
- A model does not read the code. That the code follows these rules is checked by tests, fuzzing
  and mutation testing.
- Nothing is proved about the strength of the ciphers themselves.
