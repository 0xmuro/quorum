# SPDX-License-Identifier: AGPL-3.0-only

defmodule QuorumControlWeb.RelayCallTest do
  @moduledoc """
  A relayed call holds up to eight, as the join reply says; a direct one two.
  """
  # Changes the application environment.
  use ExUnit.Case, async: false

  import Phoenix.ChannelTest

  alias QuorumControl.{Limits, Ticket}
  alias QuorumControlWeb.{Pass, RoomChannel, UserSocket}

  @endpoint QuorumControlWeb.Endpoint

  defp topic do
    {pass, text} = Pass.new()
    {pass, "room:" <> text}
  end

  defp enter({pass, topic}) do
    {:ok, socket} = connect(UserSocket, %{}, connect_info: %{auth_token: pass})
    subscribe_and_join(socket, RoomChannel, topic, %{})
  end

  defp with_relay do
    Application.put_env(:quorum_control, Ticket, key_id: 3, secret: :binary.copy(<<7>>, 32))

    Application.put_env(:quorum_control, QuorumControl.Relays, [
      %{id: :binary.copy(<<9>>, 16), door: nil}
    ])

    on_exit(fn ->
      Application.delete_env(:quorum_control, Ticket)
      Application.delete_env(:quorum_control, QuorumControl.Relays)
    end)
  end

  test "without a relay a join says so, and a call is of two" do
    assert Limits.call_members() == 2
    topic = topic()
    assert {:ok, %{relay: false}, _a} = enter(topic)
    assert {:ok, %{relay: false}, _b} = enter(topic)
    assert {:error, %{reason: "room_full"}} = enter(topic)
  end

  test "where a relay carries the calls a join says so, and eight are in a call, not nine" do
    with_relay()
    assert Limits.call_members() == 8
    topic = topic()

    members =
      for n <- 1..8 do
        assert {:ok, %{member: ^n, relay: true}, socket} = enter(topic)
        socket
      end

    assert length(members) == 8
    assert {:error, %{reason: "room_full"}} = enter(topic)
  end
end
