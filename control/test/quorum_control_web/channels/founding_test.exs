# SPDX-License-Identifier: AGPL-3.0-only

defmodule QuorumControlWeb.FoundingTest do
  @moduledoc "Who may start a room."

  # Changes the application setting.
  use ExUnit.Case, async: false

  import Phoenix.ChannelTest

  alias QuorumControl.{Founders, Room, RoomId}
  alias QuorumControlWeb.{Pass, RoomChannel, UserSocket}

  @endpoint QuorumControlWeb.Endpoint

  @key String.duplicate("k", 43)
  @other String.duplicate("o", 43)

  setup do
    before = Application.get_env(:quorum_control, :founding)
    path = Path.join(System.tmp_dir!(), "founders-#{System.unique_integer([:positive])}")

    on_exit(fn ->
      Application.put_env(:quorum_control, :founding, before)
      File.rm(path)
    end)

    Application.put_env(:quorum_control, :founding, {:file, path})
    keep(path, [{"anna", @key}])
    %{path: path}
  end

  defp keep(path, keys) do
    lines =
      for {name, key} <- keys,
          do: [name, " ", Base.encode16(:crypto.hash(:sha256, key), case: :lower), "\n"]

    File.write!(path, lines)
  end

  defp room, do: Pass.new()

  defp join_room({pass, text}, params) do
    {:ok, socket} = connect(UserSocket, %{}, connect_info: %{auth_token: pass})
    subscribe_and_join(socket, RoomChannel, "room:" <> text, params)
  end

  defp runs?({_pass, text}) do
    {:ok, id} = RoomId.parse(text)
    Room.whereis(id) != nil
  end

  test "nobody without a key starts a room, and none is left behind" do
    for params <- [
          %{},
          %{"founder" => @other},
          %{"founder" => ""},
          %{"founder" => String.duplicate("k", 44)},
          %{"founder" => [@key]},
          %{"founder" => 1},
          %{"wait" => true}
        ] do
      made = room()
      assert {:error, %{reason: "not_founded"}} = join_room(made, params)
      refute runs?(made)
    end
  end

  test "the holder of a key starts a room, and the link alone enters it" do
    made = room()
    assert {:ok, _, _} = join_room(made, %{"founder" => @key})
    assert {:ok, %{others: [_]}, _} = join_room(made, %{})

    # A meaningless key is no hindrance in a running room.
    second = room()
    assert {:ok, _, _} = join_room(second, %{"founder" => @key})
    assert {:ok, _, _} = join_room(second, %{"founder" => @other})
  end

  test "a room that stopped is not started again by its link" do
    made = room()
    {:ok, _, first} = join_room(made, %{"founder" => @key})
    {:ok, id} = RoomId.parse(elem(made, 1))
    pid = Room.whereis(id)
    Process.unlink(first.channel_pid)
    gone = Process.monitor(pid)
    Process.exit(pid, :kill)
    assert_receive {:DOWN, ^gone, :process, ^pid, :killed}
    await(fn -> not runs?(made) end)
    assert {:error, %{reason: "not_founded"}} = join_room(made, %{})
  end

  test "a key taken back opens nothing, without a restart", %{path: path} do
    keep(path, [{"boris", @other}])
    assert {:error, %{reason: "not_founded"}} = join_room(room(), %{"founder" => @key})
    assert {:ok, _, _} = join_room(room(), %{"founder" => @other})
  end

  test "nobody without the file, with a broken one or with no setting", %{path: path} do
    File.write!(path, "anna\n" <> @key <> "\nanna " <> @key <> " x\n")
    refute Founders.permits?(@key)
    File.rm!(path)
    refute Founders.permits?(@key)

    for setting <- [nil, :closed, {:file, nil}, "open", true] do
      Application.put_env(:quorum_control, :founding, setting)
      refute Founders.permits?(@key), inspect(setting)
    end

    Application.put_env(:quorum_control, :founding, :open)
    assert Founders.permits?(nil)
  end

  defp await(condition, tries \\ 200) do
    cond do
      condition.() -> :ok
      tries == 0 -> flunk("not reached")
      true -> Process.sleep(5) && await(condition, tries - 1)
    end
  end
end
