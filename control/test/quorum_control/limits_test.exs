# SPDX-License-Identifier: AGPL-3.0-only
defmodule QuorumControl.LimitsTest do
  # Reads the application environment other tests change.
  use ExUnit.Case, async: false

  alias QuorumControl.Limits

  @spec_file Path.expand("../../../spec/limits.txt", __DIR__)

  defp spec do
    @spec_file
    |> File.read!()
    |> String.split("\n")
    |> Enum.reject(&(&1 == "" or String.starts_with?(&1, "#")))
    |> Map.new(fn line ->
      [name, value] = String.split(line, " ", parts: 2)
      {String.to_existing_atom(name), String.to_integer(value)}
    end)
  end

  test "the shared sizes agree with spec/limits.txt" do
    spec = spec()
    # A truncated file must fail.
    assert map_size(spec) >= 8
    assert Limits.max_commit_bytes() == spec.max_commit_bytes
    assert Limits.max_welcome_bytes() == spec.max_welcome_bytes
    assert Limits.max_frame_bytes() == spec.max_frame_bytes
    assert Limits.max_sdp_bytes() == spec.max_sdp_bytes
    assert Limits.max_candidate_bytes() == spec.max_candidate_bytes
    assert Limits.max_mid_bytes() == spec.max_mid_bytes
    assert Limits.max_join_request_bytes() == spec.max_join_request_bytes
    assert Limits.max_signal_bytes() == spec.max_signal_bytes
    assert Limits.max_batch_members() == spec.max_batch_members
    assert Limits.socket_heartbeat_ms() == spec.socket_heartbeat_ms
    assert Limits.socket_timeout_ms() == spec.socket_timeout_ms
  end

  test "the socket gives up on a client that missed two of its words" do
    [{_path, _module, opts}] = QuorumControlWeb.Endpoint.__sockets__()
    assert opts[:websocket][:timeout] == Limits.socket_timeout_ms()
    assert Limits.socket_timeout_ms() >= 2 * Limits.socket_heartbeat_ms()
  end

  test "the limits fit together" do
    assert Limits.consistent?()
  end

  test "the socket accepts exactly the frame size of the spec" do
    [{_path, _module, opts}] = QuorumControlWeb.Endpoint.__sockets__()
    assert opts[:websocket][:max_frame_size] == Limits.max_frame_bytes()
  end

  test "a node can override a limit, and only that one" do
    previous = Application.get_env(:quorum_control, :limits)
    on_exit(fn -> Application.put_env(:quorum_control, :limits, previous || []) end)

    Application.put_env(:quorum_control, :limits, max_commit_bytes: 1_000)
    assert Limits.max_commit_bytes() == 1_000
    assert Limits.max_welcome_bytes() == Keyword.fetch!(Limits.defaults(), :max_welcome_bytes)
  end

  test "an inconsistent override is noticed" do
    previous = Application.get_env(:quorum_control, :limits)
    on_exit(fn -> Application.put_env(:quorum_control, :limits, previous || []) end)

    Application.put_env(:quorum_control, :limits, max_frame_bytes: 1_000)
    refute Limits.consistent?()
  end

  test "every default is a positive integer" do
    for {name, value} <- Limits.defaults() do
      assert is_integer(value) and value > 0, "#{name} = #{inspect(value)}"
    end
  end

  test "a call is of two, and of up to eight where a relay carries it" do
    assert Limits.max_call_members() == 2
    assert Limits.max_relay_call_members() == 8
    assert Limits.call_members() == 2
  end
end
