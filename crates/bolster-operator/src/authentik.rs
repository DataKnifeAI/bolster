//! Idempotent Authentik OAuth2 application for one Hermes instance.
//!
//! Public PKCE client, `authorization_code` + `refresh_token` grants (empty
//! `grant_types` is the "malformed request" footgun), strict callback,
//! user bindings. Does not create Authentik users. Never logs tokens or
//! `client_secret`.

use std::env;
use std::time::Duration;

use bolster_crd::{
    adopt_oidc_slug, occupancy_from_slugs, oidc_backend_slug, oidc_backend_slug_legacy,
    space_display_name, AgentAuthMode, AgentAuthSpec, AgentRef, OidcDesired, DIRECTOR_PUBLIC_HOST,
    SPACE_HASH_HEX_LEN,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use thiserror::Error;

const GRANT_AUTHORIZATION_CODE: &str = "authorization_code";
const GRANT_REFRESH_TOKEN: &str = "refresh_token";
const CLIENT_TYPE_PUBLIC: &str = "public";

const FLOW_AUTHENTICATION: &str = "default-authentication-flow";
const FLOW_AUTHORIZATION: &str = "default-provider-authorization-implicit-consent";
const FLOW_INVALIDATION: &str = "default-invalidation-flow";

const SCOPE_MANAGED: &[&str] = &[
    "goauthentik.io/providers/oauth2/scope-openid",
    "goauthentik.io/providers/oauth2/scope-profile",
    "goauthentik.io/providers/oauth2/scope-email",
    "goauthentik.io/providers/oauth2/scope-offline_access",
];

const DASHBOARD_OAUTH_SCOPES: &[&str] = &["openid", "profile", "email", "offline_access"];

fn mappings_need_patch(existing: &[String], wanted: &[String]) -> bool {
    let mut have = existing.to_vec();
    let mut need = wanted.to_vec();
    have.sort();
    need.sort();
    have != need
}

#[derive(Debug, Error)]
pub enum Error {
    #[error("missing environment variable {0}")]
    MissingEnv(&'static str),
    #[error("authentik HTTP {method} {path} -> {status}: {body}")]
    Http {
        method: String,
        path: String,
        status: u16,
        body: String,
    },
    #[error("authentik {0} not found")]
    NotFound(&'static str),
    #[error("authentik user {0} does not exist (operator does not create users)")]
    MissingUser(String),
    #[error("authentik group {0} does not exist (operator does not create groups)")]
    MissingGroup(String),
    #[error(transparent)]
    AuthSpec(#[from] bolster_crd::AuthSpecError),
    #[error(transparent)]
    SpaceHash(#[from] bolster_crd::SpaceHashError),
    #[error(transparent)]
    Request(#[from] reqwest::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ensured {
    pub provider_pk: i32,
    pub application_slug: String,
    pub client_id: String,
    pub created_provider: bool,
    pub patched_provider: bool,
    pub created_application: bool,
    pub bound_users: Vec<String>,
    pub bound_groups: Vec<String>,
}

impl Ensured {
    /// Values M3 writes into `dashboard.oauth.self_hosted`.
    pub fn dashboard_oauth(&self, authentik_base: &str) -> DashboardOauth {
        let base = authentik_base.trim_end_matches('/');
        DashboardOauth {
            issuer: format!("{base}/application/o/{}/", self.application_slug),
            client_id: self.client_id.clone(),
            scopes: DASHBOARD_OAUTH_SCOPES
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DashboardOauth {
    pub issuer: String,
    pub client_id: String,
    pub scopes: Vec<String>,
}

pub struct Client {
    http: reqwest::Client,
    base: String,
    token: String,
}

impl Client {
    pub fn new(base: impl Into<String>, token: impl Into<String>) -> Result<Self, Error> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .user_agent(concat!("bolster-operator/", env!("CARGO_PKG_VERSION")))
            .build()?;
        Ok(Self {
            http,
            base: base.into().trim_end_matches('/').to_string(),
            token: token.into(),
        })
    }

    pub fn from_env() -> Result<Self, Error> {
        let base = env::var("AUTHENTIK_URL").map_err(|_| Error::MissingEnv("AUTHENTIK_URL"))?;
        let token =
            env::var("AUTHENTIK_TOKEN").map_err(|_| Error::MissingEnv("AUTHENTIK_TOKEN"))?;
        if token.trim().is_empty() {
            return Err(Error::MissingEnv("AUTHENTIK_TOKEN"));
        }
        Self::new(base, token)
    }

    pub async fn ensure(&self, desired: &OidcDesired) -> Result<Ensured, Error> {
        // Group-gated apps (director) must not create a public PKCE client
        // before the group exists — Authentik with no bindings fail-opens.
        for name in &desired.allowed_groups {
            let name = name.trim();
            self.find_group(name)
                .await?
                .ok_or_else(|| Error::MissingGroup(name.to_string()))?;
        }

        let flows = self.resolve_flows().await?;
        let mappings = self.resolve_scope_mappings().await?;
        let signing_key = self.resolve_signing_key().await?;

        let (provider_pk, created_provider, patched_provider) = self
            .ensure_provider(desired, &flows, &mappings, &signing_key)
            .await?;
        let (application_pk, created_application) =
            self.ensure_application(desired, provider_pk).await?;
        let bound_users = self
            .ensure_user_bindings(&application_pk, &desired.allowed_users)
            .await?;
        let bound_groups = self
            .ensure_group_bindings(&application_pk, &desired.allowed_groups)
            .await?;

        Ok(Ensured {
            provider_pk,
            application_slug: desired.application_slug.clone(),
            client_id: desired.client_id.clone(),
            created_provider,
            patched_provider,
            created_application,
            bound_users,
            bound_groups,
        })
    }

    async fn ensure_provider(
        &self,
        desired: &OidcDesired,
        flows: &Flows,
        mappings: &[String],
        signing_key: &str,
    ) -> Result<(i32, bool, bool), Error> {
        let redirect = vec![RedirectUri {
            matching_mode: "strict".into(),
            url: desired.redirect_uri.clone(),
            redirect_uri_type: "authorization".into(),
        }];
        let grants = vec![
            GRANT_AUTHORIZATION_CODE.to_string(),
            GRANT_REFRESH_TOKEN.to_string(),
        ];
        let name = desired.application_name.clone();

        if let Some(existing) = self.find_provider(&desired.client_id).await? {
            let needs_patch = existing.name.as_deref().is_some_and(|n| n != name)
                || !existing
                    .grant_types
                    .iter()
                    .any(|g| g == GRANT_AUTHORIZATION_CODE)
                || existing.client_type != CLIENT_TYPE_PUBLIC
                || !redirect_has(&existing.redirect_uris, &desired.redirect_uri)
                || mappings_need_patch(&existing.property_mappings, mappings);
            if needs_patch {
                let body = json!({
                    "name": name,
                    "client_type": CLIENT_TYPE_PUBLIC,
                    "grant_types": grants,
                    "redirect_uris": redirect,
                    "property_mappings": mappings,
                });
                let _: Provider = self
                    .json(
                        reqwest::Method::PATCH,
                        &format!("/api/v3/providers/oauth2/{}/", existing.pk),
                        Some(&body),
                    )
                    .await?;
                tracing::info!(
                    pk = existing.pk,
                    client_id = %desired.client_id,
                    name = %name,
                    "patched Authentik OAuth2 provider (name/grant_types/redirect/public)"
                );
                return Ok((existing.pk, false, true));
            }
            return Ok((existing.pk, false, false));
        }

        let body = json!({
            "name": name,
            "authentication_flow": flows.authentication,
            "authorization_flow": flows.authorization,
            "invalidation_flow": flows.invalidation,
            "property_mappings": mappings,
            "client_type": CLIENT_TYPE_PUBLIC,
            "client_id": desired.client_id,
            "grant_types": grants,
            "redirect_uris": redirect,
            "sub_mode": "user_username",
            "issuer_mode": "per_provider",
            "include_claims_in_id_token": true,
            "signing_key": signing_key,
        });
        let created: Provider = self
            .json(
                reqwest::Method::POST,
                "/api/v3/providers/oauth2/",
                Some(&body),
            )
            .await?;
        tracing::info!(
            pk = created.pk,
            client_id = %desired.client_id,
            "created Authentik OAuth2 provider"
        );
        Ok((created.pk, true, false))
    }

    async fn ensure_application(
        &self,
        desired: &OidcDesired,
        provider_pk: i32,
    ) -> Result<(String, bool), Error> {
        if let Some(existing) = self.find_application(&desired.application_slug).await? {
            let provider_ok = existing.provider == Some(provider_pk);
            let mode_ok = existing.policy_engine_mode.as_deref() == Some("any");
            let name_ok = existing.name == desired.application_name;
            if !provider_ok || !mode_ok || !name_ok {
                let body = json!({
                    "name": desired.application_name,
                    "slug": desired.application_slug,
                    "provider": provider_pk,
                    "policy_engine_mode": "any",
                });
                let _: Application = self
                    .json(
                        reqwest::Method::PATCH,
                        &format!("/api/v3/core/applications/{}/", desired.application_slug),
                        Some(&body),
                    )
                    .await?;
            }
            return Ok((existing.pk, false));
        }
        let body = json!({
            "name": desired.application_name,
            "slug": desired.application_slug,
            "provider": provider_pk,
            "policy_engine_mode": "any",
        });
        let created: Application = self
            .json(
                reqwest::Method::POST,
                "/api/v3/core/applications/",
                Some(&body),
            )
            .await?;
        tracing::info!(slug = %desired.application_slug, "created Authentik application");
        Ok((created.pk, true))
    }

    async fn ensure_user_bindings(
        &self,
        application_pk: &str,
        usernames: &[String],
    ) -> Result<Vec<String>, Error> {
        let existing: List<Binding> = self
            .json(
                reqwest::Method::GET,
                &format!("/api/v3/policies/bindings/?target={application_pk}&page_size=100"),
                None,
            )
            .await?;
        let mut bound = Vec::new();
        for username in usernames {
            let user = self
                .find_user(username)
                .await?
                .ok_or_else(|| Error::MissingUser(username.clone()))?;
            let already = existing
                .results
                .iter()
                .any(|b| b.user == Some(user.pk) && b.enabled);
            if already {
                bound.push(username.clone());
                continue;
            }
            let body = json!({
                "user": user.pk,
                "target": application_pk,
                "order": 0,
                "timeout": 30,
                "enabled": true,
                "negate": false,
                "failure_result": false,
            });
            let _: Value = self
                .json(
                    reqwest::Method::POST,
                    "/api/v3/policies/bindings/",
                    Some(&body),
                )
                .await?;
            bound.push(username.clone());
        }
        Ok(bound)
    }

    async fn ensure_group_bindings(
        &self,
        application_pk: &str,
        groups: &[String],
    ) -> Result<Vec<String>, Error> {
        if groups.is_empty() {
            return Ok(Vec::new());
        }
        let existing: List<Binding> = self
            .json(
                reqwest::Method::GET,
                &format!("/api/v3/policies/bindings/?target={application_pk}&page_size=100"),
                None,
            )
            .await?;
        let mut bound = Vec::new();
        for name in groups {
            let group = self
                .find_group(name)
                .await?
                .ok_or_else(|| Error::MissingGroup(name.clone()))?;
            let already = existing
                .results
                .iter()
                .any(|b| b.group.as_ref() == Some(&group.pk) && b.enabled);
            if already {
                bound.push(name.clone());
                continue;
            }
            let body = json!({
                "group": group.pk,
                "target": application_pk,
                "order": 0,
                "timeout": 30,
                "enabled": true,
                "negate": false,
                "failure_result": false,
            });
            let _: Value = self
                .json(
                    reqwest::Method::POST,
                    "/api/v3/policies/bindings/",
                    Some(&body),
                )
                .await?;
            tracing::info!(group = %name, "bound Authentik group to application");
            bound.push(name.clone());
        }
        Ok(bound)
    }

    pub async fn user_in_group(&self, username: &str, group_name: &str) -> Result<bool, Error> {
        let Some(listed) = self.find_user(username).await? else {
            return Ok(false);
        };
        let user: User = self
            .json(
                reqwest::Method::GET,
                &format!("/api/v3/core/users/{}/", listed.pk),
                None,
            )
            .await?;
        let Some(group) = self.find_group(group_name).await? else {
            return Err(Error::MissingGroup(group_name.to_string()));
        };
        Ok(user.groups.iter().any(|g| pk_key(g) == pk_key(&group.pk)))
    }

    async fn drop_director_oidc(&self) -> Result<(), Error> {
        let slug = DIRECTOR_APP_SLUG;
        let app = self.find_application(slug).await?;
        let provider_pk = app.as_ref().and_then(|a| a.provider);
        if app.is_some() {
            self.delete_ok(&format!("/api/v3/core/applications/{slug}/"))
                .await?;
            tracing::warn!(
                slug,
                "dropped director Authentik application; group missing"
            );
        }
        if let Some(pk) = provider_pk {
            self.delete_ok(&format!("/api/v3/providers/oauth2/{pk}/"))
                .await?;
        }
        if let Some(p) = self.find_provider(DIRECTOR_CLIENT_ID).await? {
            if Some(p.pk) != provider_pk {
                self.delete_ok(&format!("/api/v3/providers/oauth2/{}/", p.pk))
                    .await?;
            }
        }
        Ok(())
    }

    async fn find_group(&self, name: &str) -> Result<Option<Group>, Error> {
        let list: List<Group> = self
            .json(
                reqwest::Method::GET,
                &format!(
                    "/api/v3/core/groups/?name={}&page_size=20",
                    urlencoding_lite(name)
                ),
                None,
            )
            .await?;
        Ok(list.results.into_iter().find(|g| g.name == name))
    }

    async fn find_provider(&self, client_id: &str) -> Result<Option<Provider>, Error> {
        let list: List<Provider> = self
            .json(
                reqwest::Method::GET,
                "/api/v3/providers/oauth2/?page_size=100",
                None,
            )
            .await?;
        Ok(list.results.into_iter().find(|p| p.client_id == client_id))
    }

    pub async fn list_application_slugs(&self) -> Result<Vec<String>, Error> {
        let mut slugs = Vec::new();
        let mut page = 1u32;
        loop {
            let list: List<Application> = self
                .json(
                    reqwest::Method::GET,
                    &format!("/api/v3/core/applications/?page_size=100&page={page}"),
                    None,
                )
                .await?;
            let n = list.results.len();
            slugs.extend(list.results.into_iter().map(|a| a.slug));
            if n < 100 || page >= 50 {
                break;
            }
            page += 1;
        }
        Ok(slugs)
    }

    async fn find_application(&self, slug: &str) -> Result<Option<Application>, Error> {
        match self
            .json::<Application>(
                reqwest::Method::GET,
                &format!("/api/v3/core/applications/{slug}/"),
                None,
            )
            .await
        {
            Ok(app) => Ok(Some(app)),
            Err(Error::Http { status: 404, .. }) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// 204 / 404 are success. Empty bodies are not JSON.
    async fn delete_ok(&self, path: &str) -> Result<(), Error> {
        let url = format!("{}{path}", self.base);
        let response = self
            .http
            .request(reqwest::Method::DELETE, &url)
            .bearer_auth(&self.token)
            .header(reqwest::header::ACCEPT, "application/json")
            .send()
            .await?;
        let status = response.status();
        let bytes = response.bytes().await?;
        if status.as_u16() == 404 {
            return Ok(());
        }
        if !status.is_success() {
            let raw = String::from_utf8_lossy(&bytes);
            return Err(Error::Http {
                method: "DELETE".into(),
                path: path.to_string(),
                status: status.as_u16(),
                body: truncate_body(&raw),
            });
        }
        Ok(())
    }

    /// Drop this machine's Authentik app (`hermes-<hash>`) and OAuth2 provider.
    /// 404 is a no-op. Does not touch leftover overlay slug `hermes` / `hermes-webapp`.
    pub async fn drop_space_oidc(&self, agent: AgentRef<'_>) -> Result<(), Error> {
        let mut slugs = vec![oidc_backend_slug(agent), oidc_backend_slug_legacy(agent)];
        slugs.sort();
        slugs.dedup();
        let mut seen_provider = Vec::new();
        for slug in slugs {
            if !is_space_oidc_slug(&slug) {
                continue;
            }
            let app = self.find_application(&slug).await?;
            let provider_pk = app.as_ref().and_then(|a| a.provider);
            if app.is_some() {
                self.delete_ok(&format!("/api/v3/core/applications/{slug}/"))
                    .await?;
                tracing::info!(slug = %slug, "deleted Authentik application");
            }
            if let Some(pk) = provider_pk {
                if !seen_provider.contains(&pk) {
                    self.delete_ok(&format!("/api/v3/providers/oauth2/{pk}/"))
                        .await?;
                    seen_provider.push(pk);
                    tracing::info!(pk, slug = %slug, "deleted Authentik OAuth2 provider");
                }
            }
            let client_id = format!("{slug}-webapp");
            if let Some(p) = self.find_provider(&client_id).await? {
                if !seen_provider.contains(&p.pk) {
                    self.delete_ok(&format!("/api/v3/providers/oauth2/{}/", p.pk))
                        .await?;
                    seen_provider.push(p.pk);
                    tracing::info!(pk = p.pk, client_id = %client_id, "deleted Authentik OAuth2 provider");
                }
            }
        }
        Ok(())
    }

    async fn find_user(&self, username: &str) -> Result<Option<User>, Error> {
        let list: List<User> = self
            .json(
                reqwest::Method::GET,
                &format!(
                    "/api/v3/core/users/?username={}&page_size=20",
                    urlencoding_lite(username)
                ),
                None,
            )
            .await?;
        Ok(list.results.into_iter().find(|u| u.username == username))
    }

    async fn resolve_flows(&self) -> Result<Flows, Error> {
        Ok(Flows {
            authentication: self.flow_pk(FLOW_AUTHENTICATION).await?,
            authorization: self.flow_pk(FLOW_AUTHORIZATION).await?,
            invalidation: self.flow_pk(FLOW_INVALIDATION).await?,
        })
    }

    async fn flow_pk(&self, slug: &str) -> Result<String, Error> {
        let list: List<Flow> = self
            .json(
                reqwest::Method::GET,
                &format!("/api/v3/flows/instances/?slug={slug}"),
                None,
            )
            .await?;
        list.results
            .into_iter()
            .find(|f| f.slug == slug)
            .map(|f| f.pk)
            .ok_or(Error::NotFound("flow"))
    }

    async fn resolve_scope_mappings(&self) -> Result<Vec<String>, Error> {
        let list: List<ScopeMapping> = self
            .json(
                reqwest::Method::GET,
                "/api/v3/propertymappings/provider/scope/?page_size=100",
                None,
            )
            .await?;
        let mut pks = Vec::new();
        for managed in SCOPE_MANAGED {
            let pk = list
                .results
                .iter()
                .find(|m| m.managed.as_deref() == Some(*managed))
                .map(|m| m.pk.clone())
                .ok_or(Error::NotFound("scope mapping"))?;
            pks.push(pk);
        }
        Ok(pks)
    }

    async fn resolve_signing_key(&self) -> Result<String, Error> {
        let list: List<Certificate> = self
            .json(
                reqwest::Method::GET,
                "/api/v3/crypto/certificatekeypairs/?has_key=true&page_size=20",
                None,
            )
            .await?;
        let default = list
            .results
            .iter()
            .find(|c| c.managed.as_deref().is_some_and(|m| m.contains("default")));
        default
            .or(list.results.first())
            .map(|c| c.pk.clone())
            .ok_or(Error::NotFound("signing key"))
    }

    async fn json<T: DeserializeOwned>(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<T, Error> {
        let url = format!("{}{path}", self.base);
        let mut req = self
            .http
            .request(method.clone(), &url)
            .bearer_auth(&self.token)
            .header(reqwest::header::ACCEPT, "application/json");
        if let Some(body) = body {
            req = req.json(body);
        }
        let response = req.send().await?;
        let status = response.status();
        let bytes = response.bytes().await?;
        if !status.is_success() {
            let raw = String::from_utf8_lossy(&bytes);
            return Err(Error::Http {
                method: method.to_string(),
                path: path.to_string(),
                status: status.as_u16(),
                body: truncate_body(&raw),
            });
        }
        if bytes.is_empty() {
            return serde_json::from_str("null").map_err(Error::from);
        }
        Ok(serde_json::from_slice(&bytes)?)
    }
}

struct Flows {
    authentication: String,
    authorization: String,
    invalidation: String,
}

#[derive(Debug, Deserialize)]
struct List<T> {
    results: Vec<T>,
}

#[derive(Debug, Deserialize)]
struct Provider {
    pk: i32,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    client_id: String,
    #[serde(default)]
    client_type: String,
    #[serde(default)]
    grant_types: Vec<String>,
    #[serde(default)]
    redirect_uris: Vec<RedirectUri>,
    #[serde(default)]
    property_mappings: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct RedirectUri {
    matching_mode: String,
    url: String,
    #[serde(default = "authorization_redirect")]
    redirect_uri_type: String,
}

fn authorization_redirect() -> String {
    "authorization".into()
}

#[derive(Debug, Deserialize)]
struct Application {
    pk: String,
    name: String,
    slug: String,
    #[serde(default)]
    provider: Option<i32>,
    #[serde(default)]
    policy_engine_mode: Option<String>,
}

#[derive(Debug, Deserialize)]
struct User {
    pk: i32,
    username: String,
    #[serde(default)]
    groups: Vec<Value>,
}

#[derive(Debug, Deserialize)]
struct Binding {
    #[serde(default)]
    user: Option<i32>,
    #[serde(default)]
    group: Option<Value>,
    #[serde(default = "default_true")]
    enabled: bool,
}

#[derive(Debug, Deserialize)]
struct Group {
    pk: Value,
    name: String,
}

fn default_true() -> bool {
    true
}

fn pk_key(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => v.to_string(),
    }
}

#[derive(Debug, Deserialize)]
struct Flow {
    pk: String,
    slug: String,
}

#[derive(Debug, Deserialize)]
struct ScopeMapping {
    pk: String,
    #[serde(default)]
    managed: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Certificate {
    pk: String,
    #[serde(default)]
    managed: Option<String>,
}

fn redirect_has(uris: &[RedirectUri], url: &str) -> bool {
    uris.iter().any(|u| u.url == url)
}

fn truncate_body(raw: &str) -> String {
    let mut s = raw.replace("client_secret", "[redacted]");
    if s.len() > 512 {
        s.truncate(512);
        s.push('…');
    }
    s
}

fn urlencoding_lite(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

pub const DIRECTOR_APP_SLUG: &str = "bolster";
pub const DIRECTOR_CLIENT_ID: &str = "bolster-webapp";

pub fn director_desired(group: &str) -> Result<OidcDesired, Error> {
    let group = group.trim();
    if group.is_empty() {
        return Err(Error::MissingEnv("BOLSTER_DIRECTOR_GROUP"));
    }
    Ok(OidcDesired {
        application_name: "Bolster".into(),
        application_slug: DIRECTOR_APP_SLUG.into(),
        client_id: DIRECTOR_CLIENT_ID.into(),
        redirect_uri: format!("https://{DIRECTOR_PUBLIC_HOST}/auth/callback"),
        allowed_users: Vec::new(),
        allowed_groups: vec![group.to_string()],
    })
}

/// Operator-owned director SSO app. Group-gated. Does not create users or groups.
/// Missing group: drop a leftover unbound director app, then error.
pub async fn ensure_director(group: &str) -> Result<Ensured, Error> {
    let client = Client::from_env()?;
    let desired = director_desired(group)?;
    if client.find_group(group.trim()).await?.is_none() {
        client.drop_director_oidc().await?;
        return Err(Error::MissingGroup(group.trim().to_string()));
    }
    client.ensure(&desired).await
}

/// Director Request space / extra-space reconcile. Env token, no secrets on argv.
pub async fn ensure_space(
    agent: AgentRef<'_>,
    public_url: &str,
    users: &[String],
) -> Result<Ensured, Error> {
    let client = Client::from_env()?;
    let slugs = client.list_application_slugs().await?;
    let slug_refs: Vec<&str> = slugs.iter().map(String::as_str).collect();
    let chosen = adopt_oidc_slug(agent, &slug_refs);
    let spec = AgentAuthSpec {
        mode: AgentAuthMode::Oidc,
        public_url: Some(public_url.to_string()),
        allowed_users: users
            .iter()
            .map(|u| u.trim().to_string())
            .filter(|u| !u.is_empty())
            .collect(),
        client_id: Some(format!("{chosen}-webapp")),
        application_slug: Some(chosen.clone()),
        application_name: Some(space_display_name(agent)),
    };
    let five = oidc_backend_slug(agent);
    let sixteen = oidc_backend_slug_legacy(agent);
    let taken = occupancy_from_slugs(&slugs, &[chosen.as_str(), five.as_str(), sixteen.as_str()]);
    let desired = spec
        .desired_oidc(agent, &taken)?
        .ok_or(Error::NotFound("oidc desired client"))?;
    client.ensure(&desired).await
}

/// Director Delete space. Best-effort; 404 is success. Never logs the token.
pub async fn drop_space(agent: AgentRef<'_>) -> Result<(), Error> {
    Client::from_env()?.drop_space_oidc(agent).await
}

/// Extra-space slugs only: `hermes-` plus 5- or leftover 16-hex. Not `hermes` / `hermes-webapp`.
fn is_space_oidc_slug(slug: &str) -> bool {
    slug.strip_prefix("hermes-").is_some_and(|h| {
        (h.len() == SPACE_HASH_HEX_LEN || h.len() == 16)
            && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

/// `bolster-operator authentik-ensure` — env in, no secrets on argv.
pub async fn run_ensure() -> Result<Option<Ensured>, Error> {
    let mut spec = env_auth_spec()?;
    let cluster = required_env("BOLSTER_CLUSTER")?;
    let namespace = required_env("BOLSTER_NAMESPACE")?;
    let name = required_env("BOLSTER_AGENT_NAME")?;
    let agent = AgentRef {
        cluster: &cluster,
        namespace: &namespace,
        name: &name,
    };
    if spec.mode == AgentAuthMode::SessionToken {
        tracing::info!("auth.mode=session-token; skipping Authentik");
        return Ok(None);
    }
    let authentik_url =
        env::var("AUTHENTIK_URL").map_err(|_| Error::MissingEnv("AUTHENTIK_URL"))?;
    let client = Client::from_env()?;
    let slugs = client.list_application_slugs().await?;
    let slug_refs: Vec<&str> = slugs.iter().map(String::as_str).collect();
    let explicit = spec
        .application_slug
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let chosen = match explicit {
        Some(s) => s.to_string(),
        None => adopt_oidc_slug(agent, &slug_refs),
    };
    if explicit.is_none() {
        spec.application_slug = Some(chosen.clone());
        if spec
            .client_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .is_none()
        {
            spec.client_id = Some(format!("{chosen}-webapp"));
        }
    }
    let five = oidc_backend_slug(agent);
    let sixteen = oidc_backend_slug_legacy(agent);
    let taken = occupancy_from_slugs(&slugs, &[chosen.as_str(), five.as_str(), sixteen.as_str()]);
    let desired = spec
        .desired_oidc(agent, &taken)?
        .expect("oidc mode always yields a desired client");
    let ensured = client.ensure(&desired).await?;
    let oauth = ensured.dashboard_oauth(&authentik_url);
    tracing::info!(
        slug = %ensured.application_slug,
        client_id = %ensured.client_id,
        issuer = %oauth.issuer,
        provider_pk = ensured.provider_pk,
        created_provider = ensured.created_provider,
        patched_provider = ensured.patched_provider,
        "Authentik OIDC client ensured"
    );
    Ok(Some(ensured))
}

fn required_env(key: &'static str) -> Result<String, Error> {
    required_env_value(key, env::var(key).as_deref().unwrap_or(""))
}

fn required_env_value(key: &'static str, raw: &str) -> Result<String, Error> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        Err(Error::MissingEnv(key))
    } else {
        Ok(trimmed.to_string())
    }
}

fn env_auth_spec() -> Result<bolster_crd::AgentAuthSpec, Error> {
    use bolster_crd::{AgentAuthMode, AgentAuthSpec};
    let mode = env::var("BOLSTER_AUTH_MODE").unwrap_or_else(|_| "oidc".into());
    let mode = match mode.as_str() {
        "session-token" => AgentAuthMode::SessionToken,
        _ => AgentAuthMode::Oidc,
    };
    let users = match env::var("BOLSTER_OIDC_USERS") {
        Ok(s) if !s.trim().is_empty() => s,
        _ => required_env("BOLSTER_DEFAULT_OWNER")?,
    };
    Ok(AgentAuthSpec {
        mode,
        public_url: env::var("BOLSTER_OIDC_PUBLIC_URL").ok(),
        allowed_users: users
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
        client_id: env::var("BOLSTER_OIDC_CLIENT_ID").ok(),
        application_slug: env::var("BOLSTER_OIDC_APP_SLUG").ok(),
        application_name: env::var("BOLSTER_OIDC_APP_NAME").ok(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use bolster_crd::{AgentAuthMode, AgentAuthSpec, AgentRef};
    use serde_json::json;
    use wiremock::matchers::{body_partial_json, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const GATEWAY: AgentRef<'static> = AgentRef {
        cluster: "nprd-apps",
        namespace: "hermes",
        name: "gateway",
    };

    fn desired() -> OidcDesired {
        AgentAuthSpec {
            mode: AgentAuthMode::Oidc,
            public_url: Some("https://hermes.dataknife.net".into()),
            allowed_users: vec!["lee".into()],
            ..AgentAuthSpec::default()
        }
        .desired_oidc(GATEWAY, &Default::default())
        .unwrap()
        .unwrap()
    }

    #[test]
    fn dashboard_oauth_includes_offline_access() {
        let ensured = Ensured {
            provider_pk: 1,
            application_slug: "hermes-abcde".into(),
            client_id: "hermes-abcde-webapp".into(),
            created_provider: false,
            patched_provider: false,
            created_application: false,
            bound_users: vec![],
            bound_groups: vec![],
        };
        assert_eq!(
            ensured.dashboard_oauth("https://idp.example.test").scopes,
            ["openid", "profile", "email", "offline_access"]
        );
    }

    #[test]
    fn mappings_need_patch_when_offline_access_missing() {
        let three = ["map-openid", "map-profile", "map-email"].map(str::to_string);
        let four = ["map-openid", "map-profile", "map-email", "map-offline"].map(str::to_string);
        assert!(mappings_need_patch(&three, &four));
        assert!(!mappings_need_patch(&four, &four));
        assert!(mappings_need_patch(&[], &four));
    }

    #[test]
    fn missing_identity_env_is_an_error() {
        assert!(matches!(
            super::required_env_value("BOLSTER_CLUSTER", ""),
            Err(Error::MissingEnv("BOLSTER_CLUSTER"))
        ));
        assert!(matches!(
            super::required_env_value("BOLSTER_CLUSTER", "   "),
            Err(Error::MissingEnv("BOLSTER_CLUSTER"))
        ));
        assert_eq!(
            super::required_env_value("BOLSTER_CLUSTER", " nprd-apps ").unwrap(),
            "nprd-apps"
        );
        assert!(matches!(
            super::required_env_value("BOLSTER_DEFAULT_OWNER", ""),
            Err(Error::MissingEnv("BOLSTER_DEFAULT_OWNER"))
        ));
    }

    fn list(results: Value) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(json!({ "results": results }))
    }

    async fn stub_lookups(server: &MockServer) {
        Mock::given(method("GET"))
            .and(path("/api/v3/flows/instances/"))
            .respond_with(|req: &wiremock::Request| {
                let slug = req
                    .url
                    .query_pairs()
                    .find(|(k, _)| k == "slug")
                    .map(|(_, v)| v.to_string())
                    .unwrap_or_default();
                list(json!([{ "pk": format!("{slug}-pk"), "slug": slug }]))
            })
            .mount(server)
            .await;

        Mock::given(method("GET"))
            .and(path("/api/v3/propertymappings/provider/scope/"))
            .respond_with(list(json!([
                { "pk": "map-openid", "managed": "goauthentik.io/providers/oauth2/scope-openid" },
                { "pk": "map-profile", "managed": "goauthentik.io/providers/oauth2/scope-profile" },
                { "pk": "map-email", "managed": "goauthentik.io/providers/oauth2/scope-email" },
                { "pk": "map-offline", "managed": "goauthentik.io/providers/oauth2/scope-offline_access" }
            ])))
            .mount(server)
            .await;

        Mock::given(method("GET"))
            .and(path("/api/v3/crypto/certificatekeypairs/"))
            .respond_with(list(json!([
                { "pk": "cert-pk", "managed": "goauthentik.io/crypto/default" }
            ])))
            .mount(server)
            .await;

        Mock::given(method("GET"))
            .and(path("/api/v3/core/users/"))
            .respond_with(list(json!([{ "pk": 3, "username": "lee" }])))
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn creates_public_provider_with_authorization_code() {
        let server = MockServer::start().await;
        stub_lookups(&server).await;

        Mock::given(method("GET"))
            .and(path("/api/v3/providers/oauth2/"))
            .respond_with(list(json!([])))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v3/core/applications/hermes-db121/"))
            .respond_with(
                ResponseTemplate::new(404).set_body_json(json!({ "detail": "not found" })),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v3/policies/bindings/"))
            .respond_with(list(json!([])))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/api/v3/providers/oauth2/"))
            .and(body_partial_json(json!({
                "name": "Hermes db121",
                "client_id": "hermes-db121-webapp",
                "client_type": "public",
                "grant_types": ["authorization_code", "refresh_token"]
            })))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({
                "pk": 7,
                "client_id": "hermes-db121-webapp",
                "client_type": "public",
                "grant_types": ["authorization_code", "refresh_token"],
                "redirect_uris": [{
                    "matching_mode": "strict",
                    "url": "https://hermes.dataknife.net/auth/callback",
                    "redirect_uri_type": "authorization"
                }]
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/v3/core/applications/"))
            .and(body_partial_json(json!({
                "slug": "hermes-db121",
                "name": "Hermes db121",
                "provider": 7,
                "policy_engine_mode": "any"
            })))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({
                "pk": "app-uuid",
                "name": "Hermes db121",
                "slug": "hermes-db121",
                "provider": 7,
                "policy_engine_mode": "any"
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/v3/policies/bindings/"))
            .and(body_partial_json(
                json!({ "user": 3, "target": "app-uuid" }),
            ))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "pk": 1 })))
            .mount(&server)
            .await;

        let client = Client::new(server.uri(), "token").unwrap();
        let ensured = client.ensure(&desired()).await.unwrap();
        assert!(ensured.created_provider);
        assert!(!ensured.patched_provider);
        assert_eq!(ensured.provider_pk, 7);
        assert_eq!(ensured.bound_users, vec!["lee"]);
        assert_eq!(
            ensured.dashboard_oauth("https://idp.example.test").issuer,
            "https://idp.example.test/application/o/hermes-db121/"
        );
    }

    #[tokio::test]
    async fn patches_empty_grant_types() {
        let server = MockServer::start().await;
        stub_lookups(&server).await;

        Mock::given(method("GET"))
            .and(path("/api/v3/providers/oauth2/"))
            .respond_with(list(json!([{
                "pk": 7,
                "client_id": "hermes-db121-webapp",
                "client_type": "public",
                "grant_types": [],
                "redirect_uris": [{
                    "matching_mode": "strict",
                    "url": "https://hermes.dataknife.net/auth/callback",
                    "redirect_uri_type": "authorization"
                }]
            }])))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v3/core/applications/hermes-db121/"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "pk": "app-uuid",
                "name": "Hermes db121",
                "slug": "hermes-db121",
                "provider": 7,
                "policy_engine_mode": "any"
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v3/policies/bindings/"))
            .respond_with(list(json!([{ "user": 3, "enabled": true }])))
            .mount(&server)
            .await;

        Mock::given(method("PATCH"))
            .and(path("/api/v3/providers/oauth2/7/"))
            .and(body_partial_json(json!({
                "name": "Hermes db121",
                "grant_types": ["authorization_code", "refresh_token"],
                "client_type": "public"
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "pk": 7,
                "client_id": "hermes-db121-webapp",
                "client_type": "public",
                "grant_types": ["authorization_code", "refresh_token"],
                "redirect_uris": [{
                    "matching_mode": "strict",
                    "url": "https://hermes.dataknife.net/auth/callback"
                }]
            })))
            .expect(1)
            .mount(&server)
            .await;

        let client = Client::new(server.uri(), "token").unwrap();
        let ensured = client.ensure(&desired()).await.unwrap();
        assert!(!ensured.created_provider);
        assert!(ensured.patched_provider);
        assert_eq!(ensured.bound_users, vec!["lee"]);
    }

    #[tokio::test]
    async fn patches_stale_provider_name() {
        let server = MockServer::start().await;
        stub_lookups(&server).await;

        Mock::given(method("GET"))
            .and(path("/api/v3/providers/oauth2/"))
            .respond_with(list(json!([{
                "pk": 7,
                "name": "gateway Hermes",
                "client_id": "hermes-db121-webapp",
                "client_type": "public",
                "grant_types": ["authorization_code", "refresh_token"],
                "redirect_uris": [{
                    "matching_mode": "strict",
                    "url": "https://hermes.dataknife.net/auth/callback",
                    "redirect_uri_type": "authorization"
                }]
            }])))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v3/core/applications/hermes-db121/"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "pk": "app-uuid",
                "name": "Hermes db121",
                "slug": "hermes-db121",
                "provider": 7,
                "policy_engine_mode": "any"
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v3/policies/bindings/"))
            .respond_with(list(json!([{ "user": 3, "enabled": true }])))
            .mount(&server)
            .await;

        Mock::given(method("PATCH"))
            .and(path("/api/v3/providers/oauth2/7/"))
            .and(body_partial_json(json!({
                "name": "Hermes db121",
                "grant_types": ["authorization_code", "refresh_token"],
                "client_type": "public"
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "pk": 7,
                "name": "Hermes db121",
                "client_id": "hermes-db121-webapp",
                "client_type": "public",
                "grant_types": ["authorization_code", "refresh_token"],
                "redirect_uris": [{
                    "matching_mode": "strict",
                    "url": "https://hermes.dataknife.net/auth/callback"
                }]
            })))
            .expect(1)
            .mount(&server)
            .await;

        let client = Client::new(server.uri(), "token").unwrap();
        let ensured = client.ensure(&desired()).await.unwrap();
        assert!(!ensured.created_provider);
        assert!(ensured.patched_provider);
        assert_eq!(ensured.bound_users, vec!["lee"]);
    }

    #[tokio::test]
    async fn patches_provider_missing_offline_access_mapping() {
        let server = MockServer::start().await;
        stub_lookups(&server).await;

        Mock::given(method("GET"))
            .and(path("/api/v3/providers/oauth2/"))
            .respond_with(list(json!([{
                "pk": 7,
                "name": "Hermes db121",
                "client_id": "hermes-db121-webapp",
                "client_type": "public",
                "grant_types": ["authorization_code", "refresh_token"],
                "property_mappings": ["map-openid", "map-profile", "map-email"],
                "redirect_uris": [{
                    "matching_mode": "strict",
                    "url": "https://hermes.dataknife.net/auth/callback",
                    "redirect_uri_type": "authorization"
                }]
            }])))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v3/core/applications/hermes-db121/"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "pk": "app-uuid",
                "name": "Hermes db121",
                "slug": "hermes-db121",
                "provider": 7,
                "policy_engine_mode": "any"
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v3/policies/bindings/"))
            .respond_with(list(json!([{ "user": 3, "enabled": true }])))
            .mount(&server)
            .await;

        Mock::given(method("PATCH"))
            .and(path("/api/v3/providers/oauth2/7/"))
            .and(body_partial_json(json!({
                "property_mappings": ["map-openid", "map-profile", "map-email", "map-offline"]
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "pk": 7,
                "client_id": "hermes-db121-webapp",
                "client_type": "public",
                "grant_types": ["authorization_code", "refresh_token"]
            })))
            .expect(1)
            .mount(&server)
            .await;

        let client = Client::new(server.uri(), "token").unwrap();
        let ensured = client.ensure(&desired()).await.unwrap();
        assert!(!ensured.created_provider);
        assert!(ensured.patched_provider);
    }

    #[tokio::test]
    async fn missing_user_is_an_error() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v3/flows/instances/"))
            .respond_with(|req: &wiremock::Request| {
                let slug = req
                    .url
                    .query_pairs()
                    .find(|(k, _)| k == "slug")
                    .map(|(_, v)| v.to_string())
                    .unwrap_or_default();
                list(json!([{ "pk": format!("{slug}-pk"), "slug": slug }]))
            })
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v3/propertymappings/provider/scope/"))
            .respond_with(list(json!([
                { "pk": "map-openid", "managed": "goauthentik.io/providers/oauth2/scope-openid" },
                { "pk": "map-profile", "managed": "goauthentik.io/providers/oauth2/scope-profile" },
                { "pk": "map-email", "managed": "goauthentik.io/providers/oauth2/scope-email" },
                { "pk": "map-offline", "managed": "goauthentik.io/providers/oauth2/scope-offline_access" }
            ])))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v3/crypto/certificatekeypairs/"))
            .respond_with(list(
                json!([{ "pk": "cert-pk", "managed": "goauthentik.io/crypto/default" }]),
            ))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v3/providers/oauth2/"))
            .respond_with(list(json!([{
                "pk": 7,
                "name": "Hermes db121",
                "client_id": "hermes-db121-webapp",
                "client_type": "public",
                "grant_types": ["authorization_code", "refresh_token"],
                "property_mappings": ["map-openid", "map-profile", "map-email", "map-offline"],
                "redirect_uris": [{
                    "matching_mode": "strict",
                    "url": "https://hermes.dataknife.net/auth/callback",
                    "redirect_uri_type": "authorization"
                }]
            }])))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v3/core/applications/hermes-db121/"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "pk": "app-uuid",
                "name": "Hermes db121",
                "slug": "hermes-db121",
                "provider": 7,
                "policy_engine_mode": "any"
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v3/policies/bindings/"))
            .respond_with(list(json!([])))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v3/core/users/"))
            .respond_with(list(json!([])))
            .mount(&server)
            .await;

        let client = Client::new(server.uri(), "token").unwrap();
        let err = client.ensure(&desired()).await.unwrap_err();
        assert!(matches!(err, Error::MissingUser(u) if u == "lee"));
    }

    #[test]
    fn space_oidc_slug_is_hash_only() {
        assert!(is_space_oidc_slug("hermes-fdc5f"));
        assert!(is_space_oidc_slug("hermes-db121"));
        assert!(is_space_oidc_slug("hermes-0123456789abcdef"));
        assert!(!is_space_oidc_slug("hermes"));
        assert!(!is_space_oidc_slug("hermes-webapp"));
        assert!(!is_space_oidc_slug("hermes-gateway"));
        assert!(!is_space_oidc_slug("gateway"));
        assert!(!is_space_oidc_slug("hermes-FDC5F"));
    }

    const SPACE: AgentRef<'static> = AgentRef {
        cluster: "nprd-apps",
        namespace: "hermes",
        name: "fdc5f",
    };

    #[tokio::test]
    async fn drop_deletes_application_then_provider() {
        let server = MockServer::start().await;
        let slug = oidc_backend_slug(SPACE);
        assert_eq!(slug, "hermes-fdc5f");
        Mock::given(method("GET"))
            .and(path("/api/v3/core/applications/hermes-fdc5f/"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "pk": "app-uuid",
                "name": "fdc5f",
                "slug": "hermes-fdc5f",
                "provider": 9,
                "policy_engine_mode": "any"
            })))
            .mount(&server)
            .await;
        Mock::given(method("DELETE"))
            .and(path("/api/v3/core/applications/hermes-fdc5f/"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("DELETE"))
            .and(path("/api/v3/providers/oauth2/9/"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
        let sixteen = format!(
            "/api/v3/core/applications/{}/",
            oidc_backend_slug_legacy(SPACE)
        );
        Mock::given(method("GET"))
            .and(path(sixteen.as_str()))
            .respond_with(
                ResponseTemplate::new(404).set_body_json(json!({ "detail": "not found" })),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v3/providers/oauth2/"))
            .respond_with(list(json!([])))
            .mount(&server)
            .await;

        let client = Client::new(server.uri(), "token").unwrap();
        client.drop_space_oidc(SPACE).await.unwrap();
    }

    #[tokio::test]
    async fn drop_deletes_legacy_slug_application() {
        let server = MockServer::start().await;
        let sixteen = oidc_backend_slug_legacy(SPACE);
        let sixteen_path = format!("/api/v3/core/applications/{sixteen}/");
        Mock::given(method("GET"))
            .and(path("/api/v3/core/applications/hermes-fdc5f/"))
            .respond_with(
                ResponseTemplate::new(404).set_body_json(json!({ "detail": "not found" })),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(sixteen_path.as_str()))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "pk": "legacy-uuid",
                "name": "fdc5f",
                "slug": sixteen,
                "provider": 11,
                "policy_engine_mode": "any"
            })))
            .mount(&server)
            .await;
        Mock::given(method("DELETE"))
            .and(path(sixteen_path.as_str()))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("DELETE"))
            .and(path("/api/v3/providers/oauth2/11/"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v3/providers/oauth2/"))
            .respond_with(list(json!([])))
            .mount(&server)
            .await;

        let client = Client::new(server.uri(), "token").unwrap();
        client.drop_space_oidc(SPACE).await.unwrap();
    }

    #[tokio::test]
    async fn drop_missing_application_is_ok() {
        let server = MockServer::start().await;
        let sixteen = format!(
            "/api/v3/core/applications/{}/",
            oidc_backend_slug_legacy(SPACE)
        );
        Mock::given(method("GET"))
            .and(path("/api/v3/core/applications/hermes-fdc5f/"))
            .respond_with(
                ResponseTemplate::new(404).set_body_json(json!({ "detail": "not found" })),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(sixteen.as_str()))
            .respond_with(
                ResponseTemplate::new(404).set_body_json(json!({ "detail": "not found" })),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v3/providers/oauth2/"))
            .respond_with(list(json!([])))
            .mount(&server)
            .await;
        Mock::given(method("DELETE"))
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(&server)
            .await;

        let client = Client::new(server.uri(), "token").unwrap();
        client.drop_space_oidc(SPACE).await.unwrap();
    }

    #[test]
    fn director_desired_is_group_gated() {
        let d = director_desired("dataknife").unwrap();
        assert_eq!(d.application_name, "Bolster");
        assert_eq!(d.application_slug, DIRECTOR_APP_SLUG);
        assert_eq!(d.client_id, DIRECTOR_CLIENT_ID);
        assert_eq!(
            d.redirect_uri,
            "https://bolster.dataknife.net/auth/callback"
        );
        assert!(d.allowed_users.is_empty());
        assert_eq!(d.allowed_groups, vec!["dataknife".to_string()]);
        assert!(director_desired("").is_err());
        assert!(director_desired("  ").is_err());
    }

    #[tokio::test]
    async fn ensure_does_not_create_app_when_group_missing() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v3/core/groups/"))
            .respond_with(list(json!([])))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/v3/core/applications/"))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({})))
            .expect(0)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/v3/providers/oauth2/"))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({})))
            .expect(0)
            .mount(&server)
            .await;

        let client = Client::new(server.uri(), "token").unwrap();
        let err = client
            .ensure(&director_desired("dataknife").unwrap())
            .await
            .unwrap_err();
        assert!(matches!(err, Error::MissingGroup(g) if g == "dataknife"));
    }

    #[tokio::test]
    async fn user_in_group_matches_pk() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v3/core/users/"))
            .respond_with(list(json!([{ "pk": 3, "username": "lee" }])))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v3/core/users/3/"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "pk": 3,
                "username": "lee",
                "groups": ["grp-uuid"]
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v3/core/groups/"))
            .respond_with(list(json!([{ "pk": "grp-uuid", "name": "dataknife" }])))
            .mount(&server)
            .await;

        let client = Client::new(server.uri(), "token").unwrap();
        assert!(client.user_in_group("lee", "dataknife").await.unwrap());
        assert!(!client.user_in_group("dad", "dataknife").await.unwrap());
    }

    #[test]
    fn pk_key_normalizes_uuid_and_int() {
        assert_eq!(pk_key(&json!("abc")), "abc");
        assert_eq!(pk_key(&json!(7)), "7");
    }
}
