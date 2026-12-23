# SPDX-License-Identifier: AGPL-3.0-only

defmodule QuorumControlWeb.ErrorJSONTest do
  use QuorumControlWeb.ConnCase, async: true

  test "renders 404" do
    assert QuorumControlWeb.ErrorJSON.render("404.json", %{}) == %{errors: %{detail: "Not Found"}}
  end

  test "renders 500" do
    assert QuorumControlWeb.ErrorJSON.render("500.json", %{}) ==
             %{errors: %{detail: "Internal Server Error"}}
  end
end
