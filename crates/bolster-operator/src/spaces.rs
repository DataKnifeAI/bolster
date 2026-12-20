//! Live Hermes spaces from StatefulSets in the operator namespace.

use std::collections::BTreeMap;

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

#[derive(Clone, Debug, Serialize, Deserialize)]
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
    #[serde(rename = "hardTop")]
    pub hard_top: SizeTpl,
    #[serde(rename = "sizeReqs")]
    pub size_reqs: Vec<SizeReq>,
}

pub fn default_settings() -> Settings {
    let mut templates = BTreeMap::new();
    templates.insert(
        "small".into(),
        SizeTpl {
            cpu: "1".into(),
            mem: "2Gi".into(),
            disk: "10Gi".into(),
        },
    );
    templates.insert(
        "medium".into(),
        SizeTpl {
            cpu: "2".into(),
            mem: "4Gi".into(),
            disk: "20Gi".into(),
        },
    );
    templates.insert(
        "large".into(),
        SizeTpl {
            cpu: "4".into(),
            mem: "8Gi".into(),
            disk: "40Gi".into(),
        },
    );
    Settings {
        templates,
        hard_top: SizeTpl {
            cpu: "8".into(),
            mem: "16Gi".into(),
            disk: "80Gi".into(),
        },
        size_reqs: Vec::new(),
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
    let c = sts
        .spec
        .as_ref()
        .and_then(|s| s.template.spec.as_ref())
        .and_then(|p| p.containers.first());
    let Some(c) = c else {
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

pub fn image_tag(sts: &StatefulSet) -> String {
    let containers = sts
        .spec
        .as_ref()
        .and_then(|s| s.template.spec.as_ref())
        .map(|p| p.containers.as_slice())
        .unwrap_or(&[]);
    let image = containers
        .iter()
        .find(|c| c.name == "hermes")
        .or_else(|| containers.first())
        .map(|c| c.image.clone().unwrap_or_default())
        .unwrap_or_default();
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

pub fn size_from_limits(cpu: &str, mem: &str) -> &'static str {
    let cpu_m = cpu_millis(cpu);
    let mem_mi = mem_mi(mem);
    if cpu_m >= 3500 || mem_mi >= 7 * 1024 {
        "large"
    } else if cpu_m >= 1500 || mem_mi >= 3 * 1024 {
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
    let Some(t) = settings.templates.get(id) else {
        return false;
    };
    cpu_millis(&t.cpu) <= cpu_millis(&settings.hard_top.cpu)
        && mem_mi(&t.mem) <= mem_mi(&settings.hard_top.mem)
        && mem_mi(&t.disk) <= mem_mi(&settings.hard_top.disk)
}

pub fn next_space_name(existing: &[String]) -> String {
    next_numbered_name("space", existing)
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

/// `space-1-0` → `space-1`.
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
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '/'))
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
                    out.push_str(model);
                    out.push('\n');
                    replaced = true;
                }
            } else if trimmed.starts_with("default:") {
                let indent = line.len() - trimmed.len();
                out.push_str(&" ".repeat(indent));
                out.push_str("default: ");
                out.push_str(model);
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
        out.push_str(model);
        out.push('\n');
    }
    let (_, default) = parse_model(&out);
    anyhow::ensure!(default == model, "model default not applied");
    Ok(out)
}

pub fn requests_for(size: &str) -> (&'static str, &'static str) {
    match size {
        "large" => ("500m", "2Gi"),
        "medium" => ("250m", "1Gi"),
        _ => ("250m", "512Mi"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_classes_match_templates() {
        assert_eq!(size_from_limits("1", "2Gi"), "small");
        assert_eq!(size_from_limits("2", "4Gi"), "medium");
        assert_eq!(size_from_limits("4", "8Gi"), "large");
        assert_eq!(size_from_limits("2000m", "4Gi"), "medium");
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
        assert_eq!(next_space_name(&["gateway".into()]), "space-1");
        assert_eq!(
            next_space_name(&["gateway".into(), "space-1".into()]),
            "space-2"
        );
        assert_eq!(next_worker_name(&[]), "worker-1");
        assert_eq!(next_worker_name(&["worker-1".into()]), "worker-2");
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
}
