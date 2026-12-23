# SPDX-License-Identifier: AGPL-3.0-only
defmodule QuorumControl.SignalTest do
  use ExUnit.Case, async: true

  alias QuorumControl.{Limits, Signal}

  @vectors Path.expand("../../../spec/test-vectors/signals.json", __DIR__)

  defp vectors, do: @vectors |> File.read!() |> Jason.decode!()

  test "what the shared vectors accept is read and passed on as they say" do
    accepted = vectors()["accepted"]
    # A truncated file must fail.
    assert length(accepted) >= 3

    for %{"name" => name, "sent" => sent, "relayed" => relayed} <- accepted do
      assert Signal.parse(sent) == {:ok, sent["to"], relayed}, name
    end
  end

  test "what the shared vectors refuse is refused" do
    refused = vectors()["refused_by_server"]
    assert length(refused) >= 15

    for message <- refused do
      assert Signal.parse(message) == {:error, :bad_request}, inspect(message)
    end
  end

  test "exactly the largest signal passes, one byte more does not" do
    max = Limits.max_signal_bytes()
    most = Base.encode64(:binary.copy(<<7>>, max))
    assert Signal.parse(%{"to" => 2, "data" => most}) == {:ok, 2, %{"data" => most}}

    for size <- [max + 1, 4 * max] do
      over = Base.encode64(:binary.copy(<<7>>, size))
      assert Signal.parse(%{"to" => 2, "data" => over}) == {:error, :payload_too_large}
    end
  end

  test "anything that is not a map is refused" do
    for message <- [nil, 1, "offer", [], [1]] do
      assert Signal.parse(message) == {:error, :bad_request}
    end
  end
end
