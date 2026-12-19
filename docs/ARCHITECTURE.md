# Architecture

## Problem

We want an **agent ecosystem**, not a single-agent installer and not a Coder
workspace per job:

- Host **always-on Hermes gateways** on local Kubernetes so work continues
  when Desktop, laptop, or mobile disconnects
- Let those gateways speak **CLI ACP** (Cursor, GitHub, Codex, Claude Code,
  Antigravity, Hermes, …) without a second product
- Attach **dependencies** (inference, search, browser, secrets, volumes)
- **Direct** work from Inferge and from Desktop (`AgentTask`, `delegate_task`)
- Prefer **sandboxing** and **typed common options** on the CRD

Existing pieces cover slices of this:

| Component | Covers | Does not cover |
|-----------|--------|----------------|
| Billet | Local Hermes ↔ vLLM on a GPU host | Fleet, k8s lifecycle, tasks |
| Hamon | Observability / status board | Create or direct agents |
| Inferge | Issue board, triage, claim queue | Spawn / sandbox workers |
| Coder / `dkai-agent` | *(retired for agents)* | — |
| hermeum operator | Third-party `HermesAgent` controller | Not used here |

**Bolster** is the command **and** runtime operator for DataKnife agents. It
replaces Coder / `dkai-agent` as the worker plane. It **owns** the Hermes
gateway workload (StatefulSet, PVC `/opt/data`, Service, Ingress, Webapp
9120). It does not install or wrap `hermeum/hermes-agent-operator`.

See [CLIENTS.md](CLIENTS.md) for Desktop Machines, gateway persistence, and ACP.

## Design principles

1. **One operator for agents**
   - *Runtime* — how a Hermes gateway pod runs (image `nousresearch/hermes-agent`,
     sandbox, mounts, NetworkPolicy, Webapp)
   - *Command* — which agents exist, what work they take, when workers spawn
2. **Clients are thin** — Desktop / laptop / mobile reconnect to a gateway; they do not own jobs
3. **Classes over snowflakes** — `AgentClass` holds 80% of config; instances stay thin
4. **ACP is a class field** — not a runtime enum and not a Coder template
5. **Dependencies are resources** — declare bundles; the operator wires them
6. **Sandbox is a profile** — named, reusable, not ad-hoc annotations
7. **Escape hatch last** — typed fields first; `raw` overlays for power users
8. **Runtime adapters** — `hermes` (Bolster-owned Hermes gateway) and `custom`. No Hermeum child CR. No Coder adapter
9. **Intake via Inferge** — board and verify stay there; Bolster turns claims into tasks
10. **Observe via Hamon** — Bolster emits status; Hamon remains the board

## Logical components

```
Inferge board  ──claim──►  AgentTask
Desktop / Mobile ──chat / delegate──►  Agent (durable gateway)
                    │
                    ▼
              AgentClass (model, acp, sandbox, deps)
                    │
     ┌──────────────┼──────────────┐
     ▼              ▼              ▼
DependencyBundle  SandboxProfile  RuntimeAdapter
(vLLM, Cursor     (NP, RuntimeClass, (hermes → StatefulSet
 key, SearXNG)     egress)            | custom)
```

## Cluster shape (live + target)

- **Bolster operator** Deployment (Rust, `kube-rs`) — GitOps `operator.yaml`
- Director HTTP at `https://bolster.dataknife.net` (operator SSA Ingress,
  Traefik default wildcard). Chrome:
  [`web/director.html`](../web/director.html) ([DIRECTOR.md](DIRECTOR.md)).
  List / request / start-stop / delete / size mutate live STS (1-user until
  director SSO; default owner `lee`).
- CRDs in group `bolster.dataknife.ai` (provisional; reconcile is M1)
- Per durable agent (Slice 0 is GitOps STS; later from `Agent`): StatefulSet
  (`nousresearch/hermes-agent`, `gateway run`), PVC `/opt/data`, Service
  (Webapp 9120), Ingress/HTTPRoute, ServiceAccount, NetworkPolicy, Secret refs
- Optional Webapp OIDC: `Agent.spec.auth.mode: oidc` → one Authentik public
  PKCE application per Agent (not a shared login across gateways). Default
  `session-token` skips Authentik. One remaining human piece: Authentik API
  token for the operator, plus users that already exist on the IdP.
- Per task: assign to a warm gateway **or** ephemeral Job/Pod from the same class
- Per-space Ingress host is `<hash>.hermes.dataknife.net`; TLS
  `*.hermes.dataknife.net` (DNS-01). Overlay does not publish apex
  `hermes.dataknife.net`.
- GitOps: `deploy/` in this repo. GitHub `main` mirrors to
  `gitlab.com/dk-raas/dkai/agents/bolster`; GitLab CI applies Slice 0 onto
  **nprd-apps**. Do not install a Hermeum chart.

## Inference & dependencies

```yaml
# conceptual — see docs/CRDS.md
model:
  provider: custom   # vllm | openai | anthropic | cursor-subscription-directsdk | xai | …
  baseUrl: http://vllm.inference.svc:8000/v1
  name: hermes3:8b
acp:
  backend: none      # none | cursor | github | codex | claude-code | antigravity | hermes
dependencies:
  - name: cluster-vllm      # DependencyBundle
  - name: cursor-api-key
```

Bundles can mean: env injection only, sidecar, external Service reference, or PVC.

## Sandboxing model

Aligned with Hermes’ own guidance: **OS/cluster isolation is the real boundary**.

Bolster owns:

- NetworkPolicy templates (DNS + allowlisted CIDRs/namespaces/ports — including internal vLLM)
- RuntimeClass (gVisor / Kata when available)
- Dropped capabilities / non-root where the image allows
- Optional nested terminal backend for tool execution (later)

Hermes in-process approvals remain available via adapter config, but are not the primary control.

## What we deliberately defer

- Multi-cluster federation
- Full multi-tenant billing/quotas (start with namespace tenancy)
- Replacing Billet or Hamon
- Installing or wrapping `hermeum/hermes-agent-operator`
- Coder / `dkai-agent` / `dkai-hermes` as an agent host
- Building Inferge’s board or Hamon’s UI in this repo
- Optional third-party dashboards (Hermeum NL UI) — Desktop Machines is the client
