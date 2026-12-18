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
    /// Authentik application slug. Default: Agent name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub application_slug: Option<String>,
    /// Authentik application display name. Default: Agent name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub application_name: Option<String>,
}

/// Idempotent Authentik target derived from [`AgentAuthSpec`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OidcDesired {
    pub application_name: String,
    pub application_slug: String,
    pub client_id: String,
    pub redirect_uri: String,
    pub allowed_users: Vec<String>,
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
}

impl AgentAuthSpec {
    /// `None` when Authentik should not be touched.
    pub fn desired_oidc(&self, agent_name: &str) -> Result<Option<OidcDesired>, AuthSpecError> {
        match self.mode {
            AgentAuthMode::SessionToken => Ok(None),
            AgentAuthMode::Oidc => Ok(Some(self.oidc_desired(agent_name)?)),
        }
    }

    fn oidc_desired(&self, agent_name: &str) -> Result<OidcDesired, AuthSpecError> {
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

        let application_slug = self
            .application_slug
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(agent_name)
            .to_string();
        if !is_authentik_slug(&application_slug) {
            return Err(AuthSpecError::InvalidSlug(application_slug));
        }

        let application_name = self
            .application_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(agent_name)
            .to_string();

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
        })
    }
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

    #[test]
    fn session_token_skips_authentik() {
        let spec = AgentAuthSpec::default();
        assert_eq!(spec.mode, AgentAuthMode::SessionToken);
        assert_eq!(spec.desired_oidc("friday").unwrap(), None);
    }

    #[test]
    fn oidc_defaults_from_agent_name() {
        let spec = AgentAuthSpec {
            mode: AgentAuthMode::Oidc,
            public_url: Some("https://hermes.dataknife.net/".into()),
            allowed_users: vec!["lee".into()],
            ..AgentAuthSpec::default()
        };
        let d = spec.desired_oidc("friday").unwrap().unwrap();
        assert_eq!(d.application_slug, "friday");
        assert_eq!(d.application_name, "friday");
        assert_eq!(d.client_id, "friday-webapp");
        assert_eq!(d.redirect_uri, "https://hermes.dataknife.net/auth/callback");
        assert_eq!(d.allowed_users, vec!["lee"]);
    }

    #[test]
    fn oidc_friday_overrides_match_live_client() {
        let spec = AgentAuthSpec {
            mode: AgentAuthMode::Oidc,
            public_url: Some("https://hermes.dataknife.net".into()),
            allowed_users: vec![" lee ".into()],
            client_id: Some("hermes-webapp".into()),
            application_slug: Some("hermes".into()),
            application_name: Some("Friday".into()),
        };
        let d = spec.desired_oidc("gateway").unwrap().unwrap();
        assert_eq!(d.application_slug, "hermes");
        assert_eq!(d.application_name, "Friday");
        assert_eq!(d.client_id, "hermes-webapp");
        assert_eq!(d.allowed_users, vec!["lee"]);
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
            spec.desired_oidc("friday").unwrap_err(),
            AuthSpecError::MissingPublicUrl
        );
        spec.public_url = Some("http://hermes.dataknife.net".into());
        assert!(matches!(
            spec.desired_oidc("friday").unwrap_err(),
            AuthSpecError::InvalidPublicUrl(_)
        ));
        spec.public_url = Some("https://hermes.dataknife.net/auth".into());
        assert!(matches!(
            spec.desired_oidc("friday").unwrap_err(),
            AuthSpecError::InvalidPublicUrl(_)
        ));
        spec.public_url = Some("https://hermes.dataknife.net".into());
        spec.allowed_users.clear();
        assert_eq!(
            spec.desired_oidc("friday").unwrap_err(),
            AuthSpecError::MissingUsers
        );
    }

    #[test]
    fn yaml_camel_case_roundtrip() {
        let spec: AgentAuthSpec = serde_json::from_str(
            r#"{
                "mode": "oidc",
                "publicUrl": "https://hermes.dataknife.net",
                "allowedUsers": ["lee"],
                "clientId": "hermes-webapp",
                "applicationSlug": "hermes",
                "applicationName": "Friday"
            }"#,
        )
        .unwrap();
        assert_eq!(spec.mode, AgentAuthMode::Oidc);
        assert_eq!(spec.client_id.as_deref(), Some("hermes-webapp"));
    }
}
