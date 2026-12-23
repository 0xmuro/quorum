# SPDX-License-Identifier: AGPL-3.0-only
defmodule QuorumControl.Ticket do
  @moduledoc """
  Relay admission tickets, issued here and checked by the relay (`quorum-relay::admission`).

  A ticket is 160 bytes of fixed layout without an algorithm field: the version implies Ed25519.
  It names the issuer key, relay, room, participant certificate, issue time, term and a random id,
  signed over a label and these. The layout is `quorum-proto::ticket`; both read
  `spec/test-vectors/ticket.json`. The relay takes the room from the ticket.

  `verify/4` mirrors the relay's first step for tests: record, key, signature, relay and time.
  Certificate and single use are the relay's.

  Keys and tickets are never logged.
  """

  alias QuorumControl.Delivery

  @label "quorum relay ticket v1"
  @length 160
  @body 96
  @max_lifetime 120
  @skew 10
  @default_lifetime 30

  @type reason ::
          :malformed | :unknown_key | :signature | :wrong_relay | :not_yet_valid | :expired

  @type fields :: %{
          key_id: non_neg_integer(),
          relay: <<_::128>>,
          room: <<_::128>>,
          fingerprint: <<_::256>>,
          issued_at: non_neg_integer(),
          lifetime: pos_integer(),
          id: <<_::128>>
        }

  @doc "Ticket length in bytes."
  @spec length() :: 160
  def length, do: @length

  @doc "Whether this node's calls go through relays."
  @spec configured?() :: boolean()
  def configured?,
    do:
      is_list(Application.get_env(:quorum_control, __MODULE__)) and
        QuorumControl.Relays.configured() != []

  @doc """
  A 30-second ticket from `now` for `room`, the certificate SHA-256 `fingerprint` and the room's
  relay `relay`, or `{:error, :not_configured}` without a signing key.
  """
  @spec issue(binary(), binary(), binary(), integer()) ::
          {:ok, binary()} | {:error, :not_configured}
  def issue(
        <<room::binary-16>>,
        <<fingerprint::binary-32>>,
        <<relay::binary-16>>,
        now \\ System.system_time(:second)
      ) do
    case Application.get_env(:quorum_control, __MODULE__) do
      config when is_list(config) ->
        fields = %{
          key_id: Keyword.fetch!(config, :key_id),
          relay: relay,
          room: room,
          fingerprint: fingerprint,
          issued_at: now,
          lifetime: Keyword.get(config, :lifetime, @default_lifetime),
          id: :crypto.strong_rand_bytes(16)
        }

        {:ok, build(fields, Keyword.fetch!(config, :secret))}

      _ ->
        {:error, :not_configured}
    end
  end

  @doc "The ticket for `fields`, signed with the 32-byte secret of `fields.key_id`."
  @spec build(fields(), binary()) :: binary()
  def build(fields, <<secret::binary-32>>) do
    body = body(fields)
    body <> :crypto.sign(:eddsa, :none, @label <> body, [secret, :ed25519])
  end

  @doc "Public key of a secret."
  @spec public(binary()) :: binary()
  def public(<<secret::binary-32>>) do
    {public, _secret} = :crypto.generate_key(:eddsa, :ed25519, secret)
    public
  end

  defp body(%{} = fields) do
    <<1, 0, fields.key_id::32, fields.relay::binary-16, fields.room::binary-16,
      fields.fingerprint::binary-32, fields.issued_at::64, fields.lifetime::16,
      fields.id::binary-16>>
  end

  @doc """
  The relay's checks before reading the offer, in order: record, key (`keys` by id), signature,
  relay `mine`, time `now`.
  """
  @spec verify(binary(), %{optional(non_neg_integer()) => binary()}, binary(), integer()) ::
          {:ok, fields()} | {:error, reason()}
  def verify(
        <<1, 0, key_id::32, relay::binary-16, room::binary-16, fingerprint::binary-32,
          issued_at::64, lifetime::16, id::binary-16, signature::binary-64>> = ticket,
        keys,
        <<mine::binary-16>>,
        now
      )
      when lifetime in 1..@max_lifetime and byte_size(ticket) == @length do
    message = @label <> binary_part(ticket, 0, @body)

    cond do
      not is_map_key(keys, key_id) -> {:error, :unknown_key}
      not Delivery.signed?(message, signature, Map.fetch!(keys, key_id)) -> {:error, :signature}
      relay != mine -> {:error, :wrong_relay}
      now + @skew < issued_at -> {:error, :not_yet_valid}
      now >= issued_at + lifetime -> {:error, :expired}
      true -> {:ok, fields(key_id, relay, room, fingerprint, issued_at, lifetime, id)}
    end
  end

  def verify(_ticket, _keys, _mine, _now), do: {:error, :malformed}

  defp fields(key_id, relay, room, fingerprint, issued_at, lifetime, id) do
    %{
      key_id: key_id,
      relay: relay,
      room: room,
      fingerprint: fingerprint,
      issued_at: issued_at,
      lifetime: lifetime,
      id: id
    }
  end
end
