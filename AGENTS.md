# AGENTS

Cursor agent guidance lives in `.cursor/rules/` (org common rule plus any project overrides).

Rust Kubernetes operator: Hermes gateway runtime (StatefulSet, Webapp 9120) plus command plane (ACP, Inferge tasks). Not hermeum. Coder is not the agent host.

`make ci` is fmt + clippy `-D warnings` + tests (`--locked`). Harbor image is cargo-chef on `rust:1.89` then distroless — do not COPY `rust-toolchain.toml` into the Docker planner. See [docs/BUILD.md](docs/BUILD.md). Director chrome: [docs/DIRECTOR.md](docs/DIRECTOR.md).
