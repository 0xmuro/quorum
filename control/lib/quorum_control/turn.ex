# SPDX-License-Identifier: AGPL-3.0-only
defmodule QuorumControl.Turn do
  @moduledoc """
  ICE servers given to browsers: the operator's own STUN and TURN server and a password for it,
  never third-party servers.

  The password follows `draft-uberti-behave-turn-rest`, as eturnal implements it: the user name
  carries the expiry and the password derives from it with a shared secret. It allows new
  relayed connections for two minutes; existing ones continue. Unconfigured, browsers connect only
  if they can reach each other.

  Secrets and passwords are never logged.
  """

  @lifetime_s 120

  @doc "ICE servers for one connection, in `RTCIceServer` form."
  @spec servers(integer()) :: [map()]
  def servers(now \\ System.system_time(:second)) do
    config = Application.get_env(:quorum_control, __MODULE__, [])

    {relays, plain} =
      config |> Keyword.get(:urls, []) |> Enum.split_with(&String.starts_with?(&1, "turn"))

    stun = if plain == [], do: [], else: [%{urls: plain}]
    if relays == [], do: stun, else: stun ++ [relay(relays, Keyword.fetch!(config, :secret), now)]
  end

  @doc "Password the TURN server derives for `username`."
  @spec password(String.t(), String.t()) :: String.t()
  def password(username, secret), do: Base.encode64(:crypto.mac(:hmac, :sha, secret, username))

  # A fresh name each time, revealing neither room nor requester.
  defp relay(urls, secret, now) do
    random = 8 |> :crypto.strong_rand_bytes() |> Base.encode16(case: :lower)
    username = "#{now + @lifetime_s}:#{random}"
    %{urls: urls, username: username, credential: password(username, secret)}
  end
end
