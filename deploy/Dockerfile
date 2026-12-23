# SPDX-License-Identifier: AGPL-3.0-only
# Images of a self-hosted Quorum built from these sources: targets `relay`, `edge` and `control`.
# Caddy and eturnal are used as published (deploy/compose.yaml). Base images are pinned by digest
# and builds follow lock files. Context: the repository root, filtered by Dockerfile.dockerignore.

FROM rust:1.100.1-slim-trixie@sha256:bdf548b9314415469f081d13981d641e7720fb716ca288af2006993cdf8fd819 AS rust
# The toolchain of rust-toolchain.toml without development components.
ENV RUSTUP_TOOLCHAIN=1.100.1
# Rejects the legacy builder, which checks no download checksum and ignores Dockerfile.dockerignore:
# only BuildKit supports `--mount`, and every target builds this stage.
RUN --mount=type=tmpfs,target=/tmp true
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY .cargo .cargo
COPY crates crates
COPY spec spec

FROM rust AS servers
RUN cargo build --locked --release -p quorum-relay -p quorum-edge

FROM rust AS wasm
RUN rustup target add wasm32-unknown-unknown
COPY scripts/build-wasm.sh scripts/
RUN scripts/build-wasm.sh --install-tool

FROM node:24-trixie-slim@sha256:fc3d17e5f2086c620cceb5410af6a7b1e44e6e3079865fbd991101784c896fe6 AS web
WORKDIR /src/apps/web
COPY apps/web/package.json apps/web/package-lock.json apps/web/.npmrc ./
RUN npm ci
COPY apps/web ./
COPY spec /src/spec
COPY --from=wasm /src/apps/web/src/lib/core/pkg src/lib/core/pkg
COPY --from=wasm /src/apps/web/src/lib/core/room-pkg src/lib/core/room-pkg
# `npm ci` runs no scripts (.npmrc), so the output of `prepare` is made here.
RUN npx svelte-kit sync && npm run build

# The project's Elixir version on the official OTP 29 image (no official image has both), verified
# by the published checksum.
FROM erlang:29-slim@sha256:750997bf21a2fd5d619fc739c7ef4655d6294754da862793b802715dbddc566d AS control-build
ADD --checksum=sha256:ca481510feb6dabc875bba43e44b25c7abafa53bd7a103639851b7aeace8a022 \
    https://github.com/elixir-lang/elixir/releases/download/v1.19.5/elixir-otp-28.zip /tmp/elixir.zip
RUN mkdir /opt/elixir && cd /opt/elixir && erl -noshell -eval \
    '{ok, _} = zip:unzip("/tmp/elixir.zip"), halt().' && chmod +x bin/* && rm /tmp/elixir.zip
ENV PATH=/opt/elixir/bin:$PATH MIX_ENV=prod LANG=C.UTF-8
# The image has no root certificates, needed by `mix`; taken from the pinned Rust image.
COPY --from=rust /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
WORKDIR /src/control
COPY control/mix.exs control/mix.lock ./
RUN mix local.hex --force && mix local.rebar --force && mix deps.get --only prod --check-locked
COPY control/config config
RUN mix deps.compile
COPY control/lib lib
RUN mix release

# Runtime on the build image, for the same OpenSSL and libc.
FROM erlang:29-slim@sha256:750997bf21a2fd5d619fc739c7ef4655d6294754da862793b802715dbddc566d AS control
COPY LICENSE /usr/share/licenses/quorum/LICENSE
COPY --from=control-build /src/control/_build/prod/rel/quorum_control /opt/quorum_control
USER 10001:10001
# No distribution, so no epmd on the host network. The filesystem is read-only: the release writes
# to /tmp, and no crash dump, which would hold secrets.
ENV LANG=C.UTF-8 HOME=/tmp RELEASE_TMP=/tmp RELEASE_DISTRIBUTION=none ERL_CRASH_DUMP_BYTES=0 \
    PHX_SERVER=true
CMD ["/opt/quorum_control/bin/quorum_control", "start"]

FROM debian:trixie-slim@sha256:faa19aad47c2bab02ff384beff2e98af8a452d6a089015a639b502e123d48979 AS relay
COPY LICENSE /usr/share/licenses/quorum/LICENSE
COPY --from=servers /src/target/release/quorum-relay /usr/local/bin/
USER 10001:10001
CMD ["quorum-relay"]

FROM debian:trixie-slim@sha256:faa19aad47c2bab02ff384beff2e98af8a452d6a089015a639b502e123d48979 AS edge
COPY LICENSE /usr/share/licenses/quorum/LICENSE
COPY --from=servers /src/target/release/quorum-edge /usr/local/bin/
COPY --from=web /src/apps/web/build /srv/web
ENV QUORUM_WEB_ROOT=/srv/web
USER 10001:10001
CMD ["quorum-edge"]
