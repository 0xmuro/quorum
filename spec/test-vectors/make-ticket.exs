# SPDX-License-Identifier: AGPL-3.0-only
# Generates spec/test-vectors/ticket.json with only OTP :crypto, byte by byte, independently of the
# code that reads it.
#
# elixir spec/test-vectors/make-ticket.exs | python3 -m json.tool --indent 2 >
# spec/test-vectors/ticket.json
#
# Ed25519 is deterministic (RFC 8032), so the output is stable.

label = "quorum relay ticket v1"
hash = fn text -> :crypto.hash(:sha256, text) end
hex = fn bytes -> Base.encode16(bytes, case: :lower) end

secret = hash.("ticket vector issuer")
{public, _} = :crypto.generate_key(:eddsa, :ed25519, secret)
other_secret = hash.("ticket vector other issuer")
{other_public, _} = :crypto.generate_key(:eddsa, :ed25519, other_secret)

key_id = 7
relay = binary_part(hash.("ticket vector relay"), 0, 16)
other_relay = binary_part(hash.("ticket vector other relay"), 0, 16)
room = binary_part(hash.("ticket vector room"), 0, 16)
fingerprint = hash.("ticket vector certificate")
other_fingerprint = hash.("ticket vector another certificate")
id = binary_part(hash.("ticket vector id"), 0, 16)
issued = 1_800_000_000
lifetime = 30

body = fn opts ->
  version = Keyword.get(opts, :version, 1)
  flags = Keyword.get(opts, :flags, 0)
  kid = Keyword.get(opts, :key_id, key_id)
  rel = Keyword.get(opts, :relay, relay)
  rm = Keyword.get(opts, :room, room)
  fp = Keyword.get(opts, :fingerprint, fingerprint)
  iss = Keyword.get(opts, :issued, issued)
  life = Keyword.get(opts, :lifetime, lifetime)
  <<version, flags, kid::32, rel::binary-16, rm::binary-16, fp::binary-32, iss::64, life::16, id::binary-16>>
end

sign = fn body, key -> :crypto.sign(:eddsa, :none, label <> body, [key, :ed25519]) end
ticket = fn opts, key -> b = body.(opts); b <> sign.(b, key) end

valid = ticket.([], secret)

flip = fn bytes, at ->
  <<head::binary-size(at), byte, rest::binary>> = bytes
  <<head::binary, Bitwise.bxor(byte, 1), rest::binary>>
end

# S plus the group order L: the same point but a scalar RFC 8032 §5.1.7 rejects (S < L).
group_order = Bitwise.bsl(1, 252) + 27_742_317_777_372_353_535_851_937_790_883_648_493

not_reduced = fn ticket ->
  <<head::binary-size(128), s::little-size(256)>> = ticket
  <<head::binary, s + group_order::little-size(256)>>
end

case_ = fn name, text, ticket, now, expect, extra ->
  Map.merge(
    %{
      "name" => name,
      "about" => text,
      "ticket" => hex.(ticket),
      "now" => now,
      "fingerprint" => hex.(fingerprint),
      "expect" => expect
    },
    extra
  )
end

cases = [
  case_.("valid", "a ticket in its first second", valid, issued, "ok",
    %{"room" => hex.(room), "id" => hex.(id), "expires_at" => issued + lifetime}),
  case_.("valid at the earliest second", "ten seconds before it was issued is still allowed (a clock ahead at the issuer)", valid, issued - 10, "ok", %{}),
  case_.("valid at the last second", "the last second before the term ends", valid, issued + lifetime - 1, "ok", %{}),
  case_.("not yet valid", "more than ten seconds before it was issued", valid, issued - 11, "not_yet_valid", %{}),
  case_.("expired", "at the second the term ends", valid, issued + lifetime, "expired", %{}),
  case_.("longest term", "120 seconds is the longest term", ticket.([lifetime: 120], secret), issued + 119, "ok", %{}),
  case_.("term too long", "121 seconds, signed", ticket.([lifetime: 121], secret), issued, "malformed", %{}),
  case_.("term zero", "no term, signed", ticket.([lifetime: 0], secret), issued, "malformed", %{}),
  case_.("version 2", "a version this reader does not know, signed", ticket.([version: 2], secret), issued, "malformed", %{}),
  case_.("version 0", "version zero, signed", ticket.([version: 0], secret), issued, "malformed", %{}),
  case_.("flags set", "a reserved flag, signed", ticket.([flags: 1], secret), issued, "malformed", %{}),
  case_.("too short", "one byte missing", binary_part(valid, 0, 159), issued, "malformed", %{}),
  case_.("too long", "one byte more", valid <> <<0>>, issued, "malformed", %{}),
  case_.("empty", "nothing", <<>>, issued, "malformed", %{}),
  case_.("unknown key", "a key id the relay does not hold, signed", ticket.([key_id: 8], secret), issued, "unknown_key", %{}),
  case_.("signed by another key", "the key id is known but another key signed", ticket.([], other_secret), issued, "signature", %{}),
  case_.("signature bit flipped", "the last bit of the signature", flip.(valid, 159), issued, "signature", %{}),
  case_.("signature scalar not reduced", "S plus the group order: the same point, a scalar RFC 8032 section 5.1.7 refuses", not_reduced.(valid), issued, "signature", %{}),
  case_.("room changed", "a byte of the room changed after signing", flip.(valid, 22), issued, "signature", %{}),
  case_.("fingerprint changed", "a byte of the fingerprint changed after signing", flip.(valid, 38), issued, "signature", %{}),
  case_.("lifetime changed", "a byte of the term changed after signing", flip.(valid, 79), issued, "signature", %{}),
  case_.("another relay", "a ticket for another relay, signed", ticket.([relay: other_relay], secret), issued, "wrong_relay", %{}),
  Map.put(
    case_.("another certificate", "the offer shows another certificate than the ticket names", valid, issued, "fingerprint", %{}),
    "fingerprint", hex.(other_fingerprint)
  ),
  Map.put(
    case_.("used before", "the same ticket a second time", valid, issued + 1, "replayed", %{}),
    "used_before", true
  )
]

out = %{
  "made_by" => "Erlang/OTP :crypto; python3 -m json.tool formats it",
  "label" => label,
  "length" => 160,
  "key_id" => key_id,
  "public" => hex.(public),
  "secret" => hex.(secret),
  "other_public" => hex.(other_public),
  "relay" => hex.(relay),
  "layers" => "control checks every case but fingerprint and replayed (they belong to the relay, which has the offer and the memory)",
  "cases" => cases
}

IO.puts(JSON.encode!(out))
