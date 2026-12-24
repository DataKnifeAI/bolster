//! Live Hermes spaces from StatefulSets in the operator namespace.

use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};

use k8s_openapi::api::apps::v1::StatefulSet;
use serde::{Deserialize, Serialize};

pub const OWNER_ANNOTATION: &str = "bolster.dataknife.ai/owner";
pub const SPACE_LABEL: &str = "bolster.dataknife.ai/space";
pub const WORKER_LABEL: &str = "bolster.dataknife.ai/worker";
pub const SIZE_ANNOTATION: &str = "bolster.dataknife.ai/size";
pub const CLASS_ANNOTATION: &str = "bolster.dataknife.ai/class";
pub const JOB_ANNOTATION: &str = "bolster.dataknife.ai/job";
pub const TITLE_ANNOTATION: &str = "bolster.dataknife.ai/title";
pub const SCHEDULE_ANNOTATION: &str = "bolster.dataknife.ai/schedule";
pub const BOARD_ANNOTATION: &str = "bolster.dataknife.ai/board";
pub const PROJECT_ANNOTATION: &str = "bolster.dataknife.ai/project";
pub const MODEL_PINNED_ANNOTATION: &str = "bolster.dataknife.ai/model-pinned";
pub const SETTINGS_CM: &str = "bolster-director-settings";
pub const SLICE0_NAME: &str = "gateway";
pub const GATEWAY_APP: &str = "hermes-gateway";
pub const GATEWAY_CONFIG_CM: &str = "gateway-config";
pub const SPACE_TLS_SECRET: &str = "wildcard-hermes-dataknife-net-tls";
pub const SPACE_TLS_CERT: &str = "wildcard-hermes-dataknife-net";
pub const DEFAULT_SPACE_SIZE: &str = "small";

