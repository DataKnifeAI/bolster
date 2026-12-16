# Plan & milestones

## Codename

**Bolster** — fasten agents into the cluster (command plane).

Sibling names (current):

- **Billet** (was Coldberth) — local Hermes + vLLM stock
- **Hamon** (was Fleetshade) — observe-only board
- **Inferge** — RSI board + claim queue (intake, not workers)
- **Bolster** — deploy and direct the fleet

## Why Rust (and when not to)

**Use Rust** for this project:

- Learning goal is explicit and valid
- `kube-rs` is production-capable for CRD controllers
- Long-lived operator benefits from predictable memory behavior
- CRD types + async reconcile map cleanly to Rust

**Do not** choose Rust expecting it to unlock fleet features — those are product
design. If delivery pressure ever outweighs learning, a Go sidecar/adapter is
fine; the CRD API stays the contract.

## Success criteria (north star)

1. Apply an `AgentClass` + `Agent` and get a sandboxed **Hermes gateway**
   (child `HermesAgent`) with Webapp reachable from Hermes Desktop
   **Settings → Machines**
2. Common options (model, **ACP backend**, sandbox, dependency bundles) are
   **typed CRD fields**
3. Submit an `AgentTask` (kubectl, Inferge claim, or Desktop delegate) and
   either assign a warm gateway or get an **ephemeral worker** that terminates
4. Point model traffic at **vLLM, Nous, xAI, or a Cursor (etc.) subscription
   plugin** without editing opaque blobs
5. Hamon can read Bolster status (labels/conditions) without a special protocol v1
6. Work continues when every client is disconnected
7. **No Coder / `dkai-agent` / `dkai-hermes`** on the agent path

## Milestones

### M0 — Bootstrap (done)

- [x] Repository, Apache-2.0 license, README
- [x] Architecture + CRD sketch
- [x] Rust workspace skeleton (`bolster-crd`, `bolster-operator`)
- [x] Makefile + CI (lint/test workflows, `make ci`)
- [x] North star: gateway + ACP + Inferge intake; Coder retired for agents
      ([CLIENTS.md](CLIENTS.md))

### Slice 0 — GitOps gateway (before M1 code)

Prove the runtime without Bolster reconcile:

- [ ] Hermeum operator + one `HermesAgent` overlay in
      [gitops-dev](https://github.com/DataKnifeAI/gitops-dev)
- [ ] Webapp published (HTTPS + sign-in); Desktop **Remote machine** Test passes
      HTTP and WebSocket
- [ ] Laptop closed: cron / session on the gateway continues
- [ ] Optional: `CURSOR_API_KEY` + `cursor-subscription-directsdk` (or xAI) on
      that instance

### Slice 1 — Inferge on the gateway

- [ ] Warm gateway claims Inferge jobs (`make verify` / tang)
- [ ] Inferge Coder client / `CODER_*` unused on the agent path
- [ ] Document mapping: claim → future `AgentTask`

### M1 — CRDs + empty reconciler

- [ ] Generate/install CRDs (`AgentClass`, `Agent`, `SandboxProfile`, `DependencyBundle`)
- [ ] Typed `acp.backend` and `common.gateway.webapp` on the class
- [ ] Operator watches resources; status `Phase=Pending` stub
- [ ] `cargo test` + kind/k3d smoke (apply CRDs)

### M2 — Durable agent from class

- [ ] `Agent` references `AgentClass`
- [ ] Create ServiceAccount + NetworkPolicy from `SandboxProfile`
- [ ] Create Pod/Deployment for `runtime: custom` (echo/sleep image first)
- [ ] Model env injection from typed `model.*` fields

### M3 — Hermes adapter (reuse, don’t rewrite)

- [ ] `runtime: hermes` creates/owns a child `HermesAgent`
- [ ] Webapp / Ingress or HTTPRoute from `common.gateway`
- [ ] Wire `baseUrl` or secret bundles (vLLM, Cursor key, xAI)
- [ ] Document Billet as out-of-cluster inference option

### M4 — Fleet + on-demand tasks

- [ ] `AgentFleet` desired replicas / pool
- [ ] `AgentTask` assign-to-gateway **or** ephemeral Job from class
- [ ] Inferge (or director HTTP) can create tasks
- [ ] TTL, retries, result status on the task
- [ ] Basic RBAC so a director SA can create tasks only

### M5 — Dependency bundles + UX

- [ ] Bundles: secret/env, sidecar (SearXNG-like), external service ref
- [ ] Example presets: `hermes-vllm-cluster`, `hermes-gateway-cursor`, `hermes-xai`
- [ ] Helm chart or kustomize install
- [ ] Hamon integration notes (label contract)

### Later

- Admission validation webhook
- gVisor/Kata RuntimeClass profiles
- Director HTTP API (Inferge / non-GitOps task submit)
- Multi-namespace tenancy controls
- Optional Hermeum dashboard beside GitOps (not required for Desktop)

## Non-goals (near term)

- Rust rewrite of hermeum
- Coder workspace adapter, `dkai-agent`, `dkai-hermes`
- Replacing Billet install scripts
- Building Hamon or Inferge inside this repo
- Perfect multi-tenant SaaS
- A new DataKnife Hermes-operator repo

## Review checklist

When reviewing this bootstrap, confirm:

1. Positioning vs Billet / Hamon / Inferge / hermeum
2. Coder / `dkai-agent` **out** of the agent path
3. CRD split (class / agent / fleet / task / sandbox / deps) + `acp` / `webapp`
4. Hermes via child `HermesAgent` vs owning Pods day one
5. Rust learning pace vs M1–M2 scope
6. API group name: `bolster.dataknife.ai` (provisional)
