# SPDX-License-Identifier: AGPL-3.0-only
defmodule QuorumControl.Signer do
  @moduledoc "A delivery key as room members derive it, and signed calls, for tests."

  alias QuorumControl.{Delivery, Room}

  defstruct [:secret, :public]

  @type t :: %__MODULE__{secret: binary(), public: binary()}

  @spec key(String.t()) :: t()
  def key(name \\ "the members") do
    secret = :crypto.hash(:sha256, ["test delivery key ", name])
    {public, _} = :crypto.generate_key(:eddsa, :ed25519, secret)
    %__MODULE__{secret: secret, public: public}
  end

  @spec sign(t(), binary()) :: binary()
  def sign(%__MODULE__{secret: secret}, message),
    do: :crypto.sign(:eddsa, :none, message, [secret, :ed25519])

  def claim(room, epoch \\ 0, key \\ key()) do
    signature = sign(key, Delivery.claim_message(room, epoch, key.public))
    Room.claim(room, epoch, key.public, signature)
  end

  def commit(room, from, payload, key \\ key(), next \\ nil) do
    next = next || key
    message = Delivery.commit_message(room, from, next.public, Delivery.digest(payload))
    Room.submit_commit(room, from, payload, next.public, sign(key, message))
  end

  def welcome(room, id, payload, epoch \\ 0, key \\ key(), readers \\ 1) do
    message = Delivery.welcome_message(room, epoch, id, Delivery.digest(payload))
    Room.put_welcome(room, id, payload, sign(key, message), readers)
  end

  def gate(room, epoch \\ 0, key \\ key()),
    do: Room.gate(room, epoch, sign(key, Delivery.gate_message(room, epoch)))

  @doc """
  Fields of a `"relay_ticket"` message.
  """
  def relay_ticket_fields(room, fingerprint, epoch \\ 0, key \\ key()) do
    signature = sign(key, Delivery.ticket_request_message(room, epoch, fingerprint))

    %{
      "epoch" => epoch,
      "fingerprint" => Base.encode64(fingerprint),
      "signature" => Base.encode64(signature)
    }
  end

  def put_out(room, member, epoch \\ 0, key \\ key()),
    do: Room.put_out(room, epoch, member, sign(key, Delivery.put_out_message(room, epoch, member)))

  @doc """
  Fields of a `"put_out"` message.
  """
  def put_out_fields(room, member, epoch \\ 0, key \\ key()) do
    signature = sign(key, Delivery.put_out_message(room, epoch, member))
    %{"epoch" => epoch, "member" => member, "signature" => Base.encode64(signature)}
  end

  @doc """
  Fields of a `"gate"` message.
  """
  def gate_fields(room, epoch \\ 0, key \\ key()) do
    signature = sign(key, Delivery.gate_message(room, epoch))
    %{"epoch" => epoch, "signature" => Base.encode64(signature)}
  end

  @doc """
  Fields of a `"claim"` message.
  """
  def claim_fields(room, epoch \\ 0, key \\ key()) do
    signature = sign(key, Delivery.claim_message(room, epoch, key.public))

    %{
      "epoch" => epoch,
      "key" => Base.encode64(key.public),
      "signature" => Base.encode64(signature)
    }
  end

  @doc """
  Fields of a `"commit"` message.
  """
  def commit_fields(room, from, payload, key \\ key(), next \\ nil) do
    next = next || key
    message = Delivery.commit_message(room, from, next.public, Delivery.digest(payload))

    %{
      "from_epoch" => from,
      "payload" => Base.encode64(payload),
      "next_key" => Base.encode64(next.public),
      "signature" => Base.encode64(sign(key, message))
    }
  end
end
