# SPDX-License-Identifier: AGPL-3.0-only
defmodule QuorumControl.AccessTest do
  use ExUnit.Case, async: true

  alias QuorumControl.{Access, Delivery, RoomId}

  @vectors Path.expand("../../../spec/test-vectors/invitation.json", __DIR__)

  defp vectors, do: @vectors |> File.read!() |> Jason.decode!()

  test "a pass opens the room the shared vectors say" do
    accepted = vectors()["accepted"]
    # A truncated file must fail.
    assert length(accepted) >= 3

    for %{"access" => pass, "room" => text} <- accepted do
      assert {:ok, room, _organizer} = Access.room_for(pass)
      assert RoomId.to_text(room) == text
    end
  end

  test "a closed room's pass names its organizer, who signs what the shared vectors say" do
    closed = Enum.filter(vectors()["accepted"], &Map.has_key?(&1, "host_message"))
    assert length(closed) >= 2

    for %{"access" => pass, "host_message" => hex} <- closed do
      assert {:ok, room, <<organizer::binary-32>>} = Access.room_for(pass)
      assert Base.encode16(Delivery.host_message(room), case: :lower) == hex
      assert Base.url_decode64!(pass, padding: false) |> binary_part(16, 32) == organizer
    end
  end

  test "anything but the one spelling of an access secret opens nothing" do
    refused = vectors()["access_refused"]
    assert length(refused) >= 8

    for pass <- refused do
      assert Access.room_for(pass) == :error, inspect(pass)
    end

    for other <- [nil, 5, ["AAAAAAAAAAAAAAAAAAAAAA"], %{}] do
      assert Access.room_for(other) == :error
    end
  end
end
