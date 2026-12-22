//! Director Authentik PKCE + session gate. Never logs tokens, codes, or verifiers.

use super::*;
use crate::authentik::{director_desired, DIRECTOR_CLIENT_ID};
use crate::session::{
    clear_cookie, code_challenge_s256, cookie_header, cookie_value, mint_pkce, mint_session,
    new_pkce_pair, now_secs, parse_pkce, parse_session, Session, PKCE_COOKIE, SESSION_COOKIE,
};
use axum::extract::{Query, Request};
use axum::http::header::{COOKIE, LOCATION, SET_COOKIE};
use axum::http::{HeaderMap, HeaderValue};
use axum::middleware::Next;

const PKCE_MAX_AGE: u64 = 600;
const SESSION_MAX_AGE: u64 = 86400;

#[derive(Deserialize)]
pub(super) struct CallbackQuery {
    #[serde(default)]
    code: String,
    #[serde(default)]
    state: String,
    #[serde(default)]
    error: String,
}

pub(super) fn session_from_headers(app: &App, headers: &HeaderMap) -> Option<Session> {
    let raw = headers.get(COOKIE)?.to_str().ok()?;
    let val = cookie_value(Some(raw), SESSION_COOKIE)?;
    parse_session(&app.session_secret, val, now_secs(), &app.admins)
}

pub(super) async fn require_session(
    State(app): State<Arc<App>>,
    mut req: Request,
    next: Next,
) -> Response {
    match session_from_headers(&app, req.headers()) {
        Some(sess) => {
            req.extensions_mut().insert(sess);
            next.run(req).await
        }
        None => fail(StatusCode::UNAUTHORIZED, "sign in"),
    }
}

pub(super) async fn api_me(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    match session_from_headers(&app, &headers) {
        Some(sess) => Json(json!({ "user": sess.user, "admin": sess.admin })).into_response(),
        None => fail(StatusCode::UNAUTHORIZED, "sign in"),
    }
}

pub(super) async fn auth_login(State(app): State<Arc<App>>) -> Response {
    let issuer = match authentik_url() {
        Ok(u) => u.trim_end_matches('/').to_string(),
        Err(_) => return redirect_sso_err(),
    };
    if director_desired(&app.director_group).is_err() {
        return redirect_sso_err();
    }
    let (state, verifier) = new_pkce_pair();
    let challenge = code_challenge_s256(&verifier);
    let pkce = mint_pkce(&app.session_secret, &state, &verifier, now_secs());
    let redirect_uri = format!("https://{DIRECTOR_PUBLIC_HOST}/auth/callback");
    let mut auth = format!("{issuer}/application/o/authorize/?");
    auth.push_str(&form(&[
        ("response_type", "code"),
        ("client_id", DIRECTOR_CLIENT_ID),
        ("redirect_uri", &redirect_uri),
        ("scope", "openid profile"),
        ("prompt", "login"),
        ("state", &state),
        ("code_challenge", &challenge),
        ("code_challenge_method", "S256"),
    ]));
    (
        StatusCode::FOUND,
        [
            (SET_COOKIE, cookie_header(PKCE_COOKIE, &pkce, PKCE_MAX_AGE)),
            (LOCATION, auth),
        ],
    )
        .into_response()
}

