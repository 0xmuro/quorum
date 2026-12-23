# SPDX-License-Identifier: AGPL-3.0-only

# A longer timeout for expected messages on busy machines; absence checks keep theirs.
ExUnit.start(assert_receive_timeout: 2_000)