pub fn space_config_name(name: &str) -> String {
    format!("{name}-config")
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SizeTpl {
    pub cpu: String,
    pub mem: String,
    pub disk: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SizeReq {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub from: String,
    pub to: String,
    pub by: String,
    pub status: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Settings {
    pub templates: BTreeMap<String, SizeTpl>,
    #[serde(rename = "sizeReqs", default)]
    pub size_reqs: Vec<SizeReq>,
    /// `latest` or a concrete `vX.Y.Z`. Create stamps Hub stable unless this is a version.
    #[serde(default = "crate::hermes_image::default_hermes_channel")]
    pub hermes: String,
}

pub fn default_settings() -> Settings {
    let mut templates = BTreeMap::new();
    templates.insert(
        "small".into(),
        SizeTpl {
            cpu: "2".into(),
            mem: "4Gi".into(),
            disk: "20Gi".into(),
        },
    );
    templates.insert(
        "medium".into(),
        SizeTpl {
            cpu: "4".into(),
            mem: "8Gi".into(),
            disk: "40Gi".into(),
        },
    );
    templates.insert(
        "large".into(),
        SizeTpl {
            cpu: "8".into(),
            mem: "16Gi".into(),
            disk: "80Gi".into(),
        },
    );
    Settings {
        templates,
        size_reqs: Vec::new(),
        hermes: crate::hermes_image::default_hermes_channel(),
    }
}

/// Old shipped defaults (1/2Gi/10Gi small, Limit row). Keep custom templates.
pub fn migrate_shipped_templates(settings: &mut Settings) {
    let mut old = BTreeMap::new();
    old.insert(
        "small".into(),
        SizeTpl {
            cpu: "1".into(),
            mem: "2Gi".into(),
            disk: "10Gi".into(),
        },
    );
    old.insert(
        "medium".into(),
        SizeTpl {
            cpu: "2".into(),
            mem: "4Gi".into(),
            disk: "20Gi".into(),
        },
    );
    old.insert(
        "large".into(),
        SizeTpl {
            cpu: "4".into(),
            mem: "8Gi".into(),
            disk: "40Gi".into(),
        },
    );
    if settings.templates == old {
        settings.templates = default_settings().templates;
    }
}

pub fn is_worker_sts(sts: &StatefulSet) -> bool {
    let meta = sts
        .metadata
        .labels
        .as_ref()
        .and_then(|m| m.get(WORKER_LABEL))
        .is_some();
    let template = sts
        .spec
        .as_ref()
        .and_then(|s| s.template.metadata.as_ref())
        .and_then(|m| m.labels.as_ref())
        .and_then(|m| m.get(WORKER_LABEL))
        .is_some();
    meta || template
}

pub fn is_hermes_gateway_sts(sts: &StatefulSet) -> bool {
    let from_selector = sts
        .spec
        .as_ref()
        .and_then(|s| s.selector.match_labels.as_ref())
        .and_then(|m| m.get("app.kubernetes.io/name"))
        .map(|v| v == GATEWAY_APP)
        .unwrap_or(false);
    let from_template = sts
        .spec
        .as_ref()
        .and_then(|s| s.template.metadata.as_ref())
        .and_then(|m| m.labels.as_ref())
        .and_then(|m| m.get("app.kubernetes.io/name"))
        .map(|v| v == GATEWAY_APP)
        .unwrap_or(false);
    from_selector || from_template
}

pub fn container_resources(sts: &StatefulSet) -> (String, String, String) {
    let containers = sts
        .spec
        .as_ref()
        .and_then(|s| s.template.spec.as_ref())
        .map(|p| p.containers.as_slice())
        .unwrap_or(&[]);
    let Some(c) = containers
        .iter()
        .find(|c| c.name == "hermes")
        .or_else(|| containers.first())
    else {
        return ("1".into(), "2Gi".into(), "hermes".into());
    };
    let res = c.resources.as_ref();
    let cpu = res
        .and_then(|r| r.limits.as_ref())
        .and_then(|m| m.get("cpu"))
        .map(|q| q.0.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "1".into());
    let mem = res
        .and_then(|r| r.limits.as_ref())
        .and_then(|m| m.get("memory"))
        .map(|q| q.0.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "2Gi".into());
    (cpu, mem, c.name.clone())
}

pub fn hermes_image(sts: &StatefulSet) -> String {
    let containers = sts
        .spec
        .as_ref()
        .and_then(|s| s.template.spec.as_ref())
        .map(|p| p.containers.as_slice())
        .unwrap_or(&[]);
    containers
        .iter()
        .find(|c| c.name == "hermes")
        .or_else(|| containers.first())
        .map(|c| c.image.clone().unwrap_or_default())
        .unwrap_or_default()
}

pub fn image_tag(sts: &StatefulSet) -> String {
    let image = hermes_image(sts);
    image
        .rsplit(':')
        .next()
        .filter(|s| !s.is_empty() && !s.contains('/'))
        .unwrap_or("v1.0.4")
        .into()
}

pub fn pvc_name(sts_name: &str) -> String {
    format!("data-{sts_name}-0")
}

pub fn is_sts_data_pvc(sts_name: &str, pvc: &str) -> bool {
    let prefix = format!("data-{sts_name}-");
    pvc.strip_prefix(&prefix)
        .and_then(|rest| rest.parse::<u32>().ok())
        .is_some()
}

pub fn size_from_limits(cpu: &str, mem: &str) -> &'static str {
    let cpu_m = cpu_millis(cpu);
    let mem_mi = mem_mi(mem);
    if cpu_m >= 7000 || mem_mi >= 15 * 1024 {
        "large"
    } else if cpu_m >= 3500 || mem_mi >= 7 * 1024 {
        "medium"
    } else {
        "small"
    }
}

pub fn cpu_millis(q: &str) -> u64 {
    let s = q.trim();
    if let Some(n) = s.strip_suffix('n') {
        return (n.parse::<f64>().unwrap_or(0.0) / 1_000_000.0) as u64;
    }
    if let Some(n) = s.strip_suffix('m') {
        return n.parse().unwrap_or(0);
    }
    if let Ok(v) = s.parse::<f64>() {
        return (v * 1000.0) as u64;
    }
    0
}

pub fn mem_mi(q: &str) -> u64 {
    let s = q.trim();
    if let Some(n) = s.strip_suffix("Gi") {
        return n.parse::<f64>().unwrap_or(0.0) as u64 * 1024;
    }
    if let Some(n) = s.strip_suffix('G') {
        return n.parse::<f64>().unwrap_or(0.0) as u64 * 1000;
    }
    if let Some(n) = s.strip_suffix("Mi") {
        return n.parse().unwrap_or(0);
    }
    if let Some(n) = s.strip_suffix('M') {
        return n.parse().unwrap_or(0);
    }
    if let Some(n) = s.strip_suffix("Ki") {
        return (n.parse::<f64>().unwrap_or(0.0) / 1024.0).round() as u64;
    }
    if let Some(n) = s.strip_suffix('K') {
        return (n.parse::<f64>().unwrap_or(0.0) / 1024.0).round() as u64;
    }
    0
}

pub fn size_fits(settings: &Settings, id: &str) -> bool {
    settings.templates.contains_key(id)
}

pub fn next_worker_name(existing: &[String]) -> String {
    next_numbered_name("worker", existing)
}

fn next_numbered_name(prefix: &str, existing: &[String]) -> String {
    let mut n = 1u32;
    loop {
        let name = format!("{prefix}-{n}");
        if !existing.iter().any(|e| e == &name) {
            return name;
        }
        n += 1;
    }
}

/// `a1b2c-0` → `a1b2c` (also leftover `space-1-0` → `space-1`).
pub fn sts_name_from_pod(pod: &str) -> &str {
    pod.rsplit_once('-').map(|(a, _)| a).unwrap_or(pod)
}

fn is_top_level_model(line: &str) -> bool {
    !line.starts_with(' ') && !line.starts_with('\t') && line.trim_end() == "model:"
}

/// Hermes model id written into `model.default` (no YAML metacharacters).
pub fn valid_model_id(s: &str) -> bool {
    let s = s.trim();
    (1..=128).contains(&s.len())
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '/' | ':'))
}

