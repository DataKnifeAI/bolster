//! Director HTTP + owned Service/Ingress/NetworkPolicy.
//!
//! GitOps installs this operator Deployment. The process serves the approved
//! chrome and SSA-applies `director` Service + Ingress `bolster.dataknife.net`
//! (Traefik default wildcard; one label). Spaces are live StatefulSets.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use bolster_crd::{
    oidc_backend_slug, space_hash, space_public_url, AgentRef, DIRECTOR_HTTP_PORT,
    DIRECTOR_PUBLIC_HOST, DIRECTOR_SERVICE_NAME, DIRECTOR_SERVICE_PORT,
};
use k8s_openapi::api::apps::v1::StatefulSet;
use k8s_openapi::api::core::v1::Service;
use k8s_openapi::api::networking::v1::{Ingress, NetworkPolicy};
use kube::api::{ListParams, Patch, PatchParams};
use kube::{Api, Client};
use serde::Serialize;
use serde_json::{json, Value};

const HTML: &str = include_str!("../../../web/director.html");
const FIELD_MANAGER: &str = "bolster-operator";
const OWNER_ANNOTATION: &str = "bolster.dataknife.ai/owner";

#[derive(Clone)]
struct App {
    cluster: String,
    namespace: String,
    client: Option<Client>,
}

#[derive(Clone, Debug, Serialize)]
struct SpaceView {
    name: String,
    hash: String,
    slug: String,
    url: String,
    owner: String,
    phase: String,
    pvc: String,
    last: String,
    authentik: String,
    client: String,
    note: String,
}

pub async fn run() -> anyhow::Result<()> {
    let app = App::from_env().await;
    if app.client.is_some() {
        if let Err(err) = ensure(&app).await {
            tracing::warn!(error = %err, "director ensure failed; serving anyway");
        }
        let bg = app.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(30)).await;
                if let Err(err) = ensure(&bg).await {
                    tracing::warn!(error = %err, "director ensure retry failed");
                }
            }
        });
    } else {
        tracing::warn!("no kube client; director HTTP only");
    }

    let bind = std::env::var("BOLSTER_DIRECTOR_BIND")
        .unwrap_or_else(|_| format!("0.0.0.0:{DIRECTOR_HTTP_PORT}"));
    let addr: SocketAddr = bind.parse()?;
    tracing::info!(%addr, host = DIRECTOR_PUBLIC_HOST, "director listening");
    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, router(app)).await?;
    Ok(())
}

pub async fn ensure_once() -> anyhow::Result<()> {
    let app = App::from_env().await;
    anyhow::ensure!(
        app.client.is_some(),
        "kube client required for director-ensure"
    );
    ensure(&app).await
}

fn router(app: App) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/api/health", get(health))
        .route("/api/spaces", get(list_spaces).post(request_space))
        .route("/api/spaces/{name}/toggle", post(toggle_space))
        .with_state(Arc::new(app))
}

async fn index() -> Html<&'static str> {
    Html(HTML)
}

async fn health() -> Json<Value> {
    Json(json!({
        "ok": true,
        "host": DIRECTOR_PUBLIC_HOST,
    }))
}

async fn list_spaces(State(app): State<Arc<App>>) -> Response {
    match load_spaces(&app).await {
        Ok(spaces) => Json(spaces).into_response(),
        Err(err) => {
            tracing::error!(error = %err, "list spaces");
            (StatusCode::INTERNAL_SERVER_ERROR, err.to_string()).into_response()
        }
    }
}

async fn request_space() -> Response {
    (
        StatusCode::NOT_IMPLEMENTED,
        "Request space needs Agent reconcile (M3). Start/stop the live gateway from Spaces.",
    )
        .into_response()
}

async fn toggle_space(Path(name): Path<String>) -> Response {
    let _ = name;
    (
        StatusCode::NOT_IMPLEMENTED,
        "Start/stop waits on director SSO. Spaces list is live.",
    )
        .into_response()
}

