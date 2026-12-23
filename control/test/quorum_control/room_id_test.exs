# SPDX-License-Identifier: AGPL-3.0-only

defmodule QuorumControl.RoomIdTest do
  use ExUnit.Case, async: true

  alias QuorumControl.RoomId

  @vectors Path.expand("../../../spec/test-vectors/room-id.txt", __DIR__)

  test "agrees with the shared test vectors" do
    cases =
      @vectors
      |> File.read!()
      |> String.split("\n")
      |> Enum.reject(&(&1 == "" or String.starts_with?(&1, "#")))
      |> Enum.map(fn line ->
        [kind, text] = String.split(line, "\t", parts: 2)
        {kind, text}
      end)

    # A truncated file must fail.
    assert length(cases) >= 15

    for {kind, text} <- cases do
      case kind do
        "valid" ->
          assert {:ok, id} = RoomId.parse(text), "valid: #{inspect(text)}"
          assert RoomId.to_text(id) == text

        "invalid" ->
          assert {:error, _} = RoomId.parse(text), "invalid: #{inspect(text)}"
      end
    end
  end

  test "the end of the text is the end: a trailing newline is not accepted" do
    # A regex `$` would let this through; `\z` does not.
    assert {:error, _} = RoomId.parse("00112233445566778899aabbccddeef\n")
  end

  test "what is not text is refused" do
    assert {:error, :not_text} = RoomId.parse(nil)
    assert {:error, :not_text} = RoomId.parse(12)
  end

  test "generated ids round-trip through their text form" do
    id = RoomId.generate()
    assert {:ok, ^id} = id |> RoomId.to_text() |> RoomId.parse()
  end
end
