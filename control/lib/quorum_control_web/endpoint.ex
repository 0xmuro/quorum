# SPDX-License-Identifier: AGPL-3.0-only

defmodule QuorumControlWeb.Endpoint do
  use Phoenix.Endpoint, otp_app: :quorum_control

  # Signalling socket, opened only with a room pass from the WebSocket protocol header
  # (`auth_token`). `check_origin` comes from config/runtime.exs. The frame limit equals
  # `max_frame_bytes` of spec/limits.txt (tested): commits travel here in base64, Welcomes over
  # HTTP. A browser silent for `socket_timeout_ms` is gone; it speaks every `socket_heartbeat_ms`.
  socket "/socket", QuorumControlWeb.UserSocket,
    websocket: [max_frame_size: 12_582_912, compress: false, timeout: 25_000],
    longpoll: false,
    auth_token: true

  if code_reloading? do
    plug Phoenix.CodeReloader
  end

  plug Plug.RequestId
  plug Plug.Telemetry, event_prefix: [:phoenix, :endpoint]

  # Bodies are bounded to small JSON documents.
  plug Plug.Parsers,
    parsers: [:json],
    pass: ["application/json", "application/octet-stream"],
    length: 65_536,
    json_decoder: Phoenix.json_library()

  plug Plug.Head
  plug QuorumControlWeb.Router
end
