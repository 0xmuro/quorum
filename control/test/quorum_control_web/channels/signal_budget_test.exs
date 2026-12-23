# SPDX-License-Identifier: AGPL-3.0-only

defmodule QuorumControlWeb.SignalBudgetTest do
  # Changes node-wide limits and log level.
  use ExUnit.Case, async: false

  import ExUnit.CaptureLog
  import Phoenix.ChannelTest

  alias QuorumControl.{Limits, RoomId, Signer}
  alias QuorumControlWeb.{Pass, RoomChannel, UserSocket}

  @endpoint QuorumControlWeb.Endpoint

  # A new room: pass and topic.
  defp topic do
    {pass, text} = Pass.new()
    {pass, "room:" <> text}
  end

  defp enter({pass, topic}) do
    {:ok, socket} = connect(UserSocket, %{}, connect_info: %{auth_token: pass})
    subscribe_and_join(socket, RoomChannel, topic)
  end

  defp limits(values) do
    previous = Application.get_env(:quorum_control, :limits, [])
    on_exit(fn -> Application.put_env(:quorum_control, :limits, previous) end)
    Application.put_env(:quorum_control, :limits, values)
  end

  test "a member may send only so many signals in a window, refused ones counted" do
    limits(signals_per_window: 3, signal_window_ms: 60_000)
    topic = topic()
    {:ok, _, a} = enter(topic)
    {:ok, %{member: to}, _b} = enter(topic)
    message = %{"to" => to, "data" => "AQE="}

    for payload <- [message, %{}, message] do
      ref = push(a, "signal", payload)
      assert_reply ref, _, _
    end

    ref = push(a, "signal", message)
    assert_reply ref, :error, %{reason: "rate_limited"}
  end

  test "the window passes" do
    limits(signals_per_window: 1, signal_window_ms: 1)
    topic = topic()
    {:ok, _, a} = enter(topic)
    {:ok, %{member: to}, b} = enter(topic)
    message = %{"to" => to, "data" => "AQE="}

    ref = push(a, "signal", message)
    assert_reply ref, :ok
    # Takes over a millisecond without sleeping.
    _ = :sys.get_state(b.channel_pid)
    wait_until(System.monotonic_time(:millisecond) + 2)
    ref = push(a, "signal", message)
    assert_reply ref, :ok
  end

  defp wait_until(deadline) do
    if System.monotonic_time(:millisecond) < deadline, do: wait_until(deadline)
  end

  test "neither a pass nor anything of a payload reaches the log, even at debug level" do
    previous = Logger.level()
    on_exit(fn -> Logger.configure(level: previous) end)
    Logger.configure(level: :debug)

    marker = "marked-payload-3f9c"
    {pass, _} = topic = topic()

    log =
      capture_log([level: :debug], fn ->
        {:ok, _, a} = enter(topic)
        {:ok, %{member: to}, _b} = enter(topic)

        ref = push(a, "signal", %{"to" => to, "data" => Base.encode64(marker)})

        assert_reply ref, :ok
        assert_push "signal", _

        {_, "room:" <> text} = topic
        {:ok, id} = RoomId.parse(text)
        ref = push(a, "claim", Signer.claim_fields(id))
        assert_reply ref, :ok, _
        ref = push(a, "commit", Signer.commit_fields(id, 0, marker))
        assert_reply ref, :ok, _
        require Logger
        Logger.debug("the log is being captured")
      end)

    assert log =~ "the log is being captured"
    refute log =~ marker
    refute log =~ Base.encode64(marker)
    refute log =~ pass
  end

  test "claims and commits count against the same rate as signals" do
    {_, "room:" <> text} = made = topic()
    {:ok, id} = RoomId.parse(text)
    {:ok, _, a} = enter(made)
    claim = Signer.claim_fields(id)

    for _ <- 1..Limits.signals_per_window() do
      ref = push(a, "claim", claim)
      assert_reply ref, :ok, _
    end

    ref = push(a, "commit", Signer.commit_fields(id, 0, "commit"))
    assert_reply ref, :error, %{reason: "rate_limited"}
  end
end