fn yaml_quoted(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Hermes `model.provider` / `model.default` from a top-level `model:` block.
pub fn parse_model(yaml: &str) -> (String, String) {
    let mut in_model = false;
    let mut provider = String::new();
    let mut default = String::new();
    for line in yaml.lines() {
        let trimmed = line.trim_start();
        if is_top_level_model(line) {
            in_model = true;
            continue;
        }
        if in_model {
            if !line.is_empty()
                && !line.starts_with(' ')
                && !line.starts_with('\t')
                && !trimmed.starts_with('#')
            {
                break;
            }
            let t = trimmed.trim();
            if let Some(v) = t.strip_prefix("provider:") {
                provider = v.trim().to_string();
            } else if let Some(v) = t.strip_prefix("default:") {
                default = v.trim().trim_matches('"').to_string();
            }
        }
    }
    (provider, default)
}

pub fn llm_id(provider: &str) -> String {
    match provider {
        "xai" => "xai-oauth".into(),
        "openai" | "chatgpt" | "codex" => "openai-codex".into(),
        "minimax" => "minimax-oauth".into(),
        "qwen" => "qwen-oauth".into(),
        "nous" | "" => "nous".into(),
        other => other.into(),
    }
}

pub fn set_model_default(yaml: &str, model: &str) -> anyhow::Result<String> {
    anyhow::ensure!(valid_model_id(model), "invalid model");
    let mut in_model = false;
    let mut saw_model = false;
    let mut replaced = false;
    let mut out = String::new();
    for line in yaml.lines() {
        let trimmed = line.trim_start();
        if is_top_level_model(line) {
            in_model = true;
            saw_model = true;
            out.push_str(line);
            out.push('\n');
            continue;
        }
        if in_model {
            if !line.is_empty()
                && !line.starts_with(' ')
                && !line.starts_with('\t')
                && !trimmed.starts_with('#')
            {
                in_model = false;
                if !replaced {
                    out.push_str("  default: ");
                    out.push_str(&yaml_quoted(model));
                    out.push('\n');
                    replaced = true;
                }
            } else if trimmed.starts_with("default:") {
                let indent = line.len() - trimmed.len();
                out.push_str(&" ".repeat(indent));
                out.push_str("default: ");
                out.push_str(&yaml_quoted(model));
                out.push('\n');
                replaced = true;
                continue;
            }
        }
        out.push_str(line);
        out.push('\n');
    }
    if !replaced {
        anyhow::ensure!(saw_model, "config.yaml has no model block");
        out.push_str("  default: ");
        out.push_str(&yaml_quoted(model));
        out.push('\n');
    }
    let (_, default) = parse_model(&out);
    anyhow::ensure!(default == model, "model default not applied");
    Ok(out)
}

fn is_top_level_key(line: &str) -> bool {
    !line.is_empty()
        && !line.starts_with(' ')
        && !line.starts_with('\t')
        && !line.trim_start().starts_with('#')
}

fn set_model_provider(yaml: &str, provider: &str) -> anyhow::Result<String> {
    anyhow::ensure!(
        (1..=64).contains(&provider.len())
            && provider
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '.' | '-' | '_')),
        "invalid provider"
    );
    let mut in_model = false;
    let mut saw_model = false;
    let mut replaced = false;
    let mut out = String::new();
    for line in yaml.lines() {
        let trimmed = line.trim_start();
        if is_top_level_model(line) {
            in_model = true;
            saw_model = true;
            out.push_str(line);
            out.push('\n');
            continue;
        }
        if in_model {
            if is_top_level_key(line) && !trimmed.starts_with('#') {
                in_model = false;
                if !replaced {
                    out.push_str("  provider: ");
                    out.push_str(provider);
                    out.push('\n');
                    replaced = true;
                }
            } else if trimmed.starts_with("provider:") {
                let indent = line.len() - trimmed.len();
                out.push_str(&" ".repeat(indent));
                out.push_str("provider: ");
                out.push_str(provider);
                out.push('\n');
                replaced = true;
                continue;
            }
        }
        out.push_str(line);
        out.push('\n');
    }
    if !replaced {
        anyhow::ensure!(saw_model, "config.yaml has no model block");
        out.push_str("  provider: ");
        out.push_str(provider);
        out.push('\n');
    }
    let (got, _) = parse_model(&out);
    anyhow::ensure!(got == provider, "model provider not applied");
    Ok(out)
}

