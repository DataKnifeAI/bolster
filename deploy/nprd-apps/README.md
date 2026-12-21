# Slice 0 — nprd-apps Hermes gateway

Hand-rolled objects that **M3 will reconcile**. No `HermesAgent`, no Hermeum chart.

| | |
|--|--|
| Cluster | nprd-apps |
| Namespace | `hermes` |
| Image | `nousresearch/hermes-agent:v1.0.4` |
| Command | image entrypoint + `args: [gateway, run]` |
| Data | PVC `/opt/data` on `truenas-csi-nfs` |
| Desktop | Label **Friday** in Hermes Desktop (not Authentik) |
| Webapp | Clone-template STS `gateway` (`replicas: 0`). Live spaces: director Request space → `<hash>.hermes.dataknife.net` |
| CI | GitHub `main` → [GitLab bolster](https://gitlab.com/dk-raas/dkai/agents/bolster) → apply this overlay |

## Secret (not in git)

Generate a token locally, write it to a file that is **not** in the repo, then:

```bash
kubectl --context nprd-apps create namespace hermes --dry-run=client -o yaml | kubectl apply -f -
# Strip a trailing newline in the token file first. The process compares the
# env value as-is; Desktop drops a newline, so /api/ws 401s otherwise.
# Use --from-file (not --from-literal) so the value is not on the argv.
tr -d '\n\r' < ./session-token > ./session-token.stripped
kubectl --context nprd-apps -n hermes create secret generic hermes-gateway-env \
  --from-file=HERMES_DASHBOARD_SESSION_TOKEN=./session-token.stripped
rm -f ./session-token.stripped
```

This instance bills **SuperGrok OAuth** (`model.provider: xai-oauth`, `grok-4.6`), same as the laptop. Copy `$HERMES_HOME/auth.json` onto the PVC (`/opt/data/auth.json`). There is no `XAI_API_KEY` in the laptop env. Do not commit `auth.json`. Optional later keys on the same secret: `XAI_API_KEY`, `CURSOR_API_KEY`, `OPENAI_API_KEY`.

Webapp with `public_url` **fails closed** without a sign-in provider. This
overlay uses Authentik **self-hosted OIDC** (public PKCE, client `hermes-webapp`)
**and** the session token. Apply kustomize only after `hermes-gateway-env`
exists or the StatefulSet stays `CreateContainerConfigError`.

`dashboard.trusted_proxies` is for Traefik `X-Forwarded-Proto` (HTTPS). It is
not an IP ACL. Do **not** put Traefik ForwardAuth on this Ingress — Desktop
`/api/ws` and `/auth/callback` stay on `/`.

TrueNAS NFS: StorageClass `truenas-csi-nfs` provisions `nfs.datasetPermissionsMode=0777` (uid 0), so UID 10000 can write a **fresh** PVC without `fsGroup`. Do **not** set `fsGroup` (restart FailedMount on `/opt/data/webapp`) and do **not** add a root initContainer to `chown` (Operation not permitted). Init `data-writable` is `test -w /opt/data` as 10000. Keep `runAsUser`/`runAsGroup` 10000. After a UID change, delete STS **and** PVC `data-gateway-0` then re-apply.

ConfigMap is mounted with `subPath` — bounce the gateway pod after editing `config.yaml`.

## Apply

GitLab CI on `main` runs `kubectl --context nprd-apps apply -k deploy/nprd-apps`
as SA `hermes/hermes-deploy`. First install of that SA is **manual** (it cannot
grant itself the Role). `ci-rbac.yaml` and `operator-rbac.yaml` are **not**
in `kustomization.yaml`.

```bash
kubectl --context nprd-apps apply -f deploy/nprd-apps/ci-rbac.yaml
kubectl --context nprd-apps apply -f deploy/nprd-apps/operator-rbac.yaml
kubectl --context nprd-apps apply -k deploy/nprd-apps
```

Re-apply `operator-rbac.yaml` when operator SA/Role/RoleBinding grow.
Do **not** grant `nodes/proxy`. Disk/net is the space `stats` sidecar
(`statvfs` on `/opt/data`, `/proc/net/dev`) scraped on cluster Service
port 9121. Re-apply
the `hermes-deploy` Role from `ci-rbac.yaml` (not the token Secret) when that
Role grows (Ingress `delete` for leftover Slice 0). Those objects stay out of
`kustomization.yaml`: GitLab `hermes-deploy` must not get
roles/rolebindings/serviceaccounts (self-escalation). GitLab cannot grant
itself. Do not grant secrets. `deploy-gateway` deletes Ingress `gateway`
because `apply -k` does not prune.

Nested TLS: overlay `certificate.yaml` is Let's Encrypt DNS-01
`*.hermes.dataknife.net` via ClusterIssuer `letsencrypt-dns01` (already on
nprd-apps). Secret `wildcard-hermes-dataknife-net-tls` is written by
cert-manager, not this Role. Overlay does not publish a Slice 0 Ingress.
Director Request space SSA-applies per-space Ingress with `secretName`.

Put a kubeconfig for that SA (context name `nprd-apps`, server
`https://nprd-apps.dataknife.net:6443`) in GitLab project var
`NPRD_APPS_KUBECONFIG`. Token comes from Secret `hermes-deploy-token`
(type `kubernetes.io/service-account-token`; the 1.24+ Token controller
fills it). Do not reuse `sayagaki-ci/sayagaki-deploy`. The Role cannot
get or create `hermes-gateway-env`. GitLab `deploy-gateway` must not
`kubectl get secret` — Forbidden looks like a missing secret and fails
the job after a successful apply. Rollout status is the gate.

Do not apply DataKnifeAI/gitops-dev#23 (closed Hermeum operator overlay).

## Desktop (Linux / Mac / browser)

URL is the space hash host from director Hermes Web
(`https://<hash>.hermes.dataknife.net`). The operator ensures Authentik OIDC for
that hash (`hermes-<hash>`) when Request space runs, and reconciles extra spaces
missing oauth. If secret `bolster-authentik` is missing, Request space still
succeeds as session-token (missing secret, missing AUTHENTIK_URL, or Authentik
outage); extra-space reconcile pins oauth later. Session token still works as
fallback.
Bolster does not write `gateway-connections.json`. Keep **This device** as
Primary until you switch.

1. Install [Hermes Desktop](https://hermesagent.com/docs/getting-started/installation)
   (macOS bundle, or `hermes desktop` after the CLI installer).
2. **Settings → Machines → Add connection → Remote machine**.
3. Name **Friday**. Machine URL from director Copy machine URL
   (`https://<hash>.hermes.dataknife.net`).
4. Authentication **Sign in** (Authentik, user `lee`) once the operator has
   pinned oauth on `{name}-config`. Session token remains fallback: paste the
   43-byte value from a **local file** you already have
   (Linux: `~/.hermes/secrets/hermes-nprd-session-token`). Copy via scp /
   1Password / AirDrop. Do not paste it in chat, tickets, or git. Strip
   trailing newlines. **Test** must pass HTTP **and** `/api/ws`.
5. Optional: Safari/Chrome at the same URL (Webapp). Sign in as `lee`, or
   the same token.

Env override (token, skips the form): `HERMES_DESKTOP_REMOTE_URL` +
`HERMES_DESKTOP_REMOTE_TOKEN`. Docs:
[multi-connection Desktop](https://hermesagent.com/docs/user-guide/multi-connection-desktop)
and [webapp-auth](https://hermesagent.com/docs/user-guide/features/webapp-auth).

Authentik objects live on **prd-apps**. The operator creates them (Request
space + extra-space reconcile). Issuer URL and API token are Secret
`bolster-authentik` keys `AUTHENTIK_URL` and `AUTHENTIK_TOKEN` (optional so
GitOps apply does not crash the director if the secret is missing). Out of
band, like `hermes-gateway-env`. Overlay does not pin the issuer host or an
OIDC user list — users are `BOLSTER_DEFAULT_OWNER` / space owner (optional
`BOLSTER_OIDC_USERS` override). Do not put the token in git or grant the
operator Role `secrets`.

```bash
# From env + a local token file you already have. Not bootstrap. Not postgres.
kubectl --context nprd-apps -n hermes create secret generic bolster-authentik \
  --from-literal=AUTHENTIK_URL="$AUTHENTIK_URL" \
  --from-file=AUTHENTIK_TOKEN=/path/you/already/have
```

CLI one-shot (optional; director owns the live path):

```bash
export AUTHENTIK_URL
export AUTHENTIK_TOKEN  # from the environment / a local file you already have
export BOLSTER_CLUSTER
export BOLSTER_NAMESPACE
export BOLSTER_DEFAULT_OWNER
export BOLSTER_AGENT_NAME=a1b2c
export BOLSTER_OIDC_PUBLIC_URL
# optional: export BOLSTER_OIDC_USERS=user1,user2
cargo run -p bolster-operator -- authentik-ensure
```

That call is idempotent: public PKCE, `grant_types` always include
`authorization_code` (empty grants caused SSO "malformed request"), redirect
`https://<hash>.hermes.dataknife.net/auth/callback`, bound to the space owner
(or `BOLSTER_OIDC_USERS`). Users must already exist in Authentik. Authentik
application name is **Hermes \<hash\>** (space). Backend slug is `hermes-<hash>`. Extra
spaces use the hash as the k8s name; Slice 0 `gateway` still digests
`cluster/namespace/name`. Ingress host is
`<hash>.hermes.dataknife.net`. Keep
`HERMES_DASHBOARD_SESSION_TOKEN` until Sign in is human-proven. Delete Space
drops that Authentik application and OAuth2 provider (best-effort; 404/403
warn, k8s still goes). Overlay leftover slug `hermes` / `hermes-webapp` is not
deleted. The operator Role needs **Can delete Application** and **Can delete
OAuth2/OpenID Provider** in addition to the existing view/add/change set.

## PVC home (not git)

`$HERMES_HOME` is `/opt/data`. Copy **skills and binaries**, not laptop `.env`.

| Copy | Skip |
|------|------|
| DataKnife skills (`dataknife-agent-fleet`, `dataknife-gitlab`, `sayagaki`, `freya`, `high-command`, `hermes-agent-skill-authoring`, `ui-mock`) | Apple / caveman / office suites |
| `gh` into `/opt/data/bin` | `kubectl` + laptop kubeconfig |
| Short `memories/USER.md` | Laptop `MEMORY.md`, full `config.yaml`, vLLM `127.0.0.1` |
| Stripped `auth.json` (xai-oauth only) | `SAYAGAKI_API_TOKEN`, `XAI_API_KEY`, Pulseblade cargo path |

```bash
# From a machine that has ~/.hermes/skills. Exclude secret filenames even
# if a skill tree should not have them.
tar -C "$HOME/.hermes/skills" --exclude='.env' --exclude='auth.json' \
  --exclude='*token*' --exclude='*.pem' --exclude='*.key' -czf - \
  software-development/dataknife-agent-fleet \
  software-development/dataknife-gitlab \
  software-development/sayagaki \
  software-development/freya \
  software-development/high-command \
  software-development/hermes-agent-skill-authoring \
  software-development/ui-mock \
| kubectl --context nprd-apps -n hermes exec -i gateway-0 -c hermes -- \
    tar -C /opt/data/skills -xzf -
```

Sayagaki MCP on this gateway is **stdio + a token minted at `/admin`**, not HTTP
`/mcp`. Do not copy the laptop MCP token onto `hermes-gateway-env`. Freya
`https://freya.dataknife.net/mcp` is 401 without studio auth — leave it off
the ConfigMap until that auth exists. GitHub: `gh` is on the PVC PATH; run
`gh auth login` **in the pod** (or a PAT you typed for this secret).

ConfigMap `browser.executable_path` is the image Chromium; `--no-sandbox` is
required in this pod. `terminal.backend: local` — no docker.sock.

The Bolster **operator** Deployment is in this overlay. It serves
https://bolster.dataknife.net and SSA-applies director Service/Ingress.
Do not install Hermeum. GitLab `test` kustomizes this overlay;
`publish-operator` then `deploy-gateway` apply + pin the Harbor image.
