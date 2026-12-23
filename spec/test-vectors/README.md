# Test vectors

| File | What | Read by |
|---|---|---|
| `room-id.txt` | text form of a room identifier, valid and invalid | `quorum-proto`, `control` |
| `sframe-rfc9605.json` | SFrame vectors of RFC 9605, from `test-vectors.json` of the `sframe` crate 2.1.0 (MIT or Apache-2.0), which repeats those of the IETF working group | `quorum-e2ee` |
| `signals.json` | what one participant may send another through the room channel | `control`, `apps/web` |
| `room-messages.json` | bytes between members and what is sealed in the group: accepted and refused; written in Python from the description of the format | `quorum-room` |
| `delivery.json` | keys and signatures of the delivery service, made with OTP's `:crypto` | `quorum-mls`, `control` |
| `invitation.json` | invitation links: fragment, server pass, room; computed with Python's `hashlib` | `quorum-invite`, `control` |
| `ticket.json` | relay tickets, each with its expected outcome; reproduced by `elixir make-ticket.exs \| python3 -m json.tool --indent 2` | `quorum-proto`, `quorum-relay`, `control` |
| `offers.json` | offers of Chrome, Firefox and Safari, cut to the lines the relay reads the certificate from | `quorum-relay` |
| `acvp-ml-kem-768.json`, `acvp-ml-dsa-44.json` | NIST ACVP vectors | `quorum-crypto` |
| `xwing.json` | X-Wing vectors | `quorum-crypto` |
| `../limits.txt` | sizes shared by client and server | `quorum-proto`, `control` |
