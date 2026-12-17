# Slice 0 — nprd-apps Hermes gateway

Hand-rolled objects that **M3 will reconcile**. No `HermesAgent`, no Hermeum chart.

| | |
|--|--|
| Cluster | nprd-apps |
| Namespace | `hermes` |
| Image | `nousresearch/hermes-agent:v1.0.4` |
| Command | image entrypoint + `args: [gateway, run]` |
| Data | PVC `/opt/data` on `truenas-csi-nfs` |
| Instance | **Bosun** (Desktop Remote label; URL unchanged) |
| Webapp | Service `gateway:9120` → Traefik `https://hermes.dataknife.net` |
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

Webapp with `public_url` **fails closed** without a sign-in provider. Slice 0 uses the session token. Apply kustomize only after this secret exists or the StatefulSet stays `CreateContainerConfigError`.

`dashboard.trusted_proxies` is for Traefik `X-Forwarded-Proto` (HTTPS). It is not an IP ACL; the session token is the gate.

TrueNAS NFS: StorageClass `truenas-csi-nfs` provisions `nfs.datasetPermissionsMode=0777` (uid 0), so UID 10000 can write a **fresh** PVC without `fsGroup`. Do **not** set `fsGroup` (restart FailedMount on `/opt/data/webapp`) and do **not** add a root initContainer to `chown` (Operation not permitted). Init `data-writable` is `test -w /opt/data` as 10000. Keep `runAsUser`/`runAsGroup` 10000. After a UID change, delete STS **and** PVC `data-gateway-0` then re-apply.

ConfigMap is mounted with `subPath` — bounce the gateway pod after editing `config.yaml`.

## Apply

GitLab CI on `main` runs `kubectl --context nprd-apps apply -k deploy/nprd-apps`. Manual:

```bash
kubectl --context nprd-apps apply -k deploy/nprd-apps
```

Do not apply DataKnifeAI/gitops-dev#23 (closed Hermeum operator overlay).

## Desktop

Settings → Machines → **Bosun** → `https://hermes.dataknife.net`  
Test must pass HTTP **and** `/api/ws`. Token: `HERMES_DASHBOARD_SESSION_TOKEN`.
