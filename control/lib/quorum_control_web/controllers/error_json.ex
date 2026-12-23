# SPDX-License-Identifier: AGPL-3.0-only

defmodule QuorumControlWeb.ErrorJSON do
  @moduledoc """
  Renders JSON errors for the endpoint.
  """

  # Add clauses to customise a status code.

  # The status message from the template name: "404.json" gives "Not Found".
  def render(template, _assigns) do
    %{errors: %{detail: Phoenix.Controller.status_message_from_template(template)}}
  end
end
