# Plan & milestones

## Codename

**Bolster** — fasten agents into the cluster (command + Hermes runtime).

Sibling names (current):

- **Billet** (was Coldberth) — local Hermes + vLLM stock
- **Hamon** (was Fleetshade) — observe-only board
- **Inferge** — RSI board + claim queue (intake, not workers)
- **Bolster** — deploy the gateway and direct the fleet

## Why Rust (and when not to)

**Use Rust** for this project:

- Learning goal is explicit and valid
- `kube-rs` is production-capable for CRD controllers
- Long-lived operator benefits from predictable memory behavior
- CRD types + async reconcile map cleanly to Rust
- The Hermes **runtime** (StatefulSet / PVC / Ingress) lives in this operator,
  not in a third-party chart

**Do not** choose Rust expecting it to unlock fleet features — those are product
design. If delivery pressure ever outweighs learning, a Go sidecar/adapter is
fine; the CRD API stays the contract.

## Success criteria (north star)

1. Apply an `AgentClass` + `Agent` and get a sandboxed **Hermes gateway**
   (Bolster-owned StatefulSet, image `nousresearch/hermes-agent`) with Webapp
   reachable from Hermes Desktop **Settings → Machines**
2. Common options (model, **ACP backend**, sandbox, dependency bundles) are
   **typed CRD fields**
3. Submit an `AgentTask` (kubectl, Inferge claim, or Desktop delegate) and
   either assign a warm gateway or get an **ephemeral worker** that terminates
4. Point model traffic at **vLLM, Nous, xAI, or a Cursor (etc.) subscription
   plugin** without editing opaque blobs
5. Hamon can read Bolster status (labels/conditions) without a special protocol v1
6. Work continues when every client is disconnected
7. **No Coder / `dkai-agent` / `dkai-hermes`** on the agent path
8. **No `HermesAgent` / hermeum operator** on the agent path

## Milestones

### M0 — Bootstrap (done)

- [x] Repository, Apache-2.0 license, README
- [x] Architecture + CRD sketch
- [x] Rust workspace skeleton (`bolster-crd`, `bolster-operator`)
- [x] Makefile + CI (lint/test workflows, `make ci`)
- [x] North star: gateway + ACP + Inferge intake; Coder retired for agents
      ([CLIENTS.md](CLIENTS.md))
- [x] Runtime owned here, not via child `HermesAgent`

### Slice 0 — GitOps gateway (before M1 code)

Prove the **same objects** the operator will later reconcile. No Hermeum chart.

- [x] `deploy/nprd-apps/` in this repo: Namespace, ConfigMap, StatefulSet
      (`nousresearch/hermes-agent`, `gateway run`), PVC, Service 9120, Traefik Ingress
- [x] GitHub `main` → GitLab `dk-raas/dkai/agents/bolster` → Harbor operator image
      + `kubectl apply -k deploy/nprd-apps` on **nprd-apps**
- [x] Webapp published (HTTPS); Desktop **Remote machine** uses session token
      or space `/login`. Human WebSocket Test is still a laptop check.
- [ ] Laptop closed: cron / session on the gateway continues (human)
- [x] Optional: xAI OAuth SuperGrok on Slice 0 (`xai-oauth`, not Cursor key)

### Director chrome

Approved UI in [`web/director.html`](../web/director.html). Operator serves it
at https://bolster.dataknife.net. Chrome is inspect packs + Audit/Fleet. List /
request / start-stop / delete / size hit live STS (1-user `lee` until director
SSO).

