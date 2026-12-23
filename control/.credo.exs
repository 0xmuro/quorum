# SPDX-License-Identifier: AGPL-3.0-only

%{
  configs: [
    %{
      name: "default",
      files: %{included: ["lib/", "test/", "config/"], excluded: []},
      strict: true,
      color: true
    }
  ]
}
