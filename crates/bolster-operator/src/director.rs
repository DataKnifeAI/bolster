//! Director HTTP + owned Service/Ingress/NetworkPolicy.
//!
//! GitOps installs this operator Deployment. The process serves the approved
//! chrome and SSA-applies `director` Service + Ingress `bolster.dataknife.net`
//! (Traefik default wildcard; one label). Spaces are live StatefulSets.

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::extract::{Extension, Path, State};
use axum::http::{header, StatusCode};
use axum::middleware;

use axum::response::{Html, IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use bolster_crd::{
    allocate_space_name, oidc_backend_slug, space_hash, space_ingress_host, space_public_url,
    AgentRef, DIRECTOR_HTTP_PORT, DIRECTOR_PUBLIC_HOST, DIRECTOR_SERVICE_NAME,
    DIRECTOR_SERVICE_PORT,
};
use k8s_openapi::api::apps::v1::StatefulSet;
use k8s_openapi::api::core::v1::{ConfigMap, PersistentVolumeClaim, Pod, Service};
use k8s_openapi::api::networking::v1::{Ingress, NetworkPolicy};
use kube::api::{
    ApiResource, DeleteParams, DynamicObject, ListParams, Patch, PatchParams, PostParams,
};
use kube::{Api, Client};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::hermes_image::{
    hermes_channel_ok, hermes_image_ref, load_hermes_catalog, resolve_hermes_tag,
    stamp_hermes_image, HERMES_FALLBACK_TAG,
};
use crate::session::{parse_csv, session_secret_from_env, Session};
use crate::spaces::{
    allowed_connect_addr, container_resources, default_settings, disk_expands, hermes_image,
    image_tag, is_hermes_gateway_sts, is_sts_data_pvc, is_worker_sts, llm_id,
    migrate_shipped_templates, next_worker_name, openai_endpoint, openai_models_url, parse_model,
    parse_openai_api_key, parse_openai_base_url, preview_edge, preview_plan, pvc_name,
    requests_for, set_model_default, set_openai_compat, set_subscription, set_tts, size_fits,
    size_from_limits, space_config_name, sts_name_from_pod, tts_cm_env, tts_view, yaml_provider,
    Settings, SizeReq, SizeTpl, TtsSettings, BOARD_ANNOTATION, CLASS_ANNOTATION,
    DEFAULT_SPACE_SIZE, GATEWAY_APP, GATEWAY_CONFIG_CM, JOB_ANNOTATION, MODEL_PINNED_ANNOTATION,
    OWNER_ANNOTATION, PROJECT_ANNOTATION, SCHEDULE_ANNOTATION, SETTINGS_CM, SIZE_ANNOTATION,
    SLICE0_NAME, SPACE_LABEL, SPACE_TLS_CERT, SPACE_TLS_SECRET, TITLE_ANNOTATION, WORKER_LABEL,
};
use crate::stats::{STATS_CONTAINER, STATS_PORT, STATS_PULL_SECRET};

#[path = "director_sso.rs"]
mod director_sso;
use director_sso::{
    api_me, auth_callback, auth_login, auth_logout, deny_admin, deny_space, require_session,
    visible_spaces,
};

const HTML: &str = include_str!("../../../web/director.html");
const MASCOT_POSTER: &[u8] = include_bytes!("../../../web/assets/hermes-girl-panel.jpg");
const MASCOT_VIDEO: &[u8] = include_bytes!("../../../web/assets/hermes-girl-panel.mp4");
const BENCH_POSTER: &[u8] = include_bytes!("../../../web/assets/hermes-girl-bench.jpg");
const BENCH_VIDEO: &[u8] = include_bytes!("../../../web/assets/hermes-girl-bench.mp4");
const SNAP_VIDEO: &[u8] = include_bytes!("../../../web/assets/hermes-girl-snap.mp4");
const FIELD_MANAGER: &str = "bolster-operator";
const SETTINGS_TRIES: u32 = 8;
static REQ_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Clone)]
struct App {
    cluster: String,
    namespace: String,
    owner: String,
    session_secret: Vec<u8>,
    admins: Vec<String>,
    director_group: String,
    client: Option<Client>,
    usage_hist: Arc<Mutex<HashMap<String, UsageHist>>>,
    net_prev: Arc<Mutex<HashMap<String, NetSample>>>,
}

#[derive(Clone, Copy)]
struct NetSample {
    rx: u64,
    tx: u64,
    at: Instant,
}

#[derive(Default)]
struct UsageHist {
    cpu: VecDeque<u8>,
    mem: VecDeque<u8>,
    disk: VecDeque<u8>,
    net: VecDeque<u8>,
}

#[derive(Clone, Debug, Serialize)]
struct SpaceView {
    name: String,
    hash: String,
    slug: String,
    url: String,
    /// Hermes Web. Always the hash host Bolster manages (`space_public_url`).
    #[serde(rename = "web")]
    web: String,
    owner: String,
    phase: String,
    pvc: String,
    last: String,
    authentik: String,
    client: String,
    note: String,
    replicas: i32,
    cpu: String,
    mem: String,
    #[serde(rename = "diskCap")]
    disk_cap: String,
    size: String,
    image: String,
    created: String,
    kind: String,
    llm: LlmView,
    tts: TtsSettings,
    usage: UsageView,
    tls: TlsView,
    procs: Vec<Value>,
}

#[derive(Clone, Debug, Default, Serialize)]
struct TlsView {
    status: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    expires: String,
}

#[derive(Clone, Debug, Default, Serialize)]
struct LlmView {
    id: String,
    model: String,
    status: String,
    catalog: Vec<String>,
    source: String,
    #[serde(rename = "baseUrl", skip_serializing_if = "String::is_empty")]
    base_url: String,
    attached: bool,
    cloned: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
struct UsageView {
    #[serde(skip_serializing_if = "Option::is_none")]
    cpu: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mem: Option<String>,
    #[serde(rename = "cpuPct", skip_serializing_if = "Option::is_none")]
    cpu_pct: Option<u8>,
    #[serde(rename = "memPct", skip_serializing_if = "Option::is_none")]
    mem_pct: Option<u8>,
    #[serde(rename = "cpuHist", skip_serializing_if = "Vec::is_empty")]
    cpu_hist: Vec<u8>,
    #[serde(rename = "memHist", skip_serializing_if = "Vec::is_empty")]
    mem_hist: Vec<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    disk: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    net: Option<String>,
    #[serde(rename = "diskPct", skip_serializing_if = "Option::is_none")]
    disk_pct: Option<u8>,
    #[serde(rename = "netPct", skip_serializing_if = "Option::is_none")]
    net_pct: Option<u8>,
    #[serde(rename = "diskHist", skip_serializing_if = "Vec::is_empty")]
    disk_hist: Vec<u8>,
    #[serde(rename = "netHist", skip_serializing_if = "Vec::is_empty")]
    net_hist: Vec<u8>,
}

#[derive(Clone, Debug, Serialize)]
struct WorkerView {
    name: String,
    title: String,
    klass: String,
    job: String,
    phase: String,
    replicas: i32,
    size: String,
    cpu: String,
    mem: String,
    disk: String,
    image: String,
    persist: bool,
    board: String,
    project: String,
    schedule: String,
    model: String,
    last: String,
    owner: String,
    procs: Vec<Value>,
    usage: UsageView,
}

#[derive(Deserialize)]
struct ModelBody {
    #[serde(default)]
    model: String,
    #[serde(default)]
    provider: String,
    #[serde(default)]
    base_url: String,
    #[serde(default)]
    api_key: String,
}

#[derive(Deserialize)]
struct ProbeBody {
    #[serde(default)]
    base_url: String,
    #[serde(default)]
    api_key: String,
}

#[derive(Clone, Deserialize)]
struct WorkerBody {
    #[serde(default)]
    klass: String,
    #[serde(default)]
    job: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    size: String,
    #[serde(default)]
    schedule: String,
    #[serde(default)]
    board: String,
    #[serde(default)]
    project: String,
    #[serde(default)]
    model: String,
    #[serde(default)]
    replicas: Option<i32>,
}

#[derive(Deserialize)]
struct ReplicasBody {
    replicas: i32,
}

#[derive(Deserialize)]
struct SizeBody {
    #[serde(default)]
    size: String,
    #[serde(default)]
    to: String,
}

#[derive(Deserialize)]
struct ImageBody {
    #[serde(default)]
    to: String,
}

#[derive(Serialize)]
struct SettingsView {
    #[serde(flatten)]
    settings: Settings,
    latest: String,
    tags: Vec<String>,
}

pub async fn run() -> anyhow::Result<()> {
    let app = App::from_env().await;
    if app.client.is_some() {
        if let Err(err) = ensure(&app).await {
            tracing::warn!(error = %err, "director ensure failed; serving anyway");
        }
        ensure_director_oidc(&app).await;
        ensure_extra_spaces_oidc(&app).await;
        ensure_space_stats(&app).await;
        let bg = app.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(30)).await;
                if let Err(err) = ensure(&bg).await {
                    tracing::warn!(error = %err, "director ensure retry failed");
                }
                ensure_director_oidc(&bg).await;
                ensure_extra_spaces_oidc(&bg).await;
                ensure_space_stats(&bg).await;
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
    axum::serve(
        listener,
        router(app).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await?;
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
    let state = Arc::new(app);
    let public = Router::new()
        .route("/", get(index))
        .route("/assets/hermes-girl-panel.jpg", get(mascot_poster))
        .route("/assets/hermes-girl-panel.mp4", get(mascot_video))
        .route("/assets/hermes-girl-bench.jpg", get(bench_poster))
        .route("/assets/hermes-girl-bench.mp4", get(bench_video))
        .route("/assets/hermes-girl-snap.mp4", get(snap_video))
        .route("/api/health", get(health))
        .route("/api/me", get(api_me))
        .route("/auth/login", get(auth_login))
        .route("/auth/callback", get(auth_callback))
        .route("/auth/logout", get(auth_logout));
    let api = Router::new()
        .route("/api/settings", get(get_settings).put(put_settings))
        .route("/api/spaces", get(list_spaces).post(request_space))
        .route("/api/spaces/{name}", delete(delete_space))
        .route("/api/spaces/{name}/toggle", post(toggle_space))
        .route("/api/spaces/{name}/size", post(apply_size))
        .route("/api/spaces/{name}/size-request", post(request_size))
        .route("/api/spaces/{name}/model", put(put_model))
        .route("/api/spaces/{name}/tts", put(put_tts))
        .route("/api/spaces/{name}/tts/preview", post(post_tts_preview))
        .route("/api/spaces/{name}/models", get(list_space_models))
        .route("/api/spaces/{name}/models/probe", post(probe_space_models))
        .route("/api/spaces/{name}/image", put(put_space_image))
        .route("/api/workers", get(list_workers).post(spin_worker))
        .route("/api/workers/{name}", delete(delete_worker))
        .route("/api/workers/{name}/toggle", post(toggle_worker))
        .route("/api/workers/{name}/replicas", post(set_worker_replicas))
        .route("/api/workers/{name}/size", post(apply_worker_size))
        .route("/api/workers/{name}/image", put(put_worker_image))
        .route("/api/updates/roll", post(roll_updates))
        .route("/api/size-requests/{id}/approve", post(approve_size))
        .route("/api/size-requests/{id}/deny", post(deny_size))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            require_session,
        ));
    public.merge(api).with_state(state)
}

async fn index() -> Html<&'static str> {
    Html(HTML)
}

async fn mascot_poster() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "image/jpeg"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        MASCOT_POSTER,
    )
}

async fn mascot_video() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "video/mp4"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        MASCOT_VIDEO,
    )
}

async fn bench_poster() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "image/jpeg"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        BENCH_POSTER,
    )
}

async fn bench_video() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "video/mp4"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        BENCH_VIDEO,
    )
}

async fn snap_video() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "video/mp4"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        SNAP_VIDEO,
    )
}

async fn health() -> Json<Value> {
    Json(json!({
        "ok": true,
        "host": DIRECTOR_PUBLIC_HOST,
    }))
}

fn fail(status: StatusCode, msg: impl ToString) -> Response {
    (status, Json(json!({ "error": msg.to_string() }))).into_response()
}

fn spaces_ok(spaces: Vec<SpaceView>) -> Response {
    Json(spaces).into_response()
}

async fn list_spaces(State(app): State<Arc<App>>, Extension(sess): Extension<Session>) -> Response {
    match load_spaces(&app).await {
        Ok(spaces) => spaces_ok(visible_spaces(&sess, spaces)),
        Err(err) => {
            tracing::error!(error = %err, "list spaces");
            fail(StatusCode::INTERNAL_SERVER_ERROR, err)
        }
    }
}

async fn get_settings(
    State(app): State<Arc<App>>,
    Extension(_sess): Extension<Session>,
) -> Response {
    match settings_view(&app).await {
        Ok(s) => Json(s).into_response(),
        Err(err) => fail(StatusCode::INTERNAL_SERVER_ERROR, err),
    }
}

async fn put_settings(
    State(app): State<Arc<App>>,
    Extension(sess): Extension<Session>,
    Json(mut body): Json<Settings>,
) -> Response {
    if let Some(r) = deny_admin(&sess) {
        return r;
    }
    body.hermes = body.hermes.trim().to_string();
    if body.hermes.is_empty() {
        body.hermes = crate::hermes_image::default_hermes_channel();
    }
    if !hermes_channel_ok(&body.hermes) {
        return fail(StatusCode::BAD_REQUEST, "invalid Hermes tag");
    }
    match save_settings(&app, &body).await {
        Ok(()) => match settings_view(&app).await {
            Ok(s) => Json(s).into_response(),
            Err(err) => fail(StatusCode::INTERNAL_SERVER_ERROR, err),
        },
        Err(err) => fail(status_for(&err), err),
    }
}

async fn put_space_image(
    State(app): State<Arc<App>>,
    Extension(sess): Extension<Session>,
    Path(name): Path<String>,
    Json(body): Json<ImageBody>,
) -> Response {
    if let Some(r) = deny_space(&app, &sess, &name).await {
        return r;
    }
    match set_image(&app, &name, false, &body.to).await {
        Ok(()) => match load_spaces(&app).await {
            Ok(spaces) => spaces_ok(spaces),
            Err(err) => fail(StatusCode::INTERNAL_SERVER_ERROR, err),
        },
        Err(err) => fail(status_for(&err), err),
    }
}

async fn put_worker_image(
    State(app): State<Arc<App>>,
    Extension(sess): Extension<Session>,
    Path(name): Path<String>,
    Json(body): Json<ImageBody>,
) -> Response {
    if let Some(r) = deny_admin(&sess) {
        return r;
    }
    match set_image(&app, &name, true, &body.to).await {
        Ok(()) => match load_workers(&app).await {
            Ok(w) => Json(w).into_response(),
            Err(err) => fail(StatusCode::INTERNAL_SERVER_ERROR, err),
        },
        Err(err) => fail(status_for(&err), err),
    }
}

async fn roll_updates(
    State(app): State<Arc<App>>,
    Extension(sess): Extension<Session>,
) -> Response {
    if let Some(r) = deny_admin(&sess) {
        return r;
    }
    match roll_images(&app).await {
        Ok(spaces) => spaces_ok(spaces),
        Err(err) => fail(status_for(&err), err),
    }
}

async fn request_space(
    State(app): State<Arc<App>>,
    Extension(sess): Extension<Session>,
) -> Response {
    match create_space(&app, &sess.user).await {
        Ok(spaces) => spaces_ok(spaces),
        Err(err) => {
            tracing::error!(error = %err, "request space");
            fail(StatusCode::BAD_GATEWAY, err)
        }
    }
}

async fn toggle_space(
    State(app): State<Arc<App>>,
    Extension(sess): Extension<Session>,
    Path(name): Path<String>,
) -> Response {
    if let Some(r) = deny_space(&app, &sess, &name).await {
        return r;
    }
    match toggle(&app, &name).await {
        Ok(spaces) => spaces_ok(spaces),
        Err(err) => fail(status_for(&err), err),
    }
}

async fn delete_space(
    State(app): State<Arc<App>>,
    Extension(sess): Extension<Session>,
    Path(name): Path<String>,
) -> Response {
    if let Some(r) = deny_space(&app, &sess, &name).await {
        return r;
    }
    match remove_space(&app, &name).await {
        Ok(spaces) => spaces_ok(spaces),
        Err(err) => fail(status_for(&err), err),
    }
}

async fn apply_size(
    State(app): State<Arc<App>>,
    Extension(sess): Extension<Session>,
    Path(name): Path<String>,
    Json(body): Json<SizeBody>,
) -> Response {
    if let Some(r) = deny_space(&app, &sess, &name).await {
        return r;
    }
    let size = if body.size.is_empty() {
        body.to
    } else {
        body.size
    };
    match set_size(&app, &name, &size, false).await {
        Ok(spaces) => spaces_ok(spaces),
        Err(err) => fail(status_for(&err), err),
    }
}

async fn request_size(
    State(app): State<Arc<App>>,
    Extension(sess): Extension<Session>,
    Path(name): Path<String>,
    Json(body): Json<SizeBody>,
) -> Response {
    if let Some(r) = deny_space(&app, &sess, &name).await {
        return r;
    }
    let to = if body.to.is_empty() {
        body.size
    } else {
        body.to
    };
    match add_size_request(&app, &name, &to).await {
        Ok(s) => Json(s).into_response(),
        Err(err) => fail(status_for(&err), err),
    }
}

async fn approve_size(
    State(app): State<Arc<App>>,
    Extension(sess): Extension<Session>,
    Path(id): Path<String>,
) -> Response {
    if let Some(r) = deny_admin(&sess) {
        return r;
    }
    match resolve_size_request(&app, &id, true).await {
        Ok(s) => Json(s).into_response(),
        Err(err) => fail(status_for(&err), err),
    }
}

async fn deny_size(
    State(app): State<Arc<App>>,
    Extension(sess): Extension<Session>,
    Path(id): Path<String>,
) -> Response {
    if let Some(r) = deny_admin(&sess) {
        return r;
    }
    match resolve_size_request(&app, &id, false).await {
        Ok(s) => Json(s).into_response(),
        Err(err) => fail(status_for(&err), err),
    }
}

fn status_for(err: &anyhow::Error) -> StatusCode {
    let m = err.to_string();
    if m.contains("not found") {
        StatusCode::NOT_FOUND
    } else if m.contains("cannot delete")
        || m.contains("cannot stop")
        || m.contains("cannot patch")
        || m.contains("cannot update")
        || m.contains("increases only")
        || m.contains("already")
        || m.contains("settings conflict")
    {
        StatusCode::CONFLICT
    } else if m.contains("invalid")
        || m.contains("unknown size")
        || m.contains("must be")
        || m.contains("required")
        || m.contains("kind mismatch")
        || m.contains("no model block")
        || m.contains("not a fleet")
        || m.contains("not a Hermes")
        || m.contains("not applied")
        || m.contains("preview uses")
    {
        StatusCode::BAD_REQUEST
    } else if m.contains("Hub tags unavailable") {
        StatusCode::SERVICE_UNAVAILABLE
    } else {
        StatusCode::BAD_GATEWAY
    }
}

