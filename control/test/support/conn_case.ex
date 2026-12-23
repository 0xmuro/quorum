# SPDX-License-Identifier: AGPL-3.0-only

defmodule QuorumControlWeb.ConnCase do
  @moduledoc """
  Test case for connections, using `Phoenix.ConnTest`.
  """

  use ExUnit.CaseTemplate

  using do
    quote do
      # Default endpoint.
      @endpoint QuorumControlWeb.Endpoint

      # Connection helpers.
      import Plug.Conn
      import Phoenix.ConnTest
      import QuorumControlWeb.ConnCase
    end
  end

  setup _tags do
    {:ok, conn: Phoenix.ConnTest.build_conn()}
  end
end
