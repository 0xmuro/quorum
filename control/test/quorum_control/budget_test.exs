# SPDX-License-Identifier: AGPL-3.0-only
defmodule QuorumControl.BudgetTest do
  # These tests set the node-wide budget ceiling, so not async.
  use ExUnit.Case, async: false

  alias QuorumControl.{Budget, Room, RoomId, Rooms, Signer}

  @mib 1_048_576
  @gib 1_073_741_824

  setup do
    previous = Application.get_env(:quorum_control, :memory_budget)

    on_exit(fn ->
      if previous == nil,
        do: Application.delete_env(:quorum_control, :memory_budget),
        else: Application.put_env(:quorum_control, :memory_budget, previous)
    end)

    %{baseline: Budget.used()}
  end

  defp budget_of(bytes), do: Application.put_env(:quorum_control, :memory_budget, bytes)

  defp new_room(opts \\ []) do
    text = RoomId.generate() |> RoomId.to_text()
    {:ok, id} = Rooms.ensure(text, opts)
    {:ok, 0} = Signer.claim(id)
    pid = QuorumControl.Room.whereis(id)
    {id, pid}
  end

  defp watch_releases do
    handler = "budget-test-#{System.unique_integer([:positive])}"
    test_pid = self()

    :telemetry.attach(
      handler,
      [:quorum_control, :budget, :released],
      fn _event, %{bytes: bytes}, %{pid: pid}, _config ->
        send(test_pid, {:released, pid, bytes})
      end,
      nil
    )

    on_exit(fn -> :telemetry.detach(handler) end)
  end

  describe "the size by default" do
    test "is a quarter of the memory, kept between 64 MiB and 16 GiB" do
      assert Budget.limit_for(16 * @gib) == 4 * @gib
      assert Budget.limit_for(4 * @gib) == @gib
      assert Budget.limit_for(100 * @mib) == 64 * @mib
      assert Budget.limit_for(1024 * @gib) == 16 * @gib
    end

    test "is read from a cgroup limit, ignoring \"no limit\"" do
      assert Budget.parse_cgroup("536870912\n") == 536_870_912
      assert Budget.parse_cgroup("max\n") == :none
      assert Budget.parse_cgroup("9223372036854771712\n") == :none
      assert Budget.parse_cgroup("0") == :none
      assert Budget.parse_cgroup("not a number") == :none
    end

    test "is read from /proc/meminfo" do
      text = "MemTotal:       16384000 kB\nMemFree:         1000 kB\n"
      assert Budget.parse_meminfo(text) == 16_384_000 * 1024
      assert Budget.parse_meminfo("MemFree: 12 kB\n") == :none
      assert Budget.parse_meminfo("") == :none
    end

    test "the node has one, and it is positive" do
      assert Budget.limit() >= 64 * @mib
      assert Budget.detect_total() > 0
    end
  end

  describe "the counter" do
    test "counts what is reserved and gives it back", %{baseline: baseline} do
      budget_of(baseline + 1_000)
      assert :ok = Budget.reserve(600)
      assert Budget.used() == baseline + 600
      Budget.release(600)
      assert Budget.used() == baseline
    end

    test "refuses what does not fit and counts nothing for it", %{baseline: baseline} do
      budget_of(baseline + 1_000)
      assert :ok = Budget.reserve(900)
      assert {:error, :node_busy} = Budget.reserve(200)
      assert Budget.used() == baseline + 900
      Budget.release(900)
    end

    test "charges what must not be refused, even over the ceiling", %{baseline: baseline} do
      budget_of(baseline + 10)
      Budget.charge(500)
      assert Budget.used() == baseline + 500
      assert Budget.over_budget?()
      Budget.release(500)
      refute Budget.over_budget?()
    end
  end

  describe "rooms" do
    test "a waiting Welcome counts, and taking it gives the bytes back", %{baseline: baseline} do
      {id, _pid} = new_room()
      welcome = RoomId.generate()
      assert :ok = Signer.welcome(id, welcome, :binary.copy("w", 4_000))
      assert Budget.used() == baseline + 4_000
      assert {:ok, _} = Room.take_welcome(id, welcome)
      assert Budget.used() == baseline
    end

    test "a Welcome is refused with :node_busy when the node is full, and accepted when it is not",
         %{baseline: baseline} do
      {id, _pid} = new_room()
      budget_of(baseline + 1_000)

      assert {:error, :node_busy} =
               Signer.welcome(id, RoomId.generate(), :binary.copy("w", 5_000))

      assert Budget.used() == baseline

      budget_of(baseline + 10_000)
      assert :ok = Signer.welcome(id, RoomId.generate(), :binary.copy("w", 5_000))
    end

    test "a room that dies gives back everything it held", %{baseline: baseline} do
      watch_releases()
      {id, pid} = new_room()
      assert :ok = Signer.welcome(id, RoomId.generate(), :binary.copy("w", 3_000))
      assert {:ok, 1} = Signer.commit(id, 0, :binary.copy("c", 2_000))
      assert Budget.used() == baseline + 5_000

      Process.exit(pid, :kill)
      assert_receive {:released, ^pid, 5_000}, 5_000
      assert Budget.used() == baseline
    end

    test "commits are never refused: over the ceiling the room keeps only the newest", %{
      baseline: baseline
    } do
      {id, _pid} = new_room()
      budget_of(baseline + 100)

      for epoch <- 0..2, do: assert({:ok, _} = Signer.commit(id, epoch, :binary.copy("c", 60)))

      assert {:error, :too_old} = Room.commits_since(id, 0)
      assert {:ok, [{3, newest}]} = Room.commits_since(id, 2)
      assert byte_size(newest) == 60
      assert Budget.used() == baseline + 60
    end

    test "a new room is refused when 90 % of the budget is used, an existing one is still found", %{
      baseline: baseline
    } do
      {_id, _pid} = new_room()
      existing = RoomId.generate() |> RoomId.to_text()
      assert {:ok, _} = Rooms.ensure(existing)

      budget_of(baseline + 1_000)
      Budget.charge(950)
      on_exit(fn -> Budget.release(950) end)

      assert {:error, :node_busy} = Rooms.ensure(RoomId.generate() |> RoomId.to_text())
      assert {:ok, _} = Rooms.ensure(existing)
    end
  end
end
