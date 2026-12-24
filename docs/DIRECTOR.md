# Director

Self-service chrome for Hermes spaces. GitOps once (`AgentClass` +
`AgentFleet`). Users never add overlay YAML.

Approved UI: [`web/director.html`](../web/director.html). The **operator**
serves it at **https://bolster.dataknife.net** and SSA-applies Service
`director` + Ingress (Traefik default `*.dataknife.net`, no secretName).
GitOps only installs `Deployment/bolster-operator`. Spaces list hits live
StatefulSets. Request space and start/stop mutate live STS (LAN CIDR until
director SSO).

## Identity

Input is `cluster/namespace/name` (Slice 0: `nprd-apps/hermes/gateway`).

| Piece | Value |
|-------|--------|
| Extra-space k8s name | 5-hex id (`a1b2c`) — STS, Service, `{name}-config`, pod `{name}-0` |
| Extra-space hash | that name (allocated from cluster/namespace/owner/time, **not** `space-N`) |
| Slice 0 | STS `gateway`; hash `sha256(nprd-apps/hermes/gateway)[:5]` — `db121` |
| Authentik slug | `hermes-<hash>` — `hermes-a1b2c` / `hermes-db121` |
| OAuth client | `{slug}-webapp` |
| Ingress host | `<hash>.hermes.dataknife.net` |
| Machine URL | `https://<hash>.hermes.dataknife.net` |
| TLS | one Certificate `*.hermes.dataknife.net`, Let's Encrypt **DNS-01**, operator-owned |

`*.dataknife.net` does not cover a nested label. Overlay GitOps does not
publish `https://hermes.dataknife.net`. Director Hermes Web and Copy machine
URL are the hash host. LAN DNS is UniFi **Host (A)**
`*.hermes.dataknife.net` (Alias/CNAME rejects `*`). Collision on 5 hex:
`allocate_space_name` probes another n (up to 2^20); `Exhausted` if none
are free.

**Friday** is the Hermes Desktop Remote label only. Never Authentik name,
slug, `client_id`, Ingress host, or `metadata.name`.

## Surfaces

| Pane | Who | Actions |
|------|-----|---------|
| Spaces | signed-in user | Own spaces only, inspect packs, start/stop, delete, request-increase, TTS |
| Audit | admin | Everyone's spaces, compact size select, Requests |
| Fleet | admin | Unattended workers (spin / start / stop / delete); size under Settings |

Request binds `preferred_username` immediately. No Claim control. One director
Authentik app (group-gated); each space still gets `hermes-<hash>`. Slice 0 is
1-user: list / request / start-stop / delete / size hit live StatefulSets.
Owner is the Authentik session `preferred_username`. Mutations require a
director session cookie (`/auth/login` PKCE). GitOps `director-ingress` still
allows only `kube-system`/`rke2-traefik` plus the LAN to reach director HTTP.
Delete refuses Slice 0 `gateway`. Toggle refuses stop on Slice 0. Settings ConfigMap writes use `resourceVersion` replace, not force SSA.
Extra spaces get `bolster.dataknife.ai/space` so they do not join the gateway
Service. Request space writes `{name}-config` with hash `public_url`, then the
operator ensures Authentik (`hermes-<hash>-webapp`) and pins
`dashboard.oauth.self_hosted`. Session token stays as fallback until Sign in is
human-proven. Delete removes that ConfigMap and, when `AUTHENTIK_TOKEN` is set,
the Authentik application plus OAuth2 provider (`hermes-<hash>` /
`hermes-<hash>-webapp`). A missing Authentik object or 403 is a warning, not a
failed k8s delete. Overlay leftover slug `hermes` / `hermes-webapp` is not
touched. Overlay STS `gateway` is the clone template (`replicas:
0`); overlay does not publish a Slice 0 Ingress. GitLab `deploy-gateway`
deletes leftover Ingress `gateway` (`apply -k` does not prune).
Spaces tab hides the clone template (`kind: template`). Audit still lists it.
Hermes Web owns TTS, personality, approvals, timezone, memory, context, image
input, and raw YAML. Director inspect is Connect plus a confirm-pack **Reset
Hermes** icon (clone-template restore on that space; PVC stays). Any rewrite of
`{name}-config` (model, OIDC, image) keeps mapping-indent `tts:` and `voice:`.
First-time model setup is Hermes Web. Director reads `model.provider` /
`model.default` from `{name}-config` and can PUT the default. One OpenAI-compatible
URL (Billet, LiteRT, llama.cpp, or any `/v1`) writes `custom:openai` plus
`custom_providers[].base_url`; catalog is GET `{base}/models`. Inference stays
out of the pod. Usage CPU/memory come from metrics-server (`metrics.k8s.io`). Disk used is
the space `stats` sidecar (`statvfs` on `/opt/data`); network is
`/proc/net/dev` rx+tx delta against a 1 Gbps chrome cap. Director scrapes
`http://{name}.{ns}.svc:9121/stats` (not Ingress, not `nodes/proxy`).
Process list is not available yet. TLS expiry is `MM/DD/YY`. Spaces and Audit
names are **Hermes \<hash\>**. Fleet workers are
StatefulSets labeled `bolster.dataknife.ai/worker` (no Ingress, no Authentik).

