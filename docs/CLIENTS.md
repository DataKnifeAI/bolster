# Clients, gateway, ACP

Bolster is the **command plane and the Hermes runtime**. Clients never own
work. A durable Hermes **gateway** on the cluster does. When a laptop sleeps
or a session moves to phone, the gateway keeps running.

## Layers

```
Desktop / Laptop / Mobile / Inferge
        │  reconnect / claim / chat
        ▼
   Hermes Gateway (always-on Agent)     ← Bolster StatefulSet
        │  ACP / plugins / tools
        ▼
   Backends: Cursor, GitHub, Codex, Claude Code,
             Antigravity, Hermes, xAI, vLLM, Nous
        ▲
        │  class / sandbox / task
   Bolster (runtime + command)     Inferge (board)     Hamon (observe)
```

| Layer | Product | Job |
|-------|---------|-----|
| Client | Hermes Desktop **Settings → Machines**, Webapp, phone | Attach, switch machine |
| Runtime + command | **Bolster** | Gateway pod, class, fleet, task, sandbox, deps |
| Intake | [Inferge](https://github.com/DataKnifeAI/inferge) | Issues → board → claim → `AgentTask` |
| Observe | [Hamon](https://github.com/DataKnifeAI/hamon) | Status only; never steers |
| Inference | [Billet](https://github.com/DataKnifeAI/billet) / cluster vLLM / cloud | Model weights, not workers |

Desktop **Machines** is the *client* registry (`gateway-connections.json`).
Bolster does not auto-register pods there. There is no Hermeum operator in
this stack.

## Durable Agent = gateway

An `Agent` is a long-lived gateway pod (`runtime: hermes` → StatefulSet of
`nousresearch/hermes-agent`, command `gateway run`). It must expose the Webapp
on **9120** so Desktop can add a **Remote machine** (HTTPS + session token or
sign-in). Test must pass HTTP **and** WebSocket `/api/ws`.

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
  runtime: hermes          # Bolster-owned Hermes image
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
| `dkai-hermes` (Hermes in Coder) | `runtime: hermes` StatefulSet |
| Inferge `CODER_TOKEN` berth | Inferge claim → `AgentTask` |
| `HermesAgent` / hermeum operator | Bolster-owned gateway objects |

Coder may remain in gitops-dev as a **human** CDE. It is not required for
agents and Bolster will not grow a Coder adapter.

## Director

Self-service is [`web/director.html`](../web/director.html) ([DIRECTOR.md](DIRECTOR.md)).
GitOps once is `AgentClass` + `AgentFleet`. Users SSO, **Request space**,
start/stop, open Hermes Web / Hermes Desktop. List titles are **Hermes -
\<hash\>**. Owner is the IdP username at request time. Isolation is one owner
per space URL. Request and start/stop are **501 until director SSO**. Delete
and size-increase are chrome-only until those APIs exist.

After cutover the machine URL is `https://<hash>.hermes.dataknife.net`
(`nprd-apps/hermes/gateway` → `db121`). Slice 0 still publishes
`https://hermes.dataknife.net`. Nested TLS is Certificate
`wildcard-hermes-dataknife-net` (DNS-01 `*.hermes.dataknife.net`); apex stays
on the Traefik default wildcard.

## GitOps

Slice 0 manifests live in [`deploy/nprd-apps/`](../deploy/nprd-apps/). GitHub
`main` mirrors to [dk-raas/dkai/agents/bolster](https://gitlab.com/dk-raas/dkai/agents/bolster);
GitLab CI applies them on **nprd-apps** (same pattern as Sayagaki). rancher-deploy
stays cluster IaC. GitOps already installs `Deployment/bolster-operator`; the
operator SSA-applies director Service/Ingress. The hand-rolled StatefulSet
**is** the Slice 0 runtime until M3. Do not apply gitops-dev Hermeum overlays.
