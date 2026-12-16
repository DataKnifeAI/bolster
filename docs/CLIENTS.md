# Clients, gateway, ACP

Bolster is the **command plane**. Clients never own work. A durable Hermes
**gateway** on the cluster does. When a laptop sleeps or a session moves to
phone, the gateway keeps running.

## Layers

```
Desktop / Laptop / Mobile / Inferge
        │  reconnect / claim / chat
        ▼
   Hermes Gateway (always-on Agent)     ← child HermesAgent (hermeum)
        │  ACP / plugins / tools
        ▼
   Backends: Cursor, GitHub, Codex, Claude Code,
             Antigravity, Hermes, xAI, vLLM, Nous
        ▲
        │  class / sandbox / task
   Bolster (command)     Inferge (board)     Hamon (observe)
```

| Layer | Product | Job |
|-------|---------|-----|
| Client | Hermes Desktop **Settings → Machines**, Webapp, phone | Attach, switch machine |
| Runtime | [hermeum/hermes-agent-operator](https://github.com/hermeum/hermes-agent-operator) `HermesAgent` | Gateway + PVC + Webapp / `hermes serve` |
| Command | **Bolster** | Class, fleet, task, sandbox, deps |
| Intake | [Inferge](https://github.com/DataKnifeAI/inferge) | Issues → board → claim → `AgentTask` |
| Observe | [Hamon](https://github.com/DataKnifeAI/hamon) | Status only; never steers |
| Inference | [Billet](https://github.com/DataKnifeAI/billet) / cluster vLLM / cloud | Model weights, not workers |

Hermeum’s UI (optional) writes `HermesAgent` CRs. Desktop **Machines** is the
*client* registry. Neither is Bolster.

## Durable Agent = gateway

An `Agent` is a long-lived gateway pod (`runtime: hermes` → child
`HermesAgent`). It must expose the Webapp / `hermes serve` path so Desktop can
add a **Remote machine** (HTTPS + session token or sign-in). Test must pass
HTTP **and** WebSocket `/api/ws`.

Clients:

- Hermes Desktop (multi-connection; one Primary; redial on drop)
- Another desktop or laptop against the same URL
- Mobile / browser against the same Webapp

Work continues if every client is gone (cron, Inferge tasks, `delegate_task`).

## ACP is a class field

CLI ACP (Cursor, GitHub Copilot CLI, Codex, Claude Code, Antigravity, Hermes)
is **not** a second control plane. The pod is still Hermes. Which CLI supplies
the model (or ACP server) lives on `AgentClass`:

```yaml
spec:
  runtime: hermes          # always the Hermes image / HermesAgent
  acp:
    backend: cursor        # none | cursor | github | codex | claude-code | antigravity | hermes
  model:
    provider: cursor-subscription-directsdk
  common:
    gateway:
      apiServer: true
      webapp: true
```

- `backend: none` + xAI / vLLM / Nous = local desktop default (keys or OAuth)
- `backend: cursor` + `CURSOR_API_KEY` (or catalog plugin) = Cursor **subscription as model**; Hermes keeps tools, memory, skills
- Do **not** set `runtime: cursor` — that was the Coder Cloud Agent path and is retired

Catalog plugins (`cursor-subscription-directsdk`, `cursor-acp`, Claude/Codex
equivalents) install on the gateway. Bolster injects secrets via
`DependencyBundle`; it does not vendor the plugins.

## Inferge

Inferge is the **board**. It does not spawn workspaces.

1. Issue / Idea → Ready
2. Worker claims (`GET /v1/jobs/claim` or board claim)
3. Bolster (later) materializes that claim as `AgentTask` (`mode: assign` to a
   warm gateway, or `ephemeral`)
4. Worker runs a turn, then `make verify` / tang; complete requires `verify_ok`

Until M4, a gateway-side script may claim Inferge jobs directly. The contract
is the same: Inferge never talks to Coder.

## Retired (agent path)

| Was | Replacement |
|-----|-------------|
| Coder workspace as agent host | Durable `Agent` (Hermes gateway) |
| `dkai-agent` (`agent worker start`) | ACP / plugin on the gateway class |
| `dkai-hermes` (Hermes in Coder) | Same `HermesAgent` Bolster already owns |
| Inferge `CODER_TOKEN` berth | Inferge claim → `AgentTask` |

Coder may remain in gitops-dev as a **human** CDE. It is not required for
agents and Bolster will not grow a Coder adapter.

## GitOps

Install the Hermeum operator and the first gateway via
[gitops-dev](https://github.com/DataKnifeAI/gitops-dev). rancher-deploy stays
cluster IaC. Bolster’s own Helm/kustomize lands at M5.
