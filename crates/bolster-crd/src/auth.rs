//! Optional Webapp sign-in on an `Agent`.
//!
//! `session-token` (default): no Authentik objects. Slice 0 still uses a
//! Secret `HERMES_DASHBOARD_SESSION_TOKEN`.
//!
//! `oidc`: operator ensures one public PKCE Authentik application for this
//! instance (own client id, callback, allow-list). Not a shared IdP login
//! across gateways.

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// How the Webapp authenticates browsers / Desktop Sign in.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum AgentAuthMode {
    /// Secret token only. Operator does not touch Authentik.
    #[default]
    SessionToken,
    /// Public PKCE client on Authentik, unique to this Agent.
    Oidc,
}

/// Per-Agent auth. Omit or `session-token` to skip Authentik.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AgentAuthSpec {
    #[serde(default)]
    pub mode: AgentAuthMode,
    /// Public Webapp origin, e.g. `https://hermes.dataknife.net`. Required for `oidc`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_url: Option<String>,
    /// Authentik usernames allowed to sign in. Required (non-empty) for `oidc`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_users: Vec<String>,
    /// OAuth client_id. Default `{applicationSlug}-webapp`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    /// Authentik application slug. Default: `hermes-<hash>` of cluster/ns/name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub application_slug: Option<String>,
    /// Authentik application name. Default: `Hermes <hash>` (space, no dash).
    /// Desktop connection labels are not this field. Backend slug is not this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub application_name: Option<String>,
}

/// Cluster identity used to mint a stable backend slug.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AgentRef<'a> {
    pub cluster: &'a str,
    pub namespace: &'a str,
    pub name: &'a str,
}

/// Idempotent Authentik target derived from [`AgentAuthSpec`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OidcDesired {
    pub application_name: String,
    pub application_slug: String,
    pub client_id: String,
    pub redirect_uri: String,
    pub allowed_users: Vec<String>,
    /// Authentik group names. Director app is group-gated; extra-space stays user-bound.
    pub allowed_groups: Vec<String>,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum AuthSpecError {
    #[error("auth.publicUrl is required when mode is oidc")]
    MissingPublicUrl,
    #[error("auth.publicUrl must be an https origin without a path (got {0})")]
    InvalidPublicUrl(String),
    #[error("auth.allowedUsers must list at least one Authentik username when mode is oidc")]
    MissingUsers,
    #[error("auth.applicationSlug {0} is not a valid Authentik slug")]
    InvalidSlug(String),
    #[error(transparent)]
    HashCollision(#[from] SpaceHashError),
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum SpaceHashError {
    #[error("space hash {hash} already used by {existing}; pick a different Agent name")]
    Collision { hash: String, existing: String },
    #[error("could not allocate a free 5-hex space name")]
    Exhausted,
}

impl AgentAuthSpec {
    /// `None` when Authentik should not be touched.
    pub fn desired_oidc(
        &self,
        agent: AgentRef<'_>,
        taken: &std::collections::HashMap<String, String>,
    ) -> Result<Option<OidcDesired>, AuthSpecError> {
        match self.mode {
            AgentAuthMode::SessionToken => Ok(None),
            AgentAuthMode::Oidc => Ok(Some(self.oidc_desired(agent, taken)?)),
        }
    }

    fn oidc_desired(
        &self,
        agent: AgentRef<'_>,
        taken: &std::collections::HashMap<String, String>,
    ) -> Result<OidcDesired, AuthSpecError> {
        let public_url = self
            .public_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or(AuthSpecError::MissingPublicUrl)?;
        let origin = normalize_https_origin(public_url)
            .ok_or_else(|| AuthSpecError::InvalidPublicUrl(public_url.to_string()))?;

        let allowed_users: Vec<String> = self
            .allowed_users
            .iter()
            .map(|u| u.trim().to_string())
            .filter(|u| !u.is_empty())
            .collect();
        if allowed_users.is_empty() {
            return Err(AuthSpecError::MissingUsers);
        }

        claim_space_hash(agent, taken)?;
        let hashed = oidc_backend_slug(agent);
        let application_slug = self
            .application_slug
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(hashed.as_str())
            .to_string();
        if !is_authentik_slug(&application_slug) {
            return Err(AuthSpecError::InvalidSlug(application_slug));
        }

        let application_name = self
            .application_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| space_display_name(agent));

        let client_id = self
            .client_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| format!("{application_slug}-webapp"));

        Ok(OidcDesired {
            application_name,
            application_slug,
            client_id,
            redirect_uri: format!("{origin}/auth/callback"),
            allowed_users,
            allowed_groups: Vec::new(),
        })
    }
}

