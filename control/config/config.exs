# SPDX-License-Identifier: AGPL-3.0-only

# Application configuration, loaded before dependencies.

# General.
import Config

config :quorum_control,
  generators: [timestamp_type: :utc_datetime]

# Endpoint.
config :quorum_control, QuorumControlWeb.Endpoint,
  url: [host: "localhost"],
  adapter: Bandit.PhoenixAdapter,
  render_errors: [
    formats: [json: QuorumControlWeb.ErrorJSON],
    layout: false
  ],
  pubsub_server: QuorumControl.PubSub

# Logger.
config :logger, :default_formatter,
  format: "$time $metadata[$level] $message\n",
  metadata: [:request_id]

# Jason for JSON.
config :phoenix, :json_library, Jason

# Keep last so environment files override the above.
import_config "#{config_env()}.exs"
