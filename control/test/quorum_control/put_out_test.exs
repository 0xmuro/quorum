# SPDX-License-Identifier: AGPL-3.0-only
defmodule QuorumControl.PutOutTest do
  @moduledoc """
  A member removed from the group is put out of the room on the group's word: only a member of the
  current epoch can ask, in a closed room only the organizer, and the removed one keeps no seat.
  """
  use ExUnit.Case, async: true

  import Phoenix.ChannelTest

  alias QuorumControl.{Room, RoomId, Rooms, Signer}
  alias QuorumControlWeb.{Pass, RoomChannel, UserSocket}

  @endpoint QuorumControlWeb.Endpoint

  defp new_room(opts \\ []) do
    text = RoomId.generate() |> RoomId.to_text()
    {:ok, id} = Rooms.ensure(text, [max_members: 8] ++ opts)
    id
  end

  # A member process forwarding room messages.
  defp member(id, asks \\ []) do
    test = self()

    pid =
      spawn(fn ->
        number =
          case Room.enter(id, asks) do
            {:ok, number, _others, _room} -> number
            {:gated, number, _room} -> number
          end

        send(test, {:entered, self(), number})
        loop(test, id)
      end)

    assert_receive {:entered, ^pid, number}
    {pid, number}
  end

  defp loop(test, id) do
    receive do
      {:run, fun} ->
        send(test, {:ran, fun.(id)})
        loop(test, id)

      message ->
        send(test, {:heard, self(), message})
        loop(test, id)
    end
  end

  defp run({pid, _}, fun) do
    send(pid, {:run, fun})
    assert_receive {:ran, result}
    result
  end

  # Three members; a commit removing `gone` moves the group to epoch 1 with key `next`.
  defp removed do
    id = new_room()
    [asker, stay, gone] = for _ <- 1..3, do: member(id)
    assert {:ok, 0} = run(asker, &Signer.claim/1)
    next = Signer.key("the epoch after the removal")
    assert {:ok, 1} = run(asker, &Signer.commit(&1, 0, "remove", Signer.key(), next))
    {id, asker, stay, gone, next}
  end

  test "a member of the epoch puts the one removed out: told, its seat free, the others hear of it" do
    {id, {_, _} = asker, {stay, _}, {gone, number}, next} = removed()
    assert :ok = run(asker, &Signer.put_out(&1, number, 1, next))
    assert_receive {:heard, ^gone, :room_put_out}
    assert_receive {:heard, ^stay, {:room_peers_left, [^number]}}
    refute Map.has_key?(:sys.get_state(Room.whereis(id)).members, number)
    # Asked again: already out.
    assert :ok = run(asker, &Signer.put_out(&1, number, 1, next))
  end

  test "the one removed cannot ask with the key it still has, nor anyone without the key" do
    {_id, asker, {_, stay}, {_, number}, next} = removed()
    # The previous epoch's key, which the removed member still has.
    assert {:error, :bad_signature} = run(asker, &Signer.put_out(&1, number, 0, Signer.key()))

    assert {:error, :bad_signature} =
             run(asker, &Signer.put_out(&1, number, 1, Signer.key("a stranger")))

    # This epoch's key over another number.
    assert {:error, :bad_signature} = run(asker, &Signer.put_out(&1, number, 0, next))
    # A signature over another member does not remove this one.
    assert {:error, :bad_signature} =
             run(asker, fn id ->
               signature = Signer.sign(next, QuorumControl.Delivery.put_out_message(id, 1, stay))
               Room.put_out(id, 1, number, signature)
             end)
  end

  test "nobody outside the room asks, and nobody puts itself out" do
    {id, {_, asker_number} = asker, _stay, _gone, next} = removed()
    assert {:error, :not_inside} = Signer.put_out(id, asker_number, 1, next)
    assert {:error, :not_another} = run(asker, &Signer.put_out(&1, asker_number, 1, next))
  end

  test "a room that holds no key puts nobody out" do
    id = new_room()
    asker = member(id)
    {_, other} = member(id)
    assert {:error, :unclaimed} = run(asker, &Signer.put_out(&1, other, 0))
  end

  test "in a closed room only the organizer puts a member out" do
    {_pass, text, _proof} = Pass.closed()
    {:ok, id} = RoomId.parse(text)
    {:ok, ^id} = Rooms.ensure(text)
    organizer = member(id, closed: true, host: true)
    assert {:ok, 0} = run(organizer, &Signer.claim/1)
    {guest_pid, guest} = member(id, closed: true)
    {_, other} = member(id, closed: true)
    # Admitted by the organizer and visible once it shows the key.
    assert {:ok, 0} = run({guest_pid, guest}, &Signer.claim/1)
    assert {:error, :not_organizer} = run({guest_pid, guest}, &Signer.put_out(&1, other, 0))
    assert :ok = run(organizer, &Signer.put_out(&1, other, 0))
  end

  test "through the channel the one put out is told and its channel ends" do
    {pass, text} = Pass.new()
    {:ok, id} = RoomId.parse(text)
    {:ok, socket} = connect(UserSocket, %{}, connect_info: %{auth_token: pass})
    {:ok, _, asker} = subscribe_and_join(socket, RoomChannel, "room:" <> text, %{})
    ref = push(asker, "claim", Signer.claim_fields(id))
    assert_reply ref, :ok
    {:ok, other_socket} = connect(UserSocket, %{}, connect_info: %{auth_token: pass})

    {:ok, %{member: gone}, target} =
      subscribe_and_join(other_socket, RoomChannel, "room:" <> text, %{})

    Process.unlink(target.channel_pid)
    watched = Process.monitor(target.channel_pid)

    ref = push(asker, "put_out", Signer.put_out_fields(id, gone))
    assert_reply ref, :ok
    assert_push "excluded", %{}
    assert_receive {:DOWN, ^watched, :process, _, :shutdown}

    ref = push(asker, "put_out", %{"epoch" => 0, "member" => 0, "signature" => ""})
    assert_reply ref, :error, %{reason: "bad_request"}
  end
end
