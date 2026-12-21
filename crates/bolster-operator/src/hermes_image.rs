//! Docker Hub Hermes tags. Stamp a concrete `vX.Y.Z` — never `:latest`.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::Context;
use serde::Deserialize;
use serde_json::{json, Value};

pub const HERMES_FALLBACK_TAG: &str = "v1.0.4";
pub const DEFAULT_HERMES_IMAGE: &str = "docker.io/nousresearch/hermes-agent";
const DEFAULT_TAGS_URL: &str =
    "https://hub.docker.com/v2/repositories/nousresearch/hermes-agent/tags";
const CACHE_TTL: Duration = Duration::from_secs(600);
/// Hub also ships calendar tags (`v2026.9.24`) that parse as semver with a
/// year-sized major. Ignore those so `latest` stays `v1.x`.
const RELEASE_MAJOR_MAX: u32 = 99;

static CACHE: Mutex<Option<(Instant, String, Vec<String>)>> = Mutex::new(None);

#[derive(Deserialize)]
struct HubPage {
    #[serde(default)]
    results: Vec<HubTag>,
}

#[derive(Deserialize)]
struct HubTag {
    #[serde(default)]
    name: String,
}

pub fn default_hermes_channel() -> String {
    "latest".into()
}

pub fn parse_release_tag(s: &str) -> Option<(u32, u32, u32)> {
    let rest = s.strip_prefix('v')?;
    let mut parts = rest.split('.');
    let major: u32 = parts.next()?.parse().ok()?;
    let minor: u32 = parts.next()?.parse().ok()?;
    let patch: u32 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || major > RELEASE_MAJOR_MAX {
        return None;
    }
    Some((major, minor, patch))
}

fn hub_list_urls(url: &str) -> Vec<String> {
    if !url.contains("://hub.docker.com/") {
        return vec![url.to_string()];
    }
    let base = url.split('?').next().unwrap_or(url);
    vec![
        format!("{base}?page_size=100&name=v1."),
        format!("{base}?page_size=100&name=v0."),
    ]
}

pub fn is_release_tag(s: &str) -> bool {
    parse_release_tag(s).is_some()
}

pub fn hermes_channel_ok(s: &str) -> bool {
    s == "latest" || is_release_tag(s)
}

pub fn pick_latest_tag(tags: &[String]) -> Option<String> {
    tags.iter()
        .filter_map(|t| parse_release_tag(t).map(|v| (v, t.clone())))
        .max_by_key(|(v, _)| *v)
        .map(|(_, t)| t)
}

#[derive(Clone, Debug)]
pub struct HermesCatalog {
    pub latest: String,
    pub tags: Vec<String>,
    pub from_hub: bool,
}

impl HermesCatalog {
    pub fn fallback(tag: &str) -> Self {
        let tag = if is_release_tag(tag) {
            tag.to_string()
        } else {
            HERMES_FALLBACK_TAG.into()
        };
        Self {
            latest: tag.clone(),
            tags: vec![tag],
            from_hub: false,
        }
    }
}

pub fn resolve_hermes_tag(channel: &str, catalog: &HermesCatalog) -> anyhow::Result<String> {
    if channel.is_empty() || channel == "latest" {
        anyhow::ensure!(catalog.from_hub, "Hermes Hub tags unavailable");
        anyhow::ensure!(is_release_tag(&catalog.latest), "invalid Hermes tag");
        return Ok(catalog.latest.clone());
    }
    anyhow::ensure!(is_release_tag(channel), "invalid Hermes tag");
    Ok(channel.to_string())
}

pub fn hermes_image_ref(current: &str, tag: &str) -> String {
    match current.rsplit_once(':') {
        Some((repo, t)) if !t.is_empty() && !t.contains('/') && !repo.is_empty() => {
            format!("{repo}:{tag}")
        }
        _ if current.contains('/') => format!("{current}:{tag}"),
        _ => format!("{DEFAULT_HERMES_IMAGE}:{tag}"),
    }
}

pub fn stamp_hermes_image(v: &mut Value, cname: &str, image: &str) {
    let Some(arr) = v["spec"]["template"]["spec"]["containers"].as_array_mut() else {
        return;
    };
    let Some(idx) = arr.iter().position(|c| c["name"].as_str() == Some(cname)) else {
        return;
    };
    if let Some(c) = arr.get_mut(idx) {
        c["image"] = json!(image);
    }
}

pub fn tags_url() -> String {
    std::env::var("BOLSTER_HERMES_TAGS_URL").unwrap_or_else(|_| DEFAULT_TAGS_URL.into())
}

pub fn cached_catalog() -> Option<(String, Vec<String>)> {
    let guard = CACHE.lock().ok()?;
    let (at, latest, tags) = guard.as_ref()?;
    if at.elapsed() > CACHE_TTL {
        return None;
    }
    Some((latest.clone(), tags.clone()))
}

pub fn store_catalog(latest: String, tags: Vec<String>) {
    if let Ok(mut guard) = CACHE.lock() {
        *guard = Some((Instant::now(), latest, tags));
    }
}

#[cfg(test)]
pub fn clear_hermes_cache() {
    if let Ok(mut guard) = CACHE.lock() {
        *guard = None;
    }
}

async fn fetch_hub_page(http: &reqwest::Client, url: &str) -> anyhow::Result<HubPage> {
    http.get(url)
        .send()
        .await
        .context("hub tags")?
        .error_for_status()
        .context("hub tags status")?
        .json()
        .await
        .context("hub tags json")
}