pub(super) async fn auth_callback(
    State(app): State<Arc<App>>,
    Query(q): Query<CallbackQuery>,
    headers: HeaderMap,
) -> Response {
    if !q.error.is_empty() || q.code.is_empty() || q.state.is_empty() {
        return redirect_sso_err();
    }
    let raw = headers
        .get(COOKIE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let Some(pkce) = cookie_value(Some(raw), PKCE_COOKIE) else {
        return redirect_sso_err();
    };
    let Some((state, verifier)) = parse_pkce(&app.session_secret, pkce, now_secs()) else {
        return redirect_sso_err();
    };
    if state != q.state {
        return redirect_sso_err();
    }
    let user = match exchange_code(&q.code, &verifier).await {
        Ok(u) => u,
        Err(err) => {
            tracing::warn!(error = %err, "director SSO callback failed");
            return redirect_sso_err();
        }
    };
    let group = app.director_group.trim();
    if group.is_empty() {
        return redirect_sso_err();
    }
    match crate::authentik::Client::from_env() {
        Ok(client) => match client.user_in_group(&user, group).await {
            Ok(true) => {}
            Ok(false) => {
                tracing::warn!("director SSO denied: user not in group");
                return redirect_sso_err();
            }
            Err(err) => {
                tracing::warn!(error = %err, "director SSO group check failed");
                return redirect_sso_err();
            }
        },
        Err(err) => {
            tracing::warn!(error = %err, "director SSO group check failed");
            return redirect_sso_err();
        }
    }
    let Some(cookie) = mint_session(&app.session_secret, &user, now_secs()) else {
        return redirect_sso_err();
    };
    found_with_cookies(
        "/",
        &[
            cookie_header(SESSION_COOKIE, &cookie, SESSION_MAX_AGE),
            clear_cookie(PKCE_COOKIE),
        ],
    )
}

pub(super) async fn auth_logout() -> Response {
    found_with_cookies(
        "/",
        &[clear_cookie(SESSION_COOKIE), clear_cookie(PKCE_COOKIE)],
    )
}

pub(super) fn visible_spaces(sess: &Session, spaces: Vec<SpaceView>) -> Vec<SpaceView> {
    if sess.admin {
        return spaces;
    }
    spaces
        .into_iter()
        .filter(|s| s.owner == sess.user && s.kind != "template")
        .collect()
}

pub(super) fn deny_admin(sess: &Session) -> Option<Response> {
    if sess.admin {
        None
    } else {
        Some(fail(StatusCode::FORBIDDEN, "admin only"))
    }
}

pub(super) async fn deny_space(app: &App, sess: &Session, name: &str) -> Option<Response> {
    if sess.admin {
        return None;
    }
    match load_spaces(app).await {
        Ok(spaces)
            if spaces
                .iter()
                .any(|s| s.name == name && s.owner == sess.user && s.kind != "template") =>
        {
            None
        }
        Ok(_) => Some(fail(StatusCode::FORBIDDEN, "forbidden")),
        Err(err) => Some(fail(StatusCode::INTERNAL_SERVER_ERROR, err)),
    }
}

fn redirect_sso_err() -> Response {
    found_with_cookies("/?error=sso", &[clear_cookie(PKCE_COOKIE)])
}

fn found_with_cookies(loc: &'static str, cookies: &[String]) -> Response {
    let mut res = (StatusCode::FOUND, [(LOCATION, loc)]).into_response();
    for c in cookies {
        if let Ok(v) = HeaderValue::from_str(c) {
            res.headers_mut().append(SET_COOKIE, v);
        }
    }
    res
}

fn form(pairs: &[(&str, &str)]) -> String {
    url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(pairs)
        .finish()
}

async fn exchange_code(code: &str, verifier: &str) -> anyhow::Result<String> {
    let issuer = authentik_url()?.trim_end_matches('/').to_string();
    let redirect_uri = format!("https://{DIRECTOR_PUBLIC_HOST}/auth/callback");
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()?;
    let token: Value = http
        .post(format!("{issuer}/application/o/token/"))
        .form(&[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", &redirect_uri),
            ("client_id", DIRECTOR_CLIENT_ID),
            ("code_verifier", verifier),
        ])
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let access = token
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow::anyhow!("token response missing access_token"))?;
    let info: Value = http
        .get(format!("{issuer}/application/o/userinfo/"))
        .bearer_auth(access)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let user = info
        .get("preferred_username")
        .or_else(|| info.get("nickname"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| crate::session::username_ok(s))
        .ok_or_else(|| anyhow::anyhow!("userinfo missing preferred_username"))?;
    Ok(user.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn director_redirect_is_public_host() {
        let d = director_desired("dataknife").unwrap();
        assert_eq!(d.application_slug, "bolster");
        assert_eq!(d.client_id, "bolster-webapp");
        assert_eq!(
            d.redirect_uri,
            "https://bolster.dataknife.net/auth/callback"
        );
        assert!(d.allowed_users.is_empty());
        assert_eq!(d.allowed_groups, vec!["dataknife".to_string()]);
        assert!(director_desired("").is_err());
        let src = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/director_sso.rs"));
        assert!(src.contains("user_in_group"));
        assert!(src.contains("clear_cookie(PKCE_COOKIE)"));
        assert!(src.contains("(\"prompt\", \"login\")"));
    }
}
