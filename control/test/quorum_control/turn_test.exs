# SPDX-License-Identifier: AGPL-3.0-only
defmodule QuorumControl.TurnTest do
  # Changes the application environment.
  use ExUnit.Case, async: false

  import Phoenix.ChannelTest

  alias QuorumControl.Turn
  alias QuorumControlWeb.{Pass, RoomChannel, UserSocket}

  @endpoint QuorumControlWeb.Endpoint

  @secret "0123456789abcdef0123456789abcdef"

  defp configured(config) do
    Application.put_env(:quorum_control, Turn, config)
    on_exit(fn -> Application.delete_env(:quorum_control, Turn) end)
  end

  test "with nothing configured there is nothing to give" do
    assert Turn.servers() == []
  end

  test "a STUN address needs no password" do
    configured(urls: ["stun:turn.example.org:3478"], secret: "")
    assert Turn.servers() == [%{urls: ["stun:turn.example.org:3478"]}]
  end

  test "a TURN address comes with a password good for two minutes from now" do
    urls = ["stun:t.example:3478", "turn:t.example:3478?transport=udp", "turns:t.example:5349"]
    configured(urls: urls, secret: @secret)

    assert [%{urls: ["stun:t.example:3478"]}, relay] = Turn.servers(1_800_000_000)
    assert relay.urls == tl(urls)
    assert [expiry, random] = String.split(relay.username, ":")
    assert expiry == "1800000120"
    assert random =~ ~r/\A[0-9a-f]{16}\z/
    assert relay.credential == Turn.password(relay.username, @secret)
    assert [_, %{username: other}] = Turn.servers(1_800_000_000)
    assert other != relay.username
  end

  test "the password is what another implementation of HMAC-SHA1 derives" do
    # Computed with Python's hmac and hashlib.
    assert Turn.password("1800000120:00112233aabbccdd", @secret) == "1kcEyJ7e4XSxgHMSdDFU8ILXZs4="
  end

  test "a member is given what to connect with, and one who still waits is not" do
    configured(urls: ["turn:t.example"], secret: @secret)
    {pass, text, proof} = Pass.closed()

    join = fn params ->
      {:ok, socket} = connect(UserSocket, %{}, connect_info: %{auth_token: pass})
      subscribe_and_join(socket, RoomChannel, "room:" <> text, params)
    end

    {:ok, %{gated: true}, waiting} = join.(%{})
    ref = push(waiting, "ice", %{})
    assert_reply ref, :error, %{reason: "not_inside"}

    {:ok, %{gated: false}, host} = join.(%{"host" => proof})
    ref = push(host, "ice", %{})
    assert_reply ref, :ok, %{servers: [%{urls: ["turn:t.example"], username: name} = server]}
    assert server.credential == Turn.password(name, @secret)
  end
end
