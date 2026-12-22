//! Director browser session: HMAC cookie + public PKCE against Authentik.
//!
//! Never logs tokens, codes, or verifiers.

use std::io::Read;
use std::time::{SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

pub const SESSION_COOKIE: &str = "bolster_session";
pub const PKCE_COOKIE: &str = "bolster_pkce";
const SESSION_TTL_SECS: u64 = 86400;
const PKCE_TTL_SECS: u64 = 600;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    pub user: String,
    pub admin: bool,
}

pub fn session_secret_from_env() -> Vec<u8> {
    if let Ok(raw) = std::env::var("BOLSTER_SESSION_SECRET") {
        let t = raw.trim();
        if !t.is_empty() {
            return sha256(t.as_bytes()).to_vec();
        }
    }
    if let Ok(token) = std::env::var("AUTHENTIK_TOKEN") {
        let t = token.trim();
        if !t.is_empty() {
            let mut d = Sha256::new();
            d.update(b"bolster-director-session");
            d.update(t.as_bytes());
            return d.finalize().to_vec();
        }
    }
    random_bytes(32)
}

pub fn parse_csv(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

pub fn is_admin(admins: &[String], user: &str) -> bool {
    admins.iter().any(|a| a == user)
}

pub fn mint_session(secret: &[u8], user: &str, now: u64) -> Option<String> {
    if !username_ok(user) {
        return None;
    }
    let exp = now.saturating_add(SESSION_TTL_SECS);
    let payload = format!("v1|{user}|{exp}");
    let mac = hex(&hmac_sha256(secret, payload.as_bytes()));
    Some(format!("{payload}.{mac}"))
}

pub fn parse_session(secret: &[u8], value: &str, now: u64, admins: &[String]) -> Option<Session> {
    let (payload, mac) = value.rsplit_once('.')?;
    let expect = hex(&hmac_sha256(secret, payload.as_bytes()));
    if !ct_eq(mac.as_bytes(), expect.as_bytes()) {
        return None;
    }
    let mut parts = payload.split('|');
    if parts.next()? != "v1" {
        return None;
    }
    let user = parts.next()?;
    let exp: u64 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || !username_ok(user) || now > exp {
        return None;
    }
    Some(Session {
        user: user.to_string(),
        admin: is_admin(admins, user),
    })
}

pub fn mint_pkce(secret: &[u8], state: &str, verifier: &str, now: u64) -> String {
    let exp = now.saturating_add(PKCE_TTL_SECS);
    let payload = format!("v1|{state}|{verifier}|{exp}");
    let mac = hex(&hmac_sha256(secret, payload.as_bytes()));
    format!("{payload}.{mac}")
}

pub fn parse_pkce(secret: &[u8], value: &str, now: u64) -> Option<(String, String)> {
    let (payload, mac) = value.rsplit_once('.')?;
    let expect = hex(&hmac_sha256(secret, payload.as_bytes()));
    if !ct_eq(mac.as_bytes(), expect.as_bytes()) {
        return None;
    }
    let mut parts = payload.split('|');
    if parts.next()? != "v1" {
        return None;
    }
    let state = parts.next()?.to_string();
    let verifier = parts.next()?.to_string();
    let exp: u64 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || now > exp || state.is_empty() || verifier.len() < 43 {
        return None;
    }
    Some((state, verifier))
}

pub fn new_pkce_pair() -> (String, String) {
    let state = b64url(&random_bytes(16));
    let verifier = b64url(&random_bytes(32));
    (state, verifier)
}

pub fn code_challenge_s256(verifier: &str) -> String {
    b64url(&sha256(verifier.as_bytes()))
}

pub fn cookie_header(name: &str, value: &str, max_age: u64) -> String {
    format!("{name}={value}; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age={max_age}")
}

pub fn clear_cookie(name: &str) -> String {
    format!("{name}=; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age=0")
}

pub fn cookie_value<'a>(header: Option<&'a str>, name: &str) -> Option<&'a str> {
    let header = header?;
    for part in header.split(';') {
        let part = part.trim();
        if let Some((k, v)) = part.split_once('=') {
            if k.trim() == name {
                return Some(v.trim());
            }
        }
    }
    None
}

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(1)
}

