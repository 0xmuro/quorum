# SPDX-License-Identifier: AGPL-3.0-only
defmodule QuorumControl.Room do
  @moduledoc """
  One process per room.

  It is the delivery service of the room's MLS group (RFC 9420, section 14) and puts the
  group's commits in a total order. Of two commits from the same epoch the first is accepted; the
  sender of the second gets `{:stale_epoch, current}` and must rebase. The server never reads a
  commit or a Welcome: both are end-to-end encrypted.

  ## Who moves the room

  Only a member of the current epoch (`QuorumControl.Delivery`). A new room holds no key and takes
  the first claim, which also states the epoch, so a group can continue after its room was lost
  with the node. Whoever holds the link and comes first can take such a room.

  A room is freed when every member that has shown its key has gone. A member shows the key of
  an epoch with a claim or a commit signed by it. A commit leaves only its author shown; the
  others show the new key with a claim. A process that is inside but has not been let into the
  group shows nothing. Once no key holder is left, the room forgets the key, epoch and commits,
  and the next claim takes it. Otherwise a browser that reloaded alone would be locked out of its
  own room.

  ## Waiting and admission

  A member entering with `wait: true` is hidden until released: it learns of no one and no one
  learns of it. It waits in order, and `queue/1` asks again. On release it gets `{:room_released,
  others}`, the group members (those that have shown a key) get `{:room_admit, numbers}`, and
  those still waiting get `{:room_position, n}`. The group decides which member commits.

  After `gate/3`, signed with the delivery key of the epoch, every entrant is held back. It is
  hidden, takes no seat of the call, and members get `{:room_knock, number}`. A newcomer that a
  member admits shows the key of the epoch and is then seen. When all key holders have gone the
  room is open again.

  A closed room (`enter/2` with `closed: true`) holds everyone back from the start except its
  organizer (`host: true`, proved by the caller). Only the organizer takes a room with no key, and
  it then gets `{:room_knock, number}` for each waiting member. When the organizer leaves, the
  room forgets the keys, sends `:room_held` to the rest and holds them. A second connection of the
  organizer replaces the first, which gets `:room_replaced`.

  A waiting member can signal group members only.

  In a crowd (`Limits.crowd_members/0` members) one batch is released per window. A smaller room
  releases at once, unless those released last have not shown the key yet; then it releases when
  they have, or left, or the window ends. No one is released while no one has shown the keys. The
  queue only paces cooperating members, since the server cannot read what a commit does.

  ## Welcomes and the call

  The room keeps Welcome messages until their recipients fetch them, each for a set number of
  reads (one by default) and a limited time. It numbers the members of the call, announces who
  comes and goes, and relays connection signals between them. It monitors every member and does
  not go idle while someone is inside.

  ## Cluster

  A room is one process in the whole cluster, registered in `:global` on the node of its first
  member. A standby process on another node holds a copy of the state. Every change is copied
  to it before the room replies or notifies anyone, so the standby knows all that a member was
  told. If the room's node is lost or stopped, the standby takes over the name: members on other
  nodes keep their numbers, the epoch and its key, and those on the lost node are removed. A
  crashed room is not taken over, since the same input would crash the copy.

  Notifications are sent after a step completes. Several joins or leaves go to a member as one
  message (`{:room_peers_joined, members}`, `{:room_peers_left, members}`).

  ## Limits

  `QuorumControl.Limits` bounds the size of commits and Welcomes, the history by entries and
  bytes, waiting Welcomes by count and bytes, and the idle time. `QuorumControl.Budget` bounds the
  memory of all rooms: on a full node a Welcome is refused with `:node_busy`, while a commit is
  accepted and the room drops its history down to the newest commit.
  """

  use GenServer, restart: :temporary

  alias QuorumControl.{Budget, Delivery, Limits, Relays, Replica, RoomId}

  @idle_timeout :timer.minutes(15)
  # Messages held until the step is done and copied to the standby.
  @outbox :quorum_room_outbox
  # State fields copied to the standby: all but those local to this node.
  @replicated [
    :room_id,
    :limits,
    :pacing,
    :unseen,
    :coming,
    :gated,
    :knockers,
    :organizer,
    :presenter,
    :queue,
    :insiders,
    :released,
    :released_at,
    :members,
    :last_member,
    :epoch,
    :delivery_key,
    :holders,
    :log,
    :log_count,
    :log_bytes,
    :welcomes,
    :welcome_bytes,
    :last_commit,
    :relay
  ]
  # Calls that are safe to repeat to the room that took over.
  @repeatable [
    :claim,
    :commit,
    :put_welcome,
    :gate,
    :put_out,
    :relay_ticket,
    :present,
    :queue,
    :since
  ]

  @type epoch :: non_neg_integer()
  @type claim_error :: :bad_signature | :no_room | :not_host | {:claimed, epoch()}
  @type commit_error ::
          :payload_too_large | :no_room | :unclaimed | :bad_signature | {:stale_epoch, epoch()}
  @type welcome_error ::
          :too_large
          | :too_many
          | :budget
          | :exists
          | :no_room
          | :node_busy
          | :unclaimed
          | :bad_signature
          | :bad_readers
  @type member :: pos_integer()
  # Maximum number of members held back by a gated room.
  @max_knockers 4
  @type enter_error :: :room_full | :already_inside | :no_room
  @type relay_error :: :not_inside | :unknown_member | :no_room

  defstruct [
    :room_id,
    :clock,
    # Limits on history, Welcomes and members.
    :limits,
    # Admission pacing: batch size, window and crowd size.
    :pacing,
    # Members waiting to be released, hidden from the others.
    unseen: MapSet.new(),
    # Released members that have not shown the keys yet.
    coming: MapSet.new(),
    # Whether newcomers are held back, and who waits so.
    gated: false,
    knockers: MapSet.new(),
    # `nil` in an open room; in a closed one the organizer's number, or `:away`.
    organizer: nil,
    # Number of the presenting member, or nil.
    presenter: nil,
    # Numbers of the members waiting for admission, in order.
    queue: [],
    # Members that have shown the key of some epoch.
    insiders: MapSet.new(),
    # Released and not yet shown the keys; asking again puts them first.
    released: MapSet.new(),
    released_at: nil,
    release_ref: nil,
    # member number => {pid, monitor reference}
    members: %{},
    last_member: 0,
    epoch: 0,
    # The public delivery key of the current epoch; nil until the room is claimed.
    delivery_key: nil,
    # Members that have signed with the key of the current epoch.
    holders: MapSet.new(),
    log: [],
    log_count: 0,
    log_bytes: 0,
    welcomes: %{},
    welcome_bytes: 0,
    sweep_ref: nil,
    # Bytes counted against the node's budget.
    accounted: 0,
    # pid => member number.
    pids: %{},
    # Last accepted commit, `{from_epoch, digest, pid}`, so that a repeat after a takeover is
    # accepted.
    last_commit: nil,
    # The relay that carries the calls of this room, or nil.
    relay: nil,
    # `role` is `:primary` or `:standby`, `partner` the other of the pair, `ref` its monitor,
    # `offset` the standby's clock minus the room's.
    pair: %{role: :primary, partner: nil, ref: nil, offset: 0}
  ]

  @doc "Largest accepted commit, in bytes."
  @spec max_commit_bytes() :: pos_integer()
  def max_commit_bytes, do: Limits.max_commit_bytes()

  @doc """
  Starts the room process for a 16-byte room id.

  Options override the node's limits, for tests: `:idle_timeout`, `:log_max_entries`,
  `:log_max_bytes`, `:welcome_ttl` (ms), `:welcome_max_count`, `:welcome_max_bytes`,
  `:max_members`, `:max_batch`, `:admit_window` (ms), `:crowd_from` and `:clock` (returns
  milliseconds).
  """
  @spec start_link({RoomId.t(), keyword()}) :: GenServer.on_start()
  def start_link({room_id, opts}) do
    # A standby registers as the standby and takes the room's name only on takeover.
    if Keyword.has_key?(opts, :standby_of),
      do: GenServer.start_link(__MODULE__, {room_id, opts}),
      else: GenServer.start_link(__MODULE__, {room_id, opts}, name: via(room_id))
  end

  @doc false
  def child_spec({room_id, opts}) do
    %{
      id: {__MODULE__, room_id},
      start: {__MODULE__, :start_link, [{room_id, opts}]},
      restart: :temporary
    }
  end

  @doc "The name of a room, the same on every node of the cluster."
  @spec via(RoomId.t()) :: {:global, {module(), RoomId.t()}}
  def via(room_id), do: {:global, {__MODULE__, room_id}}

  @doc "The process of a room, on whichever node it runs, or nil."
  @spec whereis(RoomId.t()) :: pid() | nil
  def whereis(room_id) do
    case :global.whereis_name({__MODULE__, room_id}) do
      :undefined -> nil
      pid -> pid
    end
  end

  @doc "The standby of a room, on whichever node it runs, or nil."
  @spec standby(RoomId.t()) :: pid() | nil
  def standby(room_id) do
    case :global.whereis_name(standby_name(room_id)) do
      :undefined -> nil
      pid -> pid
    end
  end

  @doc """
  Makes the standby take over if the room is gone. `Rooms.ensure/2` calls this so that no second,
  empty room is started.
  """
  @spec promote(pid()) :: :ok | {:error, :no_room}
  def promote(standby) do
    GenServer.call(standby, :promote, Limits.failover_wait_ms())
  catch
    :exit, _ -> {:error, :no_room}
  end

  @doc """
  Returns the room that took over from `gone`, waiting up to `Limits.failover_wait_ms/0`, or nil.
  """
  @spec successor(RoomId.t(), pid()) :: pid() | nil
  def successor(room_id, gone) do
    until = System.monotonic_time(:millisecond) + Limits.failover_wait_ms()
    await_successor(room_id, gone, until)
  end

  defp await_successor(room_id, gone, until) do
    case whereis(room_id) do
      pid when is_pid(pid) and pid != gone ->
        pid

      _ ->
        if System.monotonic_time(:millisecond) < until do
          Process.sleep(10)
          await_successor(room_id, gone, until)
        end
    end
  end

  @doc "Returns the member number of the calling process, or nil."
  @spec whoami(pid()) :: member() | nil
  def whoami(room) do
    GenServer.call(room, :whoami)
  catch
    :exit, _ -> nil
  end

  defp standby_name(room_id), do: {__MODULE__, :standby, room_id}

  @doc """
  Claims a room that no one holds, starting at `epoch`. Repeating the claim changes nothing.
  """
  @spec claim(RoomId.t(), epoch(), binary(), binary()) :: {:ok, epoch()} | {:error, claim_error()}
  def claim(room_id, epoch, key, signature) when is_integer(epoch) and epoch >= 0,
    do: call(room_id, {:claim, epoch, key, signature})

  @doc """
  Submits a commit made from `from_epoch`, signed with that epoch's delivery key over the commit
  and `next_key`. Returns the new epoch.
  """
  @spec submit_commit(RoomId.t(), epoch(), binary(), binary(), binary()) ::
          {:ok, epoch()} | {:error, commit_error()}
  def submit_commit(room_id, from_epoch, payload, next_key, signature)
      when is_integer(from_epoch) and from_epoch >= 0 and is_binary(payload) do
    if byte_size(payload) > Limits.max_commit_bytes() do
      {:error, :payload_too_large}
    else
      digest = Delivery.digest(payload)
      call(room_id, {:commit, from_epoch, payload, digest, next_key, signature})
    end
  end

  @doc """
  Returns the commits from `epoch` to the current one, oldest first, or `{:error, :too_old}` when
  the history no longer reaches back and the member must be added again.
  """
  @spec commits_since(RoomId.t(), epoch()) ::
          {:ok, [{epoch(), binary()}]} | {:error, :too_old | :future | :no_room}
  def commits_since(room_id, epoch) when is_integer(epoch) and epoch >= 0 do
    call(room_id, {:since, epoch})
  end

  @doc """
  Stores a Welcome under a 16-byte `welcome_id`, signed with the delivery key of the current
  epoch, for `readers` recipients, at most a batch.

  Refused when it is too large, the id is taken, the room holds too many Welcomes or bytes, or the
  node is out of memory budget (`:node_busy`).
  """
  @spec put_welcome(RoomId.t(), <<_::128>>, binary(), binary(), pos_integer()) ::
          :ok | {:error, welcome_error()}
  def put_welcome(room_id, <<_::128>> = welcome_id, blob, signature, readers \\ 1)
      when is_binary(blob) do
    cond do
      byte_size(blob) > Limits.max_welcome_bytes() ->
        {:error, :too_large}

      not (is_integer(readers) and readers in 1..Limits.max_batch_members()) ->
        {:error, :bad_readers}

      true ->
        call(room_id, {:put_welcome, welcome_id, blob, Delivery.digest(blob), signature, readers})
    end
  end

  @doc """
  Returns a Welcome to a recipient, deleting it after its last reader. Unknown or expired ones
  give `{:error, :not_found}`.
  """
  @spec take_welcome(RoomId.t(), <<_::128>>) :: {:ok, binary()} | {:error, :not_found | :no_room}
  def take_welcome(room_id, <<_::128>> = welcome_id), do: call(room_id, {:take_welcome, welcome_id})

  @doc """
  Enters the calling process into the call. Returns its number, the numbers of those present and
  the room's pid. The others get `{:room_peer_joined, number}`, and `{:room_peer_left, number}`
  when the caller exits.

  With `wait: true` the caller waits to be admitted and gets no numbers. `closed: true` marks the
  pass of a closed room, `host: true` a caller proved to be its organizer.
  """
  @spec enter(RoomId.t(), keyword()) ::
          {:ok, member(), [member()], pid()}
          | {:gated, member(), pid()}
          | {:error, enter_error()}
  def enter(room_id, opts \\ []) do
    asks = Map.new([:wait, :closed, :host], &{&1, Keyword.get(opts, &1, false)})
    call(room_id, {:enter, asks})
  end

  @doc """
  Starts or stops presenting a screen or document. One member at a time; in a closed room only the
  organizer. All inside get `{:room_presenter, number}`, or `nil` when it ends, and newcomers are
  told at once.
  """
  @spec present(RoomId.t(), boolean()) :: :ok | {:error, :not_inside | :busy | :not_organizer}
  def present(room_id, on) when is_boolean(on), do: call(room_id, {:present, on})

  @doc """
  Sends `{:room_signal, from, signal}` to member `to`. The sender is the caller.
  """
  @spec relay(RoomId.t(), term(), term()) :: :ok | {:error, relay_error()}
  def relay(room_id, to, signal), do: call(room_id, {:relay, to, signal})

  @doc """
  Removes `member` after the group has removed it by a commit. A member of the current epoch asks,
  signed with its delivery key, which the removed one lacks. The removed process gets
  `:room_put_out`. In a closed room only the organizer may ask. `:ok` if already gone.
  """
  @spec put_out(RoomId.t(), epoch(), pos_integer(), binary()) ::
          :ok
          | {:error,
             :unclaimed | :bad_signature | :not_inside | :not_organizer | :not_another | :no_room}
  def put_out(room_id, epoch, member, signature)
      when is_integer(epoch) and epoch >= 0 and is_integer(member) and member > 0,
      do: call(room_id, {:put_out, epoch, member, signature})

  @doc """
  Holds newcomers back, signed with the delivery key of `epoch`.
  """
  @spec gate(RoomId.t(), epoch(), binary()) ::
          :ok | {:error, :unclaimed | :bad_signature | :no_room}
  def gate(room_id, epoch, signature) when is_integer(epoch) and epoch >= 0,
    do: call(room_id, {:gate, epoch, signature})

  @doc """
  Returns the room's relay if `signature` proves that a member of `epoch` asks for a ticket for
  the certificate `fingerprint`. The relay is chosen at the first request and replaced if
  unreachable for long. `{:error, :not_configured}` without relays.
  """
  @spec relay_ticket(RoomId.t(), epoch(), binary(), binary()) ::
          {:ok, <<_::128>>}
          | {:error, :unclaimed | :bad_signature | :no_room | :not_configured}
  def relay_ticket(room_id, epoch, fingerprint, signature)
      when is_integer(epoch) and epoch >= 0,
      do: call(room_id, {:relay_ticket, epoch, fingerprint, signature})

  @doc """
  Waits for admission. Returns the place in the queue, or 0 if released at once.
  """
  @spec queue(RoomId.t()) :: {:ok, non_neg_integer()} | {:error, :not_inside | :no_room}
  def queue(room_id), do: call(room_id, :queue)

  # Repeats a repeatable call to the room that took over; otherwise answers `:no_room`.
  defp call(room_id, message) do
    case whereis(room_id) do
      nil -> {:error, :no_room}
      room -> call(room_id, room, message, repeatable?(message))
    end
  end

  defp repeatable?(message) when is_tuple(message), do: elem(message, 0) in @repeatable
  defp repeatable?(message), do: message in @repeatable

  defp call(room_id, room, message, again) do
    GenServer.call(room, message)
  catch
    :exit, _ ->
      case again && successor(room_id, room) do
        next when is_pid(next) -> call(room_id, next, {:again, message}, false)
        _ -> {:error, :no_room}
      end
  end

  @impl true
  def init({room_id, opts}) do
    state = %__MODULE__{
      room_id: room_id,
      clock: Keyword.get(opts, :clock, fn -> System.monotonic_time(:millisecond) end),
      limits: %{
        idle_timeout: Keyword.get(opts, :idle_timeout, @idle_timeout),
        log_max_entries: Keyword.get(opts, :log_max_entries, Limits.log_max_entries()),
        log_max_bytes: Keyword.get(opts, :log_max_bytes, Limits.log_max_bytes()),
        welcome_ttl: Keyword.get(opts, :welcome_ttl, Limits.welcome_ttl_ms()),
        welcome_max_count: Keyword.get(opts, :welcome_max_count, Limits.welcome_max_count()),
        welcome_max_bytes:
          Keyword.get(opts, :welcome_max_bytes, Limits.welcome_max_bytes_per_room()),
        max_members: Keyword.get(opts, :max_members, Limits.call_members())
      },
      pacing: %{
        max_batch: Keyword.get(opts, :max_batch, Limits.max_batch_members()),
        window: Keyword.get(opts, :admit_window, Limits.admit_window_ms()),
        crowd_from: Keyword.get(opts, :crowd_from, Limits.crowd_members())
      }
    }

    Budget.watch(self())
    begin(state, Keyword.get(opts, :standby_of))
  end

  # A new room looks for a standby at once.
  defp begin(state, nil) do
    send(self(), :standby_check)
    {:ok, state, idle(state)}
  end

  defp begin(state, room) do
    case :global.register_name(standby_name(state.room_id), self()) do
      :yes -> {:ok, paired(state, :standby, room)}
      :no -> :ignore
    end
  end

  @impl true
  def handle_call(message, from, %{pair: %{role: :standby}} = state),
    do: standby_call(message, from, state)

  def handle_call(message, from, state) do
    Process.put(@outbox, [])
    message |> call_in(from, state) |> settled(state)
  end

  @impl true
  def handle_info(message, %{pair: %{role: :standby}} = state), do: standby_info(message, state)

  def handle_info(message, state) do
    Process.put(@outbox, [])
    message |> info_in(state) |> settled(state)
  end

  # Copies the changes to the standby before anyone hears of the step.
  defp settled({:reply, reply, new, timeout}, old) do
    new = replicate(old, new)
    flush()
    {:reply, reply, new, timeout}
  end

  defp settled({:noreply, new, timeout}, old) do
    new = replicate(old, new)
    flush()
    {:noreply, new, timeout}
  end

  defp settled({:stop, reason, new}, _old) do
    flush()
    {:stop, reason, new}
  end

  defp emit(pid, message), do: Process.put(@outbox, [{pid, message} | Process.get(@outbox, [])])

  # Sends the step's messages in order, merging several joins or leaves.
  defp flush do
    case Process.put(@outbox, []) do
      out when is_list(out) and out != [] ->
        out
        |> Enum.reverse()
        |> Enum.group_by(&elem(&1, 0), &elem(&1, 1))
        |> Enum.each(fn {pid, messages} -> messages |> merge() |> Enum.each(&send(pid, &1)) end)

      _ ->
        :ok
    end
  end

  defp merge(messages) do
    messages
    |> Enum.chunk_by(fn
      {kind, _} when kind in [:room_peers_joined, :room_peers_left] -> kind
      _ -> :other
    end)
    |> Enum.flat_map(fn
      [{kind, _} | _] = news when kind in [:room_peers_joined, :room_peers_left] ->
        [{kind, Enum.flat_map(news, &elem(&1, 1))}]

      others ->
        others
    end)
  end

  defp replicate(old, %{pair: %{partner: partner}} = new) when is_pid(partner) do
    case Replica.diff(old, new, @replicated) do
      [] -> new
      changes -> give(new, changes)
    end
  end

  defp replicate(_old, new), do: new

  # Sends `changes` to the standby. One that does not answer in time is ended and replaced, since it
  # must never take over.
  defp give(state, changes) do
    message = {:replica, changes, state.clock.()}

    case GenServer.call(state.pair.partner, message, Limits.standby_timeout_ms()) do
      :ok -> state
      _ -> state |> drop_standby() |> check_later()
    end
  catch
    :exit, _ -> state |> drop_standby() |> check_later()
  end

  # Records the pair with `partner` monitored, or no partner.
  defp paired(state, role, nil),
    do: %{state | pair: %{role: role, partner: nil, ref: nil, offset: 0}}

  defp paired(state, role, partner),
    do: %{state | pair: %{role: role, partner: partner, ref: Process.monitor(partner), offset: 0}}

  defp drop_standby(state) do
    Process.demonitor(state.pair.ref, [:flush])
    Process.exit(state.pair.partner, :kill)
    paired(state, :primary, nil)
  end

  defp check_later(state) do
    if Node.list() != [], do: Process.send_after(self(), :standby_check, Limits.standby_retry_ms())
    state
  end

  # The standby is on the node with the highest hash with the room, so a node joining later does not
  # move it.
  defp choose_standby(%{pair: %{partner: nil}} = state) do
    case Node.list() do
      [] ->
        state

      nodes ->
        node = Enum.max_by(nodes, &:erlang.phash2({state.room_id, &1}, 4_294_967_296))

        case start_standby(node, state.room_id) do
          {:ok, pid} ->
            state = paired(state, :primary, pid)
            give(state, Replica.whole(state, @replicated))

          _ ->
            check_later(state)
        end
    end
  end

  defp choose_standby(state), do: state

  defp start_standby(node, room_id) do
    spec = {__MODULE__, {room_id, standby_of: self()}}
    DynamicSupervisor.start_child({QuorumControl.StandbySupervisor, node}, spec)
  catch
    :exit, _ -> {:error, :unreachable}
  end

  defp standby_call({:replica, changes, sent_at}, {room, _tag}, %{pair: %{partner: room}} = state) do
    state = Replica.apply(state, changes)
    {:reply, :ok, settle(put_in(state.pair.offset, state.clock.() - sent_at))}
  end

  defp standby_call(:promote, _from, state) do
    Process.put(@outbox, [])

    case take_over(state) do
      {:ok, state} ->
        flush()
        {:reply, :ok, state, idle(state)}

      :lost ->
        {:stop, :normal, {:error, :no_room}, state}
    end
  end

  defp standby_call(_message, _from, state), do: {:reply, {:error, :no_room}, state}

  defp standby_info({:DOWN, ref, :process, room, reason}, %{pair: %{ref: ref}} = state) do
    with true <- taken_over?(reason, room),
         Process.put(@outbox, []),
         {:ok, state} <- take_over(state) do
      flush()
      {:noreply, state, idle(state)}
    else
      _ -> {:stop, :normal, state}
    end
  end

  defp standby_info(_message, state), do: {:noreply, state}

  # Whether the room went with its node rather than by itself. A disconnect is not a lost node: a
  # busy node, or one cut off by `:global`, still runs the room. Its node is asked first, so that
  # two processes never order the group's commits.
  defp taken_over?(:noconnection, room), do: not runs?(room)
  defp taken_over?(reason, _room), do: reason == :shutdown or match?({:shutdown, _}, reason)

  defp runs?(room) do
    :erpc.call(node(room), Process, :alive?, [room], Limits.standby_timeout_ms()) == true
  catch
    _kind, _reason -> false
  end

  # The standby becomes the room: takes the name, converts times to its own clock, monitors members,
  # removes those of lost nodes, starts timers and finds a standby.
  defp take_over(state) do
    case take_name(state, Limits.failover_wait_ms()) do
      :ok ->
        Process.demonitor(state.pair.ref, [:flush])

        state =
          state
          |> rebase()
          |> paired(:primary, nil)
          |> take_out_lost()
          |> watch_members()
          |> rejoin_relay()
          |> ensure_sweep()
          |> release()
          |> choose_standby()

        {:ok, state}

      :error ->
        :lost
    end
  end

  # Under the room's lock, which `Rooms.ensure/2` also takes, the standby swaps names in one step so
  # that no second room starts. Retries while `:global` still holds the old name.
  defp take_name(state, wait) do
    case locked(state.room_id, fn -> rename(state) end, 3) do
      :ok ->
        :ok

      again when again in [:again, :aborted] and wait > 0 ->
        Process.sleep(10)
        take_name(state, wait - 10)

      _ ->
        :error
    end
  end

  defp rename(%{room_id: room_id, pair: %{partner: room}}) do
    case :global.whereis_name({__MODULE__, room_id}) do
      :undefined ->
        :global.unregister_name(standby_name(room_id))
        if :global.register_name({__MODULE__, room_id}, self()) == :yes, do: :ok, else: :lost

      ^room ->
        :again

      _another ->
        :lost
    end
  end

  @doc """
  Runs `fun` under the cluster-wide lock of the room's names, with `tries` attempts (3 is about a
  second, 5 about three). Returns `:aborted` if the lock was not taken.
  """
  @spec locked(RoomId.t(), (-> result), pos_integer()) :: result | :aborted when result: term()
  def locked(room_id, fun, tries),
    do: :global.trans({{__MODULE__, room_id}, self()}, fun, [node() | Node.list()], tries)

  defp rebase(%{pair: %{offset: offset}} = state) do
    welcomes =
      Map.new(state.welcomes, fn {id, {blob, expires, left}} ->
        {id, {blob, expires + offset, left}}
      end)

    released_at = state.released_at && state.released_at + offset
    %{state | welcomes: welcomes, released_at: released_at}
  end

  defp watch_members(state) do
    members =
      Map.new(state.members, fn {member, {pid, _}} -> {member, {pid, Process.monitor(pid)}} end)

    %{state | members: members, pids: Map.new(members, fn {member, {pid, _}} -> {pid, member} end)}
  end

  # Runs before monitoring, since monitoring a process on a silent node blocks for seconds.
  defp take_out_lost(state) do
    alive = MapSet.new([node() | Node.list()])

    state.members
    |> Enum.reject(fn {_member, {pid, _}} -> MapSet.member?(alive, node(pid)) end)
    |> Enum.map(&elem(&1, 0))
    |> Enum.sort()
    |> Enum.reduce(state, &gone(&2, &1))
  end

  defp rejoin_relay(%{relay: nil} = state), do: state

  defp rejoin_relay(state) do
    Relays.join(state.relay)
    state
  end

  # A call repeated after a takeover: what the old room already did is answered as done.
  defp call_in(
         {:again, {:commit, from_epoch, _payload, digest, _next_key, _signature}},
         {pid, _tag},
         %{last_commit: {from_epoch, digest, pid}} = state
       ),
       do: {:reply, {:ok, from_epoch + 1}, state, idle(state)}

  defp call_in(
         {:again, {:put_welcome, id, blob, _digest, _signature, _readers} = asked},
         from,
         state
       ) do
    if match?({:ok, {^blob, _expires, _left}}, Map.fetch(state.welcomes, id)),
      do: {:reply, :ok, state, idle(state)},
      else: call_in(asked, from, state)
  end

  defp call_in({:again, asked}, from, state), do: call_in(asked, from, state)

  defp call_in(:whoami, {pid, _tag}, state), do: {:reply, number_of(state, pid), state, idle(state)}

  # The standby has already taken over.
  defp call_in(:promote, _from, state), do: {:reply, :ok, state, idle(state)}

  defp call_in({:enter, asks}, {pid, _tag}, state) do
    state = if asks.closed, do: close(state), else: state

    cond do
      number_of(state, pid) ->
        {:reply, {:error, :already_inside}, state, idle(state)}

      asks.host ->
        state = unseat(state)
        member = state.last_member + 1
        {others, state} = admit_to_room(state, member, pid, false)
        state = %{state | organizer: member}
        {:reply, {:ok, member, others, self()}, state, idle(state)}

      state.gated and MapSet.size(state.knockers) < @max_knockers ->
        member = state.last_member + 1
        state = let_knock(state, member, pid)
        {:reply, {:gated, member, self()}, state, idle(state)}

      state.gated or map_size(state.members) >= state.limits.max_members ->
        {:reply, {:error, :room_full}, state, idle(state)}

      true ->
        member = state.last_member + 1
        {others, state} = admit_to_room(state, member, pid, asks.wait)
        {:reply, {:ok, member, others, self()}, state, idle(state)}
    end
  end

  defp call_in({:relay, to, signal}, {pid, _tag}, state) do
    from = number_of(state, pid)

    reply =
      case {from, Map.fetch(state.members, to)} do
        {nil, _} ->
          {:error, :not_inside}

        {from, {:ok, {target, _}}} when from != to ->
          pass(state, from, to, target, signal)

        _ ->
          {:error, :unknown_member}
      end

    {:reply, reply, state, idle(state)}
  end

  defp call_in({:present, on}, {pid, _tag}, state) do
    {reply, state} = floor(state, number_of(state, pid), on)
    {:reply, reply, state, idle(state)}
  end

  defp call_in({:put_out, epoch, member, signature}, {pid, _tag}, state) do
    case put_out_refusal(state, epoch, member, signature, number_of(state, pid)) do
      nil when is_map_key(state.members, member) ->
        {target, monitor} = Map.fetch!(state.members, member)
        Process.demonitor(monitor, [:flush])
        emit(target, :room_put_out)
        state = gone(state, member)
        {:reply, :ok, state, idle(state)}

      # Already gone.
      nil ->
        {:reply, :ok, state, idle(state)}

      reason ->
        {:reply, {:error, reason}, state, idle(state)}
    end
  end

  defp call_in({:gate, epoch, signature}, _from, state) do
    signed = fn -> Delivery.gate_message(state.room_id, epoch) end

    cond do
      state.delivery_key == nil ->
        {:reply, {:error, :unclaimed}, state, idle(state)}

      epoch != state.epoch or
          not Delivery.signed?(signed.(), signature, state.delivery_key) ->
        {:reply, {:error, :bad_signature}, state, idle(state)}

      true ->
        {:reply, :ok, %{state | gated: true}, idle(state)}
    end
  end

  defp call_in({:relay_ticket, epoch, fingerprint, signature}, _from, state) do
    cond do
      state.delivery_key == nil ->
        {:reply, {:error, :unclaimed}, state, idle(state)}

      epoch != state.epoch or
          not Delivery.signed?(
            Delivery.ticket_request_message(state.room_id, epoch, fingerprint),
            signature,
            state.delivery_key
          ) ->
        {:reply, {:error, :bad_signature}, state, idle(state)}

      true ->
        state = with_relay(state)
        reply = if state.relay, do: {:ok, state.relay}, else: {:error, :not_configured}
        {:reply, reply, state, idle(state)}
    end
  end

  defp call_in(:queue, {pid, _tag}, state) do
    member = number_of(state, pid)

    # A member that must be admitted cannot queue its way in.
    if member == nil or MapSet.member?(state.knockers, member) do
      {:reply, {:error, :not_inside}, state, idle(state)}
    else
      state = state |> wait(member) |> release()
      place = Enum.find_index(state.queue, &(&1 == member))
      {:reply, {:ok, if(place, do: place + 1, else: 0)}, state, idle(state)}
    end
  end

  defp call_in({:claim, epoch, key, signature}, {pid, _tag}, state) do
    signed = fn -> Delivery.claim_message(state.room_id, epoch, key) end

    cond do
      not claimed_with?(key, signature, signed) ->
        {:reply, {:error, :bad_signature}, state, idle(state)}

      state.delivery_key == nil and not may_take?(state, pid) ->
        {:reply, {:error, :not_host}, state, idle(state)}

      state.delivery_key == nil ->
        state = %{state | delivery_key: key, epoch: epoch, holders: MapSet.new()}
        state = state |> show(pid) |> say_who_knocks() |> release()
        {:reply, {:ok, epoch}, state, idle(state)}

      state.delivery_key == key and state.epoch == epoch ->
        state = state |> show(pid) |> admitted(pid) |> release()
        {:reply, {:ok, epoch}, state, idle(state)}

      true ->
        {:reply, {:error, {:claimed, state.epoch}}, state, idle(state)}
    end
  end

  defp call_in({:commit, from_epoch, payload, digest, next_key, signature}, {pid, _tag}, state) do
    case check_commit(state, from_epoch, digest, next_key, signature) do
      :ok ->
        next = from_epoch + 1

        state =
          %{
            state
            | epoch: next,
              delivery_key: next_key,
              last_commit: {from_epoch, digest, pid},
              holders: MapSet.new(),
              log: [{next, payload} | state.log],
              log_count: state.log_count + 1,
              log_bytes: state.log_bytes + byte_size(payload)
          }
          |> show(pid)
          |> trim_log()
          |> settle()
          |> relieve_pressure()

        {:reply, {:ok, next}, state, idle(state)}

      {:error, _} = error ->
        {:reply, error, state, idle(state)}
    end
  end

  defp call_in({:since, epoch}, _from, state) do
    oldest_kept = state.epoch - state.log_count

    reply =
      cond do
        epoch > state.epoch -> {:error, :future}
        epoch < oldest_kept -> {:error, :too_old}
        true -> {:ok, state.log |> Enum.filter(fn {e, _} -> e > epoch end) |> Enum.reverse()}
      end

    {:reply, reply, state, idle(state)}
  end

  defp call_in({:put_welcome, id, blob, digest, signature, readers}, _from, state) do
    state = state |> purge_expired() |> settle()

    with :ok <- check_signer(state, id, digest, signature),
         :ok <- check_welcome(state, id, blob),
         :ok <- Budget.reserve(byte_size(blob)) do
      entry = {blob, state.clock.() + state.limits.welcome_ttl, readers}
      size = byte_size(blob)

      # `reserve` has already counted these bytes.
      state =
        %{
          state
          | welcomes: Map.put(state.welcomes, id, entry),
            welcome_bytes: state.welcome_bytes + size,
            accounted: state.accounted + size
        }
        |> settle()
        |> ensure_sweep()

      {:reply, :ok, state, idle(state)}
    else
      {:error, _} = error -> {:reply, error, state, idle(state)}
    end
  end

  defp call_in({:take_welcome, id}, _from, state) do
    state = state |> purge_expired() |> settle()

    case Map.fetch(state.welcomes, id) do
      {:ok, {blob, _expires, 1}} ->
        rest = Map.delete(state.welcomes, id)

        state =
          %{state | welcomes: rest, welcome_bytes: state.welcome_bytes - byte_size(blob)}
          |> settle()

        {:reply, {:ok, blob}, state, idle(state)}

      {:ok, {blob, expires, left}} ->
        state = %{state | welcomes: Map.put(state.welcomes, id, {blob, expires, left - 1})}
        {:reply, {:ok, blob}, state, idle(state)}

      :error ->
        {:reply, {:error, :not_found}, state, idle(state)}
    end
  end

  defp info_in(:release, state) do
    if state.release_ref, do: Process.cancel_timer(state.release_ref)
    state = release(%{state | release_ref: nil})
    {:noreply, state, idle(state)}
  end

  defp info_in(:sweep, state) do
    state = %{state | sweep_ref: nil} |> purge_expired() |> settle() |> ensure_sweep()
    {:noreply, state, idle(state)}
  end

  defp info_in(:standby_check, state) do
    state = choose_standby(state)
    {:noreply, state, idle(state)}
  end

  defp info_in({:DOWN, ref, :process, _standby, _reason}, %{pair: %{ref: ref}} = state) do
    state = choose_standby(paired(state, :primary, nil))
    {:noreply, state, idle(state)}
  end

  defp info_in({:DOWN, _ref, :process, pid, _reason}, state) do
    case number_of(state, pid) do
      nil ->
        {:noreply, state, idle(state)}

      member ->
        state = state |> gone(member) |> gone_too()
        {:noreply, state, idle(state)}
    end
  end

  defp info_in(:timeout, state), do: {:stop, :normal, state}

  # Removes `member` from the room.
  defp gone(state, member) do
    hidden = MapSet.member?(state.unseen, member)

    # Members were told of its knock, so they are told it left.
    if MapSet.member?(state.knockers, member),
      do: Enum.each(state.insiders, &tell(state, &1, {:room_peers_left, [member]}))

    {pid, _monitor} = Map.fetch!(state.members, member)

    state = %{
      state
      | members: Map.delete(state.members, member),
        pids: Map.delete(state.pids, pid),
        insiders: MapSet.delete(state.insiders, member),
        queue: List.delete(state.queue, member),
        released: MapSet.delete(state.released, member),
        coming: MapSet.delete(state.coming, member),
        unseen: MapSet.delete(state.unseen, member),
        knockers: MapSet.delete(state.knockers, member)
    }

    # Sent before any waiting member is shown the room.
    unless hidden, do: tell_all(state, {:room_peers_left, [member]})
    state = if state.presenter == member, do: presenting(state, nil), else: state

    if state.organizer == member,
      do: hold(state),
      else: state |> let_go(member) |> release()
  end

  # Removes others lost with the same node in this step, so that each member gets one message.
  defp gone_too(%{pids: pids} = state) do
    receive do
      {:DOWN, _ref, :process, pid, _reason} when is_map_key(pids, pid) ->
        state |> gone(Map.fetch!(pids, pid)) |> gone_too()
    after
      0 -> state
    end
  end

  # The pass of a closed room marks it closed from the first entrant.
  defp close(%{organizer: nil} = state), do: %{state | organizer: :away, gated: true}
  defp close(state), do: state

  # A new connection of the organizer replaces the old one.
  defp unseat(%{organizer: member} = state) when is_integer(member) do
    {pid, monitor} = Map.fetch!(state.members, member)
    Process.demonitor(monitor, [:flush])
    emit(pid, :room_replaced)
    gone(state, member)
  end

  defp unseat(state), do: state

  # Without its organizer a closed room forgets the keys and holds everyone, voiding admissions in
  # progress.
  defp hold(state) do
    waiting = MapSet.new(Map.keys(state.members))
    Enum.each(waiting, &tell(state, &1, :room_held))

    forget_keys(%{
      state
      | organizer: :away,
        unseen: waiting,
        knockers: waiting,
        queue: [],
        released: MapSet.new(),
        coming: MapSet.new()
    })
  end

  # A claim is signed with the key it states.
  defp claimed_with?(<<key::binary-32>>, signature, signed),
    do: Delivery.signed?(signed.(), signature, key)

  defp claimed_with?(_key, _signature, _signed), do: false

  defp may_take?(%{organizer: nil}, _pid), do: true
  defp may_take?(state, pid), do: number_of(state, pid) == state.organizer

  # Tell the organizer who is waiting.
  defp say_who_knocks(%{organizer: member} = state) when is_integer(member) do
    Enum.each(state.knockers, &tell(state, member, {:room_knock, &1}))
    state
  end

  defp say_who_knocks(state), do: state

  # A waiting member can reach group members only.
  defp pass(state, from, to, target, signal) do
    if MapSet.member?(state.knockers, from) and not MapSet.member?(state.insiders, to) do
      {:error, :unknown_member}
    else
      emit(target, {:room_signal, from, signal})
      :ok
    end
  end

  # Enters the caller as `member`; returns the numbers to tell it and the new state.
  defp admit_to_room(state, member, pid, waits) do
    members = Map.put(state.members, member, {pid, Process.monitor(pid)})
    pids = Map.put(state.pids, pid, member)

    if waits do
      hidden = MapSet.put(state.unseen, member)
      state = %{state | members: members, pids: pids, last_member: member, unseen: hidden}
      {[], line_up(state, member)}
    else
      tell_all(state, {:room_peers_joined, [member]})
      if state.presenter, do: emit(pid, {:room_presenter, state.presenter})
      {seen(state), %{state | members: members, pids: pids, last_member: member}}
    end
  end

  # Who may present.
  defp floor(state, nil, _on), do: {{:error, :not_inside}, state}

  defp floor(state, member, false) do
    cond do
      waits?(state, member) -> {{:error, :not_inside}, state}
      state.presenter == member -> {:ok, presenting(state, nil)}
      true -> {:ok, state}
    end
  end

  defp floor(state, member, true) do
    cond do
      waits?(state, member) -> {{:error, :not_inside}, state}
      state.presenter == member -> {:ok, state}
      state.presenter != nil -> {{:error, :busy}, state}
      state.organizer != nil and state.organizer != member -> {{:error, :not_organizer}, state}
      true -> {:ok, presenting(state, member)}
    end
  end

  # Announces a change of presenter.
  defp presenting(state, who) do
    tell_all(state, {:room_presenter, who})
    %{state | presenter: who}
  end

  defp waits?(state, member),
    do: MapSet.member?(state.unseen, member) or MapSet.member?(state.knockers, member)

  # An occupied room does not go idle.
  defp idle(%{members: members, limits: %{idle_timeout: timeout}}) when map_size(members) == 0,
    do: timeout

  defp idle(_state), do: :infinity

  # Records that a member has signed with the key of the epoch.
  defp show(state, pid) do
    case number_of(state, pid) do
      nil ->
        state

      member ->
        %{
          state
          | holders: MapSet.put(state.holders, member),
            insiders: MapSet.put(state.insiders, member),
            released: MapSet.delete(state.released, member),
            coming: MapSet.delete(state.coming, member)
        }
    end
  end

  defp wait(state, member) do
    cond do
      member in state.queue ->
        state

      MapSet.member?(state.released, member) ->
        released = MapSet.delete(state.released, member)
        %{state | queue: [member | state.queue], released: released}

      true ->
        %{state | queue: state.queue ++ [member]}
    end
  end

  # A gated newcomer: members learn only that it knocks.
  defp let_knock(state, member, pid) do
    members = Map.put(state.members, member, {pid, Process.monitor(pid)})
    Enum.each(state.insiders, &tell(state, &1, {:room_knock, member}))

    %{
      state
      | members: members,
        pids: Map.put(state.pids, pid, member),
        last_member: member,
        unseen: MapSet.put(state.unseen, member),
        knockers: MapSet.put(state.knockers, member)
    }
  end

  # A knocker that shows the key has been admitted.
  defp admitted(state, pid) do
    member = number_of(state, pid)

    if member && MapSet.member?(state.knockers, member) do
      state = show_batch(state, [member])
      %{state | knockers: MapSet.delete(state.knockers, member)}
    else
      state
    end
  end

  # Adds a waiting member to the queue.
  defp line_up(state, member) do
    state = state |> wait(member) |> release()
    place = Enum.find_index(state.queue, &(&1 == member))
    if place, do: tell(state, member, {:room_position, place + 1})
    state
  end

  # Releases the next batch if someone can commit it and it is time.
  defp release(%{queue: []} = state), do: state

  defp release(state) do
    now = state.clock.()
    since = state.released_at && now - state.released_at

    cond do
      MapSet.size(state.holders) == 0 ->
        state

      since != nil and since < state.pacing.window and paced?(state) ->
        release_in(state, state.pacing.window - since)

      true ->
        {batch, rest} = Enum.split(state.queue, state.pacing.max_batch)
        # A member waiting again is no insider meanwhile.
        insiders = Enum.reduce(state.queue, state.insiders, &MapSet.delete(&2, &1))
        Enum.each(insiders, &tell(state, &1, {:room_admit, batch}))
        state = show_batch(state, batch)

        rest
        |> Enum.with_index(1)
        |> Enum.each(fn {member, place} -> tell(state, member, {:room_position, place}) end)

        released = Enum.into(batch, state.released)
        coming = MapSet.new(batch)
        state = %{state | queue: rest, released: released, coming: coming, released_at: now}
        if rest == [], do: state, else: release_in(state, state.pacing.window)
    end
  end

  # Whether the next batch must wait for the window.
  defp paced?(state),
    do: MapSet.size(state.insiders) >= state.pacing.crowd_from or MapSet.size(state.coming) > 0

  # Announces the batch and sends each of its members the list of those present.
  defp show_batch(state, batch) do
    batch
    |> Enum.filter(&MapSet.member?(state.unseen, &1))
    |> Enum.each(&tell_all(state, {:room_peers_joined, [&1]}))

    state = %{state | unseen: Enum.reduce(batch, state.unseen, &MapSet.delete(&2, &1))}
    there = seen(state)
    Enum.each(batch, &tell(state, &1, {:room_released, List.delete(there, &1)}))

    if state.presenter,
      do: Enum.each(batch, &tell(state, &1, {:room_presenter, state.presenter}))

    state
  end

  defp release_in(%{release_ref: nil} = state, ms),
    do: %{state | release_ref: Process.send_after(self(), :release, ms)}

  defp release_in(state, _ms), do: state

  defp tell(state, member, message) do
    {pid, _} = Map.fetch!(state.members, member)
    emit(pid, message)
  end

  # With the last key holder gone the room is free.
  defp let_go(state, member) do
    holders = MapSet.delete(state.holders, member)

    cond do
      not MapSet.member?(state.holders, member) -> state
      MapSet.size(holders) > 0 -> %{state | holders: holders}
      true -> state |> reopen() |> forget_keys()
    end
  end

  # An open room admits its knockers; a closed one keeps them for the organizer.
  defp reopen(%{organizer: nil} = state) do
    state = show_batch(state, MapSet.to_list(state.knockers))
    %{state | gated: false, knockers: MapSet.new()}
  end

  defp reopen(state), do: state

  defp forget_keys(state) do
    if state.relay, do: Relays.leave(state.relay)

    settle(%{
      state
      | relay: nil,
        last_commit: nil,
        holders: MapSet.new(),
        insiders: MapSet.new(),
        delivery_key: nil,
        epoch: 0,
        log: [],
        log_count: 0,
        log_bytes: 0
    })
  end

  # Reason to refuse removing `member` at `asker`'s request, or nil.
  defp put_out_refusal(state, epoch, member, signature, asker) do
    signed = fn -> Delivery.put_out_message(state.room_id, epoch, member) end

    cond do
      state.delivery_key == nil -> :unclaimed
      epoch != state.epoch -> :bad_signature
      not Delivery.signed?(signed.(), signature, state.delivery_key) -> :bad_signature
      asker == nil -> :not_inside
      state.organizer != nil and state.organizer != asker -> :not_organizer
      member == asker -> :not_another
      true -> nil
    end
  end

  defp number_of(state, pid), do: Map.get(state.pids, pid)

  # Sends to everyone who may see the others.
  defp tell_all(state, message) do
    Enum.each(state.members, fn {member, {pid, _}} ->
      unless MapSet.member?(state.unseen, member), do: emit(pid, message)
    end)
  end

  defp seen(state) do
    state.members |> Map.keys() |> Enum.reject(&MapSet.member?(state.unseen, &1)) |> Enum.sort()
  end

  defp check_commit(%{delivery_key: nil}, _from, _digest, _next, _signature),
    do: {:error, :unclaimed}

  defp check_commit(%{epoch: epoch}, from, _digest, _next, _signature) when from != epoch,
    do: {:error, {:stale_epoch, epoch}}

  defp check_commit(state, from, digest, <<next::binary-32>>, signature) do
    message = Delivery.commit_message(state.room_id, from, next, digest)

    if Delivery.signed?(message, signature, state.delivery_key),
      do: :ok,
      else: {:error, :bad_signature}
  end

  defp check_commit(_state, _from, _digest, _next, _signature), do: {:error, :bad_signature}

  defp check_signer(%{delivery_key: nil}, _id, _digest, _signature), do: {:error, :unclaimed}

  defp check_signer(state, id, digest, signature) do
    message = Delivery.welcome_message(state.room_id, state.epoch, id, digest)

    if Delivery.signed?(message, signature, state.delivery_key),
      do: :ok,
      else: {:error, :bad_signature}
  end

  # Keeps the current relay while reachable, else picks the least loaded.
  defp with_relay(state) do
    if state.relay != nil and Relays.alive?(state.relay) do
      state
    else
      case Relays.choose(state.room_id, state.relay) do
        nil ->
          state

        relay ->
          if state.relay, do: Relays.leave(state.relay)
          Relays.join(relay)
          %{state | relay: relay}
      end
    end
  end

  defp check_welcome(state, id, blob) do
    cond do
      Map.has_key?(state.welcomes, id) -> {:error, :exists}
      map_size(state.welcomes) >= state.limits.welcome_max_count -> {:error, :too_many}
      state.welcome_bytes + byte_size(blob) > state.limits.welcome_max_bytes -> {:error, :budget}
      true -> :ok
    end
  end

  # Drops the oldest commits to meet both limits, keeping the newest.
  defp trim_log(%{log_count: count, log_bytes: bytes} = state)
       when count > 1 and
              (count > state.limits.log_max_entries or bytes > state.limits.log_max_bytes) do
    {kept, [{_epoch, dropped}]} = Enum.split(state.log, count - 1)
    trim_log(%{state | log: kept, log_count: count - 1, log_bytes: bytes - byte_size(dropped)})
  end

  defp trim_log(state), do: state

  # Over budget: keep only the newest commit, which is enough for ordering.
  defp relieve_pressure(%{log: [{_epoch, newest} | _]} = state) do
    if Budget.over_budget?() and state.log_count > 1 do
      settle(%{state | log: [hd(state.log)], log_count: 1, log_bytes: byte_size(newest)})
    else
      state
    end
  end

  defp relieve_pressure(state), do: state

  # Updates the budget count to match what the room holds.
  defp settle(state) do
    bytes = state.log_bytes + state.welcome_bytes

    case bytes - state.accounted do
      delta when delta > 0 -> Budget.charge(delta)
      delta when delta < 0 -> Budget.release(-delta)
      0 -> :ok
    end

    Budget.record(self(), bytes)
    %{state | accounted: bytes}
  end

  defp purge_expired(%{welcomes: welcomes} = state) when map_size(welcomes) == 0, do: state

  defp purge_expired(state) do
    now = state.clock.()

    {expired, live} =
      Enum.split_with(state.welcomes, fn {_id, {_blob, expires, _left}} -> expires <= now end)

    freed = Enum.reduce(expired, 0, fn {_id, {blob, _, _}}, sum -> sum + byte_size(blob) end)
    %{state | welcomes: Map.new(live), welcome_bytes: state.welcome_bytes - freed}
  end

  # A sweep timer runs only while Welcomes wait, so that an empty room can go idle.
  defp ensure_sweep(%{sweep_ref: nil, welcomes: welcomes} = state) when map_size(welcomes) > 0 do
    %{state | sweep_ref: Process.send_after(self(), :sweep, state.limits.welcome_ttl + 1)}
  end

  defp ensure_sweep(state), do: state
end
