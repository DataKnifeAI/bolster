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

fn push_nested(out: &mut String, pad2: &str, pad3: &str, name: &str, fields: &[(&str, &str)]) {
    if fields.iter().all(|(_, v)| v.is_empty()) {
        return;
    }
    out.push_str(pad2);
    out.push_str(name);
    out.push_str(":\n");
    for (key, value) in fields {
        push_field(out, pad3, key, value);
    }
}

/// Hermes process env names. Not `tts.api_key` (Hermes ignores that field).
pub fn tts_env_name(provider: &str) -> Option<&'static str> {
    match provider {
        "elevenlabs" => Some("ELEVENLABS_API_KEY"),
        "xai" => Some("XAI_API_KEY"),
        _ => None,
    }
}

/// Stamp `{name}-config` data with the Hermes env key. Empty patch keeps an
/// existing ConfigMap key (returns None). Leftover yaml `tts.api_key` migrates.
pub fn tts_cm_env(
    patch: &TtsSettings,
    yaml_before: &str,
    data: Option<&std::collections::BTreeMap<String, String>>,
) -> Option<(String, String)> {
    let name = tts_env_name(patch.provider.trim())?.to_string();
    let from_patch = patch.api_key.trim();
    if !from_patch.is_empty() {
        return Some((name, from_patch.to_string()));
    }
    if data
        .and_then(|d| d.get(&name))
        .is_some_and(|s| !s.is_empty())
    {
        return None;
    }
    let leftover = mapping_field(yaml_before, "tts", "api_key");
    if leftover.is_empty() {
        None
    } else {
        Some((name, leftover))
    }
}

pub fn tts_view(
    yaml: &str,
    data: Option<&std::collections::BTreeMap<String, String>>,
) -> TtsSettings {
    let mut t = tts_from_yaml(yaml);
    if t.has_key {
        return t;
    }
    if let Some(name) = tts_env_name(&t.provider) {
        t.has_key = data
            .and_then(|d| d.get(name))
            .is_some_and(|s| !s.is_empty());
    }
    t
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
        voice: first_nonempty(&[
            mapping_field(yaml, "edge", "voice"),
            mapping_field(yaml, "tts", "voice"),
        ]),
        voice_id: first_nonempty(&[
            mapping_field(yaml, "elevenlabs", "voice_id"),
            mapping_field(yaml, "xai", "voice_id"),
            mapping_field(yaml, "tts", "voice_id"),
        ]),
        model_id: first_nonempty(&[
            mapping_field(yaml, "elevenlabs", "model_id"),
            mapping_field(yaml, "tts", "model_id"),
        ]),
        piper: mapping_field(yaml, "tts", "piper"),
        ref_audio: mapping_field(yaml, "tts", "ref_audio"),
        command: mapping_field(yaml, "tts", "command"),
        has_key: !key.is_empty(),
        api_key: String::new(),
    }
}

fn first_nonempty(parts: &[String]) -> String {
    parts
        .iter()
        .find(|s| !s.is_empty())
        .cloned()
        .unwrap_or_default()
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
    let at = mapping_indent(yaml);
    let pad = " ".repeat(at);
    let pad2 = " ".repeat(at + 2);
    let pad3 = " ".repeat(at + 4);
    let mut block = String::new();
    block.push_str(&pad);
    block.push_str("tts:\n");
    push_field(&mut block, &pad2, "provider", provider);
    match provider {
        "elevenlabs" => push_nested(
            &mut block,
            &pad2,
            &pad3,
            "elevenlabs",
            &[
                ("voice_id", patch.voice_id.trim()),
                ("model_id", patch.model_id.trim()),
            ],
        ),
        "xai" => push_nested(
            &mut block,
            &pad2,
            &pad3,
            "xai",
            &[("voice_id", patch.voice_id.trim())],
        ),
        "edge" => push_nested(
            &mut block,
            &pad2,
            &pad3,
            "edge",
            &[("voice", patch.voice.trim())],
        ),
        "piper" => push_field(&mut block, &pad2, "piper", patch.piper.trim()),
        "neutts" => push_field(&mut block, &pad2, "ref_audio", patch.ref_audio.trim()),
        "command" => push_field(&mut block, &pad2, "command", patch.command.trim()),
        _ => {}
    }
    let out = replace_mapping_block(yaml, "tts:", &block);
    Ok(set_voice_auto(&out, patch.auto_tts, mode))
}

const PREVIEW_SAMPLE: &str = "This is a preview of this space's voice.";

fn valid_edge_voice(voice: &str) -> bool {
    (8..=64).contains(&voice.len())
        && voice
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && voice.ends_with("Neural")
}

pub fn preview_plan(patch: &TtsSettings) -> anyhow::Result<(String, String)> {
    let provider = patch.provider.trim();
    anyhow::ensure!(
        provider == "edge",
        "preview uses Edge · live would call {provider}"
    );
    anyhow::ensure!(valid_edge_voice(&patch.voice), "invalid voice");
    Ok((patch.voice.clone(), PREVIEW_SAMPLE.to_string()))
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

pub fn edge_preview_ssml(voice: &str, text: &str) -> String {
    format!(
        "<speak version='1.0' xmlns='http://www.w3.org/2001/10/synthesis' xml:lang='en-US'><voice name='{}'>{}</voice></speak>",
        xml_escape(voice),
        xml_escape(text)
    )
}

fn conn_id() -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
            .to_le_bytes(),
    );
    let hex = format!("{:x}", h.finalize());
    hex[..32].to_string()
}