pub async fn fetch_hermes_tags(url: &str) -> anyhow::Result<(String, Vec<String>)> {
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(4))
        .user_agent("bolster-operator/hermes-tags")
        .build()?;
    let mut names = Vec::new();
    for u in hub_list_urls(url) {
        let page = fetch_hub_page(&http, &u).await?;
        names.extend(page.results.into_iter().map(|t| t.name));
    }
    let mut tags: Vec<String> = names.into_iter().filter(|n| is_release_tag(n)).collect();
    tags.sort_by_key(|a| std::cmp::Reverse(parse_release_tag(a)));
    tags.dedup();
    let latest = pick_latest_tag(&tags).ok_or_else(|| anyhow::anyhow!("no Hermes release tags"))?;
    Ok((latest, tags))
}

pub async fn load_hermes_catalog(fallback: &str) -> HermesCatalog {
    if let Some((latest, tags)) = cached_catalog() {
        return HermesCatalog {
            latest,
            tags,
            from_hub: true,
        };
    }
    match fetch_hermes_tags(&tags_url()).await {
        Ok((latest, tags)) => {
            store_catalog(latest.clone(), tags.clone());
            HermesCatalog {
                latest,
                tags,
                from_hub: true,
            }
        }
        Err(err) => {
            tracing::warn!(error = %err, "Hermes Hub tags unavailable");
            HermesCatalog::fallback(fallback)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn release_tags_only() {
        assert_eq!(parse_release_tag("v1.0.8"), Some((1, 0, 8)));
        assert!(parse_release_tag("latest").is_none());
        assert!(parse_release_tag("main").is_none());
        assert!(parse_release_tag("v1.0.8-desktop").is_none());
        assert!(parse_release_tag("canary.20261221T065238Z-v1.0.8").is_none());
        assert!(parse_release_tag("v2026.9.24").is_none());
        assert!(hermes_channel_ok("latest"));
        assert!(hermes_channel_ok("v1.0.8"));
        assert!(!hermes_channel_ok("main"));
        assert!(!hermes_channel_ok("v2026.9.24"));
        assert_eq!(
            pick_latest_tag(&[
                "v2026.9.24".into(),
                "v1.0.4".into(),
                "v1.0.8".into(),
                "v1.0.7".into()
            ])
            .as_deref(),
            Some("v1.0.8")
        );
        let hub_urls = hub_list_urls(DEFAULT_TAGS_URL);
        assert_eq!(hub_urls.len(), 2);
        assert!(hub_urls[0].contains("name=v1."));
        assert!(hub_urls[1].contains("name=v0."));
        assert_eq!(
            hub_list_urls("http://127.0.0.1:9/tags"),
            vec!["http://127.0.0.1:9/tags".to_string()]
        );
        assert_eq!(
            hermes_image_ref("docker.io/nousresearch/hermes-agent:v1.0.4", "v1.0.8"),
            "docker.io/nousresearch/hermes-agent:v1.0.8"
        );
        assert_eq!(
            hermes_image_ref("broken", "v1.0.8"),
            "docker.io/nousresearch/hermes-agent:v1.0.8"
        );
        assert_eq!(
            hermes_image_ref("registry:5000/hermes-agent", "v1.0.8"),
            "registry:5000/hermes-agent:v1.0.8"
        );
        let hub = HermesCatalog {
            latest: "v1.0.8".into(),
            tags: vec!["v1.0.8".into()],
            from_hub: true,
        };
        let down = HermesCatalog::fallback("v1.0.4");
        assert_eq!(resolve_hermes_tag("latest", &hub).unwrap(), "v1.0.8");
        assert_eq!(resolve_hermes_tag("v1.0.4", &hub).unwrap(), "v1.0.4");
        assert!(resolve_hermes_tag(
            "latest",
            &HermesCatalog {
                latest: "main".into(),
                tags: vec!["main".into()],
                from_hub: true,
            }
        )
        .is_err());
        assert!(resolve_hermes_tag("latest", &down).is_err());
        assert_eq!(resolve_hermes_tag("v1.0.8", &down).unwrap(), "v1.0.8");
        assert!(!down.from_hub);
        assert_eq!(down.latest, "v1.0.4");
    }

    #[test]
    fn stamp_replaces_hermes_container_only() {
        let mut v = json!({
            "spec": { "template": { "spec": { "containers": [
                { "name": "hermes", "image": "docker.io/nousresearch/hermes-agent:v1.0.4" },
                { "name": "stats", "image": "harbor.dataknife.net/library/bolster-stats:x" }
            ]}}}
        });
        stamp_hermes_image(
            &mut v,
            "hermes",
            "docker.io/nousresearch/hermes-agent:v1.0.8",
        );
        assert_eq!(
            v["spec"]["template"]["spec"]["containers"][0]["image"],
            "docker.io/nousresearch/hermes-agent:v1.0.8"
        );
        assert_eq!(
            v["spec"]["template"]["spec"]["containers"][1]["image"],
            "harbor.dataknife.net/library/bolster-stats:x"
        );
    }

    #[tokio::test]
    async fn hub_picks_highest_release() {
        clear_hermes_cache();
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "results": [
                    {"name": "latest"},
                    {"name": "main"},
                    {"name": "v2026.9.24"},
                    {"name": "v1.0.8-desktop"},
                    {"name": "canary.20261221T065238Z-v1.0.8"},
                    {"name": "v1.0.7"},
                    {"name": "v1.0.8"},
                    {"name": "v1.0.4"}
                ]
            })))
            .mount(&server)
            .await;
        let (latest, tags) = fetch_hermes_tags(&format!("{}/tags", server.uri()))
            .await
            .unwrap();
        assert_eq!(latest, "v1.0.8");
        assert_eq!(tags, vec!["v1.0.8", "v1.0.7", "v1.0.4"]);
        clear_hermes_cache();
    }
}