fn replace_top_level_block(yaml: &str, key: &str, block: &str) -> String {
    let mut out = String::new();
    let mut skipping = false;
    let mut replaced = false;
    for line in yaml.lines() {
        if skipping {
            if is_top_level_key(line) {
                skipping = false;
            } else {
                continue;
            }
        }
        if is_top_level_key(line) && line.trim().split('#').next().unwrap_or("").trim() == key {
            out.push_str(block);
            if !block.ends_with('\n') {
                out.push('\n');
            }
            skipping = true;
            replaced = true;
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    if !replaced {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(block);
        if !block.ends_with('\n') {
            out.push('\n');
        }
    }
    out
}

fn parse_custom_providers_field(yaml: &str, field: &str) -> String {
    let mut in_block = false;
    let mut in_openai = false;
    for line in yaml.lines() {
        if is_top_level_key(line) {
            in_block = line.trim().starts_with("custom_providers:");
            in_openai = false;
            continue;
        }
        if !in_block {
            continue;
        }
        let t = line.trim();
        if t.starts_with("- name:") {
            in_openai = t.trim_start_matches("- name:").trim().trim_matches('"') == "openai";
            continue;
        }
        if !in_openai {
            continue;
        }
        if let Some(v) = t.strip_prefix(field) {
            if v.is_empty() || v.starts_with(char::is_whitespace) {
                return v.trim().trim_matches('"').to_string();
            }
        }
    }
    String::new()
}

pub fn parse_openai_base_url(yaml: &str) -> String {
    parse_custom_providers_field(yaml, "base_url:")
}

pub fn parse_openai_api_key(yaml: &str) -> String {
    parse_custom_providers_field(yaml, "api_key:")
}

pub fn valid_api_key(s: &str) -> bool {
    s.is_empty()
        || ((1..=256).contains(&s.len())
            && s.chars()
                .all(|c| c.is_ascii_graphic() && !matches!(c, '"' | '\\' | '#')))
}

fn ipv4_denied(ip: std::net::Ipv4Addr) -> bool {
    if ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_link_local()
        || ip.is_multicast()
        || ip.is_broadcast()
    {
        return true;
    }
    let o = ip.octets();
    // Cluster CIDRs: 10/8, 172.16/12. LAN inference stays 192.168/16.
    // 0.0.0.0/8 (this-net) and 100.64/10 (CGNAT) are not LAN Billet.
    o[0] == 0
        || o[0] == 10
        || (o[0] == 172 && (16..=31).contains(&o[1]))
        || (o[0] == 100 && (64..=127).contains(&o[1]))
        || (o[0] == 192 && o[1] == 0 && o[2] == 0)
}

fn ipv6_denied(ip: std::net::Ipv6Addr) -> bool {
    if ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() {
        return true;
    }
    let o = ip.octets();
    // fe80::/10 link-local; fc00::/7 unique-local.
    if o[0] == 0xfe && o[1] & 0xc0 == 0x80 {
        return true;
    }
    if o[0] & 0xfe == 0xfc {
        return true;
    }
    // 64:ff9b::/96 NAT64.
    if o[0] == 0 && o[1] == 0x64 && o[2] == 0xff && o[3] == 0x9b {
        return true;
    }
    ip.to_ipv4_mapped().is_some_and(ipv4_denied)
}

fn domain_name_denied(d: &str) -> bool {
    let d = d.to_ascii_lowercase();
    d == "localhost"
        || d == "kubernetes"
        || d.ends_with(".localhost")
        || d.ends_with(".cluster.local")
        || d.ends_with(".svc")
        || d == "metadata.google.internal"
}

fn ip_denied(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => ipv4_denied(v),
        IpAddr::V6(v) => ipv6_denied(v),
    }
}

/// Resolve `host` and return one allowed connect address. Fail closed if lookup
/// fails, yields nothing, or any A/AAAA is denied — the fetch pins this IP.
pub fn allowed_connect_addr(host: &str, port: u16) -> Option<SocketAddr> {
    if host.is_empty() || domain_name_denied(host) {
        return None;
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        return if ip_denied(ip) {
            None
        } else {
            Some(SocketAddr::new(ip, port))
        };
    }
    let Ok(addrs) = (host, port).to_socket_addrs() else {
        return None;
    };
    let mut picked = None;
    let mut n = 0usize;
    for a in addrs {
        n += 1;
        if ip_denied(a.ip()) {
            return None;
        }
        if picked.is_none() {
            picked = Some(a);
        }
    }
    if n == 0 {
        None
    } else {
        picked
    }
}

fn resolved_denied(host: &str) -> bool {
    allowed_connect_addr(host, 0).is_none()
}

fn host_denied(host: url::Host<&str>) -> bool {
    match host {
        url::Host::Domain(d) => domain_name_denied(d) || resolved_denied(d),
        url::Host::Ipv4(ip) => ipv4_denied(ip),
        url::Host::Ipv6(ip) => ipv6_denied(ip),
    }
}

/// OpenAI-compatible base URL. RFC1918 is allowed (LAN Billet / LiteRT).
/// Loopback, link-local, multicast, userinfo, and in-cluster DNS are not.
pub fn openai_endpoint(raw: &str) -> Option<String> {
    let s = raw.trim();
    if !(10..=256).contains(&s.len()) {
        return None;
    }
    if s.chars()
        .any(|c| c.is_whitespace() || matches!(c, '#' | '"' | '\\'))
    {
        return None;
    }
    let u = url::Url::parse(s).ok()?;
    if u.scheme() != "http" && u.scheme() != "https" {
        return None;
    }
    if !u.username().is_empty() || u.password().is_some() {
        return None;
    }
    if host_denied(u.host()?) {
        return None;
    }
    Some(s.trim_end_matches('/').to_string())
}

/// ConfigMap `model.provider` for a Director subscription row.
pub fn yaml_provider(id: &str) -> Option<&'static str> {
    match id.trim() {
        "nous" => Some("nous"),
        "xai" | "xai-oauth" => Some("xai"),
        "openai" | "chatgpt" | "codex" | "openai-codex" => Some("openai"),
        "minimax" | "minimax-oauth" => Some("minimax"),
        "qwen" | "qwen-oauth" => Some("qwen"),
        _ => None,
    }
}

