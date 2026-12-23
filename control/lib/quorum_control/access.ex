# SPDX-License-Identifier: AGPL-3.0-only

defmodule QuorumControl.Access do
  @moduledoc """
  Who may use a room: whoever presents its access secret, the first secret of the link, plus
  the organizer's public key for a closed room. The room id derives from it, so the server stores
  nothing, has no accounts and learns nothing of the invitation secret.

  The pass is secret: it travels in a header, never a URL, and is never logged.
  """

  alias QuorumControl.RoomId

  @label "quorum room v1"
  @closed_label "quorum room v2"
  # 16 bytes, or 16 plus the 32-byte organizer key.
  @pass_chars [22, 64]

  @doc """
  The room of a pass and, for a closed room, its organizer's public key; `:error` unless it is the
  one spelling (unpadded base64url).
  """
  @spec room_for(term()) :: {:ok, RoomId.t(), binary() | nil} | :error
  def room_for(pass) when is_binary(pass) and byte_size(pass) in @pass_chars do
    with {:ok, bytes} <- Base.url_decode64(pass, padding: false),
         # Unused bits of the last character would allow a second spelling.
         ^pass <- Base.url_encode64(bytes, padding: false) do
      read(bytes)
    else
      _ -> :error
    end
  end

  def room_for(_pass), do: :error

  defp read(<<access::binary-16>>), do: {:ok, id([@label, access]), nil}

  # The room depends on the key too, so another organizer means another room.
  defp read(<<access::binary-16, organizer::binary-32>>),
    do: {:ok, id([@closed_label, access, organizer]), organizer}

  defp read(_other), do: :error

  defp id(parts) do
    <<room::binary-size(16), _::binary>> = :crypto.hash(:sha256, parts)
    room
  end
end
