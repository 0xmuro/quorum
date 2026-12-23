# SPDX-License-Identifier: AGPL-3.0-only
defmodule QuorumControlWeb.Pass do
  @moduledoc "A new room and its pass, as a client makes them."

  alias QuorumControl.{Access, RoomId}

  @spec new() :: {String.t(), String.t()}
  def new do
    pass = Base.url_encode64(:crypto.strong_rand_bytes(16), padding: false)
    {:ok, room, nil} = Access.room_for(pass)
    {pass, RoomId.to_text(room)}
  end

  @doc "A new closed room: pass, id and organizer proof."
  @spec closed() :: {String.t(), String.t(), String.t()}
  def closed do
    organizer = QuorumControl.Signer.key("organizer")
    access = :crypto.strong_rand_bytes(16)
    pass = Base.url_encode64(access <> organizer.public, padding: false)
    {:ok, room, _} = Access.room_for(pass)
    proof = QuorumControl.Signer.sign(organizer, QuorumControl.Delivery.host_message(room))
    {pass, RoomId.to_text(room), Base.encode64(proof)}
  end
end
