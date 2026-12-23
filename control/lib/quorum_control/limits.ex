# SPDX-License-Identifier: AGPL-3.0-only
defmodule QuorumControl.Limits do
  @moduledoc """
  All size, count and time limits of the control plane.

  Sizes clients must know (commit, Welcome, frame, call signals) are shared with Rust through
  `spec/limits.txt`; a test keeps them in step. The rest are server budgets.

  Override per node with `config :quorum_control, :limits, key: value`; changing a shared size
  also requires changing the file and clients.

  From measurements: a commit of an unrefreshed tree costs about 1 KiB per member, a Welcome 1.4
  to 5 KiB. Sized for groups of more than 3000 members: 8 MiB of commit covers about 7900 in
  the worst case, 64 MiB of Welcome about 12 800 with ML-DSA-44. The node total is
  `QuorumControl.Budget`.
  """

  @defaults [
    # Shared with clients (spec/limits.txt).
    max_commit_bytes: 8_388_608,
    max_welcome_bytes: 67_108_864,
    max_frame_bytes: 12_582_912,
    max_sdp_bytes: 65_536,
    max_candidate_bytes: 1_024,
    max_mid_bytes: 64,
    max_join_request_bytes: 16_384,
    max_signal_bytes: 69_632,
    max_batch_members: 100,
    # Socket heartbeat interval, and silence after which a client is gone.
    socket_heartbeat_ms: 10_000,
    socket_timeout_ms: 25_000,
    # From this many group members, newcomers are admitted one batch per interval, since each batch
    # is two commits every member receives.
    crowd_members: 50,
    admit_window_ms: 10_000,
    # A direct call has two members; a relayed one (`QuorumControl.Ticket`) up to eight, the slots
    # of a relay connection.
    max_call_members: 2,
    max_relay_call_members: 8,
    # Signals per member per window; a connection needs a description and a few candidates per
    # interface.
    signal_window_ms: 10_000,
    signals_per_window: 200,
    # Retained commits per room, limited by count and bytes.
    log_max_entries: 1_024,
    log_max_bytes: 67_108_864,
    # Unfetched Welcomes: single use, short-lived, bounded per room.
    welcome_ttl_ms: 600_000,
    welcome_max_count: 64,
    welcome_max_bytes_per_room: 134_217_728,
    # Cluster: how long a channel waits for the standby of a lost room, a room for its standby's
    # step, and before seeking a new standby.
    failover_wait_ms: 3_000,
    standby_timeout_ms: 2_000,
    standby_retry_ms: 1_000,
    # Relay door probe interval and unreachability before a room's relay is replaced; also the
    # reconnect interval of cluster nodes.
    relay_check_ms: 2_000,
    relay_down_ms: 10_000,
    cluster_connect_ms: 5_000,
    # How long a node waits to join its listed peers before serving anyway.
    cluster_join_ms: 10_000
  ]

  for {key, _default} <- @defaults do
    @doc "The `#{key}` limit."
    @spec unquote(key)() :: pos_integer()
    def unquote(key)(), do: fetch(unquote(key))
  end

  @doc """
  Maximum call members here: [`max_relay_call_members/0`] with a relay, else
  [`max_call_members/0`].
  """
  @spec call_members() :: pos_integer()
  def call_members do
    if QuorumControl.Ticket.configured?(), do: max_relay_call_members(), else: max_call_members()
  end

  @doc "Built-in values, for tests and documentation."
  @spec defaults() :: keyword(pos_integer())
  def defaults, do: @defaults

  @doc """
  Whether the limits fit together: the log holds a maximal commit, the Welcome budget a maximal
  Welcome, and a frame a maximal commit in base64.
  """
  @spec consistent?() :: boolean()
  def consistent? do
    commit = max_commit_bytes()
    base64 = div(commit + 2, 3) * 4

    log_max_bytes() >= commit and welcome_max_bytes_per_room() >= max_welcome_bytes() and
      max_frame_bytes() >= base64 + 4_096
  end

  defp fetch(key) do
    :quorum_control
    |> Application.get_env(:limits, [])
    |> Keyword.get(key, Keyword.fetch!(@defaults, key))
  end
end