impl App {
    async fn from_env() -> Self {
        let cluster = std::env::var("BOLSTER_CLUSTER").unwrap_or_else(|_| "nprd-apps".into());
        let namespace = std::env::var("BOLSTER_NAMESPACE").unwrap_or_else(|_| "hermes".into());
        let client = match Client::try_default().await {
            Ok(c) => Some(c),
            Err(err) => {
                tracing::warn!(error = %err, "kube client unavailable");
                None
            }
        };
        Self {
            cluster,
            namespace,
            client,
        }
    }
}

async fn load_spaces(app: &App) -> anyhow::Result<Vec<SpaceView>> {
    let Some(client) = app.client.clone() else {
        anyhow::bail!("kube client unavailable");
    };
    let sts: Api<StatefulSet> = Api::namespaced(client, &app.namespace);
    let list = sts
        .list(&ListParams::default().labels("app.kubernetes.io/name=hermes-gateway"))
        .await?;
    let mut out = Vec::new();
    for item in list {
        let name = item.metadata.name.clone().unwrap_or_default();
        if name.is_empty() {
            continue;
        }
        let agent = AgentRef {
            cluster: &app.cluster,
            namespace: &app.namespace,
            name: &name,
        };
        let hash = space_hash(agent);
        let slug = oidc_backend_slug(agent);
        let replicas = item.spec.as_ref().and_then(|s| s.replicas).unwrap_or(0);
        let ready = item
            .status
            .as_ref()
            .and_then(|s| s.ready_replicas)
            .unwrap_or(0);
        let phase = if replicas <= 0 {
            "stopped"
        } else if ready > 0 {
            "running"
        } else {
            "provisioning"
        };
        let owner = item
            .metadata
            .annotations
            .as_ref()
            .and_then(|a| a.get(OWNER_ANNOTATION).cloned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                if name == "gateway" {
                    "lee".into()
                } else {
                    String::new()
                }
            });
        out.push(SpaceView {
            url: space_public_url(agent),
            authentik: slug.clone(),
            client: format!("{slug}-webapp"),
            note: if name == "gateway" {
                "Slice 0. Ingress host is the hash only. Label Friday locally.".into()
            } else {
                String::new()
            },
            name,
            hash,
            slug,
            owner,
            phase: phase.into(),
            pvc: "cluster".into(),
            last: "live".into(),
        });
    }
    Ok(out)
}

async fn ensure(app: &App) -> anyhow::Result<()> {
    let Some(client) = app.client.clone() else {
        anyhow::bail!("kube client unavailable");
    };
    let params = PatchParams::apply(FIELD_MANAGER).force();
    let ns = app.namespace.as_str();

    let svc: Api<Service> = Api::namespaced(client.clone(), ns);
    svc.patch(
        DIRECTOR_SERVICE_NAME,
        &params,
        &Patch::Apply(serde_json::from_value::<Service>(director_service(ns))?),
    )
    .await?;

    let ing: Api<Ingress> = Api::namespaced(client.clone(), ns);
    ing.patch(
        DIRECTOR_SERVICE_NAME,
        &params,
        &Patch::Apply(serde_json::from_value::<Ingress>(director_ingress(ns))?),
    )
    .await?;

    let np: Api<NetworkPolicy> = Api::namespaced(client, ns);
    np.patch(
        "director-ingress",
        &params,
        &Patch::Apply(serde_json::from_value::<NetworkPolicy>(
            director_network_policy(ns),
        )?),
    )
    .await?;

    tracing::info!(
        host = DIRECTOR_PUBLIC_HOST,
        "director Service/Ingress/NP applied"
    );
    Ok(())
}

fn director_service(namespace: &str) -> Value {
    json!({
        "apiVersion": "v1",
        "kind": "Service",
        "metadata": {
            "name": DIRECTOR_SERVICE_NAME,
            "namespace": namespace,
            "labels": {
                "app.kubernetes.io/name": "bolster-operator",
                "app.kubernetes.io/part-of": "bolster",
            }
        },
        "spec": {
            "selector": { "app.kubernetes.io/name": "bolster-operator" },
            "ports": [{
                "name": "http",
                "port": DIRECTOR_SERVICE_PORT,
                "targetPort": DIRECTOR_HTTP_PORT,
            }]
        }
    })
}

