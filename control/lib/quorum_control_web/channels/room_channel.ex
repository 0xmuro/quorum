# SPDX-License-Identifier: AGPL-3.0-only

defmodule QuorumControlWeb.RoomChannel do
  @moduledoc """
  Signalling of one room. Joining `room:<32 hex digits>` makes the client a member of the call.
  The channel carries MLS commits to the room's delivery service and opaque messages between
  members (`QuorumControl.Room`). Payloads are checked only for shape and size and never logged.

  A join replies `%{member: n, others: [m], gated: bool, relay: bool}`. `relay`: a relay carries
  this node's calls, so up to eight join and each connects to the relay. A gated room holds
  newcomers: the reply names nobody, `"knock"` with `%{member: n}` tells the group's members, and
  `"gate"` (`epoch`, `signature`) requests gating. Pushed to members: `"peers_joined"` and
  `"peers_left"` with `%{members: [n]}` (all changes of one room step), `"signal"` with `%{"from"
  => n, ...}`, `"commit"`. `"relay_ticket"` replies `%{ticket: t, relay: hex}`, with the relay at
  `/relay/<hex>/join`.

  A newcomer to a group joins with `%{"wait" => true}`: the reply names nobody and the others are
  not told. `"queue"` with `%{position: n}` reports its place and `%{position: 0, others: [..]}`
  its release; `"admit"` with `%{members: [..]}` tells the group whom to admit. A `"queue"`
  message asks again. A waiting member gets no commits, which it cannot read.

  A join that would create a room needs `%{"founder" => key}` (`QuorumControl.Founders`), else it
  is refused with `not_founded`.

  The organizer of a closed room joins with `%{"host" => signature}`, a signature of
  `QuorumControl.Delivery.host_message/1` by the key the room's pass names; a wrong one is
  refused. Members of a closed room get `"held"` when the organizer has left and they wait again,
  and an organizer who joined elsewhere gets `"replaced"`.

  `"ice"` returns `%{servers: [..]}` for a new connection (`QuorumControl.Turn`), nothing to a
  waiting member.

  `"claim"` (`epoch`, `key`, `signature`) and `"commit"` (`from_epoch`, `payload`, `next_key`,
  `signature`) advance the room, with base64 binaries, checked by `QuorumControl.Delivery` and
  counted against the signal rate. `"put_out"` (`epoch`, `member`, `signature`) asks, after a
  commit removing `member`, that the room remove it too; it is pushed `"excluded"` and its channel
  ends.
  """

  use QuorumControlWeb, :channel

  alias QuorumControl.{Delivery, Founders, Limits, Room, RoomId, Rooms, Signal, Ticket, Turn}

  intercept ["commit"]

  @impl true
  def join("room:" <> text, params, socket) do
    waits = match?(%{"wait" => true}, params)

    %{admitted_room: admitted_room, organizer: organizer} = socket.assigns

    with :ok <- admitted(text, admitted_room),
         {:ok, host} <- hosts(params, admitted_room, organizer),
         {:ok, room_id} <- Rooms.ensure(text, may_start: founder(params)),
         {:ok, member, others, room, gated} <-
           enter(room_id, wait: waits, closed: organizer != nil, host: host) do
      Process.monitor(room)

      socket =
        socket
        |> assign(:room_id, room_id)
        |> assign(:member, member)
        |> assign(:window, {now(), 0})
        |> assign(:waiting, waits or gated)

      {:ok, %{member: member, others: others, gated: gated, relay: Ticket.configured?()}, socket}
    else
      {:error, :room_full} -> refuse("room_full")
      {:error, :not_admitted} -> refuse("not_admitted")
      # No founder has started the room: the client waits and retries.
      {:error, :not_founded} -> refuse("not_founded")
      # The room stopped between lookup and join: the client retries.
      {:error, reason} when reason in [:too_many_rooms, :node_busy, :no_room] -> refuse("busy")
      {:error, _invalid} -> refuse("invalid_room")
    end
  end

  def join(_topic, _params, _socket), do: refuse("invalid_room")

  # Read only if the room does not exist. The key is never logged.
  defp founder(params) do
    key = is_map(params) && params["founder"]
    fn -> Founders.permits?(key) end
  end

  # Whether the joiner proved to be the organizer of this closed room.
  defp present(socket, on) do
    case Room.present(socket.assigns.room_id, on) do
      :ok -> :ok
      {:error, reason} -> {:error, %{reason: Atom.to_string(reason)}}
    end
  end

  defp hosts(%{"host" => proof}, room, <<organizer::binary-32>>) do
    with {:ok, signature} <- decode(proof),
         true <- Delivery.signed?(Delivery.host_message(room), signature, organizer) do
      {:ok, true}
    else
      _ -> {:error, :not_admitted}
    end
  end

  defp hosts(%{"host" => _}, _room, nil), do: {:error, :not_admitted}
  defp hosts(_params, _room, _organizer), do: {:ok, false}

  defp enter(room_id, asks) do
    case Room.enter(room_id, asks) do
      {:ok, member, others, room} -> {:ok, member, others, room, false}
      {:gated, member, room} -> {:ok, member, [], room, true}
      error -> error
    end
  end

  # Epochs are 64-bit on the wire and in signatures.
  @epochs 0..18_446_744_073_709_551_615

  @impl true
  def handle_in(event, message, socket)
      when event in ["claim", "commit", "gate", "put_out", "relay_ticket"] do
    case count_signal(socket) do
      {:ok, socket} -> {:reply, move(event, message, socket), socket}
      :rate_limited -> {:reply, {:error, %{reason: "rate_limited"}}, socket}
    end
  end

  def handle_in("signal", message, socket) do
    case count_signal(socket) do
      {:ok, socket} -> {:reply, relay(socket, message), socket}
      :rate_limited -> {:reply, {:error, %{reason: "rate_limited"}}, socket}
    end
  end

  def handle_in("ice", _message, socket) do
    case count_signal(socket) do
      {:ok, socket} -> {:reply, ice(socket.assigns.waiting), socket}
      :rate_limited -> {:reply, {:error, %{reason: "rate_limited"}}, socket}
    end
  end

  def handle_in("queue", _message, socket) do
    with {:ok, socket} <- count_signal(socket),
         {:ok, position} <- Room.queue(socket.assigns.room_id) do
      {:reply, {:ok, %{position: position}}, assign(socket, :waiting, position > 0)}
    else
      :rate_limited -> {:reply, {:error, %{reason: "rate_limited"}}, socket}
      {:error, reason} -> {:reply, {:error, %{reason: Atom.to_string(reason)}}, socket}
    end
  end

  # The member starts or stops presenting.
  def handle_in("present", %{"on" => on}, socket) when is_boolean(on) do
    case count_signal(socket) do
      {:ok, socket} -> {:reply, present(socket, on), socket}
      :rate_limited -> {:reply, {:error, %{reason: "rate_limited"}}, socket}
    end
  end

  def handle_in(_event, _payload, socket) do
    {:reply, {:error, %{reason: "bad_request"}}, socket}
  end

  @impl true
  def handle_info({:room_signal, from, signal}, socket) do
    push(socket, "signal", Map.put(signal, "from", from))
    {:noreply, socket}
  end

  def handle_info({:room_presenter, member}, socket) do
    push(socket, "presenter", %{member: member})
    {:noreply, socket}
  end

  def handle_info({:room_released, others}, socket) do
    push(socket, "queue", %{position: 0, others: others})
    {:noreply, assign(socket, :waiting, false)}
  end

  def handle_info({:room_position, position}, socket) do
    push(socket, "queue", %{position: position})
    {:noreply, socket}
  end

  def handle_info(:room_held, socket) do
    push(socket, "held", %{})
    {:noreply, assign(socket, :waiting, true)}
  end

  def handle_info(:room_replaced, socket) do
    push(socket, "replaced", %{})
    {:noreply, socket}
  end

  # The group removed this member and asked the room to do so; its channel ends. On rejoining it is
  # a newcomer the group is asked about.
  def handle_info(:room_put_out, socket) do
    push(socket, "excluded", %{})
    {:stop, :shutdown, socket}
  end

  def handle_info({:room_knock, member}, socket) do
    push(socket, "knock", %{member: member})
    {:noreply, socket}
  end

  def handle_info({:room_admit, members}, socket) do
    push(socket, "admit", %{members: members})
    {:noreply, socket}
  end

  def handle_info({:room_peers_joined, members}, socket) do
    push(socket, "peers_joined", %{members: members})
    {:noreply, socket}
  end

  def handle_info({:room_peers_left, members}, socket) do
    push(socket, "peers_left", %{members: members})
    {:noreply, socket}
  end

  # Only the room is monitored. A room lost with its node is taken over by its standby, which knows
  # this member by the same number; it is monitored instead, unnoticed by the client. Otherwise the
  # client rejoins.
  def handle_info({:DOWN, _ref, :process, room, reason}, socket) do
    with true <- reason != :normal,
         next when is_pid(next) <- Room.successor(socket.assigns.room_id, room),
         member when member == socket.assigns.member <- Room.whoami(next) do
      Process.monitor(next)
      {:noreply, socket}
    else
      _ -> {:stop, :shutdown, socket}
    end
  end

  @impl true
  def handle_out("commit", payload, socket) do
    unless socket.assigns.waiting, do: push(socket, "commit", payload)
    {:noreply, socket}
  end

  defp ice(true), do: {:error, %{reason: "not_inside"}}
  defp ice(false), do: {:ok, %{servers: Turn.servers()}}

  defp move("claim", %{"epoch" => epoch, "key" => key, "signature" => signature}, socket)
       when is_integer(epoch) and epoch in @epochs do
    with {:ok, key} <- decode(key),
         {:ok, signature} <- decode(signature),
         {:ok, epoch} <- Room.claim(socket.assigns.room_id, epoch, key, signature) do
      {:ok, %{epoch: epoch}}
    else
      error -> refused(error)
    end
  end

  defp move(
         "commit",
         %{
           "from_epoch" => from_epoch,
           "payload" => encoded,
           "next_key" => next_key,
           "signature" => signature
         },
         socket
       )
       when is_integer(from_epoch) and from_epoch in @epochs do
    with {:ok, payload} <- decode(encoded),
         {:ok, next_key} <- decode(next_key),
         {:ok, signature} <- decode(signature),
         {:ok, epoch} <-
           Room.submit_commit(socket.assigns.room_id, from_epoch, payload, next_key, signature) do
      broadcast_from!(socket, "commit", %{epoch: epoch, payload: encoded})
      {:ok, %{epoch: epoch}}
    else
      error -> refused(error)
    end
  end

  defp move(
         "put_out",
         %{"epoch" => epoch, "member" => member, "signature" => signature},
         socket
       )
       when is_integer(epoch) and epoch in @epochs and is_integer(member) and
              member in 1..4_294_967_295 do
    with {:ok, signature} <- decode(signature),
         :ok <- Room.put_out(socket.assigns.room_id, epoch, member, signature) do
      :ok
    else
      error -> refused(error)
    end
  end

  defp move("gate", %{"epoch" => epoch, "signature" => signature}, socket)
       when is_integer(epoch) and epoch in @epochs do
    with {:ok, signature} <- decode(signature),
         :ok <- Room.gate(socket.assigns.room_id, epoch, signature) do
      :ok
    else
      error -> refused(error)
    end
  end

  # A relay ticket only for a signature with the current epoch's key, that is, for a member. It
  # appears only in the reply and is not logged.
  defp move(
         "relay_ticket",
         %{"epoch" => epoch, "fingerprint" => fingerprint, "signature" => signature},
         socket
       )
       when is_integer(epoch) and epoch in @epochs do
    with {:ok, <<_::binary-32>> = fingerprint} <- decode(fingerprint),
         {:ok, signature} <- decode(signature),
         {:ok, relay} <- Room.relay_ticket(socket.assigns.room_id, epoch, fingerprint, signature),
         {:ok, ticket} <- Ticket.issue(socket.assigns.room_id, fingerprint, relay) do
      {:ok,
       %{
         ticket: Base.url_encode64(ticket, padding: false),
         relay: Base.encode16(relay, case: :lower)
       }}
    else
      {:ok, _not_a_certificate} -> refused(:bad_payload)
      error -> refused(error)
    end
  end

  defp move(_event, _message, _socket), do: {:error, %{reason: "bad_request"}}

  defp decode(text) when is_binary(text) do
    case Base.decode64(text) do
      {:ok, bytes} -> {:ok, bytes}
      :error -> :bad_payload
    end
  end

  defp decode(_other), do: :bad_payload

  defp refused(:bad_payload), do: {:error, %{reason: "bad_payload"}}

  defp refused({:error, {reason, current}}) when reason in [:stale_epoch, :claimed],
    do: {:error, %{reason: Atom.to_string(reason), epoch: current}}

  defp refused({:error, :not_configured}), do: {:error, %{reason: "no_relay"}}

  defp refused({:error, reason}), do: {:error, %{reason: Atom.to_string(reason)}}

  # Every signal counts, refused ones too, so that refusals are not free.
  defp count_signal(socket) do
    {started, count} = socket.assigns.window
    time = now()

    {started, count} =
      if time - started >= Limits.signal_window_ms(), do: {time, 0}, else: {started, count}

    if count >= Limits.signals_per_window(),
      do: :rate_limited,
      else: {:ok, assign(socket, :window, {started, count + 1})}
  end

  defp relay(socket, message) do
    with {:ok, to, signal} <- Signal.parse(message),
         :ok <- Room.relay(socket.assigns.room_id, to, signal) do
      :ok
    else
      {:error, reason} -> {:error, %{reason: Atom.to_string(reason)}}
    end
  end

  # The socket's pass opens one room, checked before the room is looked up or started.
  defp admitted(text, room) do
    case RoomId.parse(text) do
      {:ok, ^room} -> :ok
      {:ok, _other} -> {:error, :not_admitted}
      {:error, _} = error -> error
    end
  end

  defp refuse(reason), do: {:error, %{reason: reason}}

  defp now, do: System.monotonic_time(:millisecond)
end