/// Truncation for the DNS label and Authentik slug suffix. Under 6 hex.
pub const SPACE_HASH_HEX_LEN: usize = 5;

/// Operator TLS name. Let's Encrypt DNS-01; not `*.dataknife.net`.
pub const SPACE_INGRESS_WILDCARD: &str = "*.hermes.dataknife.net";

/// True when the k8s object name *is* the public 5-hex id.
pub fn is_hash_name(name: &str) -> bool {
    name.len() == SPACE_HASH_HEX_LEN
        && name
            .as_bytes()
            .iter()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Public 5-hex id. Extra spaces use the STS name as the hash (allocated from
/// cluster/namespace/owner/time, not from `space-N`). Slice 0 `gateway` and
/// leftover numbered names still digest `cluster/namespace/name`.
pub fn space_hash(agent: AgentRef<'_>) -> String {
    if is_hash_name(agent.name) {
        return agent.name.to_string();
    }
    let digest = space_digest(agent);
    let mut hex = hex_lower(&digest[..3]);
    hex.truncate(SPACE_HASH_HEX_LEN);
    hex
}

/// Allocate a free 5-hex STS name. `mix` is caller entropy (unix nanos).
/// Seed is cluster/namespace/owner/mix/n — never the object name.
pub fn allocate_space_name(
    cluster: &str,
    namespace: &str,
    owner: &str,
    taken: &std::collections::HashSet<String>,
    mix: u128,
) -> Result<String, SpaceHashError> {
    use sha2::{Digest, Sha256};
    for n in 0..(1u32 << 20) {
        let mut hasher = Sha256::new();
        hasher.update(b"bolster-space-alloc");
        hasher.update(cluster.as_bytes());
        hasher.update([0]);
        hasher.update(namespace.as_bytes());
        hasher.update([0]);
        hasher.update(owner.as_bytes());
        hasher.update([0]);
        hasher.update(mix.to_le_bytes());
        hasher.update(n.to_le_bytes());
        let digest = hasher.finalize();
        let mut hex = hex_lower(&digest[..3]);
        hex.truncate(SPACE_HASH_HEX_LEN);
        if is_hash_name(&hex) && !taken.contains(&hex) {
            return Ok(hex);
        }
    }
    Err(SpaceHashError::Exhausted)
}

/// Human title for Director chrome and Authentik App / provider.
/// `Hermes <hash>` (space). Backend slug stays [`oidc_backend_slug`].
pub fn space_display_name(agent: AgentRef<'_>) -> String {
    format!("Hermes {}", space_hash(agent))
}

/// Backend Authentik / k8s slug: `hermes-<hash>`.
pub fn oidc_backend_slug(agent: AgentRef<'_>) -> String {
    format!("hermes-{}", space_hash(agent))
}

/// Pre-cutover slug `hermes-<16 hex>` from #21. Adopt if that app still exists.
pub fn oidc_backend_slug_legacy(agent: AgentRef<'_>) -> String {
    format!("hermes-{}", hex_lower(&space_digest(agent)[..8]))
}

/// Prefer the 5-hex slug unless only the 16-hex Authentik app exists.
pub fn adopt_oidc_slug(agent: AgentRef<'_>, existing_slugs: &[&str]) -> String {
    let five = oidc_backend_slug(agent);
    if existing_slugs.iter().any(|s| *s == five) {
        return five;
    }
    let sixteen = oidc_backend_slug_legacy(agent);
    if existing_slugs.iter().any(|s| *s == sixteen) {
        sixteen
    } else {
        five
    }
}

/// Ingress DNS label is the hash only: `<hash>.hermes.dataknife.net`.
pub fn space_ingress_host(agent: AgentRef<'_>) -> String {
    format!("{}.hermes.dataknife.net", space_hash(agent))
}

/// Machine URL is always the nested hash host.
pub fn space_public_url(agent: AgentRef<'_>) -> String {
    format!("https://{}", space_ingress_host(agent))
}

/// Occupancy map: hash → `cluster/namespace/name`.
///
/// 5 hex is short on purpose. Callers that allocate a new Agent must retry a
/// different `metadata.name` when this returns [`SpaceHashError::Collision`].
pub fn claim_space_hash(
    agent: AgentRef<'_>,
    taken: &std::collections::HashMap<String, String>,
) -> Result<String, SpaceHashError> {
    let hash = space_hash(agent);
    let key = format!("{}/{}/{}", agent.cluster, agent.namespace, agent.name);
    match taken.get(&hash) {
        None => Ok(hash),
        Some(existing) if existing == &key => Ok(hash),
        Some(existing) => Err(SpaceHashError::Collision {
            hash,
            existing: existing.clone(),
        }),
    }
}

/// Build occupancy for a fleet. Errors if two Agents share a 5-hex hash.
pub fn occupancy_from_agents<'a>(
    agents: impl IntoIterator<Item = AgentRef<'a>>,
) -> Result<std::collections::HashMap<String, String>, SpaceHashError> {
    let mut taken = std::collections::HashMap::new();
    for agent in agents {
        let hash = claim_space_hash(agent, &taken)?;
        taken.insert(
            hash,
            format!("{}/{}/{}", agent.cluster, agent.namespace, agent.name),
        );
    }
    Ok(taken)
}

/// Occupancy from Authentik slugs. `self_slugs` are this Agent (5-hex and/or 16-hex).
pub fn occupancy_from_slugs(
    slugs: impl IntoIterator<Item = impl AsRef<str>>,
    self_slugs: &[&str],
) -> std::collections::HashMap<String, String> {
    let mut taken = std::collections::HashMap::new();
    for slug in slugs {
        let slug = slug.as_ref();
        if self_slugs.contains(&slug) {
            continue;
        }
        let Some(rest) = slug.strip_prefix("hermes-") else {
            continue;
        };
        if rest.is_empty() || !rest.chars().all(|c| c.is_ascii_hexdigit()) {
            continue;
        }
        let hash: String = rest.chars().take(SPACE_HASH_HEX_LEN).collect();
        taken.insert(hash, format!("authentik:{slug}"));
    }
    taken
}

fn space_digest(agent: AgentRef<'_>) -> sha2::digest::Output<sha2::Sha256> {
    use sha2::{Digest, Sha256};
    let key = format!("{}/{}/{}", agent.cluster, agent.namespace, agent.name);
    Sha256::digest(key.as_bytes())
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0xf) as usize] as char);
    }
    s
}