fn director_ingress(namespace: &str) -> Value {
    // One-label host. Same TLS contract as gateway apex in
    // deploy/nprd-apps/ingress.yaml: omit secretName so Traefik uses its
    // default store (wildcard-dataknife-net-tls / *.dataknife.net). Nested
    // *.hermes.dataknife.net does not cover this host.
    json!({
        "apiVersion": "networking.k8s.io/v1",
        "kind": "Ingress",
        "metadata": {
            "name": DIRECTOR_SERVICE_NAME,
            "namespace": namespace,
            "labels": {
                "app.kubernetes.io/name": "bolster-operator",
                "app.kubernetes.io/part-of": "bolster",
            },
            "annotations": {
                "bolster.dataknife.ai/tls": "traefik-default-wildcard",
            }
        },
        "spec": {
            "ingressClassName": "traefik",
            "tls": [{ "hosts": [DIRECTOR_PUBLIC_HOST] }],
            "rules": [{
                "host": DIRECTOR_PUBLIC_HOST,
                "http": {
                    "paths": [{
                        "path": "/",
                        "pathType": "Prefix",
                        "backend": {
                            "service": {
                                "name": DIRECTOR_SERVICE_NAME,
                                "port": { "number": DIRECTOR_SERVICE_PORT }
                            }
                        }
                    }]
                }
            }]
        }
    })
}

fn director_network_policy(namespace: &str) -> Value {
    json!({
        "apiVersion": "networking.k8s.io/v1",
        "kind": "NetworkPolicy",
        "metadata": {
            "name": "director-ingress",
            "namespace": namespace,
            "labels": {
                "app.kubernetes.io/name": "bolster-operator",
                "app.kubernetes.io/part-of": "bolster",
            }
        },
        "spec": {
            "podSelector": { "matchLabels": { "app.kubernetes.io/name": "bolster-operator" } },
            "policyTypes": ["Ingress"],
            "ingress": [{
                "from": [
                    {
                        "namespaceSelector": { "matchLabels": { "kubernetes.io/metadata.name": "kube-system" } },
                        "podSelector": { "matchLabels": { "app.kubernetes.io/name": "rke2-traefik" } }
                    },
                    { "ipBlock": { "cidr": "192.168.14.0/24" } }
                ],
                "ports": [{ "protocol": "TCP", "port": DIRECTOR_HTTP_PORT }]
            }]
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ingress_is_bolster_apex_without_secret() {
        let ing = director_ingress("hermes");
        assert_eq!(ing["spec"]["tls"][0]["hosts"][0], DIRECTOR_PUBLIC_HOST);
        assert!(ing["spec"]["tls"][0].get("secretName").is_none());
        let gateway = include_str!("../../../deploy/nprd-apps/ingress.yaml");
        assert!(gateway.contains("Apex uses Traefik default wildcard"));
        assert!(gateway.contains("wildcard-dataknife-net-tls"));
        let apex_tls = gateway
            .split("secretName:")
            .next()
            .expect("nested secret is after apex");
        assert!(apex_tls.contains("hermes.dataknife.net"));
        assert_eq!(
            ing["metadata"]["annotations"]["bolster.dataknife.ai/tls"],
            "traefik-default-wildcard"
        );
        assert_eq!(ing["spec"]["rules"][0]["host"], "bolster.dataknife.net");
        assert_eq!(
            ing["spec"]["rules"][0]["http"]["paths"][0]["backend"]["service"]["name"],
            "director"
        );
        let dumped = ing.to_string();
        assert!(!dumped.to_ascii_lowercase().contains("friday"));
        assert!(!dumped.contains("db121.hermes"));
    }

    #[test]
    fn html_is_baked_into_operator() {
        assert!(HTML.contains("<title>Bolster · Director</title>"));
        assert!(HTML.contains("fetch(\"/api/spaces\")"));
    }
}
