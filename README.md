# Bolster

![Bolster — fasten agents into the cluster](docs/assets/bolster-hero.jpg)

**Bolster — fasten agents into the cluster.**

Formerly **nauarchos** / **helmrail**.

Rust Kubernetes control plane for deploying and directing agents with declared dependencies, sandbox profiles, and on-demand workers.

| Sibling | Role |
|---------|------|
| [tang](https://github.com/DataKnifeAI/tang) | Verify packs / skills (spine) |
| [inferge](https://github.com/DataKnifeAI/inferge) | RSI board + warm workers |
| [billet](https://github.com/DataKnifeAI/billet) | Local Hermes + vLLM stock |
| [hamon](https://github.com/DataKnifeAI/hamon) | Observe-only status board |
| **Bolster** | Deploy + direct (command) |

Bolster does **not** replace [hermeum/hermes-agent-operator](https://github.com/hermeum/hermes-agent-operator). That operator provisions a single Hermes instance. Bolster sits above (and beside) runtime operators: classes, fleets, tasks, sandboxes, and dependency bundles.

## Goals

- **Scale** — many agents as first-class cluster resources
- **Customization** — common options as typed CRD fields; escape hatch for advanced config
- **Self-hosting** — point at in-cluster or network vLLM / OpenAI-compatible APIs
- **Ease of use** — presets (`AgentClass`) + thin instances
- **Sandboxing** — NetworkPolicy, RuntimeClass, egress templates, optional nested terminal backends
- **Direction** — a director that spins **sub-agents on demand** for tasks

## Why Rust

Intentional learning vehicle for DataKnife: `kube-rs` controllers, typed CRDs, and a small async control plane.

Rust is a fit here (memory-safe long-lived controllers, solid `kube` ecosystem). Tradeoff vs Go is slower scaffolding and fewer operator tutorials — acceptable for this project. See [docs/PLAN.md](docs/PLAN.md).

## Status

**Design bootstrap** — architecture and CRD sketch checked in; operator reconcile loop not implemented yet.

## Quick map

```
GitOps / kubectl / API
         │
         ▼
   Bolster operator (Rust / kube-rs)
         │
         ├── AgentClass      (presets: model, sandbox, deps)
         ├── Agent           (long-lived worker)
         ├── AgentFleet      (desired capacity / director)
         ├── AgentTask       (work unit → spawn/attach worker)
         └── SandboxProfile  (network / runtime constraints)
```

## Docs

- [ARCHITECTURE.md](docs/ARCHITECTURE.md)
- [CRDS.md](docs/CRDS.md)
- [PLAN.md](docs/PLAN.md)

## License

Apache-2.0 · DataKnifeAI
