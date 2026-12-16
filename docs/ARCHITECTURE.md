# Architecture

## Problem

We want an **agent ecosystem**, not a single-agent installer and not a Coder
workspace per job:

- Host **always-on Hermes gateways** on local Kubernetes so work continues
  when Desktop, laptop, or mobile disconnects
- Let those gateways speak **CLI ACP** (Cursor, GitHub, Codex, Claude Code,
  Antigravity, Hermes, …) without a second operator
- Attach **dependencies** (inference, search, browser, secrets, volumes)
- **Direct** work from Inferge and from Desktop (`AgentTask`, `delegate_task`)
- Prefer **sandboxing** and **typed common options** on the CRD

Existing pieces cover slices of this:

| Component | Covers | Does not cover |
|-----------|--------|----------------|
| Billet | Local Hermes ↔ vLLM on a GPU host | Fleet, k8s lifecycle, tasks |
| Hamon | Observability / status board | Create or direct agents |
| Inferge | Issue board, triage, claim queue | Spawn / sandbox workers |
| hermes-agent-operator | One Hermes StatefulSet + config.raw | Fleet director, typed model/sandbox, ephemeral workers, Inferge |
| Coder / `dkai-agent` | *(retired for agents)* | — |

**Bolster** is the missing command layer. It does **not** replace Hermeum,
Inferge, Hamon, or Billet. It **does** replace Coder and `dkai-agent` as the
place agents run.

See [CLIENTS.md](CLIENTS.md) for Desktop Machines, gateway persistence, and ACP.

## Design principles

1. **Two planes**
   - *Runtime plane* — how an agent pod runs (image, sandbox, mounts, NetworkPolicy)
   - *Command plane* — which agents exist, what work they take, when workers spawn
2. **Clients are thin** — Desktop / laptop / mobile reconnect to a gateway; they do not own jobs
3. **Classes over snowflakes** — `AgentClass` holds 80% of config; instances stay thin
4. **ACP is a class field** — not a runtime enum and not a Coder template
5. **Dependencies are resources** — declare bundles; the operator wires them (don’t hide sidecars only in raw YAML)
6. **Sandbox is a profile** — named, reusable, not ad-hoc annotations
7. **Escape hatch last** — typed fields first; `raw` / unstructured overlays for power users
8. **Runtime adapters** — `hermes` (child `HermesAgent`) and `custom`. No Coder adapter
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
(vLLM, Cursor     (NP, RuntimeClass, (hermes → HermesAgent
 key, SearXNG)     egress)            | custom)
```

## Cluster shape (target)

- **Bolster operator** Deployment (Rust, `kube-rs`)
- CRDs in group `bolster.dataknife.ai` (provisional)
- Per durable agent: child `HermesAgent` (Hermeum), Service, Webapp Ingress/HTTPRoute, ServiceAccount, NetworkPolicy, Secret refs
- Per task: assign to a warm gateway **or** ephemeral Job/Pod from the same class
- Optional: director Service (HTTP/gRPC) for Inferge / non-GitOps task submit
- GitOps overlay home: `gitops-dev` (Hermeum chart + first gateway before M1)

## Inference & dependencies

Customization of “where it comes from”:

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
- Forking or rewriting hermes-agent-operator
- Coder / `dkai-agent` / `dkai-hermes` as an agent host
- Building Inferge’s board or Hamon’s UI in this repo

## Relation to a Rust rewrite of hermeum

Rewriting hermes-agent-operator in Rust is **out of scope**. The `runtime: hermes`
adapter:

1. Creates child `HermesAgent` CRs (reuse hermeum), or
2. Owns a minimal Hermes Pod spec itself

Prefer (1) until we outgrow it.