Inspect CTAs: icon-only **Hermes Web** and **Copy machine URL**. Drifted extra
spaces add a download icon plus pack badge **update available**. Desktop pairing
stays on Connect (Get Desktop); no inspect deeplink. Pairing is paste HTTPS.

No Catalog pane. No ACP setup. No Advanced fold. No inspect TTS.

## Session

Director identity is Authentik SSO. **Log out** ends the director session.
Signed-out chrome is **Sign in**. Space `/login` on the machine URL is a
different app.

## Chrome

Hermes Webapp IA (left sidebar, Mona Sans / Oswald, 15px, `0.5rem`). Light is
Desktop nous-alt (`#F8FAFF`, accent `#0053FD`). Dark is deeper navy than
nous-alt `#0D2F86`: canvas `#06102A`, chrome `#040C1F`, card `#0A1A42`, accent
`#4a84fe`.

Knife lockup is **BOLSTER / DIRECTOR**. Spaces tagline: *You set direction.
Hermes grows with the work — on infrastructure you own.* Theme is one 36px
Auto → Light → Dark icon next to red logout in the pagehead. Live pulse is
centered in the aside footer.

Inspect packs: Hermes Web / Copy URL, then start/stop, Reset Hermes, delete, request-increase
(larger sets only), plus Update when the instance is behind the resolved Hermes
tag. Packs, stats, metrics, Connect, and Settings hide while an image update or
start/restart is in flight; those reuse the upgrade mascot card (Restart, or
from-tag → to-tag) plus the current phase line (Pull image → Restart instance →
Health check; restart skips pull). No fill bar, no step list. The bouncing
create bar is first create only. Inspect `data-for` is the raw 5-hex name so
`patchLive` can match `dataset.for` without remounting the mascot. The Update icon does not spin. Size lives in Space stats (not Host / Runtime). List titles are **Hermes
\<hash\>** (space, no dash) with a phase dot. Authentik App names match.
Backend slug stays `hermes-<hash>`. Stop/Delete confirm as **Stop Space** /
**Delete Space** (Worker on Fleet). Delete: *You will lose your data on …* plus
red *This cannot be undone.*

Audit: Spaces table, one filter under the list, Requests, collapsible Template
settings (small/medium/large hard limits + Hermes channel, save on edit). Fleet
matches Spaces split with extra worker controls; size is under Settings.

## Hermes image

Extra-space and worker Hermes tags are director settings, not the overlay STS
`gateway` pin. Create stamps a concrete Hub `vX.Y.Z` (Template settings Hermes,
default latest). Live instances keep that birth tag until owner/admin Update.
Overlay apply does not roll extra STS. Slice 0 `gateway` is the clone template
and cannot be updated (`PUT`/`POST` 409 `cannot update template`). PVC stays.

GET `/api/settings` includes `latest` and `tags` from Docker Hub
`nousresearch/hermes-agent` (release `vX.Y.Z` with major ≤ 99; calendar
`vYYYY.*` tags are ignored; Hub is queried as `name=v1.` and `name=v0.`, not
`ordering=-last_updated`; display fallback `v1.0.4` when Hub is down). Create,
PUT `.../image`, and POST `/api/updates/roll` refuse
`latest` unless Hub answered — they do not stamp or roll to the fallback. PUT
`/api/spaces/{name}/image` `{to:"latest"}` (or a `vX.Y.Z`) Strategic-patches the
hermes container image plus `kubectl.kubernetes.io/restartedAt`. Same for
workers. POST `/api/updates/roll` walks drifted spaces then workers serially
and continues after a per-instance patch error. Chrome mentions **update
available** only as the inspect pack badge.