impl App {
    async fn from_env() -> Self {
        let cluster = std::env::var("BOLSTER_CLUSTER").unwrap_or_else(|_| "nprd-apps".into());
        let namespace = std::env::var("BOLSTER_NAMESPACE").unwrap_or_else(|_| "hermes".into());
        let owner = std::env::var("BOLSTER_DEFAULT_OWNER").unwrap_or_else(|_| "lee".into());
        let session_secret = session_secret_from_env();
        let admins = parse_csv(&std::env::var("BOLSTER_ADMINS").unwrap_or_else(|_| "lee".into()));
        let director_group = std::env::var("BOLSTER_DIRECTOR_GROUP").unwrap_or_default();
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
            owner,
            session_secret,
            admins,
            director_group,
            client,
            usage_hist: Arc::new(Mutex::new(HashMap::new())),
            net_prev: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    fn agent<'a>(&'a self, name: &'a str) -> AgentRef<'a> {
        AgentRef {
            cluster: &self.cluster,
            namespace: &self.namespace,
            name,
        }
    }
}

async fn kube(app: &App) -> anyhow::Result<Client> {
    app.client
        .clone()
        .ok_or_else(|| anyhow::anyhow!("kube client unavailable"))
}

async fn list_workers(
    State(app): State<Arc<App>>,
    Extension(sess): Extension<Session>,
) -> Response {
    if let Some(r) = deny_admin(&sess) {
        return r;
    }
    match load_workers(&app).await {
        Ok(workers) => Json(workers).into_response(),
        Err(err) => {
            tracing::error!(error = %err, "list workers");
            fail(StatusCode::INTERNAL_SERVER_ERROR, err)
        }
    }
}

async fn spin_worker(
    State(app): State<Arc<App>>,
    Extension(sess): Extension<Session>,
    Json(body): Json<WorkerBody>,
) -> Response {
    if let Some(r) = deny_admin(&sess) {
        return r;
    }
    match create_worker(&app, &body).await {
        Ok(workers) => Json(workers).into_response(),
        Err(err) => {
            tracing::error!(error = %err, "spin worker");
            fail(status_for(&err), err)
        }
    }
}

async fn toggle_worker(
    State(app): State<Arc<App>>,
    Extension(sess): Extension<Session>,
    Path(name): Path<String>,
) -> Response {
    if let Some(r) = deny_admin(&sess) {
        return r;
    }
    match toggle_named(&app, &name, true).await {
        Ok(_) => match load_workers(&app).await {
            Ok(w) => Json(w).into_response(),
            Err(err) => fail(StatusCode::INTERNAL_SERVER_ERROR, err),
        },
        Err(err) => fail(status_for(&err), err),
    }
}

async fn delete_worker(
    State(app): State<Arc<App>>,
    Extension(sess): Extension<Session>,
    Path(name): Path<String>,
) -> Response {
    if let Some(r) = deny_admin(&sess) {
        return r;
    }
    match remove_worker(&app, &name).await {
        Ok(w) => Json(w).into_response(),
        Err(err) => fail(status_for(&err), err),
    }
}

async fn set_worker_replicas(
    State(app): State<Arc<App>>,
    Extension(sess): Extension<Session>,
    Path(name): Path<String>,
    Json(body): Json<ReplicasBody>,
) -> Response {
    if let Some(r) = deny_admin(&sess) {
        return r;
    }
    match patch_replicas(&app, &name, body.replicas, true).await {
        Ok(_) => match load_workers(&app).await {
            Ok(w) => Json(w).into_response(),
            Err(err) => fail(StatusCode::INTERNAL_SERVER_ERROR, err),
        },
        Err(err) => fail(status_for(&err), err),
    }
}

async fn apply_worker_size(
    State(app): State<Arc<App>>,
    Extension(sess): Extension<Session>,
    Path(name): Path<String>,
    Json(body): Json<SizeBody>,
) -> Response {
    if let Some(r) = deny_admin(&sess) {
        return r;
    }
    let size = if body.size.is_empty() {
        body.to
    } else {
        body.size
    };
    match set_size(&app, &name, &size, true).await {
        Ok(_) => match load_workers(&app).await {
            Ok(w) => Json(w).into_response(),
            Err(err) => fail(StatusCode::INTERNAL_SERVER_ERROR, err),
        },
        Err(err) => fail(status_for(&err), err),
    }
}

async fn put_tts(
    State(app): State<Arc<App>>,
    Extension(sess): Extension<Session>,
    Path(name): Path<String>,
    Json(body): Json<TtsSettings>,
) -> Response {
    if let Some(r) = deny_space(&app, &sess, &name).await {
        return r;
    }
    match patch_tts(&app, &name, &body).await {
        Ok(spaces) => spaces_ok(spaces),
        Err(err) => fail(status_for(&err), err),
    }
}

async fn post_tts_preview(
    State(app): State<Arc<App>>,
    Extension(sess): Extension<Session>,
    Path(name): Path<String>,
    Json(body): Json<TtsSettings>,
) -> Response {
    if let Some(r) = deny_space(&app, &sess, &name).await {
        return r;
    }
    match preview_plan(&body) {
        Err(err) => fail(status_for(&err), err),
        Ok((voice, text)) => match preview_edge(&voice, &text).await {
            Ok(bytes) => (
                [
                    (header::CONTENT_TYPE, "audio/mpeg"),
                    (header::CACHE_CONTROL, "no-store"),
                ],
                bytes,
            )
                .into_response(),
            Err(err) => fail(StatusCode::BAD_GATEWAY, err),
        },
    }
}

async fn put_model(
    State(app): State<Arc<App>>,
    Extension(sess): Extension<Session>,
    Path(name): Path<String>,
    Json(body): Json<ModelBody>,
) -> Response {
    if let Some(r) = deny_space(&app, &sess, &name).await {
        return r;
    }
    match patch_model(&app, &name, &body).await {
        Ok(spaces) => spaces_ok(spaces),
        Err(err) => fail(status_for(&err), err),
    }
}

async fn probe_space_models(
    State(app): State<Arc<App>>,
    Extension(sess): Extension<Session>,
    Path(name): Path<String>,
    Json(body): Json<ProbeBody>,
) -> Response {
    if let Some(r) = deny_space(&app, &sess, &name).await {
        return r;
    }
    match probe_remote_models(&app, &name, &body.base_url, &body.api_key).await {
        Ok(llm) => Json(llm).into_response(),
        Err(err) => fail(status_for(&err), err),
    }
}

async fn list_space_models(
    State(app): State<Arc<App>>,
    Extension(sess): Extension<Session>,
    Path(name): Path<String>,
) -> Response {
    if let Some(r) = deny_space(&app, &sess, &name).await {
        return r;
    }
    match space_models(&app, &name).await {
        Ok(llm) => Json(llm).into_response(),
        Err(err) => fail(status_for(&err), err),
    }
}

async fn load_spaces(app: &App) -> anyhow::Result<Vec<SpaceView>> {
    let client = kube(app).await?;
    let sts_api: Api<StatefulSet> = Api::namespaced(client.clone(), &app.namespace);
    let pvc_api: Api<PersistentVolumeClaim> = Api::namespaced(client.clone(), &app.namespace);
    let cm_api: Api<ConfigMap> = Api::namespaced(client.clone(), &app.namespace);
    let (usage, procs) = load_usage(app, &client, &app.namespace).await;
    let tls = load_tls(&client, &app.namespace).await;
    let cms = match cm_api.list(&ListParams::default()).await {
        Ok(list) => list.items,
        Err(_) => Vec::new(),
    };
    let mut yaml_by_cm = std::collections::BTreeMap::new();
    let mut cm_data = std::collections::BTreeMap::new();
    for cm in cms {
        if let Some(name) = cm.metadata.name.clone() {
            if let Some(data) = cm.data.clone() {
                if let Some(y) = data.get("config.yaml").cloned() {
                    yaml_by_cm.insert(name.clone(), y);
                }
                cm_data.insert(name, data);
            }
        }
    }
    let list = sts_api.list(&ListParams::default()).await?;
    let mut out = Vec::new();
    for item in list {
        if is_worker_sts(&item) || !is_hermes_gateway_sts(&item) {
            continue;
        }
        let name = item.metadata.name.clone().unwrap_or_default();
        if name.is_empty() {
            continue;
        }
        let agent = app.agent(&name);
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
                if name == SLICE0_NAME {
                    app.owner.clone()
                } else {
                    String::new()
                }
            });
        let (cpu, mem, _) = container_resources(&item);
        let size = item
            .metadata
            .annotations
            .as_ref()
            .and_then(|a| a.get(SIZE_ANNOTATION).cloned())
            .filter(|s| matches!(s.as_str(), "small" | "medium" | "large"))
            .unwrap_or_else(|| size_from_limits(&cpu, &mem).into());
        let (disk_cap, pvc_phase) = match pvc_api.get(&pvc_name(&name)).await {
            Ok(pvc) => {
                let cap = pvc
                    .spec
                    .as_ref()
                    .and_then(|s| s.resources.as_ref())
                    .and_then(|r| r.requests.as_ref())
                    .and_then(|m| m.get("storage"))
                    .map(|q| q.0.clone())
                    .unwrap_or_else(|| "10Gi".into());
                let phase = pvc
                    .status
                    .as_ref()
                    .and_then(|s| s.phase.clone())
                    .unwrap_or_else(|| "Pending".into());
                (cap, phase)
            }
            Err(_) => ("10Gi".into(), "Pending".into()),
        };
        let pvc = if pvc_phase.eq_ignore_ascii_case("bound") {
            "bound"
        } else {
            "provisioning"
        };
        let created = item
            .metadata
            .creation_timestamp
            .as_ref()
            .map(|t| t.0.format("%Y-%m-%d").to_string())
            .unwrap_or_else(|| "—".into());
        let last = if replicas <= 0 { "stopped" } else { "live" };
        let url = space_public_url(agent);
        let yaml = yaml_by_cm
            .get(&space_config_name(&name))
            .cloned()
            .unwrap_or_default();
        let pin_ann = ann(&item, MODEL_PINNED_ANNOTATION);
        let (provider, _) = parse_model(&yaml);
        let pinned = model_is_pinned(pin_ann, &owner, &app.owner, !provider.is_empty());
        let llm = llm_from_yaml(&yaml, pinned);
        let mut u = usage.get(&name).cloned().unwrap_or_default();
        fill_usage_pct(&mut u, &cpu, &mem);
        record_hist(app, &name, &mut u);
        out.push(SpaceView {
            url: url.clone(),
            web: url,
            authentik: slug.clone(),
            client: format!("{slug}-webapp"),
            note: if name == SLICE0_NAME {
                "GitOps clone template (replicas 0). Label Friday locally.".into()
            } else {
                "Ingress host is the hash only. Label Friday locally.".into()
            },
            replicas,
            cpu,
            mem,
            disk_cap,
            size,
            image: image_tag(&item),
            created,
            kind: if name == SLICE0_NAME {
                "template".into()
            } else {
                "space".into()
            },
            llm,
            tts: tts_view(&yaml, cm_data.get(&space_config_name(&name))),
            usage: u,
            tls: tls.clone(),
            procs: procs.get(&name).cloned().unwrap_or_default(),
            name,
            hash,
            slug,
            owner,
            phase: phase.into(),
            pvc: pvc.into(),
            last: last.into(),
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

fn toggle_replicas(name: &str, replicas: i32) -> anyhow::Result<i32> {
    let dest = if replicas <= 0 { 1 } else { 0 };
    anyhow::ensure!(
        name != SLICE0_NAME || dest != 0,
        "cannot stop Slice 0 gateway"
    );
    Ok(dest)
}

async fn toggle(app: &App, name: &str) -> anyhow::Result<Vec<SpaceView>> {
    toggle_named(app, name, false).await?;
    load_spaces(app).await
}

async fn toggle_named(app: &App, name: &str, worker: bool) -> anyhow::Result<()> {
    let client = kube(app).await?;
    let sts_api: Api<StatefulSet> = Api::namespaced(client, &app.namespace);
    let item = sts_api.get(name).await?;
    anyhow::ensure!(is_hermes_gateway_sts(&item), "{name} is not a Hermes space");
    anyhow::ensure!(
        is_worker_sts(&item) == worker,
        if worker {
            "{name} is not a fleet worker"
        } else {
            "{name} is a fleet worker"
        }
    );
    let replicas = item.spec.as_ref().and_then(|s| s.replicas).unwrap_or(0);
    let dest = toggle_replicas(name, replicas)?;
    sts_api
        .patch(
            name,
            &PatchParams::default(),
            &Patch::Merge(json!({ "spec": { "replicas": dest } })),
        )
        .await?;
    Ok(())
}

async fn patch_replicas(app: &App, name: &str, dest: i32, worker: bool) -> anyhow::Result<()> {
    anyhow::ensure!((0..=8).contains(&dest), "replicas must be 0..=8");
    anyhow::ensure!(
        name != SLICE0_NAME || dest != 0,
        "cannot stop Slice 0 gateway"
    );
    let client = kube(app).await?;
    let sts_api: Api<StatefulSet> = Api::namespaced(client, &app.namespace);
    let item = sts_api.get(name).await?;
    anyhow::ensure!(is_hermes_gateway_sts(&item), "{name} is not a Hermes space");
    anyhow::ensure!(is_worker_sts(&item) == worker, "{name} kind mismatch");
    sts_api
        .patch(
            name,
            &PatchParams::default(),
            &Patch::Merge(json!({ "spec": { "replicas": dest } })),
        )
        .await?;
    Ok(())
}

async fn remove_space(app: &App, name: &str) -> anyhow::Result<Vec<SpaceView>> {
    anyhow::ensure!(
        name != SLICE0_NAME && name != DIRECTOR_SERVICE_NAME,
        "cannot delete Slice 0 gateway"
    );
    let client = kube(app).await?;
    let sts_api: Api<StatefulSet> = Api::namespaced(client.clone(), &app.namespace);
    let item = sts_api.get(name).await?;
    anyhow::ensure!(is_hermes_gateway_sts(&item), "{name} is not a Hermes space");
    anyhow::ensure!(!is_worker_sts(&item), "{name} is a fleet worker");
    let dp = DeleteParams::default();
    require_gone(sts_api.delete(name, &dp).await)?;
    let svc: Api<Service> = Api::namespaced(client.clone(), &app.namespace);
    warn_unless_gone("service", name, svc.delete(name, &dp).await);
    let ing: Api<Ingress> = Api::namespaced(client.clone(), &app.namespace);
    warn_unless_gone("ingress", name, ing.delete(name, &dp).await);
    let cm: Api<ConfigMap> = Api::namespaced(client.clone(), &app.namespace);
    let cm_name = space_config_name(name);
    warn_unless_gone("configmap", &cm_name, cm.delete(&cm_name, &dp).await);
    let pvc: Api<PersistentVolumeClaim> = Api::namespaced(client, &app.namespace);
    warn_unless_gone(
        "pvc",
        &pvc_name(name),
        pvc.delete(&pvc_name(name), &dp).await,
    );
    drop_hist(app, name);
    drop_space_oidc(app, name).await;
    load_spaces(app).await
}

async fn drop_space_oidc(app: &App, name: &str) {
    if name == SLICE0_NAME {
        return;
    }
    if !authentik_token_present() {
        tracing::debug!("AUTHENTIK_TOKEN unset; skip Authentik drop");
        return;
    }
    if let Err(err) = crate::authentik::drop_space(app.agent(name)).await {
        tracing::warn!(space = %name, error = %err, "Authentik OIDC drop failed");
    }
}

fn is_not_found(err: &kube::Error) -> bool {
    matches!(err, kube::Error::Api(status) if status.code == 404)
}

fn require_gone<T>(res: Result<T, kube::Error>) -> anyhow::Result<()> {
    match res {
        Ok(_) => Ok(()),
        Err(err) if is_not_found(&err) => Ok(()),
        Err(err) => Err(err.into()),
    }
}

fn warn_unless_gone<T>(kind: &str, name: &str, res: Result<T, kube::Error>) {
    if let Err(err) = res {
        if !is_not_found(&err) {
            tracing::warn!(kind, name, error = %err, "delete leftover failed");
        }
    }
}

async fn create_space(app: &App, owner: &str) -> anyhow::Result<Vec<SpaceView>> {
    let client = kube(app).await?;
    let sts_api: Api<StatefulSet> = Api::namespaced(client.clone(), &app.namespace);
    let gateway = sts_api.get(SLICE0_NAME).await?;
    anyhow::ensure!(
        is_hermes_gateway_sts(&gateway),
        "gateway STS is not a Hermes space"
    );
    let existing = load_spaces(app).await?;
    let mut taken = HashSet::new();
    for s in &existing {
        taken.insert(s.name.clone());
        if s.hash.is_empty() {
            taken.insert(space_hash(app.agent(&s.name)));
        } else {
            taken.insert(s.hash.clone());
        }
    }
    let mix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
        .wrapping_add(taken.len() as u128)
        .wrapping_add(1);
    let name = allocate_space_name(&app.cluster, &app.namespace, owner, &taken, mix)?;
    let cm_api: Api<ConfigMap> = Api::namespaced(client.clone(), &app.namespace);
    let gateway_cm = cm_api.get(GATEWAY_CONFIG_CM).await?;
    let src = gateway_cm
        .data
        .as_ref()
        .and_then(|d| d.get("config.yaml"))
        .ok_or_else(|| anyhow::anyhow!("{GATEWAY_CONFIG_CM} missing config.yaml"))?;
    let agent = app.agent(&name);
    let public_url = space_public_url(agent);
    let mut yaml = strip_cloned_model(&space_config_yaml(src, &public_url));
    yaml = maybe_pin_oauth(app, agent, &public_url, yaml, owner).await;
    let cm_name = space_config_name(&name);
    let settings = load_settings(app).await?;
    let size = DEFAULT_SPACE_SIZE;
    anyhow::ensure!(size_fits(&settings, size), "unknown size {size}");
    let tpl = settings
        .templates
        .get(size)
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("unknown size {size}"))?;
    let mut body = clone_sts(
        &gateway,
        &app.namespace,
        &name,
        owner,
        &cm_name,
        &stats_image(app).await,
    )?;
    let (_, _, cname) = container_resources(&body);
    let mut v = serde_json::to_value(&body)?;
    stamp_size(&mut v, size, &tpl, &cname);
    let tag = resolved_hermes_tag(&settings).await?;
    stamp_hermes_image(
        &mut v,
        &cname,
        &hermes_image_ref(&hermes_image(&body), &tag),
    );
    body = serde_json::from_value(v)?;
    cm_api
        .create(
            &PostParams::default(),
            &serde_json::from_value(space_config_cm(&app.namespace, &name, &yaml))?,
        )
        .await?;
    let dp = DeleteParams::default();
    if let Err(err) = sts_api.create(&PostParams::default(), &body).await {
        warn_unless_gone("configmap", &cm_name, cm_api.delete(&cm_name, &dp).await);
        return Err(err.into());
    }
    let svc: Api<Service> = Api::namespaced(client.clone(), &app.namespace);
    if let Err(err) = svc
        .create(
            &PostParams::default(),
            &serde_json::from_value(space_service(&app.namespace, &name))?,
        )
        .await
    {
        warn_unless_gone("statefulset", &name, sts_api.delete(&name, &dp).await);
        warn_unless_gone("configmap", &cm_name, cm_api.delete(&cm_name, &dp).await);
        return Err(err.into());
    }
    let host = space_ingress_host(app.agent(&name));
    let ing: Api<Ingress> = Api::namespaced(client, &app.namespace);
    if let Err(err) = ing
        .create(
            &PostParams::default(),
            &serde_json::from_value(space_ingress(&app.namespace, &name, &host))?,
        )
        .await
    {
        warn_unless_gone("service", &name, svc.delete(&name, &dp).await);
        warn_unless_gone("statefulset", &name, sts_api.delete(&name, &dp).await);
        warn_unless_gone("configmap", &cm_name, cm_api.delete(&cm_name, &dp).await);
        return Err(err.into());
    }
    load_spaces(app).await
}

fn stamp_size(v: &mut Value, size: &str, tpl: &SizeTpl, cname: &str) {
    if !v["metadata"]["annotations"].is_object() {
        v["metadata"]["annotations"] = json!({});
    }
    if let Some(ann) = v["metadata"]["annotations"].as_object_mut() {
        ann.insert(SIZE_ANNOTATION.to_string(), json!(size));
    }
    let (req_cpu, req_mem) = requests_for(size);
    let Some(arr) = v["spec"]["template"]["spec"]["containers"].as_array_mut() else {
        return;
    };
    let Some(idx) = arr.iter().position(|c| c["name"].as_str() == Some(cname)) else {
        return;
    };
    let Some(c) = arr.get_mut(idx) else {
        return;
    };
    c["resources"] = json!({
        "limits": { "cpu": tpl.cpu, "memory": tpl.mem },
        "requests": { "cpu": req_cpu, "memory": req_mem }
    });
    if let Some(arr) = v["spec"]["volumeClaimTemplates"].as_array_mut() {
        for claim in arr {
            let data = claim["metadata"]["name"].as_str() == Some("data")
                || claim["name"].as_str() == Some("data");
            if data {
                claim["spec"]["resources"]["requests"]["storage"] = json!(tpl.disk);
            }
        }
    }
}

fn clone_sts(
    src: &StatefulSet,
    namespace: &str,
    name: &str,
    owner: &str,
    config_cm: &str,
    stats_image: &str,
) -> anyhow::Result<StatefulSet> {
    let mut v = serde_json::to_value(src)?;
    v["metadata"] = json!({
        "name": name,
        "namespace": namespace,
        "labels": {
            "app.kubernetes.io/name": GATEWAY_APP,
            "app.kubernetes.io/part-of": "bolster",
            SPACE_LABEL: name,
        },
        "annotations": {
            OWNER_ANNOTATION: owner,
        }
    });
    v["status"] = Value::Null;
    v["spec"]["serviceName"] = json!(name);
    v["spec"]["replicas"] = json!(1);
    v["spec"]["selector"]["matchLabels"][SPACE_LABEL] = json!(name);
    v["spec"]["template"]["metadata"]["labels"][SPACE_LABEL] = json!(name);
    pin_config_volume(&mut v, config_cm)?;
    inject_tts_env(&mut v, config_cm);
    inject_stats_sidecar(&mut v, stats_image);
    Ok(serde_json::from_value(v)?)
}

const HERMES_CONTAINER: &str = "hermes";
const TTS_ENV_KEYS: &[(&str, &str)] = &[
    ("ELEVENLABS_API_KEY", "ELEVENLABS_API_KEY"),
    ("XAI_API_KEY", "XAI_API_KEY"),
];

fn inject_tts_env(sts: &mut Value, config_cm: &str) {
    let Some(arr) = sts["spec"]["template"]["spec"]["containers"].as_array_mut() else {
        return;
    };
    let Some(c) = arr
        .iter_mut()
        .find(|c| c["name"].as_str() == Some(HERMES_CONTAINER))
    else {
        return;
    };
    if !c["env"].is_array() {
        c["env"] = json!([]);
    }
    let Some(env) = c["env"].as_array_mut() else {
        return;
    };
    for (name, key) in TTS_ENV_KEYS {
        if env.iter().any(|e| e["name"].as_str() == Some(name)) {
            continue;
        }
        env.push(json!({
            "name": name,
            "valueFrom": {
                "configMapKeyRef": {
                    "name": config_cm,
                    "key": key,
                    "optional": true
                }
            }
        }));
    }
}

fn json_named_data(arr: Option<&Vec<Value>>) -> bool {
    arr.map(|vs| {
        vs.iter().any(|v| {
            v["name"].as_str() == Some("data") || v["metadata"]["name"].as_str() == Some("data")
        })
    })
    .unwrap_or(false)
}

fn json_has_data_volume(sts: &Value) -> bool {
    json_named_data(sts["spec"]["template"]["spec"]["volumes"].as_array())
        || json_named_data(sts["spec"]["volumeClaimTemplates"].as_array())
}

fn sts_has_data_volume(item: &StatefulSet) -> bool {
    let in_vols = item
        .spec
        .as_ref()
        .and_then(|s| s.template.spec.as_ref())
        .and_then(|p| p.volumes.as_ref())
        .map(|vs| vs.iter().any(|v| v.name == "data"))
        .unwrap_or(false);
    let in_vct = item
        .spec
        .as_ref()
        .and_then(|s| s.volume_claim_templates.as_ref())
        .map(|vs| {
            vs.iter()
                .any(|v| v.metadata.name.as_deref() == Some("data"))
        })
        .unwrap_or(false);
    in_vols || in_vct
}

fn inject_stats_sidecar(sts: &mut Value, image: &str) {
    if image.is_empty() || !json_has_data_volume(sts) {
        return;
    }
    let spec = &mut sts["spec"]["template"]["spec"];
    {
        let Some(arr) = spec["containers"].as_array_mut() else {
            return;
        };
        if let Some(c) = arr
            .iter_mut()
            .find(|c| c["name"].as_str() == Some(STATS_CONTAINER))
        {
            c["image"] = json!(image);
        } else {
            arr.push(stats_container(image));
        }
    }
    let secrets = spec
        .as_object_mut()
        .map(|o| o.entry("imagePullSecrets").or_insert_with(|| json!([])));
    if let Some(Value::Array(s)) = secrets {
        if !s
            .iter()
            .any(|e| e["name"].as_str() == Some(STATS_PULL_SECRET))
        {
            s.push(json!({ "name": STATS_PULL_SECRET }));
        }
    }
    spec["shareProcessNamespace"] = json!(true);
}

fn stats_container(image: &str) -> Value {
    json!({
        "name": STATS_CONTAINER,
        "image": image,
        "imagePullPolicy": "IfNotPresent",
        "args": ["stats"],
        "ports": [{
            "name": "stats",
            "containerPort": STATS_PORT,
            "protocol": "TCP",
        }],
        "env": [{ "name": "BOLSTER_STATS_DIR", "value": "/opt/data" }],
        "resources": {
            "requests": { "cpu": "10m", "memory": "16Mi" },
            "limits": { "cpu": "50m", "memory": "32Mi" }
        },
        "securityContext": {
            "allowPrivilegeEscalation": false,
            "readOnlyRootFilesystem": true,
            "runAsNonRoot": true,
            "runAsUser": 65532,
            "runAsGroup": 65532,
            "capabilities": { "drop": ["ALL"] }
        },
        "volumeMounts": [{
            "name": "data",
            "mountPath": "/opt/data",
            "readOnly": true
        }]
    })
}

fn stats_service_ports() -> Value {
    json!([
        { "name": "webapp", "port": 9120, "targetPort": "webapp" },
        { "name": "stats", "port": STATS_PORT, "targetPort": "stats" }
    ])
}

fn pin_config_volume(sts: &mut Value, config_cm: &str) -> anyhow::Result<()> {
    let vols = sts["spec"]["template"]["spec"]["volumes"]
        .as_array_mut()
        .ok_or_else(|| anyhow::anyhow!("gateway STS has no volumes"))?;
    let mut pinned = 0usize;
    for vol in vols {
        let from_cm = vol["configMap"]["name"].as_str();
        let named_cm = vol["name"].as_str() == Some("config") && from_cm.is_some();
        let from_gateway = from_cm == Some(GATEWAY_CONFIG_CM);
        if named_cm || from_gateway {
            vol["configMap"]["name"] = json!(config_cm);
            pinned += 1;
        }
    }
    anyhow::ensure!(
        pinned > 0,
        "gateway STS has no ConfigMap volume to pin off {GATEWAY_CONFIG_CM}"
    );
    Ok(())
}

fn relabel_worker(sts: &mut Value, name: &str, klass: &str, job: &str, title: &str) {
    if let Some(labels) = sts["metadata"]["labels"].as_object_mut() {
        labels.remove(SPACE_LABEL);
        labels.insert(WORKER_LABEL.to_string(), json!(name));
    }
    if let Some(ann) = sts["metadata"]["annotations"].as_object_mut() {
        ann.insert(CLASS_ANNOTATION.to_string(), json!(klass));
        ann.insert(JOB_ANNOTATION.to_string(), json!(job));
        ann.insert(TITLE_ANNOTATION.to_string(), json!(title));
    }
    if let Some(sel) = sts["spec"]["selector"]["matchLabels"].as_object_mut() {
        sel.remove(SPACE_LABEL);
        sel.insert(WORKER_LABEL.to_string(), json!(name));
    }
    if let Some(labels) = sts["spec"]["template"]["metadata"]["labels"].as_object_mut() {
        labels.remove(SPACE_LABEL);
        labels.insert(WORKER_LABEL.to_string(), json!(name));
    }
}

fn clone_worker_sts(
    src: &StatefulSet,
    namespace: &str,
    name: &str,
    owner: &str,
    config_cm: &str,
    stats_image: &str,
    body: &WorkerBody,
) -> anyhow::Result<StatefulSet> {
    let mut sts = serde_json::to_value(clone_sts(
        src,
        namespace,
        name,
        owner,
        config_cm,
        stats_image,
    )?)?;
    relabel_worker(
        &mut sts,
        name,
        body.klass.trim(),
        body.job.trim(),
        body.title.trim(),
    );
    Ok(serde_json::from_value(sts)?)
}

fn worker_config_cm(namespace: &str, name: &str, yaml: &str) -> Value {
    json!({
        "apiVersion": "v1",
        "kind": "ConfigMap",
        "metadata": {
            "name": space_config_name(name),
            "namespace": namespace,
            "labels": {
                "app.kubernetes.io/name": GATEWAY_APP,
                "app.kubernetes.io/part-of": "bolster",
                WORKER_LABEL: name,
            }
        },
        "data": { "config.yaml": yaml }
    })
}

fn worker_service(namespace: &str, name: &str) -> Value {
    json!({
        "apiVersion": "v1",
        "kind": "Service",
        "metadata": {
            "name": name,
            "namespace": namespace,
            "labels": {
                "app.kubernetes.io/name": GATEWAY_APP,
                "app.kubernetes.io/part-of": "bolster",
                WORKER_LABEL: name,
            }
        },
        "spec": {
            "selector": {
                "app.kubernetes.io/name": GATEWAY_APP,
                WORKER_LABEL: name,
            },
            "ports": stats_service_ports(),
        }
    })
}

fn is_detach_model(body: &ModelBody) -> bool {
    body.provider.trim().is_empty() && body.model.trim() == "-"
}

fn model_is_pinned(ann: &str, owner: &str, default_owner: &str, has_provider: bool) -> bool {
    match ann.trim() {
        "0" => false,
        "1" => true,
        _ => has_provider && !owner.is_empty() && owner == default_owner,
    }
}

fn llm_from_yaml(yaml: &str, pinned: bool) -> LlmView {
    let (provider, default) = parse_model(yaml);
    if provider.is_empty() && default.is_empty() {
        return LlmView::default();
    }
    let id = llm_id(&provider);
    let catalog = if default.is_empty() {
        Vec::new()
    } else {
        vec![default.clone()]
    };
    LlmView {
        status: if default.is_empty() {
            "disconnected".into()
        } else {
            "connected".into()
        },
        source: if yaml.is_empty() {
            String::new()
        } else {
            "config.yaml".into()
        },
        id,
        model: default,
        catalog,
        base_url: parse_openai_base_url(yaml),
        attached: pinned,
        cloned: !pinned,
    }
}

const HIST_LEN: usize = 8;
const MODELS_DEV: &str = "https://models.dev/api.json";

fn record_hist(app: &App, name: &str, u: &mut UsageView) {
    if u.cpu_pct.is_none() && u.mem_pct.is_none() && u.disk_pct.is_none() && u.net_pct.is_none() {
        return;
    }
    let Ok(mut map) = app.usage_hist.lock() else {
        return;
    };
    let e = map.entry(name.to_string()).or_default();
    push_hist(&mut e.cpu, u.cpu_pct);
    push_hist(&mut e.mem, u.mem_pct);
    push_hist(&mut e.disk, u.disk_pct);
    push_hist(&mut e.net, u.net_pct);
    u.cpu_hist = e.cpu.iter().copied().collect();
    u.mem_hist = e.mem.iter().copied().collect();
    u.disk_hist = e.disk.iter().copied().collect();
    u.net_hist = e.net.iter().copied().collect();
}

fn push_hist(buf: &mut VecDeque<u8>, pct: Option<u8>) {
    if let Some(p) = pct {
        buf.push_back(p);
        while buf.len() > HIST_LEN {
            buf.pop_front();
        }
    }
}

fn drop_hist(app: &App, name: &str) {
    if let Ok(mut map) = app.usage_hist.lock() {
        map.remove(name);
    }
    if let Ok(mut map) = app.net_prev.lock() {
        map.remove(name);
    }
}

fn cert_resource() -> ApiResource {
    ApiResource {
        group: "cert-manager.io".into(),
        version: "v1".into(),
        api_version: "cert-manager.io/v1".into(),
        kind: "Certificate".into(),
        plural: "certificates".into(),
    }
}

fn format_expires(rfc3339: &str) -> String {
    let date = rfc3339.get(..10).unwrap_or("");
    let Ok(y) = date.get(..4).unwrap_or("").parse::<i32>() else {
        return String::new();
    };
    let Ok(m) = date.get(5..7).unwrap_or("").parse::<u8>() else {
        return String::new();
    };
    let Ok(d) = date.get(8..10).unwrap_or("").parse::<u8>() else {
        return String::new();
    };
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return String::new();
    }
    format!("{:02}/{:02}/{:02}", m, d, (y.unsigned_abs() % 100) as u8)
}

fn not_after_unix(rfc3339: &str) -> Option<u64> {
    let date = rfc3339.get(..10)?;
    let y: i32 = date.get(..4)?.parse().ok()?;
    let m: u32 = date.get(5..7)?.parse().ok()?;
    let d: u32 = date.get(8..10)?.parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let mut yday = d.saturating_sub(1);
    const CUM: [u32; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
    yday = yday.saturating_add(CUM[(m - 1) as usize]);
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    if leap && m > 2 {
        yday += 1;
    }
    let years = (y - 1970) as i64;
    let leaps =
        ((y - 1) / 4 - 1969 / 4) - ((y - 1) / 100 - 1969 / 100) + ((y - 1) / 400 - 1969 / 400);
    let days = years * 365 + leaps as i64 + yday as i64;
    let mut secs = (days * 86400) as u64;
    if rfc3339.len() >= 19 && rfc3339.as_bytes().get(10) == Some(&b'T') {
        let h: u64 = rfc3339.get(11..13)?.parse().ok()?;
        let mi: u64 = rfc3339.get(14..16)?.parse().ok()?;
        let s: u64 = rfc3339.get(17..19)?.parse().ok()?;
        if h < 24 && mi < 60 && s < 60 {
            secs = secs.saturating_add(h * 3600 + mi * 60 + s);
        }
    }
    let offset = tz_offset_secs(rfc3339).unwrap_or(0);
    Some((secs as i64).saturating_sub(offset).max(0) as u64)
}

fn tz_offset_secs(rfc3339: &str) -> Option<i64> {
    let t = rfc3339.find('T')?;
    let tail = rfc3339.get(t + 1..)?;
    if tail.ends_with('Z') || tail.ends_with('z') {
        return Some(0);
    }
    let plus = tail.rfind('+');
    let minus = tail.rfind('-').filter(|&i| i > 2);
    let (sign, at) = match (plus, minus) {
        (Some(i), None) => (1i64, i),
        (None, Some(i)) => (-1i64, i),
        (Some(p), Some(m)) if p > m => (1i64, p),
        (Some(_), Some(m)) => (-1i64, m),
        _ => return Some(0),
    };
    let off = tail.get(at + 1..)?;
    let hh: i64 = off.get(..2)?.parse().ok()?;
    let mm: i64 = if off.len() >= 5 {
        off.get(3..5)?.parse().ok()?
    } else {
        off.get(2..4)?.parse().ok()?
    };
    Some(sign * (hh * 3600 + mm * 60))
}

fn tls_from_cert(item: &DynamicObject) -> TlsView {
    let status = item.data.get("status");
    let not_after = status
        .and_then(|s| s.get("notAfter"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let ready = status
        .and_then(|s| s.get("conditions"))
        .and_then(|c| c.as_array())
        .and_then(|arr| {
            arr.iter()
                .find(|c| c.get("type").and_then(|t| t.as_str()) == Some("Ready"))
        })
        .and_then(|c| c.get("status").and_then(|s| s.as_str()))
        .unwrap_or("");
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let expired = not_after_unix(not_after).map(|t| t < now).unwrap_or(false);
    let word = if expired {
        "expired"
    } else if ready == "True" && !not_after.is_empty() {
        "valid"
    } else {
        "pending"
    };
    TlsView {
        status: word.into(),
        expires: format_expires(not_after),
    }
}

async fn load_tls(client: &Client, ns: &str) -> TlsView {
    let api: Api<DynamicObject> = Api::namespaced_with(client.clone(), ns, &cert_resource());
    match api.get(SPACE_TLS_CERT).await {
        Ok(item) => tls_from_cert(&item),
        Err(_) => TlsView {
            status: "pending".into(),
            expires: String::new(),
        },
    }
}

fn parse_model_ids(v: &Value) -> Vec<String> {
    let mut out = Vec::new();
    match v {
        Value::Array(arr) => {
            for item in arr {
                if let Some(s) = item.as_str() {
                    if !s.is_empty() {
                        out.push(s.to_string());
                    }
                } else if let Some(s) = item.get("id").and_then(|x| x.as_str()) {
                    if !s.is_empty() {
                        out.push(s.to_string());
                    }
                }
            }
        }
        Value::Object(map) => {
            for key in ["catalog", "models", "data"] {
                if let Some(arr) = map.get(key) {
                    out.extend(parse_model_ids(arr));
                }
            }
        }
        Value::String(s) if !s.is_empty() => out.push(s.clone()),
        _ => {}
    }
    out
}

fn parse_xai_ids(v: &Value) -> Vec<String> {
    let mut out = Vec::new();
    match v {
        Value::Object(map) => {
            if map.contains_key("models") || map.contains_key("data") || map.contains_key("catalog")
            {
                out.extend(
                    parse_model_ids(v)
                        .into_iter()
                        .filter(|id| id.contains("grok") || id.starts_with("xai/")),
                );
            }
            for (k, item) in map {
                let id = item
                    .get("id")
                    .and_then(|x| x.as_str())
                    .unwrap_or(k.as_str());
                let xai = item.get("provider").and_then(|p| p.as_str()) == Some("xai")
                    || item.get("providers").and_then(|p| p.get("xai")).is_some()
                    || k.starts_with("grok-")
                    || id.starts_with("grok-")
                    || id.starts_with("xai/grok");
                if xai {
                    let clean = id.strip_prefix("xai/").unwrap_or(id);
                    if clean.starts_with("grok") {
                        out.push(clean.to_string());
                    }
                }
            }
        }
        _ => out.extend(parse_model_ids(v)),
    }
    out.sort();
    out.dedup();
    out
}

async fn http_json(url: &str) -> Option<Value> {
    http_json_get(url, None).await
}

async fn spawn_openai_endpoint(raw: &str) -> Option<String> {
    let s = raw.to_owned();
    tokio::task::spawn_blocking(move || openai_endpoint(&s))
        .await
        .ok()
        .flatten()
}

async fn spawn_openai_models_url(base: &str) -> Option<String> {
    let s = base.to_owned();
    tokio::task::spawn_blocking(move || openai_models_url(&s))
        .await
        .ok()
        .flatten()
}

async fn spawn_connect_addr(host: String, port: u16) -> Option<SocketAddr> {
    tokio::task::spawn_blocking(move || allowed_connect_addr(&host, port))
        .await
        .ok()
        .flatten()
}

async fn http_json_get(url: &str, api_key: Option<&str>) -> Option<Value> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(8))
        .build()
        .ok()?;
    http_json_send(&client, url, api_key).await
}

/// Probe a user-supplied OpenAI URL: pin the denylist-checked IP and refuse redirects.
async fn http_json_get_openai(url: &str, api_key: Option<&str>) -> Option<Value> {
    let parsed = url::Url::parse(url).ok()?;
    let host = parsed.host_str()?.to_string();
    let port = parsed.port_or_known_default()?;
    let addr = spawn_connect_addr(host.clone(), port).await?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(8))
        .redirect(reqwest::redirect::Policy::none())
        .resolve(&host, addr)
        .build()
        .ok()?;
    http_json_send(&client, url, api_key).await
}

async fn http_json_send(
    client: &reqwest::Client,
    url: &str,
    api_key: Option<&str>,
) -> Option<Value> {
    let mut req = client.get(url);
    if let Some(k) = api_key.filter(|s| !s.is_empty()) {
        req = req.bearer_auth(k);
    }
    let res = req.send().await.ok()?;
    if !res.status().is_success() {
        return None;
    }
    res.json().await.ok()
}

async fn probe_openai_catalog(base_url: &str, api_key: Option<&str>) -> Vec<String> {
    let Some(url) = spawn_openai_models_url(base_url).await else {
        return Vec::new();
    };
    let mut ids = Vec::new();
    if let Some(v) = http_json_get_openai(&url, api_key).await {
        ids.extend(parse_model_ids(&v));
    }
    ids
}

async fn probe_remote_models(
    app: &App,
    name: &str,
    base_url: &str,
    api_key: &str,
) -> anyhow::Result<LlmView> {
    anyhow::ensure!(
        spawn_openai_endpoint(base_url).await.is_some(),
        "invalid base_url"
    );
    anyhow::ensure!(crate::spaces::valid_api_key(api_key), "invalid api_key");
    let spaces = load_spaces(app).await?;
    let space = spaces
        .iter()
        .find(|s| s.name == name)
        .ok_or_else(|| anyhow::anyhow!("{name} not found"))?;
    anyhow::ensure!(space.kind != "template", "{name} is the clone template");
    let ids = probe_openai_catalog(base_url, Some(api_key).filter(|s| !s.is_empty())).await;
    Ok(LlmView {
        id: "custom:openai".into(),
        model: space.llm.model.clone(),
        status: if ids.is_empty() {
            "disconnected".into()
        } else {
            "connected".into()
        },
        catalog: merge_catalog(&space.llm.model, ids),
        source: "openai".into(),
        base_url: spawn_openai_endpoint(base_url).await.unwrap_or_default(),
        attached: true,
        cloned: false,
    })
}

fn merge_catalog(current: &str, mut ids: Vec<String>) -> Vec<String> {
    ids.retain(|id| crate::spaces::valid_model_id(id));
    ids.sort();
    ids.dedup();
    if !current.is_empty() && !ids.iter().any(|id| id == current) {
        ids.insert(0, current.to_string());
    }
    ids
}

async fn query_model_catalog(app: &App, name: &str, llm: &LlmView) -> Vec<String> {
    if llm.id.starts_with("custom:") && spawn_openai_endpoint(&llm.base_url).await.is_some() {
        let key = load_openai_key(app, name).await;
        let ids = probe_openai_catalog(&llm.base_url, key.as_deref()).await;
        return merge_catalog(&llm.model, ids);
    }
    let mut ids = Vec::new();
    let base = format!("http://{}.{}.svc:9120", name, app.namespace);
    for path in ["/api/models", "/v1/models"] {
        if let Some(v) = http_json(&format!("{base}{path}")).await {
            ids.extend(parse_model_ids(&v));
        }
        if !ids.is_empty() {
            break;
        }
    }
    if ids.is_empty() && llm.id == "xai-oauth" {
        if let Some(v) = http_json(MODELS_DEV).await {
            ids.extend(parse_xai_ids(&v));
        }
    }
    merge_catalog(&llm.model, ids)
}

async fn load_openai_key(app: &App, name: &str) -> Option<String> {
    let client = kube(app).await.ok()?;
    let cm_api: Api<ConfigMap> = Api::namespaced(client, &app.namespace);
    let cm = cm_api.get(&space_config_name(name)).await.ok()?;
    let yaml = cm.data.as_ref().and_then(|d| d.get("config.yaml"))?;
    let key = parse_openai_api_key(yaml);
    if key.is_empty() {
        None
    } else {
        Some(key)
    }
}

async fn space_models(app: &App, name: &str) -> anyhow::Result<LlmView> {
    let spaces = load_spaces(app).await?;
    let space = spaces
        .iter()
        .find(|s| s.name == name)
        .ok_or_else(|| anyhow::anyhow!("{name} not found"))?;
    anyhow::ensure!(space.kind != "template", "{name} is the clone template");
    let mut llm = space.llm.clone();
    let catalog = query_model_catalog(app, name, &llm).await;
    if !catalog.is_empty() {
        llm.catalog = catalog;
        llm.source = "query".into();
        llm.status = if llm.model.is_empty() {
            "disconnected".into()
        } else {
            "connected".into()
        };
    }
    Ok(llm)
}

fn fill_usage_pct(u: &mut UsageView, cpu_limit: &str, mem_limit: &str) {
    if let Some(cpu) = &u.cpu {
        let used = crate::spaces::cpu_millis(cpu);
        let lim = crate::spaces::cpu_millis(cpu_limit);
        if let Some(pct) = used.checked_mul(100).and_then(|n| n.checked_div(lim)) {
            u.cpu_pct = Some(pct.min(100) as u8);
        }
    }
    if let Some(mem) = &u.mem {
        let used = crate::spaces::mem_mi(mem);
        let lim = crate::spaces::mem_mi(mem_limit);
        if let Some(pct) = used.checked_mul(100).and_then(|n| n.checked_div(lim)) {
            u.mem_pct = Some(pct.min(100) as u8);
        }
    }
}

fn pod_metrics_resource() -> ApiResource {
    ApiResource {
        group: "metrics.k8s.io".into(),
        version: "v1beta1".into(),
        api_version: "metrics.k8s.io/v1beta1".into(),
        kind: "PodMetrics".into(),
        plural: "pods".into(),
    }
}

async fn load_pod_usage(
    client: &Client,
    ns: &str,
) -> std::collections::BTreeMap<String, UsageView> {
    let api: Api<DynamicObject> = Api::namespaced_with(client.clone(), ns, &pod_metrics_resource());
    let Ok(list) = api.list(&ListParams::default()).await else {
        return std::collections::BTreeMap::new();
    };
    let mut totals: std::collections::BTreeMap<String, (u64, u64)> =
        std::collections::BTreeMap::new();
    for item in list {
        let pod = item.metadata.name.clone().unwrap_or_default();
        let sts = sts_name_from_pod(&pod).to_string();
        let mut cpu_m = 0u64;
        let mut mem_mi = 0u64;
        if let Some(containers) = item.data.get("containers").and_then(|c| c.as_array()) {
            for c in containers {
                if let Some(usage) = c.get("usage") {
                    if let Some(cpu) = usage.get("cpu").and_then(|v| v.as_str()) {
                        cpu_m = cpu_m.saturating_add(crate::spaces::cpu_millis(cpu));
                    }
                    if let Some(mem) = usage.get("memory").and_then(|v| v.as_str()) {
                        mem_mi = mem_mi.saturating_add(crate::spaces::mem_mi(mem));
                    }
                }
            }
        }
        if cpu_m == 0 && mem_mi == 0 {
            continue;
        }
        let e = totals.entry(sts).or_insert((0, 0));
        e.0 = e.0.saturating_add(cpu_m);
        e.1 = e.1.saturating_add(mem_mi);
    }
    totals
        .into_iter()
        .map(|(sts, (cpu_m, mem_mi))| {
            (
                sts,
                UsageView {
                    cpu: Some(format!("{cpu_m}m")),
                    mem: Some(format!("{mem_mi}Mi")),
                    ..Default::default()
                },
            )
        })
        .collect()
}

const NET_CAP_MBPS: f64 = 1000.0;

async fn load_usage(
    app: &App,
    client: &Client,
    ns: &str,
) -> (
    std::collections::BTreeMap<String, UsageView>,
    std::collections::BTreeMap<String, Vec<Value>>,
) {
    let mut usage = load_pod_usage(client, ns).await;
    let procs = merge_sidecar_stats(app, client, ns, &mut usage).await;
    (usage, procs)
}

fn dns_label(s: &str) -> bool {
    !s.is_empty() && s.len() <= 63 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

async fn merge_sidecar_stats(
    app: &App,
    client: &Client,
    ns: &str,
    usage: &mut std::collections::BTreeMap<String, UsageView>,
) -> std::collections::BTreeMap<String, Vec<Value>> {
    if !dns_label(ns) {
        return std::collections::BTreeMap::new();
    }
    let sts_api: Api<StatefulSet> = Api::namespaced(client.clone(), ns);
    let list = match sts_api.list(&ListParams::default()).await {
        Ok(list) => list.items,
        Err(_) => return std::collections::BTreeMap::new(),
    };
    let http = match reqwest::Client::builder()
        .timeout(Duration::from_millis(400))
        .build()
    {
        Ok(c) => c,
        Err(_) => return std::collections::BTreeMap::new(),
    };
    let mut names = Vec::new();
    for item in list {
        if !is_hermes_gateway_sts(&item) && !is_worker_sts(&item) {
            continue;
        }
        let Some(name) = item.metadata.name.as_deref() else {
            continue;
        };
        if name == SLICE0_NAME || !dns_label(name) {
            continue;
        }
        names.push(name.to_string());
    }
    let ns = ns.to_string();
    let mut set = tokio::task::JoinSet::new();
    for name in names {
        let http = http.clone();
        let ns = ns.clone();
        set.spawn(async move {
            fetch_sidecar_stats(&http, &ns, &name)
                .await
                .map(|s| (name, s))
        });
    }
    let mut totals: std::collections::BTreeMap<String, (u64, u64, u64, u64)> =
        std::collections::BTreeMap::new();
    let mut procs: std::collections::BTreeMap<String, Vec<Value>> =
        std::collections::BTreeMap::new();
    while let Some(joined) = set.join_next().await {
        if let Ok(Some((name, stats))) = joined {
            totals.insert(
                name.clone(),
                (stats.disk_used, stats.disk_cap, stats.rx, stats.tx),
            );
            if !stats.procs.is_empty() {
                procs.insert(name, stats.procs);
            }
        }
    }
    apply_disk_net_totals(app, usage, totals, Instant::now());
    procs
}

struct SidecarSnap {
    disk_used: u64,
    disk_cap: u64,
    rx: u64,
    tx: u64,
    procs: Vec<Value>,
}

async fn fetch_sidecar_stats(http: &reqwest::Client, ns: &str, name: &str) -> Option<SidecarSnap> {
    let url = format!("http://{name}.{ns}.svc:{STATS_PORT}/stats");
    let v: Value = http.get(url).send().await.ok()?.json().await.ok()?;
    Some(SidecarSnap {
        disk_used: json_u64(v.get("diskUsed")),
        disk_cap: json_u64(v.get("diskCap")),
        rx: json_u64(v.get("rxBytes")),
        tx: json_u64(v.get("txBytes")),
        procs: sidecar_procs(&v),
    })
}

fn clip_field(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn sidecar_procs(v: &Value) -> Vec<Value> {
    let Some(arr) = v.get("procs").and_then(|x| x.as_array()) else {
        return Vec::new();
    };
    arr.iter()
        .take(16)
        .filter_map(|p| {
            let id = clip_field(p.get("id").and_then(|x| x.as_str()).unwrap_or(""), 32);
            if id.is_empty() {
                return None;
            }
            let kind = clip_field(p.get("kind").and_then(|x| x.as_str()).unwrap_or("proc"), 16);
            let killable = kind != "hermes" && kind != "gateway" && kind != "worker";
            Some(json!({
                "id": id,
                "kind": kind,
                "name": clip_field(p.get("name").and_then(|x| x.as_str()).unwrap_or(""), 64),
                "cpu": clip_field(p.get("cpu").and_then(|x| x.as_str()).unwrap_or(""), 16),
                "mem": clip_field(p.get("mem").and_then(|x| x.as_str()).unwrap_or(""), 16),
                "age": clip_field(p.get("age").and_then(|x| x.as_str()).unwrap_or(""), 16),
                "killable": killable,
            }))
        })
        .collect()
}

fn apply_disk_net_totals(
    app: &App,
    usage: &mut std::collections::BTreeMap<String, UsageView>,
    totals: std::collections::BTreeMap<String, (u64, u64, u64, u64)>,
    now: Instant,
) {
    for (sts, (used, cap, rx, tx)) in totals {
        let e = usage.entry(sts.clone()).or_default();
        if cap > 0 {
            e.disk = Some(format_bytes(used));
            e.disk_pct = Some(((used as u128 * 100 / cap as u128).min(100)) as u8);
        }
        apply_net_rate(app, &sts, e, rx, tx, now);
    }
}

fn json_u64(v: Option<&Value>) -> u64 {
    v.and_then(|v| v.as_u64().or_else(|| v.as_f64().map(|f| f as u64)))
        .unwrap_or(0)
}

fn usable_stats_image(img: &str) -> bool {
    if img.is_empty() {
        return false;
    }
    let name = img.rsplit('/').next().unwrap_or(img);
    matches!(name.rsplit_once(':'), Some((_, tag)) if !tag.is_empty() && tag != "latest")
}

/// Recycle the space pod only when stats is missing, `:latest`, or
/// `shareProcessNamespace` is off. An older digest stays put so an
/// operator image roll does not restart Hermes.
fn stats_sidecar_needs_roll(stats_now: Option<&str>, share: bool) -> bool {
    !share || !usable_stats_image(stats_now.unwrap_or(""))
}

/// Apply a newer sidecar digest only when the space is stopped, or when
/// a reboot is already required. A running replica keeps Hermes up.
fn stats_sidecar_should_patch(
    stats_now: Option<&str>,
    share: bool,
    desired: &str,
    replicas: i32,
) -> bool {
    if !usable_stats_image(desired) {
        return false;
    }
    if stats_sidecar_needs_roll(stats_now, share) {
        return true;
    }
    replicas == 0 && stats_now != Some(desired)
}

fn stats_image_for_rollout<'a>(item: &StatefulSet, discovered: &'a str) -> Option<&'a str> {
    if sts_has_data_volume(item)
        && sts_stats_image(item).is_some()
        && usable_stats_image(discovered)
    {
        Some(discovered)
    } else {
        None
    }
}

fn pick_usable_image<I>(imgs: I) -> Option<String>
where
    I: IntoIterator<Item = String>,
{
    let mut seen: Option<String> = None;
    for img in imgs {
        if !usable_stats_image(&img) {
            continue;
        }
        match &seen {
            None => seen = Some(img),
            Some(prev) if prev == &img => {}
            Some(_) => return None,
        }
    }
    seen
}

fn operator_pod_image(pods: &[Pod]) -> Option<String> {
    pick_usable_image(pods.iter().map(|p| {
        p.spec
            .as_ref()
            .and_then(|spec| spec.containers.iter().find(|c| c.name == "operator"))
            .and_then(|c| c.image.clone())
            .unwrap_or_default()
    }))
}

fn sts_stats_image(item: &StatefulSet) -> Option<String> {
    pick_usable_image(
        item.spec
            .as_ref()
            .and_then(|s| s.template.spec.as_ref())
            .and_then(|p| p.containers.iter().find(|c| c.name == STATS_CONTAINER))
            .and_then(|c| c.image.clone()),
    )
}

async fn stats_image(app: &App) -> String {
    if let Ok(img) = std::env::var("BOLSTER_STATS_IMAGE") {
        if usable_stats_image(&img) {
            return img;
        }
        if !img.is_empty() {
            tracing::warn!(image = %img, "BOLSTER_STATS_IMAGE ignored (not a digest tag)");
        }
    }
    let Some(client) = &app.client else {
        return String::new();
    };
    let pods: Api<Pod> = Api::namespaced(client.clone(), &app.namespace);
    if let Ok(pod_name) = std::env::var("HOSTNAME") {
        if dns_label(&pod_name) {
            if let Ok(p) = pods.get(&pod_name).await {
                if let Some(img) = operator_pod_image(std::slice::from_ref(&p)) {
                    return img;
                }
            }
        }
    }
    let lp = ListParams::default().labels("app.kubernetes.io/name=bolster-operator");
    match pods.list(&lp).await {
        Ok(list) => {
            if let Some(img) = operator_pod_image(&list.items) {
                return img;
            }
        }
        Err(err) => {
            tracing::error!(error = %err, "list operator pods for stats image failed");
        }
    }
    String::new()
}

async fn ensure_space_stats(app: &App) {
    let Some(client) = &app.client else {
        return;
    };
    let sts_api: Api<StatefulSet> = Api::namespaced(client.clone(), &app.namespace);
    let svc_api: Api<Service> = Api::namespaced(client.clone(), &app.namespace);
    let list = match sts_api.list(&ListParams::default()).await {
        Ok(list) => list.items,
        Err(err) => {
            tracing::warn!(error = %err, "list STS for stats sidecar failed");
            return;
        }
    };
    let discovered = stats_image(app).await;
    let pp = PatchParams::default();
    for item in list {
        if !is_hermes_gateway_sts(&item) && !is_worker_sts(&item) {
            continue;
        }
        let Some(name) = item.metadata.name.clone() else {
            continue;
        };
        if name == SLICE0_NAME || !dns_label(&name) {
            continue;
        }
        let tpl = item.spec.as_ref().and_then(|s| s.template.spec.as_ref());
        let stats_now = tpl.and_then(|p| {
            p.containers
                .iter()
                .find(|c| c.name == STATS_CONTAINER)
                .and_then(|c| c.image.clone())
        });
        let image = if usable_stats_image(&discovered) {
            discovered.clone()
        } else {
            sts_stats_image(&item).unwrap_or_default()
        };
        let has_data = sts_has_data_volume(&item);
        let share = tpl.and_then(|p| p.share_process_namespace).unwrap_or(false);
        let replicas = item.spec.as_ref().and_then(|s| s.replicas).unwrap_or(1);
        if has_data && stats_sidecar_should_patch(stats_now.as_deref(), share, &image, replicas) {
            let Ok(mut v) = serde_json::to_value(&item) else {
                continue;
            };
            inject_stats_sidecar(&mut v, &image);
            let patch = json!({
                "spec": {
                    "template": {
                        "spec": {
                            "shareProcessNamespace": true,
                            "containers": v["spec"]["template"]["spec"]["containers"],
                            "imagePullSecrets": [{ "name": STATS_PULL_SECRET }]
                        }
                    }
                }
            });
            if let Err(err) = sts_api.patch(&name, &pp, &Patch::Strategic(patch)).await {
                tracing::warn!(sts = %name, error = %err, "stats sidecar patch failed");
            }
        }
        if let Ok(svc) = svc_api.get(&name).await {
            let has_port = svc
                .spec
                .as_ref()
                .and_then(|s| s.ports.as_ref())
                .map(|ps| ps.iter().any(|p| p.name.as_deref() == Some("stats")))
                .unwrap_or(false);
            if !has_port {
                let patch = json!({
                    "spec": { "ports": stats_service_ports() }
                });
                if let Err(err) = svc_api.patch(&name, &pp, &Patch::Strategic(patch)).await {
                    tracing::warn!(svc = %name, error = %err, "stats port patch failed");
                }
            }
        }
    }
}

fn format_bytes(n: u64) -> String {
    const K: u64 = 1024;
    if n >= K * K * K {
        format!("{}Gi", n / (K * K * K))
    } else if n >= K * K {
        format!("{}Mi", n / (K * K))
    } else if n >= K {
        format!("{}Ki", n / K)
    } else {
        format!("{n}B")
    }
}

fn format_mbps(mbps: f64) -> String {
    if mbps < 10.0 {
        format!("{mbps:.2} Mbps")
    } else {
        format!("{:.0} Mbps", mbps)
    }
}

fn apply_net_rate(app: &App, name: &str, u: &mut UsageView, rx: u64, tx: u64, now: Instant) {
    let Ok(mut prev) = app.net_prev.lock() else {
        return;
    };
    if let Some(old) = prev.get(name).copied() {
        let dt = now.saturating_duration_since(old.at).as_secs_f64();
        if dt >= 0.2 {
            let bits = (rx
                .saturating_sub(old.rx)
                .saturating_add(tx.saturating_sub(old.tx))) as f64
                * 8.0;
            let mbps = bits / dt / 1_000_000.0;
            u.net = Some(format_mbps(mbps));
            u.net_pct = Some(((mbps / NET_CAP_MBPS) * 100.0).round().clamp(0.0, 100.0) as u8);
        }
    }
    prev.insert(name.to_string(), NetSample { rx, tx, at: now });
}

fn ann<'a>(item: &'a StatefulSet, key: &str) -> &'a str {
    item.metadata
        .annotations
        .as_ref()
        .and_then(|a| a.get(key))
        .map(|s| s.as_str())
        .unwrap_or("")
}

