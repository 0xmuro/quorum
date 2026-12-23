# SPDX-License-Identifier: AGPL-3.0-only
defmodule QuorumControl.TicketTest do
  # Changes the application environment.
  use ExUnit.Case, async: false

  alias QuorumControl.Ticket

  @vectors Path.expand("../../../spec/test-vectors/ticket.json", __DIR__)

  defp file, do: @vectors |> File.read!() |> Jason.decode!()
  defp unhex(text), do: Base.decode16!(text, case: :lower)

  describe "the shared vectors" do
    test "every case ends as the file says, for what control checks" do
      file = file()
      keys = %{file["key_id"] => unhex(file["public"])}
      relay = unhex(file["relay"])

      checked =
        for %{"name" => name, "expect" => expect} = vector <- file["cases"],
            expect not in ["fingerprint", "replayed"] do
          got = Ticket.verify(unhex(vector["ticket"]), keys, relay, vector["now"])

          case expect do
            "ok" -> assert {:ok, _} = got, name
            other -> assert got == {:error, String.to_existing_atom(other)}, name
          end
        end

      assert length(checked) >= 20
    end

    test "the ticket this module writes is the ticket the independent script wrote" do
      file = file()
      valid = hd(file["cases"])
      keys = %{file["key_id"] => unhex(file["public"])}

      {:ok, fields} =
        Ticket.verify(unhex(valid["ticket"]), keys, unhex(file["relay"]), valid["now"])

      assert Ticket.build(fields, unhex(file["secret"])) == unhex(valid["ticket"])
      assert Ticket.public(unhex(file["secret"])) == unhex(file["public"])
      assert byte_size(unhex(valid["ticket"])) == Ticket.length()
    end
  end

  describe "issue/4" do
    @secret :crypto.hash(:sha256, "a ticket key for tests")
    @relay :binary.copy(<<0x11>>, 16)
    @room :binary.copy(<<7>>, 16)
    @certificate :binary.copy(<<9>>, 32)

    defp configured(extra \\ []) do
      config = [key_id: 3, secret: @secret] ++ extra
      Application.put_env(:quorum_control, Ticket, config)
      on_exit(fn -> Application.delete_env(:quorum_control, Ticket) end)
      %{3 => Ticket.public(@secret)}
    end

    test "with no key configured there is no ticket" do
      assert Ticket.issue(@room, @certificate, @relay) == {:error, :not_configured}
    end

    test "a ticket is good for thirty seconds for the room and the certificate asked for" do
      keys = configured()
      {:ok, ticket} = Ticket.issue(@room, @certificate, @relay, 1_000)

      assert {:ok, %{room: @room, fingerprint: @certificate, lifetime: 30, key_id: 3}} =
               Ticket.verify(ticket, keys, @relay, 1_000)

      assert Ticket.verify(ticket, keys, @relay, 1_029) |> elem(0) == :ok
      assert Ticket.verify(ticket, keys, @relay, 1_030) == {:error, :expired}
      assert Ticket.verify(ticket, keys, @relay, 989) == {:error, :not_yet_valid}
    end

    test "each ticket has an identifier of its own" do
      configured()
      {:ok, a} = Ticket.issue(@room, @certificate, @relay)
      {:ok, b} = Ticket.issue(@room, @certificate, @relay)
      assert binary_part(a, 80, 16) != binary_part(b, 80, 16)
    end

    test "another relay, another key and a changed byte are each refused" do
      keys = configured()
      {:ok, ticket} = Ticket.issue(@room, @certificate, @relay)
      now = System.system_time(:second)

      assert Ticket.verify(ticket, keys, :binary.copy(<<0x22>>, 16), now) == {:error, :wrong_relay}

      assert Ticket.verify(ticket, %{3 => Ticket.public(<<1::256>>)}, @relay, now) ==
               {:error, :signature}

      assert Ticket.verify(ticket, %{4 => Ticket.public(@secret)}, @relay, now) ==
               {:error, :unknown_key}

      <<head::binary-size(22), byte, rest::binary>> = ticket
      other = <<head::binary, Bitwise.bxor(byte, 1), rest::binary>>
      assert Ticket.verify(other, keys, @relay, now) == {:error, :signature}
    end

    test "a ticket names the relay it is given for" do
      keys = configured()
      other = :binary.copy(<<0x22>>, 16)
      {:ok, ticket} = Ticket.issue(@room, @certificate, other)
      now = System.system_time(:second)
      assert {:ok, %{relay: ^other}} = Ticket.verify(ticket, keys, other, now)
      assert Ticket.verify(ticket, keys, @relay, now) == {:error, :wrong_relay}
    end

    test "a ticket is never given for anything but a room, a certificate and a relay of the right size" do
      configured()
      assert_raise FunctionClauseError, fn -> Ticket.issue(@room, "short", @relay) end
      assert_raise FunctionClauseError, fn -> Ticket.issue("short", @certificate, @relay) end
      assert_raise FunctionClauseError, fn -> Ticket.issue(@room, @certificate, "short") end
    end
  end
end
