# SPDX-License-Identifier: AGPL-3.0-only

import Config

# No server during tests.
config :quorum_control, QuorumControlWeb.Endpoint,
  http: [ip: {127, 0, 0, 1}, port: 4002],
  secret_key_base: String.duplicate("test-only-not-a-secret-", 4),
  server: false

# Only warnings and errors.
config :logger, level: :warning

# Plugs initialise at runtime for faster compilation.
config :phoenix, :plug_init_mode, :runtime

# Sorted query parameters in verified routes.
config :phoenix,
  sort_verified_routes_query_params: true

# Anyone may start a room; a public node uses a founder key file.
config :quorum_control, :founding, :open