/// Pin a cloud subscription and drop `custom_providers`.
pub fn set_subscription(yaml: &str, provider_id: &str, model: &str) -> anyhow::Result<String> {
    let provider = yaml_provider(provider_id).ok_or_else(|| anyhow::anyhow!("invalid provider"))?;
    let yaml = set_model_default(yaml, model)?;
    let yaml = set_model_provider(&yaml, provider)?;
    let out = replace_top_level_block(&yaml, "custom_providers:", "");
    let (got, default) = parse_model(&out);
    anyhow::ensure!(got == provider && default == model);
    anyhow::ensure!(
        !out.lines()
            .any(|l| l.trim().starts_with("custom_providers:")),
        "custom_providers still present"
    );
    Ok(out)
}

pub fn openai_models_url(base: &str) -> Option<String> {
    let b = openai_endpoint(base)?;
    if b.ends_with("/models") {
        Some(b)
    } else {
        Some(format!("{b}/models"))
    }
}

/// Pin `custom:openai` plus `custom_providers` for Billet, LiteRT, or any `/v1`.
pub fn set_openai_compat(
    yaml: &str,
    base_url: &str,
    model: &str,
    api_key: &str,
) -> anyhow::Result<String> {
    anyhow::ensure!(valid_model_id(model), "invalid model");
    anyhow::ensure!(valid_api_key(api_key), "invalid api_key");
    let base = openai_endpoint(base_url).ok_or_else(|| anyhow::anyhow!("invalid base_url"))?;
    let yaml = set_model_default(yaml, model)?;
    let yaml = set_model_provider(&yaml, "custom:openai")?;
    let key = if !api_key.trim().is_empty() {
        api_key.trim().to_string()
    } else if openai_endpoint(&parse_openai_base_url(&yaml)).as_deref() == Some(base.as_str()) {
        parse_openai_api_key(&yaml)
    } else {
        String::new()
    };
    anyhow::ensure!(valid_api_key(&key), "invalid api_key");
    let block = format!(
        "custom_providers:\n  - name: openai\n    base_url: {}\n    api_key: {}\n    models:\n      {}:\n        context_length: 65536\n",
        yaml_quoted(&base),
        yaml_quoted(&key),
        yaml_quoted(model),
    );
    let out = replace_top_level_block(&yaml, "custom_providers:", &block);
    anyhow::ensure!(parse_openai_base_url(&out) == base, "base_url not applied");
    let (provider, default) = parse_model(&out);
    anyhow::ensure!(provider == "custom:openai" && default == model);
    Ok(out)
}

pub fn requests_for(_size: &str) -> (&'static str, &'static str) {
    ("1", "2Gi")
}

pub fn disk_expands(current: &str, want: &str) -> bool {
    mem_mi(want) > mem_mi(current)
}

#[path = "edge_gec.rs"]
mod edge_gec;
#[path = "tts.rs"]
mod tts;
pub use tts::{preview_edge, preview_plan, set_tts, tts_cm_env, tts_view, TtsSettings};

#[cfg(test)]
mod tests {
    use super::tts::tts_from_yaml;
    use super::*;

