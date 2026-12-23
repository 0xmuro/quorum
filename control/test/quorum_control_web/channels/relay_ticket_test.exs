# SPDX-License-Identifier: AGPL-3.0-only

defmodule QuorumControlWeb.RelayTicketTest do
  @moduledoc "Only a member of the current epoch gets a relay ticket."
  # Changes the application environment, so not async.
  use ExUnit.Case, async: false

  import Phoenix.ChannelTest

  alias QuorumControl.{Delivery, Signer, Ticket}
  alias QuorumControlWeb.{Pass, RoomChannel, UserSocket}

  @endpoint QuorumControlWeb.Endpoint

  @secret :crypto.hash(:sha256, "a ticket key for the channel tests")
  @relay :binary.copy(<<0x11>>, 16)
  @certificate :crypto.hash(:sha256, "the certificate of a browser")

  setup do
    Application.put_env(:quorum_control, Ticket, key_id: 3, secret: @secret)
    Application.put_env(:quorum_control, QuorumControl.Relays, [%{id: @relay, door: nil}])

    on_exit(fn ->
      Application.delete_env(:quorum_control, Ticket)
      Application.delete_env(:quorum_control, QuorumControl.Relays)
    end)

    %{keys: %{3 => Ticket.public(@secret)}}
  end

  # A claimed room with a member's channel (first epoch, key `Signer.key()`).
  defp room do
    {pass, text} = Pass.new()
    {:ok, id} = QuorumControl.RoomId.parse(text)
    {:ok, socket} = connect(UserSocket, %{}, connect_info: %{auth_token: pass})
    {:ok, _reply, channel} = subscribe_and_join(socket, RoomChannel, "room:" <> text, %{})
    ref = push(channel, "claim", Signer.claim_fields(id))
    assert_reply ref, :ok
    {id, channel}
  end

  defp request(room, epoch, key, fingerprint \\ @certificate) do
    signature = Signer.sign(key, Delivery.ticket_request_message(room, epoch, fingerprint))

    %{
      "epoch" => epoch,
      "fingerprint" => Base.encode64(fingerprint),
      "signature" => Base.encode64(signature)
    }
  end

  test "a member of the epoch is given a ticket for the room and its own certificate", %{keys: keys} do
    {id, channel} = room()
    ref = push(channel, "relay_ticket", request(id, 0, Signer.key()))
    assert_reply ref, :ok, %{ticket: text, relay: relay}
    assert relay == Base.encode16(@relay, case: :lower)

    {:ok, ticket} = Base.url_decode64(text, padding: false)
    now = System.system_time(:second)
    assert {:ok, %{room: ^id, fingerprint: @certificate}} = Ticket.verify(ticket, keys, @relay, now)
    refute String.contains?(text, "=")
  end

  test "neither the ticket nor what is asked for it is ever written to the log", %{keys: _} do
    previous = Logger.level()
    Logger.configure(level: :debug)
    on_exit(fn -> Logger.configure(level: previous) end)

    log =
      ExUnit.CaptureLog.capture_log([level: :debug], fn ->
        {id, channel} = room()
        asked = request(id, 0, Signer.key())
        ref = push(channel, "relay_ticket", asked)
        assert_reply ref, :ok, %{ticket: text}
        send(self(), {:done, text, asked})
      end)

    assert_received {:done, text, asked}

    # A silent log would prove nothing, so the socket connection must appear (channels log neither
    # joins nor payloads, `lib/quorum_control_web.ex`).
    assert log =~ "CONNECTED TO", "the test does not see the log of Phoenix"

    for secret <- [text, asked["signature"], asked["fingerprint"]] do
      refute String.contains?(log, secret), "the log holds #{String.slice(secret, 0, 12)}..."
    end
  end

  test "one who holds the pass and not the key of the epoch is given none" do
    {id, channel} = room()
    ref = push(channel, "relay_ticket", request(id, 0, Signer.key("someone who only has the link")))
    assert_reply ref, :error, %{reason: "bad_signature"}
  end

  test "a request of another epoch, another room or another certificate is not one for this" do
    {id, channel} = room()
    {other, _} = room()

    ref = push(channel, "relay_ticket", request(id, 1, Signer.key()))
    assert_reply ref, :error, %{reason: "bad_signature"}

    ref = push(channel, "relay_ticket", request(other, 0, Signer.key()))
    assert_reply ref, :error, %{reason: "bad_signature"}

    # Signed for one certificate, requested for another.
    wrong = %{
      request(id, 0, Signer.key())
      | "fingerprint" => Base.encode64(:crypto.hash(:sha256, "another"))
    }

    ref = push(channel, "relay_ticket", wrong)
    assert_reply ref, :error, %{reason: "bad_signature"}
  end

  test "a room that no one holds yet gives no ticket" do
    {pass, text} = Pass.new()
    {:ok, id} = QuorumControl.RoomId.parse(text)
    {:ok, socket} = connect(UserSocket, %{}, connect_info: %{auth_token: pass})
    {:ok, _reply, channel} = subscribe_and_join(socket, RoomChannel, "room:" <> text, %{})
    ref = push(channel, "relay_ticket", request(id, 0, Signer.key()))
    assert_reply ref, :error, %{reason: "unclaimed"}
  end

  test "with no relay configured the answer says so, after the signature was judged" do
    {id, channel} = room()
    Application.delete_env(:quorum_control, Ticket)
    ref = push(channel, "relay_ticket", request(id, 0, Signer.key()))
    assert_reply ref, :error, %{reason: "no_relay"}
  end

  test "a request that is not well formed is refused whole" do
    {id, channel} = room()
    good = request(id, 0, Signer.key())

    for bad <- [
          Map.delete(good, "fingerprint"),
          %{good | "fingerprint" => Base.encode64("short")},
          %{good | "fingerprint" => "not base 64 !"},
          %{good | "signature" => 5},
          %{good | "epoch" => -1},
          %{good | "epoch" => "0"}
        ] do
      ref = push(channel, "relay_ticket", bad)
      assert_reply ref, :error, %{reason: reason}
      assert reason in ["bad_payload", "bad_request"]
    end
  end
end
