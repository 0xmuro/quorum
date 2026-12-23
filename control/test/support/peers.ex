# SPDX-License-Identifier: AGPL-3.0-only
defmodule QuorumControl.Peers do
  @moduledoc """
  Real cluster nodes for tests: this node distributed, plus `:peer` nodes running the application
  with the same configuration.

  A room member on any node is a process (`member/3`) that enters, runs what it is told (`act/3`,
  as the member, since the room identifies members by process) and forwards room messages as
  `{:heard, member_pid, message}`.
  """

  @apps [:logger, :phoenix, :quorum_control]

  @doc "Distributes this node once, starting `epmd` if needed."
  @spec distributed!() :: :ok
  def distributed! do
    unless Node.alive?() do
      {_, 0} = System.cmd("epmd", ["-daemon"])
      name = :"quorum_test_#{System.unique_integer([:positive])}@127.0.0.1"
      {:ok, _} = Node.start(name, :longnames)
      Node.set_cookie(:quorum_test_cookie)
      # The application started before distribution, so it is told to connect now.
      send(QuorumControl.Cluster, :connect)
      _ = :sys.get_state(QuorumControl.Cluster)
    end

    :ok
  end

  @doc "Starts a linked peer node running the application; returns `{peer, node}`."
  @spec start() :: {pid(), node()}
  def start do
    name = :"quorum_peer_#{System.unique_integer([:positive])}"

    # Controlled over stdin, so that cutting the distribution link does not halt the peer.
    {:ok, peer, node} =
      :peer.start_link(%{
        name: name,
        host: ~c"127.0.0.1",
        longnames: true,
        connection: :standard_io,
        args: [~c"-setcookie", ~c"#{Node.get_cookie()}", ~c"-connect_all", ~c"true"]
      })

    true = Node.connect(node)

    :ok = :erpc.call(node, :code, :add_paths, [:code.get_path()])
    env = for app <- @apps, do: {app, Application.get_all_env(app)}
    :ok = :erpc.call(node, Application, :put_all_env, [env])
    {:ok, _} = :erpc.call(node, Application, :ensure_all_started, [:quorum_control])
    :global.sync()
    {peer, node}
  end

  @doc "Kills a peer at once, like a power loss."
  @spec crash(node()) :: :ok
  def crash(node) do
    true = Node.monitor(node, true)
    :erpc.cast(node, :erlang, :halt, [137])

    receive do
      {:nodedown, ^node} -> :ok
    after
      10_000 -> raise "#{node} did not go"
    end
  end

  @doc "Stops a peer in order."
  @spec stop(pid(), node()) :: :ok
  def stop(peer, node) do
    Node.monitor(node, true)
    :peer.stop(peer)

    receive do
      {:nodedown, ^node} -> :ok
    after
      10_000 -> raise "#{node} did not stop"
    end
  end

  @doc """
  A member of `room_id` on `node` that enters with `asks` (see `QuorumControl.Room.enter/2`);
  returns `{pid, number}`. Room messages reach the caller as `{:heard, pid, message}`.
  """
  @spec member(node(), binary(), keyword()) :: {pid(), pos_integer()}
  def member(node, room_id, asks \\ []) do
    test = self()
    pid = Node.spawn(node, __MODULE__, :run_member, [room_id, asks, test])

    receive do
      {:entered, ^pid, {:ok, member, _others, _room}} -> {pid, member}
      {:entered, ^pid, other} -> raise "a member was not let in: #{inspect(other)}"
    after
      5_000 -> raise "a member did not enter"
    end
  end

  @doc "Runs `module.function(args)` in member `pid`."
  @spec act(pid(), module(), atom(), list()) :: term()
  def act(pid, module, function, args) do
    ref = make_ref()
    send(pid, {:act, self(), ref, {module, function, args}})

    receive do
      {^ref, result} -> result
    after
      10_000 -> raise "a member did not act"
    end
  end

  @doc "A clock 1000 s behind, like another node's may be."
  @spec behind() :: integer()
  def behind, do: System.monotonic_time(:millisecond) - 1_000_000

  @doc false
  def run_member(room_id, asks, test) do
    send(test, {:entered, self(), QuorumControl.Room.enter(room_id, asks)})
    loop(test)
  end

  defp loop(test) do
    receive do
      {:act, from, ref, {module, function, args}} ->
        send(from, {ref, apply(module, function, args)})

      message ->
        send(test, {:heard, self(), message})
    end

    loop(test)
  end
end
