//! Live Hermes spaces from StatefulSets in the operator namespace.

use std::collections::BTreeMap;

use k8s_openapi::api::apps::v1::StatefulSet;
use serde::{Deserialize, Serialize};

pub const OWNER_ANNOTATION: &str = "bolster.dataknife.ai/owner";
pub const SPACE_LABEL: &str = "bolster.dataknife.ai/space";
pub const SIZE_ANNOTATION: &str = "bolster.dataknife.ai/size";
pub const SETTINGS_CM: &str = "bolster-director-settings";
pub const SLICE0_NAME: &str = "gateway";
pub const GATEWAY_APP: &str = "hermes-gateway";
pub const GATEWAY_CONFIG_CM: &str = "gateway-config";
pub const SPACE_TLS_SECRET: &str = "wildcard-hermes-dataknife-net-tls";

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
    let image = sts
        .spec
        .as_ref()
        .and_then(|s| s.template.spec.as_ref())
        .and_then(|p| p.containers.first())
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
    let mut n = 1u32;
    loop {
        let name = format!("space-{n}");
        if !existing.iter().any(|e| e == &name) {
            return name;
        }
        n += 1;
    }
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
    fn slice0_delete_is_named_gateway() {
        assert_eq!(SLICE0_NAME, "gateway");
        assert_eq!(pvc_name("gateway"), "data-gateway-0");
        assert_eq!(next_space_name(&["gateway".into()]), "space-1");
        assert_eq!(
            next_space_name(&["gateway".into(), "space-1".into()]),
            "space-2"
        );
    }
}
