# SPDX-License-Identifier: AGPL-3.0-only

defmodule QuorumControlWeb.JoinLogTest do
  @moduledoc "A join logs nothing that would let a reader repeat it."

  use ExUnit.Case, async: false

  import ExUnit.CaptureLog
  import Phoenix.ChannelTest

  alias QuorumControlWeb.{Pass, RoomChannel, UserSocket}

  @endpoint QuorumControlWeb.Endpoint

  setup do
    level = Logger.level()
    Logger.configure(level: :debug)
    on_exit(fn -> Logger.configure(level: level) end)
  end

  test "the proofs and keys sent with a join are not in the log" do
    {pass, text} = Pass.new()
    {:ok, socket} = connect(UserSocket, %{}, connect_info: %{auth_token: pass})
    proof = Base.encode64(:binary.copy(<<7>>, 64))
    key = String.duplicate("k", 43)

    log =
      capture_log(fn ->
        subscribe_and_join(socket, RoomChannel, "room:" <> text, %{
          "host" => proof,
          "founder" => key,
          "wait" => true
        })
      end)

    refute log =~ proof
    refute log =~ key
  end
end
