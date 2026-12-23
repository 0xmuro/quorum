# SPDX-License-Identifier: AGPL-3.0-only

defmodule QuorumControlWeb.HealthController do
  use QuorumControlWeb, :controller

  @doc "Liveness only; reveals nothing about rooms or users."
  def show(conn, _params), do: json(conn, %{status: "ok"})
end
