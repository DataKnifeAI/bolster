//! Hermes `tts:` / `voice.auto_tts` on extra-space ConfigMaps.

use super::{valid_api_key, yaml_quoted};

const TTS_PROVIDERS: &[&str] = &["edge", "elevenlabs", "xai", "piper", "neutts", "command"];

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct TtsSettings {
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub auto_tts: bool,
    #[serde(default)]
    pub auto_tts_mode: String,
    #[serde(default)]
    pub voice: String,
    #[serde(default)]
    pub voice_id: String,
    #[serde(default)]
    pub model_id: String,
    #[serde(default)]
    pub piper: String,
    #[serde(default)]
    pub ref_audio: String,
    #[serde(default)]
    pub command: String,
    #[serde(default, skip_serializing)]
    pub api_key: String,
    #[serde(default)]
    pub has_key: bool,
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

fn scalar_ok(s: &str, max: usize) -> bool {
    s.len() <= max && !s.contains('\n') && !s.contains('\r') && !s.contains('#')
}

fn mapping_field(src: &str, parent: &str, field: &str) -> String {
    let at = mapping_indent(src);
    let parent_key = format!("{parent}:");
    let mut in_parent = false;
    for line in src.lines() {
        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();
        if indent == at && !trimmed.is_empty() && !trimmed.starts_with('#') {
            in_parent = is_yaml_key(trimmed, &parent_key);
            continue;
        }
        if !in_parent {
            continue;
        }
        if !trimmed.is_empty() && indent <= at {
            break;
        }
        let prefix = format!("{field}:");
        if let Some(rest) = trimmed.strip_prefix(&prefix) {
            return rest.trim().trim_matches('"').to_string();
        }
    }
    String::new()
}

fn replace_mapping_block(src: &str, key: &str, block: &str) -> String {
    let at = mapping_indent(src);
    let mut out = String::new();
    let mut skip_until: Option<usize> = None;
    let mut replaced = false;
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
        if indent == at && is_yaml_key(trimmed, key) {
            out.push_str(block);
            if !block.ends_with('\n') {
                out.push('\n');
            }
            skip_until = Some(indent);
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

fn set_voice_auto(src: &str, auto_tts: bool, mode: &str) -> String {
    let at = mapping_indent(src);
    let pad = " ".repeat(at);
    let pad2 = " ".repeat(at + 2);
    let auto = if auto_tts { "true" } else { "false" };
    let mut out = String::new();
    let mut in_voice = false;
    let mut saw_voice = false;
    let mut saw_auto = false;
    let mut saw_mode = false;
    let mut voice_indent = at;
    for line in src.lines() {
        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();
        if in_voice && !trimmed.is_empty() && indent <= voice_indent {
            if !saw_auto {
                out.push_str(&pad2);
                out.push_str("auto_tts: ");
                out.push_str(auto);
                out.push('\n');
            }
            if !saw_mode {
                out.push_str(&pad2);
                out.push_str("auto_tts_mode: ");
                out.push_str(mode);
                out.push('\n');
            }
            in_voice = false;
        }
        if in_voice && trimmed.starts_with("auto_tts:") && !trimmed.starts_with("auto_tts_mode:") {
            out.push_str(&" ".repeat(indent));
            out.push_str("auto_tts: ");
            out.push_str(auto);
            out.push('\n');
            saw_auto = true;
            continue;
        }
        if in_voice && trimmed.starts_with("auto_tts_mode:") {
            out.push_str(&" ".repeat(indent));
            out.push_str("auto_tts_mode: ");
            out.push_str(mode);
            out.push('\n');
            saw_mode = true;
            continue;
        }
        if indent == at && is_yaml_key(trimmed, "voice:") {
            in_voice = true;
            saw_voice = true;
            voice_indent = indent;
            saw_auto = false;
            saw_mode = false;
        }
        out.push_str(line);
        out.push('\n');
    }
    if in_voice {
        if !saw_auto {
            out.push_str(&pad2);
            out.push_str("auto_tts: ");
            out.push_str(auto);
            out.push('\n');
        }
        if !saw_mode {
            out.push_str(&pad2);
            out.push_str("auto_tts_mode: ");
            out.push_str(mode);
            out.push('\n');
        }
    }
    if !saw_voice {
        out.push_str(&pad);
        out.push_str("voice:\n");
        out.push_str(&pad2);
        out.push_str("auto_tts: ");
        out.push_str(auto);
        out.push('\n');
        out.push_str(&pad2);
        out.push_str("auto_tts_mode: ");
        out.push_str(mode);
        out.push('\n');
    }
    out
}

fn push_field(out: &mut String, pad2: &str, key: &str, value: &str) {
    if value.is_empty() {
        return;
    }
    out.push_str(pad2);
    out.push_str(key);
    out.push_str(": ");
    out.push_str(&yaml_quoted(value));
    out.push('\n');
}

/// Hermes `tts` + `voice.auto_tts` without echoing the API key.
pub fn tts_from_yaml(yaml: &str) -> TtsSettings {
    let auto_raw = mapping_field(yaml, "voice", "auto_tts");
    let mode = mapping_field(yaml, "voice", "auto_tts_mode");
    let key = mapping_field(yaml, "tts", "api_key");
    TtsSettings {
        provider: mapping_field(yaml, "tts", "provider"),
        auto_tts: matches!(auto_raw.as_str(), "true" | "yes" | "on" | ""),
        auto_tts_mode: if mode.is_empty() { "all".into() } else { mode },
        voice: mapping_field(yaml, "tts", "voice"),
        voice_id: mapping_field(yaml, "tts", "voice_id"),
        model_id: mapping_field(yaml, "tts", "model_id"),
        piper: mapping_field(yaml, "tts", "piper"),
        ref_audio: mapping_field(yaml, "tts", "ref_audio"),
        command: mapping_field(yaml, "tts", "command"),
        has_key: !key.is_empty(),
        api_key: String::new(),
    }
}

pub fn set_tts(yaml: &str, patch: &TtsSettings) -> anyhow::Result<String> {
    let provider = patch.provider.trim();
    anyhow::ensure!(TTS_PROVIDERS.contains(&provider), "invalid tts provider");
    let mode = if patch.auto_tts_mode.trim().is_empty() {
        "all"
    } else {
        patch.auto_tts_mode.trim()
    };
    anyhow::ensure!(
        matches!(mode, "all" | "voice_only"),
        "invalid auto_tts_mode"
    );
    for (label, value) in [
        ("voice", patch.voice.as_str()),
        ("voice_id", patch.voice_id.as_str()),
        ("model_id", patch.model_id.as_str()),
        ("piper", patch.piper.as_str()),
        ("ref_audio", patch.ref_audio.as_str()),
        ("command", patch.command.as_str()),
    ] {
        anyhow::ensure!(scalar_ok(value, 256), "invalid {label}");
    }
    anyhow::ensure!(valid_api_key(&patch.api_key), "invalid api_key");
    let keep_key = mapping_field(yaml, "tts", "api_key");
    let api_key = if patch.api_key.trim().is_empty() {
        keep_key
    } else {
        patch.api_key.trim().to_string()
    };
    let at = mapping_indent(yaml);
    let pad = " ".repeat(at);
    let pad2 = " ".repeat(at + 2);
    let mut block = String::new();
    block.push_str(&pad);
    block.push_str("tts:\n");
    push_field(&mut block, &pad2, "provider", provider);
    push_field(&mut block, &pad2, "voice", patch.voice.trim());
    push_field(&mut block, &pad2, "voice_id", patch.voice_id.trim());
    push_field(&mut block, &pad2, "model_id", patch.model_id.trim());
    push_field(&mut block, &pad2, "piper", patch.piper.trim());
    push_field(&mut block, &pad2, "ref_audio", patch.ref_audio.trim());
    push_field(&mut block, &pad2, "command", patch.command.trim());
    if !api_key.is_empty() {
        block.push_str(&pad2);
        block.push_str("api_key: ");
        block.push_str(&yaml_quoted(&api_key));
        block.push('\n');
    }
    let out = replace_mapping_block(yaml, "tts:", &block);
    Ok(set_voice_auto(&out, patch.auto_tts, mode))
}
