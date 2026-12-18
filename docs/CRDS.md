# CRD sketch (provisional)

API group: `bolster.dataknife.ai`  
Version: `v1alpha1`

Names and fields will move during M1–M2; this is the contract for review.

## AgentClass

Reusable preset. Instances should stay thin.

`runtime` is the **pod** adapter (`hermes` → Bolster-owned StatefulSet of
`nousresearch/hermes-agent`, `custom` → raw image). CLI ACP is `acp.backend`,
not a third runtime. Do not emit `HermesAgent` CRs.

```yaml
apiVersion: bolster.dataknife.ai/v1alpha1
kind: AgentClass
metadata:
  name: hermes-gateway-cursor
spec:
  runtime: hermes          # hermes | custom
  image:
    repository: nousresearch/hermes-agent   # adapter default if omitted
    tag: latest
  acp:
    backend: cursor        # none | cursor | github | codex | claude-code | antigravity | hermes
  model:
    provider: cursor-subscription-directsdk
    name: claude-opus-4
  sandboxRef: restricted
  dependencyRefs:
    - cursor-api-key
  common:
    approvalsMode: smart
    gateway:
      apiServer: true
      webapp: true         # Desktop Remote machine / mobile Webapp
  # escape hatch
  raw: {}
```

vLLM-only class (no ACP):

```yaml
spec:
  runtime: hermes
  acp:
    backend: none
  model:
    provider: vllm
    baseUrl: http://vllm.inference.svc.cluster.local:8000/v1
    name: hermes3:8b
  dependencyRefs:
    - cluster-vllm-egress
  common:
    gateway:
      apiServer: true
      webapp: true
```

## SandboxProfile

```yaml
apiVersion: bolster.dataknife.ai/v1alpha1
kind: SandboxProfile
metadata:
  name: restricted
spec:
  networkPolicy:
    enabled: true
    allowDNS: true
    # default: no blanket 0.0.0.0/0 on 443 — declare intents
    egress:
      - name: https-apis
        ports: [{ port: 443, protocol: TCP }]
        toCIDRs: ["0.0.0.0/0"]
      - name: cluster-vllm
        ports: [{ port: 8000, protocol: TCP }]
        toNamespace: inference
  runtimeClassName: gvisor   # optional
  pod:
    seccompProfile: RuntimeDefault
    # main container hardening depends on runtime image realities
```

## DependencyBundle

Declares *what* to attach; operator materializes *how*.

```yaml
apiVersion: bolster.dataknife.ai/v1alpha1
kind: DependencyBundle
metadata:
  name: cursor-api-key
spec:
  env:
    - name: CURSOR_API_KEY
      valueFrom:
        secretKeyRef: { name: cursor-subscription, key: api-key }
```

```yaml
apiVersion: bolster.dataknife.ai/v1alpha1
kind: DependencyBundle
metadata:
  name: cluster-vllm-egress
spec:
  env:
    - name: OPENAI_BASE_URL
      valueFrom:
        configMapKeyRef: { name: vllm-endpoints, key: url }
  # later: sidecars, volumes, externalService refs
```

## Agent

Long-lived **gateway**. Clients (Desktop, laptop, mobile) attach here.

```yaml
apiVersion: bolster.dataknife.ai/v1alpha1
kind: Agent
metadata:
  name: devops-1
spec:
  classRef: hermes-gateway-cursor
  # sparse overrides only
  suspend: false
  # default: session-token (Secret only; no Authentik objects)
  # auth:
  #   mode: session-token
```

Webapp Sign in is **optional**. Isolation is still one Agent (STS + PVC + URL)
per person. When `auth.mode` is `oidc`, that Agent gets **its own** Authentik
application (public PKCE, `authorization_code` + `refresh_token`, that
callback, bound users). Authentik stays one IdP.

```yaml
apiVersion: bolster.dataknife.ai/v1alpha1
kind: Agent
metadata:
  name: gateway
  namespace: hermes
spec:
  classRef: hermes-gateway-cursor
  suspend: false
  auth:
    mode: oidc
    publicUrl: https://hermes.dataknife.net
    allowedUsers: [lee]
    applicationName: Friday   # display only (Desktop / Authentik name)
    # applicationSlug default: hermes-<sha256(cluster/ns/name)[:16 hex]>
    # clientId default: {slug}-webapp
```

`session-token` skips Authentik. `oidc` requires `https` `publicUrl` and at
least one `allowedUsers` username that **already exists** in Authentik (the
operator does not create users). Empty `grant_types` on the provider is a
create-default footgun; ensure always sets `authorization_code`.

## AgentFleet

Desired pool / director policy.

```yaml
apiVersion: bolster.dataknife.ai/v1alpha1
kind: AgentFleet
metadata:
  name: devops
spec:
  classRef: hermes-gateway-cursor
  replicas: 3
  # later: autoscaling, max ephemeral workers, queues
```

## AgentTask

On-demand work → spawn or assign a worker. Sources: kubectl, Inferge claim,
Desktop `delegate_task` (director API later).

```yaml
apiVersion: bolster.dataknife.ai/v1alpha1
kind: AgentTask
metadata:
  name: review-pr-123
spec:
  classRef: hermes-gateway-cursor
  mode: assign             # assign (warm gateway) | ephemeral
  agentRef: devops-1       # required for assign
  ttlSecondsAfterFinished: 600
  prompt: |
    Review PR #123 in org/repo and comment.
  # later: result sink, callbacks, inferge job id
```

## Status conventions (for Hamon)

All Bolster CRs should expose:

- `status.phase`: Pending | Running | Succeeded | Failed | Suspended
- `status.conditions[]` with `Available` / `Degraded`
- Labels: `bolster.dataknife.ai/class`, `bolster.dataknife.ai/fleet`, `bolster.dataknife.ai/runtime`
- Durable agents should surface a client URL (Webapp) when `gateway.webapp` is set

## Mapping from hermes-agent-operator (not used)

What Hermeum would have owned, Bolster owns as native objects:

| hermeum | Bolster |
|---------|---------|
| `HermesAgent` CR | `Agent` + `AgentClass` |
| `hermes.config.raw.model` | `AgentClass.spec.model` |
| StatefulSet / PVC `/opt/data` | M3 reconciler (Slice 0: `deploy/nprd-apps/`) |
| Ingress / Webapp 9120 | `common.gateway.webapp` |
| Authentik app / OIDC | `Agent.spec.auth.mode: oidc` (optional) |
| `security.networkPolicy` | `SandboxProfile` |
| `searxng` / `camofox` | `DependencyBundle` (sidecar kind) |
| `profiles` | multiple `Agent`s for true sub-agents |
| *(missing)* | `AgentFleet`, `AgentTask`, `acp.backend` |

## Mapping from Coder / `dkai-agent` (retired)

| Was | Bolster |
|-----|---------|
| Coder workspace | Durable `Agent` (gateway) |
| `dkai-agent` + `agent worker start` | `acp.backend: cursor` (or plugin) on `AgentClass` |
| `dkai-hermes` | `runtime: hermes` StatefulSet |
| Inferge `CODER_TOKEN` create/start | Inferge claim → `AgentTask` |
