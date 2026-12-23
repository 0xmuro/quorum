# SPDX-License-Identifier: AGPL-3.0-only

defmodule QuorumControlWeb.UserSocketTest do
  use ExUnit.Case, async: true

  import Phoenix.ChannelTest

  alias QuorumControlWeb.{Pass, RoomChannel, UserSocket}

  @endpoint QuorumControlWeb.Endpoint

  defp open(info), do: connect(UserSocket, %{}, connect_info: info)

  test "the socket does not open without a pass" do
    assert :error = connect(UserSocket, %{})
    assert :error = open(%{})
    assert :error = open(%{auth_token: nil})
    assert :error = open(%{auth_token: ""})
    assert :error = open(%{auth_token: "not a pass"})
    # A pass in the URL does not count.
    {pass, _} = Pass.new()
    assert :error = connect(UserSocket, %{"token" => pass, "auth_token" => pass})
  end

  test "a pass opens the socket for its own room and no other" do
    {pass, room} = Pass.new()
    {_, another} = Pass.new()
    assert {:ok, socket} = open(%{auth_token: pass})

    assert {:error, %{reason: "not_admitted"}} =
             subscribe_and_join(socket, RoomChannel, "room:" <> another)

    assert {:ok, %{member: 1}, _} = subscribe_and_join(socket, RoomChannel, "room:" <> room)
  end

  test "a refused room is not started" do
    {pass, _} = Pass.new()
    {_, another} = Pass.new()
    {:ok, socket} = open(%{auth_token: pass})
    subscribe_and_join(socket, RoomChannel, "room:" <> another)
    {:ok, id} = QuorumControl.RoomId.parse(another)
    assert QuorumControl.Room.whereis(id) == nil
  end

  test "the endpoint takes the pass from the protocol header" do
    [{_path, _module, opts}] = QuorumControlWeb.Endpoint.__sockets__()
    assert opts[:auth_token] == true
  end
end
