# Build

Local and CI stay on the workspace `make ci` gate. Harbor images match
**freya-operator**: `cargo-chef` + `rust:1.89-bookworm` + distroless nonroot.

## Local

```
make ci          # fmt-check + clippy -D warnings + cargo test --locked
make release     # cargo build --workspace --release --locked
make run         # bolster-operator (director HTTP on :8080 if no kube)
```

`rust-toolchain.toml` is `stable` + rustfmt/clippy (GitHub Actions
`dtolnay/rust-toolchain@stable`). Do not copy that file into the Docker
planner/builder — rustup would download stable on top of `rust:1.89`.

## Image

```
make docker-build   # IMG ?= harbor.dataknife.net/library/bolster-operator:latest
```

GitLab `publish-operator` uses rootless buildkit with registry cache
(`:buildcache`). `CARGO_BUILD_JOBS` defaults to 2 (same cap as the GitLab
test job). `web/director.html` is baked at compile time (`include_str!`).

## GitLab test

The test image is `rust:1.89-bookworm`. `RUSTUP_TOOLCHAIN=1.89.0` keeps
`rust-toolchain.toml` from installing a second toolchain. The job already
unsets inherited `SSL_CERT_FILE` (Harbor host path) before cargo.

## Why not LTO / `target-cpu`

Sibling kube operators (freya-operator, palworld, windrose) ship thin
release binaries without workspace `[profile.release]` LTO. GitLab CPU is
capped at 2; LTO would lengthen every image publish for little operator
gain. Pulseblade uses chef `--locked` and `CARGO_BUILD_JOBS=2` — that is
the pattern copied here.
