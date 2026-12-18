# Bolster

![Bolster — fasten agents into the cluster](docs/assets/bolster-hero.jpg)

**Bolster — fasten agents into the cluster.**

Formerly **nauarchos** / **helmrail**.

Rust Kubernetes **operator**: always-on Hermes gateways plus classes, fleets,
sandboxes, and on-demand tasks. Clients (Hermes Desktop, laptop, mobile)
reconnect; work stays on the cluster. CLI ACP (Cursor, GitHub, Codex, Claude
Code, Antigravity, Hermes, …) is a class field, not a Coder workspace.

| Sibling | Role |
|---------|------|
| [tang](https://github.com/DataKnifeAI/tang) | Verify packs / skills (spine) |
| [inferge](https://github.com/DataKnifeAI/inferge) | RSI board + claim queue (intake) |
| [billet](https://github.com/DataKnifeAI/billet) | Local Hermes + vLLM stock |
| [hamon](https://github.com/DataKnifeAI/hamon) | Observe-only status board |
| **Bolster** | Hermes runtime + command plane |

Bolster **owns** the gateway pod (`nousresearch/hermes-agent`, Webapp 9120).
It does **not** install [hermeum/hermes-agent-operator](https://github.com/hermeum/hermes-agent-operator)
and does not create `HermesAgent` CRs. It **does** replace Coder and
`dkai-agent` as the agent worker plane.

## Goals

- **Always-on gateways** — Desktop / laptop / mobile are thin; the pod owns the session
- **Own the runtime** — StatefulSet, PVC, Service, Ingress from `Agent` / `AgentClass`
- **Scale** — many agents as first-class cluster resources
- **ACP** — Cursor (and other CLI ACP) as the model backend on a Hermes class
- **Intake** — Inferge claims become `AgentTask`s
- **Customization** — common options as typed CRD fields; escape hatch for advanced config
- **Self-hosting** — vLLM, Nous, xAI, or a subscription plugin
- **Sandboxing** — NetworkPolicy, RuntimeClass, egress templates
- **Direction** — assign to a warm gateway or spawn an ephemeral worker

## Why Rust

Intentional learning vehicle for DataKnife: `kube-rs` controllers, typed CRDs, and a small async control plane.

Rust is a fit here (memory-safe long-lived controllers, solid `kube` ecosystem). Tradeoff vs Go is slower scaffolding and fewer operator tutorials — acceptable for this project. See [docs/PLAN.md](docs/PLAN.md).

## Status

**Design bootstrap** — architecture and CRD sketch checked in; operator reconcile
loop not implemented yet. Optional Authentik OIDC is implemented as
`bolster-operator authentik-ensure` (public PKCE per Agent). First runtime
proof is `deploy/nprd-apps/` (Slice 0): the same StatefulSet the reconciler
will own, not a third-party operator.

GitHub `main` mirrors to [dk-raas/dkai/agents/bolster](https://gitlab.com/dk-raas/dkai/agents/bolster).
That pipeline publishes `library/bolster-operator` to Harbor and applies the
gateway overlay on nprd-apps.

## Quick map

```
Inferge / Desktop / kubectl
         │
         ▼
   Bolster operator (Rust / kube-rs)
         │
         ├── AgentClass      (model, acp, sandbox, deps, webapp)
         ├── Agent           (durable Hermes gateway)
         ├── AgentFleet      (desired capacity / director)
         ├── AgentTask       (assign or ephemeral)
         └── SandboxProfile  (network / runtime constraints)
         │
         ▼
   StatefulSet nousresearch/hermes-agent — gateway + Webapp :9120
```

## Docs

- [ARCHITECTURE.md](docs/ARCHITECTURE.md)
- [CLIENTS.md](docs/CLIENTS.md) — Desktop, gateway, ACP, Inferge, retired Coder / hermeum path
- [DIRECTOR.md](docs/DIRECTOR.md) — self-service chrome (`web/director.html`)
- [CRDS.md](docs/CRDS.md)
- [PLAN.md](docs/PLAN.md)

## License

Apache-2.0 · DataKnifeAI
