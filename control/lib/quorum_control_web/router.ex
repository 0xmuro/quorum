# SPDX-License-Identifier: AGPL-3.0-only

defmodule QuorumControlWeb.Router do
  use QuorumControlWeb, :router

  pipeline :api do
    plug :accepts, ["json"]
  end

  # Binary bodies: no `accepts` check, and access is still required.
  pipeline :blob do
    plug QuorumControlWeb.RequireAccess
  end

  scope "/", QuorumControlWeb do
    pipe_through :api

    get "/healthz", HealthController, :show
  end

  scope "/rooms/:room_id/welcomes", QuorumControlWeb do
    pipe_through :blob

    put "/:welcome_id", WelcomeController, :put
    get "/:welcome_id", WelcomeController, :take
  end
end
