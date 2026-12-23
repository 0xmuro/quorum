# SPDX-License-Identifier: AGPL-3.0-only

defmodule QuorumControlWeb.HealthControllerTest do
  use QuorumControlWeb.ConnCase, async: true

  test "GET /healthz answers ok", %{conn: conn} do
    conn = get(conn, "/healthz")
    assert json_response(conn, 200) == %{"status" => "ok"}
  end

  test "an unknown path is a JSON 404, not a page", %{conn: conn} do
    conn = get(conn, "/nope")
    assert json_response(conn, 404)
  end
end