/// Authentik application slugs: lowercase alphanumeric + hyphen, start with a letter.
fn is_authentik_slug(s: &str) -> bool {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c.is_ascii_lowercase() => {}
        _ => return false,
    }
    s.len() <= 64
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn normalize_https_origin(raw: &str) -> Option<String> {
    let url = url::Url::parse(raw).ok()?;
    if url.scheme() != "https" {
        return None;
    }
    if url.username() != "" || url.password().is_some() {
        return None;
    }
    match url.path() {
        "" | "/" => {}
        _ => return None,
    }
    if url.query().is_some() || url.fragment().is_some() {
        return None;
    }
    let host = url.host_str()?;
    Some(match url.port() {
        Some(port) => format!("https://{host}:{port}"),
        None => format!("https://{host}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const GATEWAY: AgentRef<'static> = AgentRef {
        cluster: "nprd-apps",
        namespace: "hermes",
        name: "gateway",
    };

    #[test]
    fn session_token_skips_authentik() {
        let spec = AgentAuthSpec::default();
        assert_eq!(spec.mode, AgentAuthMode::SessionToken);
        assert_eq!(
            spec.desired_oidc(GATEWAY, &Default::default()).unwrap(),
            None
        );
    }

    #[test]
    fn oidc_defaults_to_hermes_hash_not_agent_name() {
        let spec = AgentAuthSpec {
            mode: AgentAuthMode::Oidc,
            public_url: Some("https://hermes.dataknife.net/".into()),
            allowed_users: vec!["lee".into()],
            ..AgentAuthSpec::default()
        };
        let d = spec
            .desired_oidc(GATEWAY, &Default::default())
            .unwrap()
            .unwrap();
        assert_eq!(d.application_slug, "hermes-db121");
        assert_eq!(d.application_name, "Hermes db121");
        assert_eq!(d.client_id, "hermes-db121-webapp");
        assert_eq!(d.redirect_uri, "https://hermes.dataknife.net/auth/callback");
        assert_ne!(d.application_slug, "gateway");
    }

    #[test]
    fn space_identity_is_five_hex_hash_host() {
        assert_eq!(space_hash(GATEWAY), "db121");
        assert_eq!(space_display_name(GATEWAY), "Hermes db121");
        assert_eq!(oidc_backend_slug(GATEWAY), "hermes-db121");
        assert_eq!(oidc_backend_slug_legacy(GATEWAY), "hermes-db121353fc0292ba");
        assert_eq!(adopt_oidc_slug(GATEWAY, &[]), "hermes-db121");
        assert_eq!(
            adopt_oidc_slug(GATEWAY, &["hermes-db121353fc0292ba"]),
            "hermes-db121353fc0292ba"
        );
        assert_eq!(
            adopt_oidc_slug(GATEWAY, &["hermes-db121", "hermes-db121353fc0292ba"]),
            "hermes-db121"
        );
        let foreign = occupancy_from_slugs(["hermes-66e4f", "hermes-db121353fc0292ba"], &[]);
        assert_eq!(foreign.get("66e4f").unwrap(), "authentik:hermes-66e4f");
        assert_eq!(
            foreign.get("db121").unwrap(),
            "authentik:hermes-db121353fc0292ba"
        );
        assert!(
            occupancy_from_slugs(["hermes-db121353fc0292ba"], &["hermes-db121353fc0292ba"])
                .is_empty()
        );
        assert_eq!(space_ingress_host(GATEWAY), "db121.hermes.dataknife.net");
        assert_eq!(
            space_public_url(GATEWAY),
            "https://db121.hermes.dataknife.net"
        );
        assert_eq!(SPACE_INGRESS_WILDCARD, "*.hermes.dataknife.net");
        let warm = AgentRef {
            cluster: "nprd-apps",
            namespace: "hermes",
            name: "warm-2",
        };
        assert_eq!(space_hash(warm), "66e4f");
        assert_eq!(space_ingress_host(warm), "66e4f.hermes.dataknife.net");
        let mut taken = std::collections::HashMap::new();
        taken.insert("db121".into(), "nprd-apps/hermes/gateway".into());
        assert_eq!(claim_space_hash(GATEWAY, &taken).unwrap(), "db121");
        taken.insert("db121".into(), "nprd-apps/hermes/other".into());
        assert!(matches!(
            claim_space_hash(GATEWAY, &taken),
            Err(SpaceHashError::Collision { ref hash, .. }) if hash == "db121"
        ));
        let own = occupancy_from_agents([GATEWAY]).unwrap();
        assert_eq!(own.get("db121").unwrap(), "nprd-apps/hermes/gateway");
        let extra = AgentRef {
            cluster: "nprd-apps",
            namespace: "hermes",
            name: "a1b2c",
        };
        assert!(is_hash_name("a1b2c"));
        assert!(!is_hash_name("gateway"));
        assert!(!is_hash_name("space-1"));
        assert_eq!(space_hash(extra), "a1b2c");
        assert_eq!(space_display_name(extra), "Hermes a1b2c");
        assert_eq!(oidc_backend_slug(extra), "hermes-a1b2c");
        assert_eq!(space_ingress_host(extra), "a1b2c.hermes.dataknife.net");
        let empty = std::collections::HashSet::new();
        let a = allocate_space_name("nprd-apps", "hermes", "lee", &empty, 1).unwrap();
        assert!(is_hash_name(&a));
        let mut reserved = std::collections::HashSet::new();
        reserved.insert(a.clone());
        let b = allocate_space_name("nprd-apps", "hermes", "lee", &reserved, 1).unwrap();
        assert_ne!(a, b);
        assert!(is_hash_name(&b));
        let leftover = AgentRef {
            cluster: "nprd-apps",
            namespace: "hermes",
            name: "space-1",
        };
        let leftover_hash = space_hash(leftover);
        let mut live = std::collections::HashSet::new();
        live.insert("gateway".into());
        live.insert("db121".into());
        live.insert("space-1".into());
        live.insert(leftover_hash.clone());
        let c = allocate_space_name("nprd-apps", "hermes", "lee", &live, 1).unwrap();
        assert!(is_hash_name(&c));
        assert_ne!(c, leftover_hash);
        assert_ne!(c, "db121");
        assert_ne!(c, "space-1");
        let spec = AgentAuthSpec {
            mode: AgentAuthMode::Oidc,
            public_url: Some("https://hermes.dataknife.net".into()),
            allowed_users: vec!["lee".into()],
            ..AgentAuthSpec::default()
        };
        assert!(matches!(
            spec.desired_oidc(GATEWAY, &taken).unwrap_err(),
            AuthSpecError::HashCollision(_)
        ));
    }

    #[test]
    fn oidc_backend_slug_is_stable_and_unique() {
        assert_eq!(oidc_backend_slug(GATEWAY), "hermes-db121");
        let other = AgentRef {
            cluster: "nprd-apps",
            namespace: "hermes",
            name: "other",
        };
        assert_ne!(oidc_backend_slug(GATEWAY), oidc_backend_slug(other));
    }

    #[test]
    fn oidc_explicit_slug_override_still_allowed() {
        let spec = AgentAuthSpec {
            mode: AgentAuthMode::Oidc,
            public_url: Some("https://hermes.dataknife.net".into()),
            allowed_users: vec![" lee ".into()],
            client_id: Some("hermes-webapp".into()),
            application_slug: Some("hermes".into()),
            ..AgentAuthSpec::default()
        };
        let d = spec
            .desired_oidc(GATEWAY, &Default::default())
            .unwrap()
            .unwrap();
        assert_eq!(d.application_slug, "hermes");
        assert_eq!(d.application_name, "Hermes db121");
        assert_eq!(d.client_id, "hermes-webapp");
        assert_eq!(d.allowed_users, vec!["lee"]);
        assert!(d.allowed_groups.is_empty());
    }

    #[test]
    fn oidc_requires_https_origin_and_users() {
        let mut spec = AgentAuthSpec {
            mode: AgentAuthMode::Oidc,
            public_url: None,
            allowed_users: vec!["lee".into()],
            ..AgentAuthSpec::default()
        };
        assert_eq!(
            spec.desired_oidc(GATEWAY, &Default::default()).unwrap_err(),
            AuthSpecError::MissingPublicUrl
        );
        spec.public_url = Some("http://hermes.dataknife.net".into());
        assert!(matches!(
            spec.desired_oidc(GATEWAY, &Default::default()).unwrap_err(),
            AuthSpecError::InvalidPublicUrl(_)
        ));
        spec.public_url = Some("https://hermes.dataknife.net/auth".into());
        assert!(matches!(
            spec.desired_oidc(GATEWAY, &Default::default()).unwrap_err(),
            AuthSpecError::InvalidPublicUrl(_)
        ));
        spec.public_url = Some("https://hermes.dataknife.net".into());
        spec.allowed_users.clear();
        assert_eq!(
            spec.desired_oidc(GATEWAY, &Default::default()).unwrap_err(),
            AuthSpecError::MissingUsers
        );
    }

    #[test]
    fn yaml_camel_case_roundtrip() {
        let spec: AgentAuthSpec = serde_json::from_str(
            r#"{
                "mode": "oidc",
                "publicUrl": "https://hermes.dataknife.net",
                "allowedUsers": ["lee"]
            }"#,
        )
        .unwrap();
        assert_eq!(spec.mode, AgentAuthMode::Oidc);
        assert!(spec.application_name.is_none());
        assert!(spec.application_slug.is_none());
    }
}
