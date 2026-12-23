# SPDX-License-Identifier: AGPL-3.0-only

import Config

# Forces TLS with HSTS; must be set at compile time.
config :quorum_control, QuorumControlWeb.Endpoint,
  force_ssl: [
    rewrite_on: [:x_forwarded_proto],
    exclude: [
      # Excluded hosts.
      hosts: ["localhost", "127.0.0.1"]
    ]
  ]

# No debug logs in production.
config :logger, level: :info

# Runtime settings are in config/runtime.exs.
