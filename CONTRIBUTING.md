# Contributing

Issues with a clear way to reproduce are welcome.

**Code contributions are not accepted yet.** The project intends to use a Contributor License
Agreement, so that apps built from it can also be published in application stores, and neither its
text nor a way to sign it exists. Until then, please open an issue instead of a pull request.

## Working on the code

```sh
./scripts/check-all.sh
```

runs every gate. The dependency checks in it need the network, `cargo-deny` and `cargo-audit`;
`--offline` leaves them out. There is one script per part: `check-rust.sh`, `check-control.sh`,
`check-web.sh`.

The rules the code follows:

- A change of behaviour comes with a test that fails without it.
- No cryptographic primitive of our own, and no classical-only choice where the policy asks for a
  hybrid one.
- Everything that comes from outside has a size limit and never reaches a panic. A new parser gets
  a fuzz target and, where two languages read the same bytes, a shared test vector.
- No key, ticket, token, password or invitation link in a log or an error.
- No `unsafe`, no `'unsafe-inline'` or `'unsafe-eval'` in the page's policy, no resources from
  other hosts.
- Every source file starts with `SPDX-License-Identifier: AGPL-3.0-only`.

Code, comments and commit messages are in English.
