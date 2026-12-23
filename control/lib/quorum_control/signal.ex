# SPDX-License-Identifier: AGPL-3.0-only

defmodule QuorumControl.Signal do
  @moduledoc """
  What members pass each other: base64 bytes. The server checks encoding and size and cannot
  read them: they are sealed in the MLS group, or under the invitation for admission. Only known
  fields are forwarded.
  """

  alias QuorumControl.Limits

  @max_u32 4_294_967_295

  @type t :: %{required(String.t()) => String.t()}
  @type error :: :bad_request | :payload_too_large

  @doc "Parses a client message into recipient and payload."
  @spec parse(term()) :: {:ok, pos_integer(), t()} | {:error, error()}
  def parse(%{"to" => to, "data" => data})
      when is_integer(to) and to > 0 and to <= @max_u32 and is_binary(data) do
    max = Limits.max_signal_bytes()

    # Checked before decoding, as longer text cannot fit the limit.
    if byte_size(data) > div(max + 2, 3) * 4 do
      {:error, :payload_too_large}
    else
      case Base.decode64(data) do
        {:ok, <<>>} -> {:error, :bad_request}
        {:ok, bytes} when byte_size(bytes) > max -> {:error, :payload_too_large}
        {:ok, _bytes} -> {:ok, to, %{"data" => data}}
        :error -> {:error, :bad_request}
      end
    end
  end

  def parse(_message), do: {:error, :bad_request}
end
