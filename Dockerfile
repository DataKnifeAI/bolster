# bolster-operator Harbor image (library/bolster-operator).
# Build: docker build -t harbor.dataknife.net/library/bolster-operator:local .
#
# Distroless nonroot (UID 65532) — same pattern as freya-operator / palworld.
# cargo-chef: cook workspace deps when Cargo.lock unchanged; HTML/src-only
# edits skip the cook layer. Stay on rust:1.89 — do not COPY rust-toolchain.toml
# (channel=stable + components) or rustup re-downloads on every planner rebuild.
# Do NOT add a `# syntax=docker/dockerfile:…` line (GitLab rootless buildkit).
#
# web/ is compile-time (include_str director.html). Copy it only on the final
# cargo build so chrome edits do not bust the dep layer.

FROM rust:1.89-bookworm AS chef
WORKDIR /src
RUN cargo install cargo-chef --locked --version 0.1.72

FROM chef AS planner
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS builder
ARG CARGO_BUILD_JOBS=2
ENV CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS} \
    CARGO_TERM_COLOR=always
COPY --from=planner /src/recipe.json recipe.json
RUN cargo chef cook --release --locked --recipe-path recipe.json
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY web ./web
RUN cargo build --release --locked -p bolster-operator

FROM gcr.io/distroless/cc-debian12:nonroot AS operator
COPY --from=builder /src/target/release/bolster-operator /usr/local/bin/bolster-operator
USER nonroot:nonroot
ENTRYPOINT ["/usr/local/bin/bolster-operator"]
