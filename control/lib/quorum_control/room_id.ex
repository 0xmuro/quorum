# SPDX-License-Identifier: AGPL-3.0-only

defmodule QuorumControl.RoomId do
  @moduledoc """
  A room id: 128 bits as 32 lowercase hex digits.

  One spelling only, so a room has one name in logs, policies and rate limits. Mirrors `RoomId` of
  `crates/quorum-proto`; both use `spec/test-vectors/room-id.txt`. Internally it is 16 raw bytes.
  """

  @text_length 32

  @typedoc "The 16 raw bytes of a room id."
  @type t :: <<_::128>>

  @type error :: :length | :character | :not_text

  @doc """
  Parses the text form; the error never carries the input.
  """
  @spec parse(term()) :: {:ok, t()} | {:error, error()}
  def parse(text) when is_binary(text) and byte_size(text) == @text_length do
    if Regex.match?(~r/\A[0-9a-f]{32}\z/, text) do
      {:ok, Base.decode16!(text, case: :lower)}
    else
      {:error, :character}
    end
  end

  def parse(text) when is_binary(text), do: {:error, :length}
  def parse(_other), do: {:error, :not_text}

  @doc "Canonical text form."
  @spec to_text(t()) :: String.t()
  def to_text(<<_::128>> = id), do: Base.encode16(id, case: :lower)

  @doc "A new random id."
  @spec generate() :: t()
  def generate, do: :crypto.strong_rand_bytes(16)
end