    #[test]
    fn yaml_quoted_escapes_quotes_and_backslashes() {
        assert_eq!(yaml_quoted(r#"a"b\c"#), r#""a\"b\\c""#);
    }

    #[test]
    fn size_classes_match_templates() {
        assert_eq!(size_from_limits("1", "2Gi"), "small");
        assert_eq!(size_from_limits("2", "4Gi"), "small");
        assert_eq!(size_from_limits("4", "8Gi"), "medium");
        assert_eq!(size_from_limits("8", "16Gi"), "large");
        assert_eq!(size_from_limits("2000m", "4Gi"), "small");
        let s = default_settings();
        assert!(size_fits(&s, "small"));
        assert!(size_fits(&s, "large"));
        assert!(!size_fits(&s, "xlarge"));
        assert_eq!(s.hermes, "latest");
        let old: Settings = serde_json::from_str(
            r#"{"templates":{"small":{"cpu":"2","mem":"4Gi","disk":"20Gi"}},"sizeReqs":[]}"#,
        )
        .unwrap();
        assert_eq!(old.hermes, "latest");
        assert_eq!(requests_for("small"), ("1", "2Gi"));
        assert_eq!(requests_for("large"), ("1", "2Gi"));
        assert!(disk_expands("10Gi", "20Gi"));
        assert!(!disk_expands("40Gi", "20Gi"));
        assert!(!disk_expands("20Gi", "20Gi"));
        let mut old = s.clone();
        old.templates.insert(
            "small".into(),
            SizeTpl {
                cpu: "1".into(),
                mem: "2Gi".into(),
                disk: "10Gi".into(),
            },
        );
        old.templates.insert(
            "medium".into(),
            SizeTpl {
                cpu: "2".into(),
                mem: "4Gi".into(),
                disk: "20Gi".into(),
            },
        );
        old.templates.insert(
            "large".into(),
            SizeTpl {
                cpu: "4".into(),
                mem: "8Gi".into(),
                disk: "40Gi".into(),
            },
        );
        migrate_shipped_templates(&mut old);
        assert_eq!(old.templates.get("small").unwrap().cpu, "2");
        let mut custom = default_settings();
        custom.templates.get_mut("small").unwrap().cpu = "3".into();
        migrate_shipped_templates(&mut custom);
        assert_eq!(custom.templates.get("small").unwrap().cpu, "3");
    }

    #[test]
    fn metrics_server_n_and_ki() {
        assert_eq!(cpu_millis("45646441n"), 45);
        assert_eq!(cpu_millis("250m"), 250);
        assert_eq!(cpu_millis("1"), 1000);
        assert_eq!(mem_mi("490196Ki"), 479);
        assert_eq!(mem_mi("479Mi"), 479);
        assert_eq!(mem_mi("2Gi"), 2048);
    }

    #[test]
    fn slice0_delete_is_named_gateway() {
        assert_eq!(SLICE0_NAME, "gateway");
        assert_eq!(pvc_name("gateway"), "data-gateway-0");
        assert_eq!(pvc_name("a1b2c"), "data-a1b2c-0");
        assert!(is_sts_data_pvc("fleet-1", "data-fleet-1-0"));
        assert!(is_sts_data_pvc("fleet-1", "data-fleet-1-7"));
        assert!(!is_sts_data_pvc("fleet-1", "data-fleet-1"));
        assert!(!is_sts_data_pvc("fleet-1", "data-fleet-10-0"));
        assert!(!is_sts_data_pvc("fleet-1", "data-other-0"));
        assert_eq!(next_worker_name(&[]), "worker-1");
        assert_eq!(next_worker_name(&["worker-1".into()]), "worker-2");
        assert_eq!(sts_name_from_pod("a1b2c-0"), "a1b2c");
        assert_eq!(sts_name_from_pod("space-1-0"), "space-1");
        assert_eq!(sts_name_from_pod("gateway-0"), "gateway");
    }

    #[test]
    fn parse_model_reads_provider_and_default() {
        let yaml = "model:\n  provider: xai\n  default: grok-4.6\ndashboard:\n  enabled: true\n";
        assert_eq!(parse_model(yaml), ("xai".into(), "grok-4.6".into()));
        assert_eq!(llm_id("xai"), "xai-oauth");
        let next = set_model_default(yaml, "grok-4").unwrap();
        assert_eq!(parse_model(&next), ("xai".into(), "grok-4".into()));
        assert!(next.contains("dashboard:"));
        assert!(set_model_default(yaml, "grok-4\nfoo: bar").is_err());
        assert!(set_model_default("dashboard:\n  enabled: true\n", "grok-4").is_err());
        let nested = "other:\n  model:\n    default: sneaky\n";
        assert_eq!(parse_model(nested), (String::new(), String::new()));
        assert!(set_model_default(nested, "grok-4").is_err());
    }

    #[test]
    fn openai_compat_rewrites_custom_providers() {
        let yaml = "model:\n  provider: xai\n  default: grok-4.6\ndashboard:\n  enabled: true\ncustom_providers:\n  - name: billet\n    base_url: \"https://old.example/v1\"\n";
        let next = set_openai_compat(yaml, "https://203.0.113.10/v1", "hermes3:8b", "").unwrap();
        assert_eq!(
            parse_model(&next),
            ("custom:openai".into(), "hermes3:8b".into())
        );
        assert_eq!(parse_openai_base_url(&next), "https://203.0.113.10/v1");
        assert!(next.contains("dashboard:"));
        assert!(!next.contains("name: billet"));
        assert!(openai_endpoint("http://192.168.3.10:18437/v1").is_some());
        assert!(openai_endpoint("http://10.96.0.1:80/v1").is_none());
        assert!(openai_endpoint("http://172.16.0.1:80/v1").is_none());
        assert!(openai_endpoint("http://[fc00::1]/v1").is_none());
        assert!(openai_endpoint("http://0.0.0.1/v1").is_none());
        assert!(openai_endpoint("http://192.0.0.1/v1").is_none());
        assert!(openai_endpoint("http://[64:ff9b::1]/v1").is_none());
        assert!(allowed_connect_addr("192.168.3.10", 18437).is_some());
        assert!(allowed_connect_addr("10.96.0.1", 80).is_none());
        assert!(openai_endpoint("https://user:pass@evil/v1").is_none());
        assert!(openai_endpoint("http://127.0.0.1:9/v1").is_none());
        assert!(openai_endpoint("http://[::1]/v1").is_none());
        assert!(openai_endpoint("http://[::ffff:127.0.0.1]/v1").is_none());
        assert!(openai_endpoint("http://[fe80::1]/v1").is_none());
        assert!(openai_endpoint("http://x.default.svc.cluster.local/v1").is_none());
        assert!(openai_endpoint("http://127.0.0.1.nip.io/v1").is_none());
        assert!(openai_endpoint("file:///etc/passwd").is_none());
        assert_eq!(
            openai_models_url("https://203.0.113.10/v1").as_deref(),
            Some("https://203.0.113.10/v1/models")
        );
        let keyed =
            set_openai_compat(yaml, "https://203.0.113.10/v1", "hermes3:8b", "sk-old").unwrap();
        assert!(keyed.contains("sk-old"));
        let moved = set_openai_compat(&keyed, "https://203.0.113.11/v1", "hermes3:8b", "").unwrap();
        assert!(!moved.contains("sk-old"));
        let same = set_openai_compat(&keyed, "https://203.0.113.10/v1", "hermes3:8b", "").unwrap();
        assert!(same.contains("sk-old"));
        let slash =
            set_openai_compat(&keyed, "https://203.0.113.10/v1/", "hermes3:8b", "").unwrap();
        assert!(slash.contains("sk-old"));
        assert!(set_openai_compat(yaml, "http://localhost:18437/v1", "m", "").is_err());
        assert!(set_openai_compat(yaml, "https://203.0.113.10/v1", "bad\nid", "").is_err());
        let back = set_subscription(&next, "xai-oauth", "grok-4.6").unwrap();
        assert_eq!(parse_model(&back), ("xai".into(), "grok-4.6".into()));
        assert!(back.contains("dashboard:"));
        assert!(!back.contains("custom_providers:"));
    }

    #[test]
    fn set_tts_writes_provider_voice_and_auto_without_echoing_key() {
        let src = concat!(
            "model:\n  provider: nous\n",
            "tts:\n  provider: edge\n",
            "voice:\n  auto_tts: true\n  auto_tts_mode: all\n",
        );
        let key_fixture = ["fix", "ture-key"].concat();
        let mut patch = TtsSettings {
            provider: "elevenlabs".into(),
            auto_tts: true,
            auto_tts_mode: "all".into(),
            voice_id: "pNInz6obpgDQGcFmaJgB".into(),
            model_id: "eleven_multilingual_v2".into(),
            api_key: key_fixture.clone(),
            ..TtsSettings::default()
        };
        let out = set_tts(src, &patch).unwrap();
        assert!(out.contains("provider: \"elevenlabs\""));
        assert!(out.contains("elevenlabs:"));
        assert!(out.contains("voice_id: \"pNInz6obpgDQGcFmaJgB\""));
        assert!(out.contains("model_id: \"eleven_multilingual_v2\""));
        assert!(!out.contains("api_key:"));
        assert!(out.contains("auto_tts: true"));
        assert!(out.contains("auto_tts_mode: all"));
        let view = tts_from_yaml(&out);
        assert_eq!(view.provider, "elevenlabs");
        assert!(!view.has_key);
        assert!(view.api_key.is_empty());
        patch.api_key.clear();
        let kept = set_tts(&out, &patch).unwrap();
        assert!(!kept.contains(&key_fixture));
        assert!(!kept.contains("api_key:"));
        let colon = set_tts(
            src,
            &TtsSettings {
                provider: "edge".into(),
                voice: "note: custom".into(),
                ..TtsSettings::default()
            },
        )
        .unwrap();
        assert!(colon.contains("voice: \"note: custom\""));
        assert!(set_tts(
            src,
            &TtsSettings {
                provider: "nope".into(),
                ..TtsSettings::default()
            }
        )
        .is_err());
        assert!(set_tts(
            src,
            &TtsSettings {
                provider: "edge".into(),
                voice: "bad\nid".into(),
                ..TtsSettings::default()
            }
        )
        .is_err());
    }

    #[test]
    fn set_tts_keeps_overlay_indent_and_existing_voice_keys() {
        let src = concat!(
            "    model:\n      provider: nous\n",
            "    tts:\n      provider: edge\n",
            "    voice:\n      auto_tts: true\n      auto_tts_mode: all\n      extra: keep\n",
        );
        let out = set_tts(
            src,
            &TtsSettings {
                provider: "edge".into(),
                auto_tts: false,
                auto_tts_mode: "voice_only".into(),
                voice: "en-IE-EmilyNeural".into(),
                ..TtsSettings::default()
            },
        )
        .unwrap();
        assert!(out.contains("    tts:"));
        assert!(out.contains("      provider: \"edge\""));
        assert!(out.contains("      edge:"));
        assert!(out.contains("        voice: \"en-IE-EmilyNeural\""));
        assert!(out.contains("      auto_tts: false"));
        assert!(out.contains("      auto_tts_mode: voice_only"));
        assert!(out.contains("      extra: keep"));
        let view = tts_from_yaml(&out);
        assert_eq!(view.voice, "en-IE-EmilyNeural");
        assert!(!view.auto_tts);
        assert_eq!(view.auto_tts_mode, "voice_only");
    }

    #[test]
    fn set_tts_elevenlabs_nests_hermes_block_and_keeps_key_off_yaml() {
        let src = concat!(
            "model:\n  provider: nous\n",
            "tts:\n  provider: edge\n",
            "voice:\n  auto_tts: true\n  auto_tts_mode: all\n",
        );
        let key_fixture = ["fix", "ture-key"].concat();
        let patch = TtsSettings {
            provider: "elevenlabs".into(),
            auto_tts: true,
            auto_tts_mode: "all".into(),
            voice_id: "pNInz6obpgDQGcFmaJgB".into(),
            model_id: "eleven_multilingual_v2".into(),
            api_key: key_fixture.clone(),
            ..TtsSettings::default()
        };
        let out = set_tts(src, &patch).unwrap();
        assert!(out.contains("provider: \"elevenlabs\""));
        assert!(out.contains("elevenlabs:"));
        assert!(out.contains("voice_id: \"pNInz6obpgDQGcFmaJgB\""));
        assert!(out.contains("model_id: \"eleven_multilingual_v2\""));
        assert!(!out.contains("api_key:"));
        let view = tts_from_yaml(&out);
        assert_eq!(view.provider, "elevenlabs");
        assert_eq!(view.voice_id, "pNInz6obpgDQGcFmaJgB");
        assert_eq!(view.model_id, "eleven_multilingual_v2");
        assert!(!view.has_key);
        assert!(view.api_key.is_empty());
        let env = tts_cm_env(&patch, src, None).expect("env");
        assert_eq!(env.0, "ELEVENLABS_API_KEY");
        assert_eq!(env.1, key_fixture);
        let mut data = std::collections::BTreeMap::new();
        data.insert("ELEVENLABS_API_KEY".into(), env.1.clone());
        let shown = tts_view(&out, Some(&data));
        assert!(shown.has_key);
        assert!(shown.api_key.is_empty());
        let empty_patch = TtsSettings {
            provider: "elevenlabs".into(),
            voice_id: "pNInz6obpgDQGcFmaJgB".into(),
            ..TtsSettings::default()
        };
        assert!(tts_cm_env(&empty_patch, &out, Some(&data)).is_none());
        let leftover = concat!(
            "tts:\n  provider: elevenlabs\n  api_key: \"",
            "fix",
            "ture-key",
            "\"\n",
        );
        let migrated = tts_cm_env(&empty_patch, leftover, None).expect("migrate");
        assert_eq!(migrated.0, "ELEVENLABS_API_KEY");
        assert_eq!(migrated.1, ["fix", "ture-key"].concat());
    }

    #[test]
    fn set_tts_edge_nests_voice() {
        let src = "tts:\n  provider: piper\n";
        let out = set_tts(
            src,
            &TtsSettings {
                provider: "edge".into(),
                voice: "en-US-AriaNeural".into(),
                ..TtsSettings::default()
            },
        )
        .unwrap();
        assert!(out.contains("edge:"));
        assert!(out.contains("voice: \"en-US-AriaNeural\""));
        assert_eq!(tts_from_yaml(&out).voice, "en-US-AriaNeural");
        assert!(tts_cm_env(
            &TtsSettings {
                provider: "edge".into(),
                ..TtsSettings::default()
            },
            src,
            None
        )
        .is_none());
    }
}
