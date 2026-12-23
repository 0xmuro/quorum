# SPDX-License-Identifier: AGPL-3.0-only

defmodule QuorumControl.Founders do
  @moduledoc """
  Who may start a room on this node: holders of a founder key. Entering a running room needs only
  its pass (`QuorumControl.Access`).

  A key is 32 random bytes as base64url (43 characters) from `deploy/founder-key.sh`. The node
  holds SHA-256 hashes in a file read at every room start, so keys change without a restart. Each
  line is a name and 64 hex digits; anything else opens nothing.

  `config :quorum_control, :founding` is `:open` (development and tests) or `{:file, path}`;
  anything else, or an unreadable file, admits nobody.
  """

  @key_chars 43
  # A key file is some tens of lines.
  @max_file_bytes 65_536

  @spec permits?(term()) :: boolean()
  def permits?(key) do
    case Application.get_env(:quorum_control, :founding) do
      :open -> true
      {:file, path} when is_binary(path) -> known?(key, path)
      _ -> false
    end
  end

  defp known?(key, path) when is_binary(key) and byte_size(key) == @key_chars do
    hash = :crypto.hash(:sha256, key) |> Base.encode16(case: :lower)

    path
    |> hashes()
    |> Enum.reduce(false, fn kept, found -> Plug.Crypto.secure_compare(hash, kept) or found end)
  end

  defp known?(_key, _path), do: false

  defp hashes(path) do
    with {:ok, file} <- File.open(path, [:read, :binary]),
         text when is_binary(text) <- IO.binread(file, @max_file_bytes),
         :ok <- File.close(file) do
      for line <- String.split(text, "\n"),
          [_name, hash] <- [String.split(line)],
          byte_size(hash) == 64,
          do: hash
    else
      _ -> []
    end
  end
end
