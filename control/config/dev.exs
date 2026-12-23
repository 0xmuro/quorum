# SPDX-License-Identifier: AGPL-3.0-only

import Config

# Development: no cache, debugging and code reloading.
config :quorum_control, QuorumControlWeb.Endpoint,
  # Loopback only; use `{0, 0, 0, 0}` to allow other machines.
  http: [ip: {127, 0, 0, 1}],
  check_origin: false,
  code_reloader: true,
  debug_errors: true,
  secret_key_base: String.duplicate("dev-only-not-a-secret-", 4),
  watchers: []

# For HTTPS in development, generate a certificate with `mix phx.gen.cert` and use an `https:` key.

# Development routes.
config :quorum_control, dev_routes: true

# No metadata or timestamps in development logs.
config :logger, :default_formatter, format: "[$level] $message\n"

# Deeper stacktraces in development only, as they are costly.
config :phoenix, :stacktrace_depth, 20

# Plugs initialise at runtime for faster compilation.
config :phoenix, :plug_init_mode, :runtime

# Anyone may start a room; a public node uses a founder key file.
config :quorum_control, :founding, :open