pub fn username_ok(user: &str) -> bool {
    let n = user.len();
    (1..=64).contains(&n)
        && user
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn random_bytes(n: usize) -> Vec<u8> {
    let mut buf = vec![0u8; n];
    let mut f = std::fs::File::open("/dev/urandom").expect("urandom");
    f.read_exact(&mut buf).expect("urandom read");
    buf
}

fn sha256(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        let d = sha256(key);
        k[..32].copy_from_slice(&d);
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut ipad = k;
    let mut opad = k;
    for b in &mut ipad {
        *b ^= 0x36;
    }
    for b in &mut opad {
        *b ^= 0x5c;
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(msg);
    let ih = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(ih);
    outer.finalize().into()
}

fn hex(bytes: &[u8]) -> String {
    const T: &[u8] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(T[(b >> 4) as usize] as char);
        out.push(T[(b & 0xf) as usize] as char);
    }
    out
}

fn b64url(data: &[u8]) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    let mut i = 0;
    while i < data.len() {
        let b0 = data[i];
        let b1 = if i + 1 < data.len() { data[i + 1] } else { 0 };
        let b2 = if i + 2 < data.len() { data[i + 2] } else { 0 };
        out.push(T[(b0 >> 2) as usize] as char);
        out.push(T[(((b0 & 3) << 4) | (b1 >> 4)) as usize] as char);
        if i + 1 < data.len() {
            out.push(T[(((b1 & 15) << 2) | (b2 >> 6)) as usize] as char);
        }
        if i + 2 < data.len() {
            out.push(T[(b2 & 63) as usize] as char);
        }
        i += 3;
    }
    out
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut d = 0u8;
    for (x, y) in a.iter().zip(b) {
        d |= x ^ y;
    }
    d == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_session() {
        let secret = b"test-secret";
        let now = 1_700_000_000;
        let raw = mint_session(secret, "lee", now).unwrap();
        let s = parse_session(secret, &raw, now, &["lee".into()]).unwrap();
        assert_eq!(s.user, "lee");
        assert!(s.admin);
        let guest = mint_session(secret, "dad", now).unwrap();
        let g = parse_session(secret, &guest, now, &["lee".into()]).unwrap();
        assert_eq!(g.user, "dad");
        assert!(!g.admin);
        assert!(parse_session(secret, &raw, now + SESSION_TTL_SECS + 1, &["lee".into()]).is_none());
        let mut bad = raw.clone();
        bad.push('x');
        assert!(parse_session(secret, &bad, now, &["lee".into()]).is_none());
    }

    #[test]
    fn rejects_bad_username() {
        assert!(mint_session(b"k", "", 1).is_none());
        assert!(mint_session(b"k", "lee/admin", 1).is_none());
        assert!(username_ok("lee"));
        assert!(username_ok("dad.1"));
        assert!(!username_ok("lee admin"));
    }

    #[test]
    fn pkce_round_trip_and_challenge() {
        let secret = b"k";
        let now = 10;
        let (state, verifier) = new_pkce_pair();
        assert!(verifier.len() >= 43);
        let raw = mint_pkce(secret, &state, &verifier, now);
        let got = parse_pkce(secret, &raw, now).unwrap();
        assert_eq!(got.0, state);
        assert_eq!(got.1, verifier);
        let ch = code_challenge_s256("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk");
        assert_eq!(ch, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    }

    #[test]
    fn cookie_parse_picks_named() {
        let h = "a=1; bolster_session=abc; b=2";
        assert_eq!(cookie_value(Some(h), SESSION_COOKIE), Some("abc"));
        assert!(cookie_value(Some(h), PKCE_COOKIE).is_none());
    }
}
