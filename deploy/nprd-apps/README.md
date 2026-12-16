# Slice 0 — nprd-apps Hermes gateway

Hand-rolled objects that **M3 will reconcile**. No `HermesAgent`, no Hermeum chart.

| | |
|--|--|
| Cluster | nprd-apps |
| Namespace | `hermes` |
| Image | `nousresearch/hermes-agent:v1.0.4` |
| Command | `gateway run` |
| Data | PVC `/opt/data` on `truenas-csi-nfs` |
| Webapp | Service `gateway:9120` → Traefik `https://hermes.dataknife.net` |

## Secret (not in git)

Generate a token locally, write it to a file that is **not** in the repo, then:

```bash
kubectl --context nprd-apps create namespace hermes --dry-run=client -o yaml | kubectl apply -f -
kubectl --context nprd-apps -n hermes create secret generic hermes-gateway-env \
  --from-file=HERMES_DASHBOARD_SESSION_TOKEN=./session-token
```

Optional keys on the same secret: `XAI_API_KEY`, `CURSOR_API_KEY`, `OPENAI_API_KEY`.

Webapp with `public_url` **fails closed** without a sign-in provider. Slice 0 uses the session token. Apply kustomize only after this secret exists or the StatefulSet stays `CreateContainerConfigError`.

`dashboard.trusted_proxies` is for Traefik `X-Forwarded-Proto` (HTTPS). It is not an IP ACL; the session token is the gate.

ConfigMap is mounted with `subPath` — bounce the gateway pod after editing `config.yaml`.

## Apply (until Fleet)

```bash
kubectl --context nprd-apps apply -k deploy/nprd-apps
```

Fleet copy lives in gitops-dev (same YAML, no HelmChart). Do not apply DataKnifeAI/gitops-dev#23 — that PR installed the Hermeum operator and is closed.

## Desktop

Settings → Machines → Remote machine → `https://hermes.dataknife.net`  
Test must pass HTTP **and** `/api/ws`. Token: `HERMES_DASHBOARD_SESSION_TOKEN`.
