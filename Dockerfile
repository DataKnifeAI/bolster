# Operator image. Serves director HTTP; kube SSA owns Service/Ingress.
FROM rust:1.89-bookworm AS builder
WORKDIR /src
COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY crates ./crates
COPY web ./web
RUN cargo build --release -p bolster-operator

FROM gcr.io/distroless/cc-debian12:nonroot
COPY --from=builder /src/target/release/bolster-operator /usr/local/bin/bolster-operator
USER nonroot:nonroot
ENTRYPOINT ["/usr/local/bin/bolster-operator"]