async fn load_workers(app: &App) -> anyhow::Result<Vec<WorkerView>> {
    let client = kube(app).await?;
    let sts_api: Api<StatefulSet> = Api::namespaced(client.clone(), &app.namespace);
    let pvc_api: Api<PersistentVolumeClaim> = Api::namespaced(client.clone(), &app.namespace);
    let cm_api: Api<ConfigMap> = Api::namespaced(client.clone(), &app.namespace);
    let (usage, procs) = load_usage(app, &client, &app.namespace).await;
    let list = sts_api.list(&ListParams::default()).await?;
    let mut out = Vec::new();
    for item in list {
        if !is_worker_sts(&item) {
            continue;
        }
        let name = item.metadata.name.clone().unwrap_or_default();
        if name.is_empty() {
            continue;
        }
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
        let (cpu, mem, _) = container_resources(&item);
        let size = item
            .metadata
            .annotations
            .as_ref()
            .and_then(|a| a.get(SIZE_ANNOTATION).cloned())
            .filter(|s| matches!(s.as_str(), "small" | "medium" | "large"))
            .unwrap_or_else(|| size_from_limits(&cpu, &mem).into());
        let disk = match pvc_api.get(&pvc_name(&name)).await {
            Ok(pvc) => pvc
                .spec
                .and_then(|s| s.resources)
                .and_then(|r| r.requests)
                .and_then(|m| m.get("storage").cloned())
                .map(|q| q.0)
                .unwrap_or_else(|| "10Gi".into()),
            Err(_) => "10Gi".into(),
        };
        let yaml = match cm_api.get(&space_config_name(&name)).await {
            Ok(cm) => cm
                .data
                .and_then(|d| d.get("config.yaml").cloned())
                .unwrap_or_default(),
            Err(_) => String::new(),
        };
        let llm = llm_from_yaml(&yaml, true);
        let mut u = usage.get(&name).cloned().unwrap_or_default();
        fill_usage_pct(&mut u, &cpu, &mem);
        record_hist(app, &name, &mut u);
        let title = ann(&item, TITLE_ANNOTATION);
        out.push(WorkerView {
            title: if title.is_empty() {
                name.clone()
            } else {
                title.into()
            },
            klass: ann(&item, CLASS_ANNOTATION).into(),
            job: ann(&item, JOB_ANNOTATION).into(),
            board: ann(&item, BOARD_ANNOTATION).into(),
            project: ann(&item, PROJECT_ANNOTATION).into(),
            schedule: ann(&item, SCHEDULE_ANNOTATION).into(),
            model: llm.model,
            persist: true,
            image: image_tag(&item),
            last: if replicas <= 0 { "stopped" } else { "live" }.into(),
            owner: item
                .metadata
                .annotations
                .as_ref()
                .and_then(|a| a.get(OWNER_ANNOTATION).cloned())
                .unwrap_or_else(|| app.owner.clone()),
            procs: procs.get(&name).cloned().unwrap_or_default(),
            usage: u,
            name,
            phase: phase.into(),
            replicas,
            size,
            cpu,
            mem,
            disk,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

async fn create_worker(app: &App, body: &WorkerBody) -> anyhow::Result<Vec<WorkerView>> {
    let klass = body.klass.trim();
    anyhow::ensure!(
        !klass.is_empty() && klass.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'),
        "invalid class"
    );
    let job = if body.job.trim().is_empty() {
        "task"
    } else {
        body.job.trim()
    };
    let title = if body.title.trim().is_empty() {
        klass
    } else {
        body.title.trim()
    };
    let size = if body.size.is_empty() {
        "small"
    } else {
        body.size.as_str()
    };
    let settings = load_settings(app).await?;
    anyhow::ensure!(size_fits(&settings, size), "unknown size {size}");
    let client = kube(app).await?;
    let sts_api: Api<StatefulSet> = Api::namespaced(client.clone(), &app.namespace);
    let gateway = sts_api.get(SLICE0_NAME).await?;
    anyhow::ensure!(
        is_hermes_gateway_sts(&gateway),
        "gateway STS is not a Hermes space"
    );
    let existing = load_workers(app).await?;
    let names: Vec<String> = existing.iter().map(|w| w.name.clone()).collect();
    let name = next_worker_name(&names);
    let cm_api: Api<ConfigMap> = Api::namespaced(client.clone(), &app.namespace);
    let gateway_cm = cm_api.get(GATEWAY_CONFIG_CM).await?;
    let src = gateway_cm
        .data
        .as_ref()
        .and_then(|d| d.get("config.yaml"))
        .ok_or_else(|| anyhow::anyhow!("{GATEWAY_CONFIG_CM} missing config.yaml"))?;
    let public_url = format!("http://{name}.{}.svc:9120", app.namespace);
    let mut yaml = strip_cloned_model(&space_config_yaml(src, &public_url));
    if !body.model.trim().is_empty() {
        yaml = set_model_default(&yaml, body.model.trim())?;
    }
    let cm_name = space_config_name(&name);
    let mut stamp = body.clone();
    stamp.klass = klass.into();
    stamp.job = job.into();
    stamp.title = title.into();
    let mut body_sts = clone_worker_sts(
        &gateway,
        &app.namespace,
        &name,
        &app.owner,
        &cm_name,
        &stats_image(app).await,
        &stamp,
    )?;
    let mut v = serde_json::to_value(&body_sts)?;
    if let Some(ann) = v["metadata"]["annotations"].as_object_mut() {
        ann.insert(SIZE_ANNOTATION.to_string(), json!(size));
        if !body.schedule.trim().is_empty() {
            ann.insert(SCHEDULE_ANNOTATION.to_string(), json!(body.schedule.trim()));
        }
        if !body.board.trim().is_empty() {
            ann.insert(BOARD_ANNOTATION.to_string(), json!(body.board.trim()));
        }
        if !body.project.trim().is_empty() {
            ann.insert(PROJECT_ANNOTATION.to_string(), json!(body.project.trim()));
        }
    }
    let (_, _, cname) = container_resources(&body_sts);
    if let Some(tpl) = settings.templates.get(size).cloned() {
        stamp_size(&mut v, size, &tpl, &cname);
    }
    let tag = resolved_hermes_tag(&settings).await?;
    stamp_hermes_image(
        &mut v,
        &cname,
        &hermes_image_ref(&hermes_image(&body_sts), &tag),
    );
    let dest = body.replicas.unwrap_or(1);
    anyhow::ensure!((1..=8).contains(&dest), "replicas must be 1..=8");
    v["spec"]["replicas"] = json!(dest);
    body_sts = serde_json::from_value(v)?;
    cm_api
        .create(
            &PostParams::default(),
            &serde_json::from_value(worker_config_cm(&app.namespace, &name, &yaml))?,
        )
        .await?;
    let dp = DeleteParams::default();
    if let Err(err) = sts_api.create(&PostParams::default(), &body_sts).await {
        warn_unless_gone("configmap", &cm_name, cm_api.delete(&cm_name, &dp).await);
        return Err(err.into());
    }
    let svc: Api<Service> = Api::namespaced(client, &app.namespace);
    if let Err(err) = svc
        .create(
            &PostParams::default(),
            &serde_json::from_value(worker_service(&app.namespace, &name))?,
        )
        .await
    {
        warn_unless_gone("statefulset", &name, sts_api.delete(&name, &dp).await);
        warn_unless_gone("configmap", &cm_name, cm_api.delete(&cm_name, &dp).await);
        return Err(err.into());
    }
    load_workers(app).await
}

async fn remove_worker(app: &App, name: &str) -> anyhow::Result<Vec<WorkerView>> {
    anyhow::ensure!(
        name != SLICE0_NAME && name != DIRECTOR_SERVICE_NAME,
        "cannot delete Slice 0 gateway"
    );
    let client = kube(app).await?;
    let sts_api: Api<StatefulSet> = Api::namespaced(client.clone(), &app.namespace);
    let item = sts_api.get(name).await?;
    anyhow::ensure!(is_worker_sts(&item), "{name} is not a fleet worker");
    let dp = DeleteParams::default();
    require_gone(sts_api.delete(name, &dp).await)?;
    let svc: Api<Service> = Api::namespaced(client.clone(), &app.namespace);
    warn_unless_gone("service", name, svc.delete(name, &dp).await);
    let cm: Api<ConfigMap> = Api::namespaced(client.clone(), &app.namespace);
    let cm_name = space_config_name(name);
    warn_unless_gone("configmap", &cm_name, cm.delete(&cm_name, &dp).await);
    let pvc: Api<PersistentVolumeClaim> = Api::namespaced(client, &app.namespace);
    warn_unless_gone(
        "pvc",
        &pvc_name(name),
        pvc.delete(&pvc_name(name), &dp).await,
    );
    drop_hist(app, name);
    load_workers(app).await
}

async fn patch_tts(app: &App, name: &str, body: &TtsSettings) -> anyhow::Result<Vec<SpaceView>> {
    anyhow::ensure!(name != SLICE0_NAME, "cannot patch Slice 0 gateway config");
    let client = kube(app).await?;
    let sts_api: Api<StatefulSet> = Api::namespaced(client.clone(), &app.namespace);
    let item = sts_api.get(name).await?;
    anyhow::ensure!(is_hermes_gateway_sts(&item), "{name} is not a Hermes space");
    anyhow::ensure!(!is_worker_sts(&item), "{name} is a fleet worker");
    let cm_api: Api<ConfigMap> = Api::namespaced(client, &app.namespace);
    let cm_name = space_config_name(name);
    let cm = cm_api.get(&cm_name).await?;
    let src = cm
        .data
        .as_ref()
        .and_then(|d| d.get("config.yaml"))
        .ok_or_else(|| anyhow::anyhow!("{cm_name} missing config.yaml"))?;
    let yaml = set_tts(src, body)?;
    let mut data = serde_json::Map::new();
    data.insert("config.yaml".into(), json!(yaml));
    if let Some((k, v)) = tts_cm_env(body, src, cm.data.as_ref()) {
        data.insert(k, json!(v));
    }
    cm_api
        .patch(
            &cm_name,
            &PatchParams::default(),
            &Patch::Merge(json!({ "data": data })),
        )
        .await?;
    let mut v = serde_json::to_value(&item)?;
    inject_tts_env(&mut v, &cm_name);
    v["spec"]["template"]["metadata"]["annotations"]["kubectl.kubernetes.io/restartedAt"] =
        json!(rfc3339_utc_now());
    sts_api
        .patch(
            name,
            &PatchParams::default(),
            &Patch::Merge(json!({ "spec": { "template": v["spec"]["template"] } })),
        )
        .await?;
    load_spaces(app).await
}

async fn patch_model(app: &App, name: &str, body: &ModelBody) -> anyhow::Result<Vec<SpaceView>> {
    anyhow::ensure!(name != SLICE0_NAME, "cannot patch Slice 0 gateway config");
    let detach = is_detach_model(body);
    let model = body.model.trim();
    if !detach {
        anyhow::ensure!(!model.is_empty(), "model required");
        anyhow::ensure!(
            !model.contains('\n') && !model.contains('\r'),
            "invalid model"
        );
    }
    let openai = !detach && body.provider.trim() == "custom:openai";
    let client = kube(app).await?;
    let sts_api: Api<StatefulSet> = Api::namespaced(client.clone(), &app.namespace);
    let item = sts_api.get(name).await?;
    anyhow::ensure!(is_hermes_gateway_sts(&item), "{name} is not a Hermes space");
    anyhow::ensure!(!is_worker_sts(&item), "{name} is a fleet worker");
    let cm_api: Api<ConfigMap> = Api::namespaced(client, &app.namespace);
    let cm_name = space_config_name(name);
    let cm = cm_api.get(&cm_name).await?;
    let src = cm
        .data
        .as_ref()
        .and_then(|d| d.get("config.yaml"))
        .ok_or_else(|| anyhow::anyhow!("{cm_name} missing config.yaml"))?;
    let pin = if detach { "0" } else { "1" };
    let yaml = if detach {
        strip_cloned_model(src)
    } else if openai {
        let base = if body.base_url.trim().is_empty() {
            parse_openai_base_url(src)
        } else {
            body.base_url.trim().to_string()
        };
        let src = src.clone();
        let model = model.to_string();
        let key = body.api_key.trim().to_string();
        tokio::task::spawn_blocking(move || set_openai_compat(&src, &base, &model, &key))
            .await
            .map_err(|e| anyhow::anyhow!(e))??
    } else if yaml_provider(&body.provider).is_some() {
        set_subscription(src, body.provider.trim(), model)?
    } else {
        set_model_default(src, model)?
    };
    cm_api
        .patch(
            &cm_name,
            &PatchParams::default(),
            &Patch::Merge(json!({ "data": { "config.yaml": yaml } })),
        )
        .await?;
    sts_api
        .patch(
            name,
            &PatchParams::default(),
            &Patch::Merge(json!({
                "metadata": { "annotations": { MODEL_PINNED_ANNOTATION: pin } }
            })),
        )
        .await?;
    load_spaces(app).await
}

fn space_config_cm(namespace: &str, name: &str, yaml: &str) -> Value {
    json!({
        "apiVersion": "v1",
        "kind": "ConfigMap",
        "metadata": {
            "name": space_config_name(name),
            "namespace": namespace,
            "labels": {
                "app.kubernetes.io/name": GATEWAY_APP,
                "app.kubernetes.io/part-of": "bolster",
                SPACE_LABEL: name,
            }
        },
        "data": { "config.yaml": yaml }
    })
}

fn authentik_token_present() -> bool {
    std::env::var("AUTHENTIK_TOKEN")
        .ok()
        .is_some_and(|s| !s.trim().is_empty())
}

fn authentik_url() -> anyhow::Result<String> {
    std::env::var("AUTHENTIK_URL").map_err(|_| anyhow::anyhow!("missing AUTHENTIK_URL"))
}

async fn ensure_director_oidc(app: &App) {
    if !authentik_token_present() {
        tracing::debug!("AUTHENTIK_TOKEN unset; skip director OIDC");
        return;
    }
    let group = app.director_group.trim();
    if group.is_empty() {
        tracing::debug!("BOLSTER_DIRECTOR_GROUP unset; skip director OIDC");
        return;
    }
    if let Err(err) = crate::authentik::ensure_director(group).await {
        tracing::warn!(error = %err, "director Authentik ensure failed");
    }
}

async fn ensure_extra_spaces_oidc(app: &App) {
    if !authentik_token_present() {
        tracing::debug!("AUTHENTIK_TOKEN unset; skip space OIDC");
        return;
    }
    let spaces = match load_spaces(app).await {
        Ok(s) => s,
        Err(err) => {
            tracing::warn!(error = %err, "list spaces for OIDC failed");
            return;
        }
    };
    for s in spaces {
        if s.name == SLICE0_NAME {
            continue;
        }
        if let Err(err) = pin_space_oidc(app, &s.name).await {
            tracing::warn!(space = %s.name, error = %err, "space OIDC ensure failed");
        }
    }
}

async fn pin_space_oidc(app: &App, name: &str) -> anyhow::Result<()> {
    let client = kube(app).await?;
    let cm_api: Api<ConfigMap> = Api::namespaced(client.clone(), &app.namespace);
    let cm_name = space_config_name(name);
    let cm = cm_api.get(&cm_name).await?;
    let src = cm
        .data
        .as_ref()
        .and_then(|d| d.get("config.yaml"))
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("{cm_name} missing config.yaml"))?;
    let agent = app.agent(name);
    if space_oidc_is_current(&src) {
        return Ok(());
    }
    let public_url = space_public_url(agent);
    let issuer_base = authentik_url()?;
    let sts_api: Api<StatefulSet> = Api::namespaced(client.clone(), &app.namespace);
    let sts = sts_api.get(name).await?;
    let owner = sts
        .metadata
        .annotations
        .as_ref()
        .and_then(|a| a.get(OWNER_ANNOTATION))
        .cloned()
        .filter(|o| !o.is_empty())
        .unwrap_or_else(|| app.owner.clone());
    let ensured = crate::authentik::ensure_space(agent, &public_url, &[owner]).await?;
    let oauth = ensured.dashboard_oauth(&issuer_base);
    let yaml = inject_self_hosted_oauth(&space_config_yaml(&src, &public_url), &oauth);
    let client_id_line = format!("client_id: {}", oauth.client_id);
    if !(yaml.contains("oauth:")
        && yaml.contains("provider: self-hosted")
        && yaml.contains(&client_id_line))
    {
        tracing::warn!(
            space = %name,
            "inject left config.yaml without dashboard.oauth for this space; skip STS restart"
        );
        return Ok(());
    }
    cm_api
        .patch(
            &cm_name,
            &PatchParams::default(),
            &Patch::Merge(json!({ "data": { "config.yaml": yaml } })),
        )
        .await?;
    // config.yaml is a subPath mount; annotation oidc alone does not remount.
    let sts: Api<StatefulSet> = Api::namespaced(client, &app.namespace);
    sts.patch(
        name,
        &PatchParams::default(),
        &Patch::Merge(oidc_rollout_patch(
            &oidc_backend_slug(agent),
            &rfc3339_utc_now(),
        )),
    )
    .await?;
    Ok(())
}

fn rfc3339_utc_now() -> String {
    let unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(1);
    rfc3339_utc_secs(unix)
}

/// Civil date from Unix seconds (UTC). Howard Hinnant's `civil_from_days`.
fn rfc3339_utc_secs(unix: u64) -> String {
    let z = unix as i64 / 86400 + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    let rem = unix % 86400;
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

fn image_rollout_patch(
    cname: &str,
    image: &str,
    restarted_at: &str,
    stats_image: Option<&str>,
) -> Value {
    let mut containers = vec![json!({
        "name": cname,
        "image": image
    })];
    if let Some(stats) = stats_image.filter(|s| usable_stats_image(s)) {
        containers.push(json!({
            "name": STATS_CONTAINER,
            "image": stats
        }));
    }
    json!({
        "spec": {
            "template": {
                "metadata": {
                    "annotations": {
                        "kubectl.kubernetes.io/restartedAt": restarted_at
                    }
                },
                "spec": {
                    "containers": containers
                }
            }
        }
    })
}

fn oidc_rollout_patch(slug: &str, restarted_at: &str) -> Value {
    json!({
        "spec": {
            "template": {
                "metadata": {
                    "annotations": {
                        "bolster.dataknife.ai/oidc": slug,
                        "kubectl.kubernetes.io/restartedAt": restarted_at
                    }
                }
            }
        }
    })
}

/// Drop Slice 0 SuperGrok so a new owner attaches their own model.
fn strip_cloned_model(src: &str) -> String {
    skip_key_at_indent(src, "model:", mapping_indent(src))
}

/// Hash `public_url`; drop leftover Slice 0 Authentik, then pin this space's client.
fn space_config_yaml(src: &str, public_url: &str) -> String {
    skip_key_block(&rewrite_public_url(src, public_url), "oauth:")
}

fn rewrite_public_url(src: &str, public_url: &str) -> String {
    let mut out = String::new();
    for line in src.lines() {
        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();
        if trimmed.starts_with("public_url:") {
            out.push_str(&" ".repeat(indent));
            out.push_str("public_url: ");
            out.push_str(public_url);
            out.push('\n');
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

fn mapping_indent(src: &str) -> usize {
    src.lines()
        .filter_map(|line| {
            let trimmed = line.trim_start();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                return None;
            }
            Some(line.len() - trimmed.len())
        })
        .min()
        .unwrap_or(0)
}

fn is_yaml_key(trimmed: &str, key: &str) -> bool {
    trimmed == key || trimmed.starts_with(key)
}

/// Drop `key` at every indent (dashboard.oauth is nested).
fn skip_key_block(src: &str, key: &str) -> String {
    skip_key(src, key, None)
}

/// Drop `key` only at overlay mapping indent (webapp/model/browser).
fn skip_key_at_indent(src: &str, key: &str, at: usize) -> String {
    skip_key(src, key, Some(at))
}

fn skip_key(src: &str, key: &str, only_indent: Option<usize>) -> String {
    let mut out = String::new();
    let mut skip_until: Option<usize> = None;
    for line in src.lines() {
        if let Some(min) = skip_until {
            if line.trim().is_empty() {
                continue;
            }
            let indent = line.chars().take_while(|c| *c == ' ').count();
            if indent > min {
                continue;
            }
            skip_until = None;
        }
        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();
        let indent_ok = only_indent.is_none_or(|at| indent == at);
        if indent_ok && is_yaml_key(trimmed, key) {
            skip_until = Some(indent);
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// Hermes reads `dashboard.oauth` (self-hosted). Insert as the last child of
/// `dashboard:`, at whatever indent that mapping uses.
fn inject_self_hosted_oauth(yaml: &str, oauth: &crate::authentik::DashboardOauth) -> String {
    if yaml.contains(&format!("client_id: {}", oauth.client_id)) {
        return upsert_self_hosted_scopes(yaml, oauth);
    }
    let mut lines: Vec<&str> = yaml.lines().collect();
    let Some(dash_i) = lines
        .iter()
        .position(|l| l.trim_start().starts_with("dashboard:"))
    else {
        return yaml.to_string();
    };
    let dash_indent = lines[dash_i].len() - lines[dash_i].trim_start().len();
    let insert_at = lines
        .iter()
        .enumerate()
        .skip(dash_i + 1)
        .find(|(_, line)| {
            !line.trim().is_empty() && line.len() - line.trim_start().len() <= dash_indent
        })
        .map(|(j, _)| j)
        .unwrap_or(lines.len());
    let pad = " ".repeat(dash_indent + 2);
    let pad2 = " ".repeat(dash_indent + 4);
    let pad3 = " ".repeat(dash_indent + 6);
    let scopes = oauth.scopes.join(" ");
    let block = format!(
        "{pad}oauth:\n{pad2}provider: self-hosted\n{pad2}self_hosted:\n{pad3}issuer: {}\n{pad3}client_id: {}\n{pad3}scopes: \"{scopes}\"",
        oauth.issuer, oauth.client_id
    );
    let extra: Vec<&str> = block.lines().collect();
    lines.splice(insert_at..insert_at, extra);
    let mut out = lines.join("\n");
    if yaml.ends_with('\n') {
        out.push('\n');
    }
    out
}

fn upsert_self_hosted_scopes(yaml: &str, oauth: &crate::authentik::DashboardOauth) -> String {
    let wanted = format!("scopes: \"{}\"", oauth.scopes.join(" "));
    let needle = format!("client_id: {}", oauth.client_id);
    let mut lines: Vec<String> = yaml.lines().map(str::to_string).collect();
    let Some(id_i) = lines.iter().position(|l| l.contains(&needle)) else {
        return yaml.to_string();
    };
    let from = id_i.saturating_sub(6);
    let to = (id_i + 8).min(lines.len());
    let Some(rel) = lines[from..to]
        .iter()
        .position(|l| l.trim_start().starts_with("scopes:"))
    else {
        return yaml.to_string();
    };
    let idx = from + rel;
    let indent = lines[idx].len() - lines[idx].trim_start().len();
    let replacement = format!("{}{wanted}", " ".repeat(indent));
    if lines[idx] == replacement {
        return yaml.to_string();
    }
    lines[idx] = replacement;
    let mut out = lines.join("\n");
    if yaml.ends_with('\n') {
        out.push('\n');
    }
    out
}

fn space_oidc_is_current(src: &str) -> bool {
    src.contains("provider: self-hosted")
        && src.contains("application/o/hermes-")
        && !src.contains("application/o/hermes-webapp/")
        && src.contains("offline_access")
}

async fn maybe_pin_oauth(
    _app: &App,
    agent: AgentRef<'_>,
    public_url: &str,
    yaml: String,
    owner: &str,
) -> String {
    if !authentik_token_present() {
        tracing::warn!(
            space = %agent.name,
            "AUTHENTIK_TOKEN unset; space stays session-token until secret bolster-authentik exists"
        );
        return yaml;
    }
    let issuer_base = match authentik_url() {
        Ok(u) => u,
        Err(err) => {
            tracing::warn!(
                error = %err,
                space = %agent.name,
                "AUTHENTIK_URL missing; space stays session-token until reconcile"
            );
            return yaml;
        }
    };
    match crate::authentik::ensure_space(agent, public_url, &[owner.to_string()]).await {
        Ok(ensured) => inject_self_hosted_oauth(&yaml, &ensured.dashboard_oauth(&issuer_base)),
        Err(err) => {
            tracing::warn!(
                error = %err,
                space = %agent.name,
                "Authentik ensure failed; space stays session-token until reconcile"
            );
            yaml
        }
    }
}

fn space_service(namespace: &str, name: &str) -> Value {
    json!({
        "apiVersion": "v1",
        "kind": "Service",
        "metadata": {
            "name": name,
            "namespace": namespace,
            "labels": {
                "app.kubernetes.io/name": GATEWAY_APP,
                "app.kubernetes.io/part-of": "bolster",
                SPACE_LABEL: name,
            }
        },
        "spec": {
            "selector": {
                "app.kubernetes.io/name": GATEWAY_APP,
                SPACE_LABEL: name,
            },
            "ports": stats_service_ports(),
        }
    })
}

fn space_ingress(namespace: &str, name: &str, host: &str) -> Value {
    json!({
        "apiVersion": "networking.k8s.io/v1",
        "kind": "Ingress",
        "metadata": {
            "name": name,
            "namespace": namespace,
            "labels": {
                "app.kubernetes.io/name": GATEWAY_APP,
                "app.kubernetes.io/part-of": "bolster",
                SPACE_LABEL: name,
            }
        },
        "spec": {
            "ingressClassName": "traefik",
            "tls": [{
                "hosts": [host],
                "secretName": SPACE_TLS_SECRET,
            }],
            "rules": [{
                "host": host,
                "http": {
                    "paths": [{
                        "path": "/",
                        "pathType": "Prefix",
                        "backend": {
                            "service": {
                                "name": name,
                                "port": { "number": 9120 }
                            }
                        }
                    }]
                }
            }]
        }
    })
}

async fn settings_view(app: &App) -> anyhow::Result<SettingsView> {
    let settings = load_settings(app).await?;
    let catalog = load_hermes_catalog(HERMES_FALLBACK_TAG).await;
    Ok(SettingsView {
        settings,
        latest: catalog.latest,
        tags: catalog.tags,
    })
}

async fn resolved_hermes_tag(settings: &Settings) -> anyhow::Result<String> {
    let catalog = load_hermes_catalog(HERMES_FALLBACK_TAG).await;
    resolve_hermes_tag(&settings.hermes, &catalog)
}

async fn set_image(app: &App, name: &str, worker: bool, to: &str) -> anyhow::Result<()> {
    anyhow::ensure!(name != SLICE0_NAME, "cannot update template");
    let client = kube(app).await?;
    let sts_api: Api<StatefulSet> = Api::namespaced(client, &app.namespace);
    let item = sts_api.get(name).await?;
    anyhow::ensure!(is_hermes_gateway_sts(&item), "{name} is not a Hermes space");
    anyhow::ensure!(is_worker_sts(&item) == worker, "{name} kind mismatch");
    let settings = load_settings(app).await?;
    let catalog = load_hermes_catalog(HERMES_FALLBACK_TAG).await;
    let trimmed = to.trim();
    let channel = if trimmed.is_empty() || trimmed == "latest" {
        settings.hermes.as_str()
    } else {
        trimmed
    };
    let tag = resolve_hermes_tag(channel, &catalog)?;
    if image_tag(&item) == tag {
        return Ok(());
    }
    let current = hermes_image(&item);
    let image = hermes_image_ref(&current, &tag);
    let (_, _, cname) = container_resources(&item);
    let stats = stats_image(app).await;
    let stats_ref = stats_image_for_rollout(&item, &stats);
    sts_api
        .patch(
            name,
            &PatchParams::default(),
            &Patch::Strategic(image_rollout_patch(
                &cname,
                &image,
                &rfc3339_utc_now(),
                stats_ref,
            )),
        )
        .await?;
    Ok(())
}

async fn roll_images(app: &App) -> anyhow::Result<Vec<SpaceView>> {
    let spaces = load_spaces(app).await?;
    let workers = load_workers(app).await?;
    let settings = load_settings(app).await?;
    let want = resolved_hermes_tag(&settings).await?;
    let mut errs = Vec::new();
    for s in &spaces {
        if s.name == SLICE0_NAME || s.image == want {
            continue;
        }
        if let Err(err) = set_image(app, &s.name, false, &want).await {
            tracing::warn!(space = %s.name, error = %err, "image roll");
            errs.push(format!("{}: {err}", s.name));
        }
    }
    for w in &workers {
        if w.image == want {
            continue;
        }
        if let Err(err) = set_image(app, &w.name, true, &want).await {
            tracing::warn!(worker = %w.name, error = %err, "image roll");
            errs.push(format!("{}: {err}", w.name));
        }
    }
    let spaces = load_spaces(app).await?;
    anyhow::ensure!(errs.is_empty(), "image roll failed: {}", errs.join("; "));
    Ok(spaces)
}

async fn set_size(
    app: &App,
    name: &str,
    size: &str,
    worker: bool,
) -> anyhow::Result<Vec<SpaceView>> {
    let settings = load_settings(app).await?;
    let tpl = settings
        .templates
        .get(size)
        .ok_or_else(|| anyhow::anyhow!("unknown size {size}"))?
        .clone();
    anyhow::ensure!(size_fits(&settings, size), "unknown size {size}");
    let client = kube(app).await?;
    let sts_api: Api<StatefulSet> = Api::namespaced(client, &app.namespace);
    let item = sts_api.get(name).await?;
    anyhow::ensure!(is_hermes_gateway_sts(&item), "{name} is not a Hermes space");
    anyhow::ensure!(is_worker_sts(&item) == worker, "{name} kind mismatch");
    let (_, _, cname) = container_resources(&item);
    let (req_cpu, req_mem) = requests_for(size);
    sts_api
        .patch(
            name,
            &PatchParams::default(),
            &Patch::Strategic(json!({
                "metadata": { "annotations": { SIZE_ANNOTATION: size } },
                "spec": {
                    "template": {
                        "spec": {
                            "containers": [{
                                "name": cname,
                                "resources": {
                                    "limits": { "cpu": tpl.cpu, "memory": tpl.mem },
                                    "requests": { "cpu": req_cpu, "memory": req_mem }
                                }
                            }]
                        }
                    }
                }
            })),
        )
        .await?;
    expand_pvc(app, name, &tpl.disk).await?;
    load_spaces(app).await
}

async fn expand_pvc(app: &App, sts_name: &str, disk: &str) -> anyhow::Result<()> {
    let client = kube(app).await?;
    let pvc_api: Api<PersistentVolumeClaim> = Api::namespaced(client, &app.namespace);
    let list = match pvc_api.list(&ListParams::default()).await {
        Ok(l) => l,
        Err(err) if is_not_found(&err) => return Ok(()),
        Err(err) => return Err(err.into()),
    };
    for pvc in list.items {
        let Some(name) = pvc.metadata.name.clone() else {
            continue;
        };
        if !is_sts_data_pvc(sts_name, &name) {
            continue;
        }
        let current = pvc
            .spec
            .as_ref()
            .and_then(|s| s.resources.as_ref())
            .and_then(|r| r.requests.as_ref())
            .and_then(|m| m.get("storage"))
            .map(|q| q.0.as_str())
            .unwrap_or("");
        if !disk_expands(current, disk) {
            continue;
        }
        pvc_api
            .patch(
                &name,
                &PatchParams::default(),
                &Patch::Strategic(json!({
                    "spec": { "resources": { "requests": { "storage": disk } } }
                })),
            )
            .await?;
    }
    Ok(())
}

async fn add_size_request(app: &App, name: &str, to: &str) -> anyhow::Result<Settings> {
    let spaces = load_spaces(app).await?;
    let space = spaces
        .iter()
        .find(|s| s.name == name)
        .ok_or_else(|| anyhow::anyhow!("{name} not found"))?;
    let from = space.size.clone();
    patch_settings(app, |settings| {
        anyhow::ensure!(size_fits(settings, to), "unknown size {to}");
        let order = ["small", "medium", "large"];
        let from_i = order.iter().position(|s| *s == from).unwrap_or(0);
        let to_i = order
            .iter()
            .position(|s| *s == to)
            .ok_or_else(|| anyhow::anyhow!("unknown size {to}"))?;
        anyhow::ensure!(to_i > from_i, "increases only");
        if settings
            .size_reqs
            .iter()
            .any(|r| r.kind == "space" && r.name == name && r.status == "pending")
        {
            anyhow::bail!("already pending");
        }
        settings.size_reqs.push(SizeReq {
            id: format!("r-{}", millis_id()),
            kind: "space".into(),
            name: name.into(),
            from: from.clone(),
            to: to.into(),
            by: app.owner.clone(),
            status: "pending".into(),
        });
        Ok(())
    })
    .await
}

fn millis_id() -> String {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(1);
    let n = REQ_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{ms}-{n}")
}

async fn resolve_size_request(app: &App, id: &str, approve: bool) -> anyhow::Result<Settings> {
    let (name, to) = {
        let settings = load_settings(app).await?;
        let req = settings
            .size_reqs
            .iter()
            .find(|r| r.id == id)
            .ok_or_else(|| anyhow::anyhow!("{id} not found"))?;
        anyhow::ensure!(req.status == "pending", "{id} already {}", req.status);
        (req.name.clone(), req.to.clone())
    };
    if approve {
        set_size(app, &name, &to, false).await?;
    }
    patch_settings(app, |settings| {
        let req = settings
            .size_reqs
            .iter_mut()
            .find(|r| r.id == id)
            .ok_or_else(|| anyhow::anyhow!("{id} not found"))?;
        anyhow::ensure!(req.status == "pending", "{id} already {}", req.status);
        req.status = if approve { "approved" } else { "denied" }.into();
        Ok(())
    })
    .await
}

async fn load_settings(app: &App) -> anyhow::Result<Settings> {
    Ok(load_settings_versioned(app).await?.0)
}

async fn load_settings_versioned(app: &App) -> anyhow::Result<(Settings, Option<String>)> {
    let client = kube(app).await?;
    let cm: Api<ConfigMap> = Api::namespaced(client, &app.namespace);
    match cm.get(SETTINGS_CM).await {
        Ok(obj) => {
            let rv = obj.metadata.resource_version.clone();
            let raw = obj
                .data
                .as_ref()
                .and_then(|d| d.get("state"))
                .cloned()
                .unwrap_or_default();
            let mut settings = if raw.is_empty() {
                default_settings()
            } else {
                serde_json::from_str(&raw)?
            };
            migrate_shipped_templates(&mut settings);
            Ok((settings, rv))
        }
        Err(err) if is_not_found(&err) => Ok((default_settings(), None)),
        Err(err) => Err(err.into()),
    }
}

fn is_conflict(err: &kube::Error) -> bool {
    matches!(err, kube::Error::Api(status) if status.code == 409)
}

async fn write_settings(
    app: &App,
    settings: &Settings,
    resource_version: Option<&str>,
) -> anyhow::Result<()> {
    let client = kube(app).await?;
    let cm: Api<ConfigMap> = Api::namespaced(client, &app.namespace);
    let mut body: ConfigMap = serde_json::from_value(json!({
        "apiVersion": "v1",
        "kind": "ConfigMap",
        "metadata": {
            "name": SETTINGS_CM,
            "namespace": app.namespace,
            "labels": { "app.kubernetes.io/part-of": "bolster" },
        },
        "data": { "state": serde_json::to_string(settings)? }
    }))?;
    if let Some(rv) = resource_version {
        body.metadata.resource_version = Some(rv.to_string());
        match cm.replace(SETTINGS_CM, &PostParams::default(), &body).await {
            Ok(_) => Ok(()),
            Err(err) if is_conflict(&err) => anyhow::bail!("settings conflict"),
            Err(err) => Err(err.into()),
        }
    } else {
        match cm.create(&PostParams::default(), &body).await {
            Ok(_) => Ok(()),
            Err(err) if is_conflict(&err) => anyhow::bail!("settings conflict"),
            Err(err) => Err(err.into()),
        }
    }
}

async fn save_settings(app: &App, settings: &Settings) -> anyhow::Result<()> {
    let (_, rv) = load_settings_versioned(app).await?;
    write_settings(app, settings, rv.as_deref()).await
}

async fn patch_settings<F>(app: &App, mut edit: F) -> anyhow::Result<Settings>
where
    F: FnMut(&mut Settings) -> anyhow::Result<()>,
{
    let mut last = anyhow::anyhow!("settings conflict");
    for _ in 0..SETTINGS_TRIES {
        let (mut settings, rv) = load_settings_versioned(app).await?;
        edit(&mut settings)?;
        match write_settings(app, &settings, rv.as_deref()).await {
            Ok(()) => return Ok(settings),
            Err(err) if err.to_string().contains("settings conflict") => {
                last = err;
                continue;
            }
            Err(err) => return Err(err),
        }
    }
    Err(last)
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
    // One-label host. Omit secretName so Traefik uses its default store
    // (wildcard-dataknife-net-tls / *.dataknife.net). Nested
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
        let kustomize = include_str!("../../../deploy/nprd-apps/kustomization.yaml");
        assert!(
            !kustomize.contains("ingress.yaml"),
            "Slice 0 overlay must not republish hermes.dataknife.net"
        );
        let sts = include_str!("../../../deploy/nprd-apps/statefulset.yaml");
        assert!(sts.contains("replicas: 0"));
        let ci = include_str!("../../../.gitlab-ci.yml");
        assert!(!ci.contains("delete ingress gateway"));
        assert!(!ci.contains("rollout status statefulset/gateway"));
        assert!(!ci.contains("kubectl kustomize deploy/nprd-apps"));
        assert!(ci.contains("rollout status deployment/bolster-operator"));
        assert!(ci.contains("bolster.dataknife.net/api/health"));
        let gh = include_str!("../../../.github/workflows/ci.yml");
        assert!(gh.contains("grep -q 'kind: NetworkPolicy'"));
        assert!(gh.contains("needs.manifests.result == 'success'"));
        let deploy_rbac = include_str!("../../../deploy/nprd-apps/ci-rbac.yaml");
        assert!(deploy_rbac.contains("resources: [\"ingresses\"]"));
        assert!(deploy_rbac.contains(
            "verbs: [\"get\", \"list\", \"watch\", \"create\", \"update\", \"patch\", \"delete\"]"
        ));
        assert!(!deploy_rbac.contains("resources: [\"ingresses\", \"networkpolicies\"]"));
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
    fn catalog_and_tls_parsers() {
        let openai = serde_json::json!({"data": [{"id": "grok-4.6"}, {"id": "grok-4.7"}]});
        assert_eq!(parse_model_ids(&openai), vec!["grok-4.6", "grok-4.7"]);
        let models_dev = serde_json::json!({
            "grok-4.6": {"id": "grok-4.6", "providers": {"xai": {}}},
            "other": {"id": "gpt", "providers": {"openai": {}}}
        });
        assert_eq!(parse_xai_ids(&models_dev), vec!["grok-4.6"]);
        assert_eq!(format_expires("2027-03-18T15:51:14Z"), "03/18/27");
        assert!(format_expires("2027-00-18T15:51:14Z").is_empty());
        assert_eq!(
            not_after_unix("2099-03-18T15:51:14Z"),
            not_after_unix("2099-03-18T15:51:14+00:00")
        );
        let cert: DynamicObject = serde_json::from_value(serde_json::json!({
            "apiVersion": "cert-manager.io/v1",
            "kind": "Certificate",
            "metadata": {"name": SPACE_TLS_CERT},
            "status": {
                "notAfter": "2099-03-18T15:51:14Z",
                "conditions": [{"type": "Ready", "status": "True"}]
            }
        }))
        .unwrap();
        let tls = tls_from_cert(&cert);
        assert_eq!(tls.status, "valid");
        assert_eq!(tls.expires, "03/18/99");
        assert_eq!(
            merge_catalog("grok-4.6", vec!["grok-4.7".into()]),
            vec!["grok-4.6", "grok-4.7"]
        );
    }

    #[test]
    fn sidecar_disk_and_net_from_totals() {
        let mut totals = std::collections::BTreeMap::new();
        totals.insert("space-1".into(), (28311552, 10737418240, 11118090, 3574796));
        assert_eq!(format_bytes(28311552), "27Mi");
        assert_eq!(format_mbps(0.079), "0.08 Mbps");
        let app = App {
            cluster: "nprd-apps".into(),
            namespace: "hermes".into(),
            owner: "lee".into(),
            session_secret: vec![1; 32],
            admins: vec!["lee".into()],
            director_group: "dataknife".into(),
            client: None,
            usage_hist: Arc::new(Mutex::new(HashMap::new())),
            net_prev: Arc::new(Mutex::new(HashMap::new())),
        };
        let mut usage = std::collections::BTreeMap::new();
        let t0 = Instant::now();
        apply_disk_net_totals(&app, &mut usage, totals.clone(), t0);
        assert_eq!(usage["space-1"].disk.as_deref(), Some("27Mi"));
        assert_eq!(usage["space-1"].disk_pct, Some(0));
        assert!(usage["space-1"].net.is_none());
        let t1 = t0 + Duration::from_secs(2);
        let mut later = totals;
        if let Some(e) = later.get_mut("space-1") {
            e.2 += 14618;
            e.3 += 5034;
        }
        apply_disk_net_totals(&app, &mut usage, later, t1);
        assert_eq!(usage["space-1"].net.as_deref(), Some("0.08 Mbps"));
        assert_eq!(usage["space-1"].net_pct, Some(0));
        let t2 = t1 + Duration::from_secs(2);
        let mut wrap = std::collections::BTreeMap::new();
        wrap.insert(
            "space-1".into(),
            (28311552, 10737418240, 1000, 3574796 + 5034 + 25000),
        );
        apply_disk_net_totals(&app, &mut usage, wrap, t2);
        assert_eq!(usage["space-1"].net.as_deref(), Some("0.10 Mbps"));
    }

    #[test]
    fn sidecar_procs_keeps_id_name_and_drops_junk() {
        let v = json!({
            "procs": [
                {"id": "7", "kind": "hermes", "name": "python", "cpu": "3%", "mem": "80Mi", "age": "2h", "env": "SECRET"},
                {"id": "9", "kind": "proc", "name": "bash", "cpu": "0%", "mem": "4Mi", "age": "1m"},
                {"id": "", "name": "skip"},
                {"kind": "proc"}
            ]
        });
        let out = sidecar_procs(&v);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0]["id"], "7");
        assert_eq!(out[0]["name"], "python");
        assert_eq!(out[0]["killable"], false);
        assert!(out[0].get("env").is_none());
        assert_eq!(out[1]["id"], "9");
        assert_eq!(out[1]["killable"], true);
    }

    #[test]
    fn html_is_baked_into_operator() {
        assert!(HTML.contains("<title>Bolster · Director</title>"));
        assert!(HTML.contains("fetch(\"/api/spaces\", { credentials: \"same-origin\" })"));
        assert!(HTML.contains("/api/spaces/\" + encodeURIComponent(name) + \"/toggle\""));
        assert!(!HTML.contains("throw new Error(\"empty\")"));
        assert!(HTML.contains("method: \"DELETE\""));
        assert!(HTML.contains("s.web || s.url"));
        assert!(HTML.contains("if (!w) location.href"));
        assert!(HTML.contains("s.kind !== \"template\" && (auditFilter"));
        assert!(HTML.contains("No spaces yet"));
        assert!(HTML.contains("data-sizes class=\"fields\""));
        assert!(HTML.contains("Create Space"));
        assert!(HTML.contains("createBusy"));
        assert!(HTML.contains("Creating space"));
        assert!(HTML.contains("pluspin"));
        assert!(HTML.contains("armSpacesPoll"));
        assert!(HTML.contains("provisionStepLabel"));
        assert!(HTML.contains("inspectTitle"));
        assert!(HTML.contains("p.killable"));
        assert!(HTML.contains("function tlsCell("));
        assert!(HTML.contains("/models"));
        assert!(HTML.contains("OpenAI-compatible"));
        assert!(HTML.contains("data-openai-url"));
        assert!(HTML.contains("/models/probe"));
        assert!(HTML.contains("Waiting for /models"));
        assert!(HTML.contains("u.cpuHist || []"));
        assert!(HTML.contains("obj.diskCap || t.disk"));
        assert!(HTML.contains("data-audit=\"${esc(x.name)}\""));
        assert!(HTML.contains("\"Hermes \" + h"));
        assert!(!HTML.contains("Hermes - "));
        assert!(HTML.contains("SPACE_STEPS"));
        assert!(HTML.contains("isWorker ? loadWorkers() : loadSpaces()"));
        assert!(!HTML.contains("Request space"));
        assert!(HTML.contains("function patchLive"));
        assert!(HTML.contains("function histPctCap"));
        assert!(HTML.contains("spark(values, histPctCap())"));
        assert!(HTML.contains("function resetModel"));
        assert!(HTML.contains("function heads(force)"));
        assert!(!HTML.contains("aria-label=\"Hermes Desktop\""));
        assert!(HTML.contains("function upgradePanel"));
        assert!(HTML.contains("function patchUpgrade"));
        assert!(HTML.contains("/assets/hermes-girl-panel.mp4"));
        assert!(HTML.contains("upgrade-mascot"));
        assert!(HTML.contains("Unleash Hermes"));
        assert!(HTML.contains("/assets/hermes-girl-bench.mp4"));
        assert!(HTML.contains("/assets/hermes-girl-snap.mp4"));
        assert!(HTML.contains("/api/me"));
        assert!(HTML.contains("/auth/login"));
        assert!(HTML.contains("function startSso"));
        assert!(HTML.contains("function afterSnap"));
        assert!(HTML.contains("startSso();"));
        assert!(HTML.contains("f.src = \"/auth/login\""));
        assert!(HTML.contains("html:not(.authed)"));
        assert!(!HTML.contains("let signedIn = true;"));
        assert!(!HTML.contains("const me = \"lee\";"));
        assert!(!HTML.contains("const MOCK"));
        assert!(HTML.contains("function extraSpaces()"));
        assert!(HTML.contains("const list = mine();"));
        assert!(HTML.contains("const pick = mine();"));
        assert!(!HTML.contains("isAdmin ? extraSpaces() : mine()"));
        assert!(HTML.contains("Reset Hermes"));
        assert!(HTML.contains("aria-label=\"Reset Hermes\""));
        assert!(HTML.contains("${ic.reset}"));
        assert!(HTML.contains("data-reset"));
        assert!(HTML.contains("JSON.stringify({ model: \"-\", provider: \"\" })"));
        assert!(!HTML.contains("Reset Model"));
        assert!(!HTML.contains("data-tab=\"models\""));
        assert!(!HTML.contains("function modelSpaces()"));
        assert!(!HTML.contains("function patchModels"));
        assert!(!HTML.contains("data-detach"));
        assert!(!HTML.contains("This space only."));
        assert!(!HTML.contains("<summary>TTS</summary>"));
        assert!(!HTML.contains("<summary>Advanced</summary>"));
        assert!(!HTML.contains("function ttsPanel("));
        assert!(!HTML.contains("function saveTts("));
        assert!(!HTML.contains("data-tts-preview"));
        assert!(!HTML.contains("function previewTts("));
        assert!(!HTML.contains("aria-label=\"Save TTS\""));
        assert!(!HTML.contains("aria-label=\"Save config\""));
        assert!(!HTML.contains("<label>Personality</label>"));
        assert!(HTML.contains("function sizeSelect(s)"));
        assert!(HTML.contains("select[data-admin-size]"));
        assert!(!HTML.contains("${admin ? sizeControls(s, true) : \"\"}"));
        assert!(HTML.contains("function markRestarting"));
        assert!(HTML.contains("const RESTART_STEPS"));
        assert!(HTML.contains("function updateSteps"));
        assert!(!HTML.contains("class=\"btn icon busy\""));
        assert!(!HTML.contains(".btn.icon.busy svg { animation: pluspin"));
        assert!(HTML.contains("s.updating ? \"\" : `<div class=\"actions\">"));
        assert!(HTML.contains(
            "w.updating || w.phase === \"provisioning\" ? \"\" : `<div class=\"stats\">"
        ));
    }

    #[test]
    fn upgrade_mascot_assets_are_baked() {
        assert!(MASCOT_POSTER.starts_with(&[0xff, 0xd8, 0xff]));
        assert!(MASCOT_POSTER.len() > 50_000);
        assert!(MASCOT_VIDEO.len() > 1_000_000);
        assert!(MASCOT_VIDEO.windows(4).any(|w| w == b"ftyp"));
        assert!(BENCH_POSTER.starts_with(&[0xff, 0xd8, 0xff]));
        assert!(BENCH_POSTER.len() > 50_000);
        assert!(BENCH_VIDEO.len() > 100_000);
        assert!(BENCH_VIDEO.windows(4).any(|w| w == b"ftyp"));
        assert!(SNAP_VIDEO.len() > 100_000);
        assert!(SNAP_VIDEO.windows(4).any(|w| w == b"ftyp"));
    }

    #[test]
    fn extra_space_service_is_isolated() {
        let svc = space_service("hermes", "space-1");
        assert_eq!(svc["spec"]["selector"][SPACE_LABEL], "space-1");
        assert_eq!(
            svc["spec"]["selector"]["app.kubernetes.io/name"],
            GATEWAY_APP
        );
        assert_eq!(svc["spec"]["ports"][1]["name"], "stats");
        assert_eq!(svc["spec"]["ports"][1]["port"], STATS_PORT);
        assert_eq!(svc["spec"]["ports"][0]["port"], 9120);
        let np = include_str!("../../../deploy/nprd-apps/networkpolicy.yaml");
        assert!(np.contains("port: 9121"));
        assert!(np.contains("app.kubernetes.io/name: bolster-operator"));
        assert!(np.contains("kubernetes.io/metadata.name: hermes"));
        assert!(!np.contains("port: 10250"));
        let ing = space_ingress("hermes", "space-1", "abcde.hermes.dataknife.net");
        assert_eq!(ing["spec"]["tls"][0]["secretName"], SPACE_TLS_SECRET);
        assert!(!ing.to_string().to_ascii_lowercase().contains("friday"));
    }

    #[test]
    fn extra_space_config_uses_hash_url_without_slice0_oidc() {
        let src = include_str!("../../../deploy/nprd-apps/configmap.yaml");
        let yaml = src
            .split_once("config.yaml: |")
            .expect("overlay config.yaml")
            .1;
        assert!(src.contains("offline_access"));
        let out = space_config_yaml(yaml, "https://abcde.hermes.dataknife.net");
        assert!(out.contains("public_url: https://abcde.hermes.dataknife.net"));
        assert!(!out.contains("public_url: https://hermes.dataknife.net"));
        assert!(!out.contains("oauth:"));
        assert!(!out.contains("hermes-webapp"));
        assert!(out.contains("10.42.0.0/16"));
        let cm = space_config_cm("hermes", "space-1", &out);
        assert_eq!(cm["metadata"]["name"], "space-1-config");
        assert_eq!(cm["metadata"]["labels"][SPACE_LABEL], "space-1");
    }

    #[test]
    fn extra_space_create_drops_slice0_model_subscription() {
        let src = include_str!("../../../deploy/nprd-apps/configmap.yaml");
        let yaml = src
            .split_once("config.yaml: |")
            .expect("overlay config.yaml")
            .1;
        assert!(yaml.contains("provider: xai-oauth"));
        let out = strip_cloned_model(&space_config_yaml(
            yaml,
            "https://abcde.hermes.dataknife.net",
        ));
        assert!(!out.lines().any(|l| l.trim_start().starts_with("model:")));
        assert!(!out.contains("provider: xai-oauth"));
        assert!(!out.contains("grok-4.6"));
        assert!(!out.contains("cli-chat-proxy.grok.com"));
        assert!(!out.contains("oauth:"));
        assert!(out.contains("public_url: https://abcde.hermes.dataknife.net"));
    }

    #[test]
    fn extra_space_config_keeps_edge_tts_after_model_strip() {
        let src = include_str!("../../../deploy/nprd-apps/configmap.yaml");
        let yaml = src
            .split_once("config.yaml: |")
            .expect("overlay config.yaml")
            .1;
        assert!(
            yaml.contains("tts:\n      provider: edge"),
            "overlay clone template must enable Edge TTS"
        );
        assert!(
            yaml.contains("voice:\n      auto_tts: true"),
            "overlay clone template must auto-speak replies"
        );
        let out = strip_cloned_model(&space_config_yaml(
            yaml,
            "https://abcde.hermes.dataknife.net",
        ));
        assert!(out.contains("tts:"));
        assert!(out.contains("provider: edge"));
        assert!(out.contains("auto_tts: true"));
        assert!(!out.contains("provider: xai-oauth"));
        assert!(!out.contains("elevenlabs:"));
    }

    #[test]
    fn strip_cloned_model_keeps_nested_model_key() {
        let src = concat!(
            "    webapp:\n",
            "      public_url: https://x\n",
            "    dashboard:\n",
            "      model:\n",
            "        nested: keep-me\n",
            "    model:\n",
            "      provider: xai-oauth\n",
        );
        let out = strip_cloned_model(src);
        assert!(out.contains("nested: keep-me"));
        assert!(out.contains("webapp:"));
        assert!(!out.contains("xai-oauth"));
        assert_eq!(
            out.lines().filter(|l| l.trim_start() == "model:").count(),
            1
        );
    }

    #[test]
    fn leftover_yaml_is_cloned_not_attached() {
        let yaml = "model:\n  provider: xai-oauth\n  default: grok-4.6\n";
        let leftover = llm_from_yaml(yaml, false);
        assert_eq!(leftover.id, "xai-oauth");
        assert!(!leftover.attached);
        assert!(leftover.cloned);
        let pinned = llm_from_yaml(yaml, true);
        assert!(pinned.attached);
        assert!(!pinned.cloned);
        let empty = llm_from_yaml("", false);
        assert!(!empty.attached);
        assert!(!empty.cloned);
        assert!(empty.id.is_empty());
    }

    #[test]
    fn empty_provider_is_detach() {
        assert!(is_detach_model(&ModelBody {
            model: "-".into(),
            provider: String::new(),
            base_url: String::new(),
            api_key: String::new(),
        }));
        assert!(!is_detach_model(&ModelBody {
            model: "grok-4.6".into(),
            provider: "xai-oauth".into(),
            base_url: String::new(),
            api_key: String::new(),
        }));
        assert!(!is_detach_model(&ModelBody {
            model: "grok-4.6".into(),
            provider: String::new(),
            base_url: String::new(),
            api_key: String::new(),
        }));
        assert!(!is_detach_model(&ModelBody {
            model: String::new(),
            provider: String::new(),
            base_url: String::new(),
            api_key: String::new(),
        }));
    }

    #[test]
    fn leftover_pin_is_default_owner_only() {
        assert!(model_is_pinned("", "lee", "lee", true));
        assert!(!model_is_pinned("", "randy", "lee", true));
        assert!(model_is_pinned("1", "randy", "lee", true));
        assert!(!model_is_pinned("0", "lee", "lee", true));
        assert!(!model_is_pinned("", "lee", "lee", false));
    }

    #[test]
    fn extra_space_config_injects_hash_oidc() {
        let src = include_str!("../../../deploy/nprd-apps/configmap.yaml");
        let yaml = src
            .split_once("config.yaml: |")
            .expect("overlay config.yaml")
            .1;
        let stripped = space_config_yaml(yaml, "https://abcde.hermes.dataknife.net");
        let oauth = crate::authentik::DashboardOauth {
            issuer: "https://idp.example.test/application/o/hermes-abcde/".into(),
            client_id: "hermes-abcde-webapp".into(),
            scopes: vec![
                "openid".into(),
                "profile".into(),
                "email".into(),
                "offline_access".into(),
            ],
        };
        let out = inject_self_hosted_oauth(&stripped, &oauth);
        assert!(out.contains("public_url: https://abcde.hermes.dataknife.net"));
        assert!(out.contains("issuer: https://idp.example.test/application/o/hermes-abcde/"));
        assert!(out.contains("client_id: hermes-abcde-webapp"));
        assert!(out.contains("provider: self-hosted"));
        assert!(out.contains("offline_access"));
        assert!(!out.contains("client_id: hermes-webapp"));
        assert!(!out.contains("https://hermes.dataknife.net"));
        assert!(!out.to_ascii_lowercase().contains("friday"));
        let again = inject_self_hosted_oauth(&out, &oauth);
        assert_eq!(out.matches("oauth:").count(), 1);
        assert_eq!(again, out);
        assert!(out.contains("      oauth:\n        provider: self-hosted"));
        assert!(!out.contains("api_server:\n      oauth:"));
        let no_anchor = inject_self_hosted_oauth(
            "webapp:\n  public_url: https://abcde.hermes.dataknife.net\n",
            &oauth,
        );
        assert!(!no_anchor.contains("oauth:"));
        // Live ConfigMap is decoded (0-indent), not the overlay `|` block.
        let live = "webapp:\n  public_url: https://abcde.hermes.dataknife.net\ndashboard:\n  trusted_proxies:\n    - 10.42.0.0/16\napi_server:\n  enabled: false\n";
        let pinned = inject_self_hosted_oauth(live, &oauth);
        assert!(pinned.contains(
            "dashboard:\n  trusted_proxies:\n    - 10.42.0.0/16\n  oauth:\n    provider: self-hosted"
        ));
        assert!(pinned.contains("client_id: hermes-abcde-webapp"));
        assert!(pinned.contains("api_server:\n  enabled: false"));
        assert!(!pinned.contains("api_server:\n  oauth:"));
        assert_eq!(pinned.matches("oauth:").count(), 1);
        let stale = "webapp:\n  public_url: https://abcde.hermes.dataknife.net\ndashboard:\n  trusted_proxies:\n    - 10.42.0.0/16\n  oauth:\n    provider: self-hosted\n    self_hosted:\n      issuer: https://idp.example.test/application/o/hermes-abcde/\n      client_id: hermes-abcde-webapp\n      scopes: \"openid profile email\"\napi_server:\n  enabled: false\n";
        assert!(!space_oidc_is_current(stale));
        let refreshed = inject_self_hosted_oauth(stale, &oauth);
        assert!(refreshed.contains("offline_access"));
        assert_eq!(refreshed.matches("oauth:").count(), 1);
        assert!(space_oidc_is_current(&refreshed));
        assert!(!space_oidc_is_current(
            "application/o/hermes-webapp/\nscopes: \"openid profile email offline_access\"\n"
        ));
        let roll = oidc_rollout_patch("hermes-abcde", "2026-12-19T18:32:30Z");
        assert_eq!(
            roll["spec"]["template"]["metadata"]["annotations"]["bolster.dataknife.ai/oidc"],
            "hermes-abcde"
        );
        assert_eq!(
            roll["spec"]["template"]["metadata"]["annotations"]
                ["kubectl.kubernetes.io/restartedAt"],
            "2026-12-19T18:32:30Z"
        );
        assert_eq!(rfc3339_utc_secs(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339_utc_secs(1_700_000_000), "2023-11-14T22:13:20Z");
        let img = image_rollout_patch(
            "hermes",
            "docker.io/nousresearch/hermes-agent:v1.0.8",
            "2026-12-21T18:00:00Z",
            None,
        );
        assert_eq!(
            img["spec"]["template"]["spec"]["containers"][0]["image"],
            "docker.io/nousresearch/hermes-agent:v1.0.8"
        );
        assert_eq!(
            img["spec"]["template"]["spec"]["containers"][0]["name"],
            "hermes"
        );
        assert_eq!(
            img["spec"]["template"]["metadata"]["annotations"]["kubectl.kubernetes.io/restartedAt"],
            "2026-12-21T18:00:00Z"
        );
        let with_stats = image_rollout_patch(
            "hermes",
            "docker.io/nousresearch/hermes-agent:v1.0.8",
            "2026-12-21T18:00:00Z",
            Some("harbor.dataknife.net/library/bolster-operator:e1263aec"),
        );
        let names: Vec<_> = with_stats["spec"]["template"]["spec"]["containers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["hermes", "stats"]);
        assert_eq!(
            with_stats["spec"]["template"]["spec"]["containers"][1]["image"],
            "harbor.dataknife.net/library/bolster-operator:e1263aec"
        );
    }

    #[test]
    fn clone_sts_pins_per_space_configmap() {
        let src: StatefulSet = serde_json::from_value(json!({
            "apiVersion": "apps/v1",
            "kind": "StatefulSet",
            "metadata": { "name": "gateway", "namespace": "hermes" },
            "spec": {
                "serviceName": "gateway",
                "selector": {
                    "matchLabels": {
                        "app.kubernetes.io/name": GATEWAY_APP,
                        SPACE_LABEL: "gateway",
                    }
                },
                "template": {
                    "metadata": { "labels": { SPACE_LABEL: "gateway" } },
                    "spec": {
                        "containers": [{ "name": "hermes", "image": "x" }],
                        "volumes": [{
                            "name": "config",
                            "configMap": { "name": GATEWAY_CONFIG_CM }
                        }, {
                            "name": "data",
                            "persistentVolumeClaim": { "claimName": "data" }
                        }]
                    }
                },
                "volumeClaimTemplates": [{
                    "metadata": { "name": "data" },
                    "spec": { "resources": { "requests": { "storage": "10Gi" } } }
                }]
            }
        }))
        .unwrap();
        let cloned = clone_sts(&src, "hermes", "space-1", "lee", "space-1-config", "img").unwrap();
        let mut v = serde_json::to_value(&cloned).unwrap();
        assert_eq!(
            v["spec"]["template"]["spec"]["volumes"][0]["configMap"]["name"],
            "space-1-config"
        );
        assert_eq!(
            v["spec"]["template"]["metadata"]["labels"][SPACE_LABEL],
            "space-1"
        );
        let tpl = crate::spaces::default_settings()
            .templates
            .remove("small")
            .unwrap();
        stamp_size(&mut v, "small", &tpl, "hermes");
        assert_eq!(v["metadata"]["annotations"][SIZE_ANNOTATION], "small");
        assert_eq!(
            v["spec"]["template"]["spec"]["containers"][0]["resources"]["limits"]["cpu"],
            "2"
        );
        assert_eq!(
            v["spec"]["template"]["spec"]["containers"][0]["resources"]["limits"]["memory"],
            "4Gi"
        );
        assert_eq!(
            v["spec"]["template"]["spec"]["containers"][0]["resources"]["requests"]["cpu"],
            "1"
        );
        assert_eq!(
            v["spec"]["template"]["spec"]["containers"][0]["resources"]["requests"]["memory"],
            "2Gi"
        );
        assert_eq!(
            v["spec"]["volumeClaimTemplates"][0]["spec"]["resources"]["requests"]["storage"],
            "20Gi"
        );
        assert_eq!(
            v["spec"]["template"]["spec"]["containers"][1]["name"],
            STATS_CONTAINER
        );
        assert_eq!(
            v["spec"]["template"]["spec"]["containers"][1]["args"][0],
            "stats"
        );
        assert_eq!(
            v["spec"]["template"]["spec"]["containers"][0]["name"],
            "hermes"
        );
        let env = v["spec"]["template"]["spec"]["containers"][0]["env"]
            .as_array()
            .expect("tts env");
        let eleven = env
            .iter()
            .find(|e| e["name"] == "ELEVENLABS_API_KEY")
            .expect("elevenlabs env");
        assert_eq!(
            eleven["valueFrom"]["configMapKeyRef"]["name"],
            "space-1-config"
        );
        assert_eq!(
            eleven["valueFrom"]["configMapKeyRef"]["key"],
            "ELEVENLABS_API_KEY"
        );
        assert_eq!(eleven["valueFrom"]["configMapKeyRef"]["optional"], true);
        let xai = env
            .iter()
            .find(|e| e["name"] == "XAI_API_KEY")
            .expect("xai env");
        assert_eq!(
            xai["valueFrom"]["configMapKeyRef"]["name"],
            "space-1-config"
        );
        assert_eq!(xai["valueFrom"]["configMapKeyRef"]["optional"], true);
    }

    #[test]
    fn clone_worker_sts_drops_space_label() {
        let src: StatefulSet = serde_json::from_value(json!({
            "apiVersion": "apps/v1",
            "kind": "StatefulSet",
            "metadata": { "name": "gateway", "namespace": "hermes" },
            "spec": {
                "serviceName": "gateway",
                "selector": {
                    "matchLabels": {
                        "app.kubernetes.io/name": GATEWAY_APP,
                        SPACE_LABEL: "gateway",
                    }
                },
                "template": {
                    "metadata": { "labels": { SPACE_LABEL: "gateway" } },
                    "spec": {
                        "containers": [{ "name": "hermes", "image": "x" }],
                        "volumes": [{
                            "name": "config",
                            "configMap": { "name": GATEWAY_CONFIG_CM }
                        }, {
                            "name": "data",
                            "persistentVolumeClaim": { "claimName": "data" }
                        }]
                    }
                }
            }
        }))
        .unwrap();
        let cloned = clone_worker_sts(
            &src,
            "hermes",
            "worker-1",
            "lee",
            "worker-1-config",
            "img",
            &WorkerBody {
                klass: "tang".into(),
                job: "board".into(),
                title: "Tang RSI".into(),
                size: String::new(),
                schedule: String::new(),
                board: String::new(),
                project: String::new(),
                model: String::new(),
                replicas: None,
            },
        )
        .unwrap();
        let v = serde_json::to_value(&cloned).unwrap();
        assert_eq!(v["metadata"]["labels"][WORKER_LABEL], "worker-1");
        assert!(
            v["metadata"]["labels"].get(SPACE_LABEL).is_none()
                || v["metadata"]["labels"][SPACE_LABEL].is_null()
        );
        assert_eq!(
            v["spec"]["selector"]["matchLabels"][WORKER_LABEL],
            "worker-1"
        );
        assert_eq!(v["metadata"]["annotations"][CLASS_ANNOTATION], "tang");
        assert_eq!(
            v["spec"]["template"]["spec"]["volumes"][0]["configMap"]["name"],
            "worker-1-config"
        );
    }

    fn gateway_sts_json(volumes: Value) -> StatefulSet {
        gateway_sts_json_with_claims(volumes, json!([]))
    }

    fn gateway_sts_json_with_claims(volumes: Value, claims: Value) -> StatefulSet {
        serde_json::from_value(json!({
            "apiVersion": "apps/v1",
            "kind": "StatefulSet",
            "metadata": { "name": "gateway", "namespace": "hermes" },
            "spec": {
                "serviceName": "gateway",
                "selector": {
                    "matchLabels": {
                        "app.kubernetes.io/name": GATEWAY_APP,
                        SPACE_LABEL: "gateway",
                    }
                },
                "template": {
                    "metadata": { "labels": { SPACE_LABEL: "gateway" } },
                    "spec": {
                        "containers": [{ "name": "hermes", "image": "x" }],
                        "volumes": volumes
                    }
                },
                "volumeClaimTemplates": claims
            }
        }))
        .unwrap()
    }

    #[test]
    fn clone_sts_fails_when_config_volume_missing() {
        let src = gateway_sts_json(json!([]));
        let err = clone_sts(&src, "hermes", "space-1", "lee", "space-1-config", "img").unwrap_err();
        assert!(err.to_string().contains("no ConfigMap volume"));
    }

    #[test]
    fn inject_stats_sidecar_skips_without_data_volume() {
        let src = gateway_sts_json(json!([{
            "name": "config",
            "configMap": { "name": GATEWAY_CONFIG_CM }
        }]));
        let cloned = clone_sts(&src, "hermes", "space-1", "lee", "space-1-config", "img").unwrap();
        let v = serde_json::to_value(&cloned).unwrap();
        let names: Vec<_> = v["spec"]["template"]["spec"]["containers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["hermes"]);
    }

    #[test]
    fn inject_stats_sidecar_from_volume_claim_template() {
        let src = gateway_sts_json_with_claims(
            json!([{
                "name": "config",
                "configMap": { "name": GATEWAY_CONFIG_CM }
            }]),
            json!([{
                "metadata": { "name": "data" },
                "spec": {
                    "accessModes": ["ReadWriteMany"],
                    "storageClassName": "nfs-client",
                    "resources": { "requests": { "storage": "20Gi" } }
                }
            }]),
        );
        let cloned = clone_sts(&src, "hermes", "space-1", "lee", "space-1-config", "img").unwrap();
        let v = serde_json::to_value(&cloned).unwrap();
        let names: Vec<_> = v["spec"]["template"]["spec"]["containers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["hermes", "stats"]);
        assert_eq!(v["spec"]["template"]["spec"]["shareProcessNamespace"], true);
    }

    fn pod_with_image(name: &str, image: &str) -> Pod {
        Pod {
            spec: Some(k8s_openapi::api::core::v1::PodSpec {
                containers: vec![k8s_openapi::api::core::v1::Container {
                    name: name.into(),
                    image: Some(image.into()),
                    ..Default::default()
                }],
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn operator_pod_image_skips_latest() {
        let latest = pod_with_image(
            "operator",
            "harbor.dataknife.net/library/bolster-operator:latest",
        );
        let digest = pod_with_image(
            "operator",
            "harbor.dataknife.net/library/bolster-operator:9f5476e5",
        );
        assert_eq!(
            operator_pod_image(&[latest, digest.clone()]).as_deref(),
            Some("harbor.dataknife.net/library/bolster-operator:9f5476e5")
        );
        assert_eq!(
            operator_pod_image(std::slice::from_ref(&digest)).as_deref(),
            Some("harbor.dataknife.net/library/bolster-operator:9f5476e5")
        );
        let only_latest = pod_with_image(
            "operator",
            "harbor.dataknife.net/library/bolster-operator:latest",
        );
        assert_eq!(operator_pod_image(&[only_latest]), None);
        let other = pod_with_image(
            "operator",
            "harbor.dataknife.net/library/bolster-operator:abc12345",
        );
        assert_eq!(operator_pod_image(&[digest, other]), None);
    }

    #[test]
    fn operator_pod_image_requires_operator_name() {
        let p = pod_with_image(
            "bolster",
            "harbor.dataknife.net/library/bolster-operator:abc12345",
        );
        assert_eq!(operator_pod_image(&[p]), None);
    }

    fn sts_with_stats_image(image: &str) -> StatefulSet {
        let mut v = serde_json::to_value(gateway_sts_json(json!([]))).unwrap();
        v["spec"]["template"]["spec"]["containers"] = json!([
            { "name": "hermes", "image": "x" },
            { "name": STATS_CONTAINER, "image": image }
        ]);
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn sts_stats_image_reuses_digest_not_latest() {
        let digest = sts_with_stats_image("harbor.dataknife.net/library/bolster-operator:9f5476e5");
        let latest = sts_with_stats_image("harbor.dataknife.net/library/bolster-operator:latest");
        assert_eq!(
            sts_stats_image(&digest).as_deref(),
            Some("harbor.dataknife.net/library/bolster-operator:9f5476e5")
        );
        assert_eq!(sts_stats_image(&latest), None);
        let other = sts_with_stats_image("harbor.dataknife.net/library/bolster-operator:abc12345");
        assert_eq!(
            sts_stats_image(&other).as_deref(),
            Some("harbor.dataknife.net/library/bolster-operator:abc12345")
        );
    }

    #[test]
    fn usable_stats_image_rejects_latest_and_untagged() {
        assert!(usable_stats_image(
            "harbor.dataknife.net/library/bolster-operator:9f5476e5"
        ));
        assert!(!usable_stats_image(
            "harbor.dataknife.net/library/bolster-operator:latest"
        ));
        assert!(!usable_stats_image(
            "harbor.dataknife.net/library/bolster-operator"
        ));
        assert!(!usable_stats_image(""));
    }

    #[test]
    fn stats_sidecar_keeps_older_digest_when_share_is_on() {
        assert!(!stats_sidecar_needs_roll(
            Some("harbor.dataknife.net/library/bolster-operator:0f365287"),
            true
        ));
        assert!(stats_sidecar_needs_roll(
            Some("harbor.dataknife.net/library/bolster-operator:0f365287"),
            false
        ));
        assert!(stats_sidecar_needs_roll(None, true));
        assert!(stats_sidecar_needs_roll(
            Some("harbor.dataknife.net/library/bolster-operator:latest"),
            true
        ));
    }

    #[test]
    fn stats_sidecar_updates_when_space_is_stopped() {
        let old_img = "harbor.dataknife.net/library/bolster-operator:0f365287";
        let new = "harbor.dataknife.net/library/bolster-operator:e1263aec";
        assert!(stats_sidecar_should_patch(Some(old_img), true, new, 0));
        assert!(!stats_sidecar_should_patch(Some(old_img), true, new, 1));
        assert!(stats_sidecar_should_patch(None, true, new, 1));
        assert!(!stats_sidecar_should_patch(Some(old_img), true, old_img, 0));
    }

    #[test]
    fn stats_rollout_skips_sts_without_data_volume() {
        let no_data = serde_json::from_value(json!({
            "spec": { "template": { "spec": { "containers": [{ "name": "hermes", "image": "x" }] } } }
        }))
        .unwrap();
        let with_data = gateway_sts_json_with_claims(
            json!([{ "name": "config", "configMap": { "name": GATEWAY_CONFIG_CM } }]),
            json!([{
                "metadata": { "name": "data" },
                "spec": {
                    "accessModes": ["ReadWriteMany"],
                    "storageClassName": "nfs-client",
                    "resources": { "requests": { "storage": "20Gi" } }
                }
            }]),
        );
        let img = "harbor.dataknife.net/library/bolster-operator:e1263aec";
        assert_eq!(stats_image_for_rollout(&no_data, img), None);
        assert_eq!(stats_image_for_rollout(&with_data, img), None);
        let mut v = serde_json::to_value(&with_data).unwrap();
        inject_stats_sidecar(&mut v, img);
        let with_stats: StatefulSet = serde_json::from_value(v).unwrap();
        assert_eq!(stats_image_for_rollout(&with_stats, img), Some(img));
        assert_eq!(
            stats_image_for_rollout(
                &with_stats,
                "harbor.dataknife.net/library/bolster-operator:latest"
            ),
            None
        );
    }

    #[test]
    fn inject_stats_sidecar_skips_empty_image() {
        let src = gateway_sts_json_with_claims(
            json!([{
                "name": "config",
                "configMap": { "name": GATEWAY_CONFIG_CM }
            }]),
            json!([{
                "metadata": { "name": "data" },
                "spec": {
                    "accessModes": ["ReadWriteMany"],
                    "storageClassName": "nfs-client",
                    "resources": { "requests": { "storage": "20Gi" } }
                }
            }]),
        );
        let mut v = serde_json::to_value(&src).unwrap();
        inject_stats_sidecar(&mut v, "");
        let names: Vec<_> = v["spec"]["template"]["spec"]["containers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["hermes"]);
        inject_stats_sidecar(
            &mut v,
            "harbor.dataknife.net/library/bolster-operator:9f5476e5",
        );
        let names: Vec<_> = v["spec"]["template"]["spec"]["containers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["hermes", "stats"]);
        inject_stats_sidecar(
            &mut v,
            "harbor.dataknife.net/library/bolster-operator:abc12345",
        );
        let stats: Vec<_> = v["spec"]["template"]["spec"]["containers"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| c["name"].as_str() == Some("stats"))
            .collect();
        assert_eq!(stats.len(), 1);
        assert_eq!(
            stats[0]["image"].as_str(),
            Some("harbor.dataknife.net/library/bolster-operator:abc12345")
        );
    }

    #[test]
    fn clone_sts_does_not_rewrite_emptydir_named_config() {
        let src = gateway_sts_json(json!([{ "name": "config", "emptyDir": {} }]));
        let err = clone_sts(&src, "hermes", "space-1", "lee", "space-1-config", "img").unwrap_err();
        assert!(err.to_string().contains("no ConfigMap volume"));
    }

    #[test]
    fn overlay_isolates_gateway_service() {
        let svc = include_str!("../../../deploy/nprd-apps/service.yaml");
        let sts = include_str!("../../../deploy/nprd-apps/statefulset.yaml");
        assert!(svc.contains("bolster.dataknife.ai/space: gateway"));
        assert!(sts.contains("bolster.dataknife.ai/space: gateway"));
        let gitops = include_str!("../../../deploy/nprd-apps/operator.yaml");
        assert!(gitops.contains("BOLSTER_DEFAULT_OWNER"));
        assert!(!gitops.contains("BOLSTER_DIRECTOR_MUTATE_CIDRS"));
        assert!(!gitops.contains("BOLSTER_DIRECTOR_TRUSTED_PROXIES"));
        assert!(gitops.contains("192.168.14.0/24"));
        assert!(!gitops.contains("10.0.0.0/8"));
        assert!(gitops.contains("AUTHENTIK_URL"));
        assert!(gitops.contains("name: bolster-authentik"));
        assert!(gitops.contains("optional: true"));
        assert!(gitops.contains("key: AUTHENTIK_URL"));
        assert!(gitops.contains("key: AUTHENTIK_TOKEN"));
        assert!(gitops.contains("BOLSTER_DIRECTOR_GROUP"));
        assert!(gitops.contains("value: dataknife"));
        assert!(gitops.contains("BOLSTER_ADMINS"));
        assert!(!gitops.contains("https://auth.dataknife.net"));
        assert!(!gitops.contains("BOLSTER_OIDC_USERS"));
        assert!(!gitops.contains("AUTHENTIK_TOKEN:"));
        assert!(!gitops.to_ascii_lowercase().contains("friday"));
        assert!(gitops.contains("rke2-traefik"));
        assert!(gitops.contains("name: director-ingress"));
        assert!(!gitops.contains("kind: Role"));
        let kust = include_str!("../../../deploy/nprd-apps/kustomization.yaml");
        assert!(!kust.contains("ci-rbac.yaml"));
        assert!(!kust.contains("operator-rbac.yaml"));
        let deploy = include_str!("../../../deploy/nprd-apps/ci-rbac.yaml");
        assert!(!deploy.contains("resources: [\"secrets\"]"));
        assert!(!deploy.contains("resources: [\"serviceaccounts\"]"));
        assert!(!deploy.contains("resources: [\"roles\", \"rolebindings\"]"));
        let rbac = include_str!("../../../deploy/nprd-apps/operator-rbac.yaml");
        assert!(rbac.contains("kind: Role"));
        assert!(rbac.contains("name: bolster-operator"));
        assert!(rbac.contains("persistentvolumeclaims"));
        assert!(rbac.contains("configmaps"));
        assert!(rbac.contains("resources: [\"services\"]"));
        assert!(rbac.contains("resources: [\"configmaps\"]"));
        assert!(rbac.contains("\"create\", \"update\", \"patch\", \"delete\""));
        assert!(rbac.contains("metrics.k8s.io"));
        assert!(rbac.contains("cert-manager.io"));
        assert!(rbac.contains("certificates"));
        assert!(!rbac.contains("kind: ClusterRole"));
        assert!(!rbac.contains("nodes/proxy"));
        assert!(!rbac.contains("bolster-operator-nodes"));
        assert!(!rbac.contains("resources: [\"secrets\"]"));
    }

    #[test]
    fn mutations_use_session_not_lan() {
        let src = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/director.rs"));
        assert!(src.contains("require_session"));
        assert!(src.contains("&sess.user"));
        assert!(src.contains("Extension(sess)"));
    }

    #[test]
    fn toggle_refuses_slice0_stop() {
        assert_eq!(toggle_replicas("space-1", 1).unwrap(), 0);
        assert_eq!(toggle_replicas("space-1", 0).unwrap(), 1);
        assert_eq!(toggle_replicas(SLICE0_NAME, 0).unwrap(), 1);
        let err = toggle_replicas(SLICE0_NAME, 1).unwrap_err().to_string();
        assert!(err.contains("cannot stop Slice 0 gateway"));
        let a = millis_id();
        let b = millis_id();
        assert_ne!(a, b);
        let src = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/director.rs"));
        assert!(src.contains("cm.replace(SETTINGS_CM"));
        let apply_body = format!("{}{}", "Patch::Apply", "(body)");
        assert!(!src.contains(&apply_body));
    }
}
