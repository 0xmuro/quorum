# SPDX-License-Identifier: AGPL-3.0-only

defmodule QuorumControlWeb do
  @moduledoc """
  Web layer entry point: `use QuorumControlWeb, :router | :channel | :controller`.

  Keep quoted blocks to imports, uses and aliases. A JSON and WebSocket API only: no HTML, cookies
  or static files (`apps/web` builds the client, `quorum-edge` serves it).
  """

  def router do
    quote do
      use Phoenix.Router, helpers: false
      import Plug.Conn
      import Phoenix.Controller
    end
  end

  def channel do
    quote do
      # Payloads hold descriptions with addresses and MLS messages, which Phoenix would log by
      # default.
      use Phoenix.Channel, log_join: false, log_handle_in: false
    end
  end

  def controller do
    quote do
      use Phoenix.Controller, formats: [:json]
      import Plug.Conn
    end
  end

  defmacro __using__(which) when is_atom(which) do
    apply(__MODULE__, which, [])
  end
end
