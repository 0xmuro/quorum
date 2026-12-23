# SPDX-License-Identifier: AGPL-3.0-only
defmodule QuorumControl.DeliveryTest do
  use ExUnit.Case, async: true

  alias QuorumControl.{Delivery, Room, RoomId, Rooms, Signer}

  @vectors Path.expand("../../../spec/test-vectors/delivery.json", __DIR__)

  defp cases do
    cases = (@vectors |> File.read!() |> Jason.decode!())["cases"]
    # A truncated file must fail.
    assert length(cases) >= 3
    cases
  end

  defp bytes(case, field), do: Base.decode16!(case[field], case: :lower)

  test "the messages are the ones clients sign, as the shared vectors say" do
    for case <- cases() do
      [room, key, next, id, commit, welcome, fingerprint] =
        Enum.map(
          ~w(room public next_key welcome_id commit welcome ticket_fingerprint),
          &bytes(case, &1)
        )

      epoch = case["epoch"]

      for {message, field} <- [
            {Delivery.claim_message(room, epoch, key), "claim"},
            {Delivery.commit_message(room, epoch, next, Delivery.digest(commit)),
             "commit_signature"},
            {Delivery.welcome_message(room, epoch, id, Delivery.digest(welcome)),
             "welcome_signature"},
            {Delivery.gate_message(room, epoch), "gate_signature"},
            {Delivery.ticket_request_message(room, epoch, fingerprint), "ticket_request_signature"},
            {Delivery.put_out_message(room, epoch, case["put_out_member"]), "put_out_signature"}
          ] do
        signature = bytes(case, field)
        assert Delivery.signed?(message, signature, key), field
        refute Delivery.signed?(message <> <<0>>, signature, key)
        refute Delivery.signed?(message, signature, Signer.key("another").public)
        <<first, rest::binary>> = signature
        refute Delivery.signed?(message, <<Bitwise.bxor(first, 1), rest::binary>>, key)
      end
    end
  end

  test "what is not a key or a signature is simply not signed" do
    key = Signer.key()
    signature = Signer.sign(key, "message")
    assert Delivery.signed?("message", signature, key.public)

    for {signature, key} <- [
          {signature, :binary.copy(<<0xFF>>, 32)},
          {signature, binary_part(key.public, 0, 31)},
          {signature <> <<0>>, key.public},
          {"", key.public},
          {nil, key.public},
          {signature, nil}
        ] do
      refute Delivery.signed?("message", signature, key)
    end
  end

  describe "who moves a room" do
    defp room do
      {:ok, id} = Rooms.ensure(RoomId.to_text(RoomId.generate()))
      id
    end

    test "nobody, until it is claimed" do
      id = room()
      assert {:error, :unclaimed} = Signer.commit(id, 0, "commit")
      assert {:error, :unclaimed} = Signer.welcome(id, RoomId.generate(), "welcome")
    end

    test "the first claim holds, and only a signed one is a claim" do
      id = room()
      first = Signer.key()
      other = Signer.key("someone with the link")
      assert {:error, :bad_signature} = Room.claim(id, 0, first.public, Signer.sign(other, "x"))
      assert {:error, :bad_signature} = Room.claim(id, 0, "short", Signer.sign(first, "x"))
      assert {:ok, 0} = Signer.claim(id, 0, first)
      assert {:ok, 0} = Signer.claim(id, 0, first)
      assert {:error, {:claimed, 0}} = Signer.claim(id, 0, other)
      assert {:error, {:claimed, 0}} = Signer.claim(id, 3, first)
      assert {:error, :bad_signature} = Signer.commit(id, 0, "junk", other)
      assert {:ok, 1} = Signer.commit(id, 0, "the members' own", first)
    end

    test "a group that is further on goes on in a room that started anew" do
      id = room()
      assert {:ok, 7} = Signer.claim(id, 7)
      assert {:ok, []} = Room.commits_since(id, 7)
      assert {:error, :too_old} = Room.commits_since(id, 6)
      assert {:ok, 8} = Signer.commit(id, 7, "commit")
      assert {:ok, [{8, "commit"}]} = Room.commits_since(id, 7)
    end

    test "only the key of the current epoch: who was removed holds an older one" do
      id = room()
      [first, second] = [Signer.key("epoch 0"), Signer.key("epoch 1")]
      {:ok, 0} = Signer.claim(id, 0, first)
      assert {:ok, 1} = Signer.commit(id, 0, "remove one", first, second)
      assert {:error, :bad_signature} = Signer.commit(id, 1, "junk", first)
      welcome = RoomId.generate()
      assert {:error, :bad_signature} = Signer.welcome(id, welcome, "w", 1, first)
      assert {:error, :bad_signature} = Signer.welcome(id, welcome, "w", 0, second)
      assert :ok = Signer.welcome(id, welcome, "w", 1, second)
      assert {:ok, 2} = Signer.commit(id, 1, "next", second)
    end

    test "a signature is for one commit, one next key and one Welcome" do
      id = room()
      key = Signer.key()
      {:ok, 0} = Signer.claim(id, 0, key)
      digest = Delivery.digest("commit")
      signature = Signer.sign(key, Delivery.commit_message(id, 0, key.public, digest))
      other = Signer.key("other").public

      assert {:error, :bad_signature} = Room.submit_commit(id, 0, "commix", key.public, signature)
      assert {:error, :bad_signature} = Room.submit_commit(id, 0, "commit", other, signature)
      assert {:error, :bad_signature} = Room.submit_commit(id, 0, "commit", "short", signature)
      assert {:ok, 1} = Room.submit_commit(id, 0, "commit", key.public, signature)

      welcome = RoomId.generate()
      digest = Delivery.digest("welcome")
      signature = Signer.sign(key, Delivery.welcome_message(id, 1, welcome, digest))

      assert {:error, :bad_signature} =
               Room.put_welcome(id, RoomId.generate(), "welcome", signature)

      assert {:error, :bad_signature} = Room.put_welcome(id, welcome, "welcomf", signature)
      assert :ok = Room.put_welcome(id, welcome, "welcome", signature)
    end
  end
end