- [x] Spaces / Models / Audit / Fleet chrome, Authentik Sign in / Log out
- [x] Identity: display **Hermes \<hash\>**, slug `hermes-<hash>`, host `<hash>.hermes.dataknife.net`
- [x] Operator Certificate `*.hermes.dataknife.net` (Let's Encrypt DNS-01)
- [x] Director HTTP at `https://bolster.dataknife.net` (operator-owned Ingress)
- [x] List live STS; request / toggle / delete / size against cluster (1-user)
- [x] Director Authentik app (group-gated; operator-owned slug `bolster`, PKCE session)
- [x] Request space clones STS + hash Ingress + `{name}-config` (1-user `lee`)
- [x] Overlay Slice 0 STS is clone template (`replicas: 0`); no apex Ingress
- [x] Request space / extra-space reconcile ensures Authentik OIDC (`hermes-<hash>`) and writes `dashboard.oauth.self_hosted` (1-user `lee`; no Agent CR)
- [x] Delete space drops Authentik application + OAuth2 provider (best-effort; not overlay leftover `hermes`)
- [ ] Request space creates `Agent` CR (SSO bind is operator Authentik ensure above)

### Slice 1 — Inferge on the gateway

- [ ] Warm gateway claims Inferge jobs (`make verify` / tang)
- [ ] Inferge Coder client / `CODER_*` unused on the agent path
- [ ] Document mapping: claim → future `AgentTask`

### M1 — CRDs + empty reconciler

- [ ] Generate/install CRDs (`AgentClass`, `Agent`, `SandboxProfile`, `DependencyBundle`)
- [ ] Typed `acp.backend` and `common.gateway.webapp` on the class
- [x] Optional `Agent.spec.auth` (`session-token` | `oidc`) + Authentik ensure
      client (`bolster-operator authentik-ensure`). Public PKCE, never empty
      `grant_types`. Watch/reconcile still pending.
- [ ] Operator watches resources; status `Phase=Pending` stub
- [ ] `cargo test` + kind/k3d smoke (apply CRDs)

### M2 — Durable agent from class

- [ ] `Agent` references `AgentClass`
- [ ] Create ServiceAccount + NetworkPolicy from `SandboxProfile`
- [ ] Create Pod/Deployment for `runtime: custom` (echo/sleep image first)
- [ ] Model env injection from typed `model.*` fields

### M3 — Hermes runtime (owned)

- [ ] `runtime: hermes` creates/owns StatefulSet + PVC `/opt/data` + Service 9120
- [ ] ConfigMap (webapp `public_url`, trusted proxies) + envFrom secret
- [x] When extra-space Request / reconcile runs, ensure Authentik app and write
      `dashboard.oauth.self_hosted` (issuer, client_id, scopes). Agent CR path still pending.
- [ ] Ingress or HTTPRoute from `common.gateway`
- [ ] Wire `baseUrl` or secret bundles (vLLM, Cursor key, xAI)
- [ ] Document Billet as out-of-cluster inference option
- [ ] Slice 0 GitOps manifests become the operator’s desired spec (delete hand-rolled copies)

### M4 — Fleet + on-demand tasks

- [ ] `AgentFleet` desired replicas / pool
- [ ] `AgentTask` assign-to-gateway **or** ephemeral Job from class
- [ ] Inferge (or director HTTP) can create tasks
- [ ] TTL, retries, result status on the task
- [ ] Basic RBAC so a director SA can create tasks only

### M5 — Dependency bundles + UX

- [ ] Bundles: secret/env, sidecar (SearXNG-like), external service ref
- [ ] Example presets: `hermes-vllm-cluster`, `hermes-gateway-cursor`, `hermes-xai`
- [ ] Helm chart or kustomize install of the **operator**
- [ ] Hamon integration notes (label contract)

### Later

- Admission validation webhook
- gVisor/Kata RuntimeClass profiles
- Director SSO (HTTP + STS mutations exist as 1-user `lee` until then)
- Multi-namespace tenancy controls

## Non-goals (near term)

- Installing or wrapping `hermeum/hermes-agent-operator` / `HermesAgent` CRs
- Coder workspace adapter, `dkai-agent`, `dkai-hermes`
- Replacing Billet install scripts
- Building Hamon or Inferge inside this repo
- Perfect multi-tenant SaaS
- A sibling DataKnife Hermes-operator repo (this repo **is** that operator)

## Review checklist

When reviewing this bootstrap, confirm:

1. Positioning vs Billet / Hamon / Inferge — Bolster owns the Hermes pod
2. Coder / `dkai-agent` **and** hermeum **out** of the agent path
3. CRD split (class / agent / fleet / task / sandbox / deps) + `acp` / `webapp`
4. Slice 0 objects match M3 (`StatefulSet`, not `HermesAgent`)
5. Rust learning pace vs M1–M3 scope
6. API group name: `bolster.dataknife.ai` (provisional)