pub async fn preview_edge(voice: &str, text: &str) -> anyhow::Result<Vec<u8>> {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    use tokio_tungstenite::tungstenite::Message;

    anyhow::ensure!(valid_edge_voice(voice), "invalid voice");
    let token = super::edge_gec::edge_client_token();
    let gec = super::edge_gec::generate_sec_ms_gec();
    let cid = conn_id();
    let url = format!(
        "wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1?TrustedClientToken={token}&Sec-MS-GEC={gec}&Sec-MS-GEC-Version=2-143.0.3650.75&ConnectionId={cid}"
    );
    let mut req = url.into_client_request()?;
    let headers = req.headers_mut();
    headers.insert(
        "Origin",
        "chrome-extension://jdiccldimpdaibmpdkjnbmckianbfold".parse()?,
    );
    headers.insert(
        "User-Agent",
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36 Edg/143.0.0.0".parse()?,
    );
    headers.insert("Pragma", "no-cache".parse()?);
    headers.insert("Cache-Control", "no-cache".parse()?);
    headers.insert("Accept-Language", "en-US,en;q=0.9".parse()?);
    headers.insert("Cookie", format!("muid={};", cid.to_uppercase()).parse()?);
    let (mut ws, _) = tokio_tungstenite::connect_async(req).await?;
    let ts = "2026-01-01T00:00:00.000Z";
    let cfg = format!(
        "X-Timestamp:{ts}\r\nContent-Type:application/json; charset=utf-8\r\nPath:speech.config\r\n\r\n{{\"context\":{{\"synthesis\":{{\"audio\":{{\"metadataoptions\":{{\"sentenceBoundary\":\"false\",\"wordBoundary\":\"false\"}},\"outputFormat\":\"audio-24khz-48kbitrate-mono-mp3\"}}}}}}}}"
    );
    ws.send(Message::Text(cfg.into())).await?;
    let ssml = edge_preview_ssml(voice, text);
    let speak = format!(
        "X-RequestId:{cid}\r\nContent-Type:application/ssml+xml\r\nX-Timestamp:{ts}\r\nPath:ssml\r\n\r\n{ssml}"
    );
    ws.send(Message::Text(speak.into())).await?;
    let mut audio = Vec::new();
    let deadline = tokio::time::Instant::now() + tokio::time::Duration::from_secs(15);
    loop {
        let next = tokio::time::timeout_at(deadline, ws.next())
            .await
            .map_err(|_| anyhow::anyhow!("preview timed out"))?;
        let Some(msg) = next else {
            break;
        };
        match msg? {
            Message::Binary(buf) => {
                if let Some(chunk) = take_audio_frame(&buf) {
                    audio.extend_from_slice(chunk);
                }
            }
            Message::Text(t) => {
                if t.contains("Path:turn.end") {
                    break;
                }
            }
            Message::Close(_) => break,
            _ => {}
        }
    }
    let _ = ws.close(None).await;
    anyhow::ensure!(!audio.is_empty(), "preview returned no audio");
    Ok(audio)
}

fn take_audio_frame(buf: &[u8]) -> Option<&[u8]> {
    if buf.len() < 2 {
        return None;
    }
    let header_len = u16::from_be_bytes([buf[0], buf[1]]) as usize;
    let start = 2usize.checked_add(header_len)?;
    if start < buf.len() {
        Some(&buf[start..])
    } else {
        None
    }
}

#[cfg(test)]
mod preview_tests {
    use super::*;

    #[test]
    fn preview_plan_accepts_edge_neural_and_default_text() {
        let patch = TtsSettings {
            provider: "edge".into(),
            voice: "en-US-AriaNeural".into(),
            ..Default::default()
        };
        let (voice, text) = preview_plan(&patch).unwrap();
        assert_eq!(voice, "en-US-AriaNeural");
        assert!(text.contains("preview"));
        assert!(text.len() <= 200);
    }

    #[test]
    fn preview_plan_rejects_non_edge_and_bad_voice() {
        let mut patch = TtsSettings {
            provider: "elevenlabs".into(),
            voice: "en-US-AriaNeural".into(),
            ..Default::default()
        };
        let err = preview_plan(&patch).unwrap_err().to_string();
        assert!(err.contains("elevenlabs"));
        patch.provider = "edge".into();
        patch.voice = "en-US-AriaNeural\n".into();
        assert!(preview_plan(&patch).is_err());
        patch.voice = "not a voice".into();
        assert!(preview_plan(&patch).is_err());
        patch.voice = "".into();
        assert!(preview_plan(&patch).is_err());
    }

    #[tokio::test]
    #[ignore]
    async fn preview_edge_live_aria() {
        let bytes = preview_edge("en-US-AriaNeural", PREVIEW_SAMPLE)
            .await
            .expect("edge");
        assert!(bytes.len() > 200, "len={}", bytes.len());
    }

    #[test]
    fn edge_preview_ssml_escapes_text() {
        let ssml = edge_preview_ssml("en-IE-EmilyNeural", "a <b> & c");
        assert!(ssml.contains("en-IE-EmilyNeural"));
        assert!(ssml.contains("&lt;b&gt;"));
        assert!(ssml.contains("&amp;"));
        assert!(!ssml.contains("<b>"));
    }

    #[test]
    fn take_audio_frame_skips_header() {
        let mut buf = vec![0, 4, b'P', b'a', b't', b'h', b'I', b'D', b'3'];
        assert_eq!(take_audio_frame(&buf), Some(b"ID3".as_slice()));
        buf = vec![0, 4, b'P', b'a', b't', b'h'];
        assert_eq!(take_audio_frame(&buf), None);
        assert_eq!(take_audio_frame(&[0]), None);
    }
}
