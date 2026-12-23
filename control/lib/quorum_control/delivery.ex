# SPDX-License-Identifier: AGPL-3.0-only

defmodule QuorumControl.Delivery do
  @moduledoc """
  Who may advance a room (modelled in `formal/delivery.spthy`).

  Commits are encrypted, so the server cannot judge them, and room passes are held by non-members
  too. Each group epoch has a signing key members derive from the group; the server keeps the
  current public key, accepts a commit only signed with it, and takes the next key from the
  signature. Welcomes are stored under the current key. The server learns that a member sent
  something, not which.

  The signed messages are fixed here, in `quorum-mls::delivery` and in
  `spec/test-vectors/delivery.json`.
  """

  @claim "quorum claim v1"
  @commit "quorum commit v1"
  @welcome "quorum welcome v1"
  @gate "quorum gate v1"
  @ticket_request "quorum relay ticket request v1"
  @put_out "quorum put out v1"
  @host "quorum host v1"

  @type key :: <<_::256>>
  @type signature :: <<_::512>>

  @doc """
  Signed bytes of a relay ticket request: room, epoch and connection certificate.
  """
  @spec ticket_request_message(binary(), non_neg_integer(), binary()) :: binary()
  def ticket_request_message(<<room::binary-16>>, epoch, <<fingerprint::binary-32>>),
    do: <<@ticket_request, room::binary, epoch::64, fingerprint::binary>>

  @doc """
  Signed bytes of a request to remove server member `member`, already removed from the group.
  """
  @spec put_out_message(binary(), non_neg_integer(), pos_integer()) :: binary()
  def put_out_message(<<room::binary-16>>, epoch, member),
    do: <<@put_out, room::binary, epoch::64, member::32>>

  @doc "Signed bytes of a room claim."
  @spec claim_message(binary(), non_neg_integer(), key()) :: binary()
  def claim_message(<<room::binary-16>>, epoch, <<key::binary-32>>),
    do: <<@claim, room::binary, epoch::64, key::binary>>

  @doc "Signed bytes of a commit submission; `digest` is the SHA-256 of the commit."
  @spec commit_message(binary(), non_neg_integer(), key(), binary()) :: binary()
  def commit_message(<<room::binary-16>>, from_epoch, <<next::binary-32>>, <<digest::binary-32>>),
    do: <<@commit, room::binary, from_epoch::64, next::binary, digest::binary>>

  @doc "Signed bytes of a stored Welcome; `digest` is its SHA-256."
  @spec welcome_message(binary(), non_neg_integer(), binary(), binary()) :: binary()
  def welcome_message(<<room::binary-16>>, epoch, <<id::binary-16>>, <<digest::binary-32>>),
    do: <<@welcome, room::binary, epoch::64, id::binary, digest::binary>>

  @doc "Signed bytes of a request to hold newcomers."
  @spec gate_message(binary(), non_neg_integer()) :: binary()
  def gate_message(<<room::binary-16>>, epoch), do: <<@gate, room::binary, epoch::64>>

  @doc """
  Signed bytes proving the organizer of a closed room, also fixed in `quorum-invite` and
  `spec/test-vectors/invitation.json`.
  """
  @spec host_message(binary()) :: binary()
  def host_message(<<room::binary-16>>), do: <<@host, room::binary>>

  @doc "Digest of a commit or Welcome, taken outside the room process."
  @spec digest(binary()) :: binary()
  def digest(blob), do: :crypto.hash(:sha256, blob)

  @doc "Verifies `signature` over `message` by `key`; malformed input is false."
  @spec signed?(binary(), term(), term()) :: boolean()
  def signed?(message, <<signature::binary-64>>, <<key::binary-32>>) do
    :crypto.verify(:eddsa, :none, message, signature, [key, :ed25519])
  rescue
    # Not a curve point.
    ErlangError -> false
  end

  def signed?(_message, _signature, _key), do: false
end
