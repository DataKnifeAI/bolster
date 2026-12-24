//! Director chrome + public host contract.
//!
//! The operator serves [`web/director.html`](../../../web/director.html) at
//! [`DIRECTOR_PUBLIC_HOST`] and owns the Service / Ingress for that host.

/// Public director URL host. One label — Traefik default `*.dataknife.net`.
pub const DIRECTOR_PUBLIC_HOST: &str = "bolster.dataknife.net";

pub const DIRECTOR_SERVICE_NAME: &str = "director";

/// Container listen port (operator HTTP).
pub const DIRECTOR_HTTP_PORT: i32 = 8080;

/// Service port Traefik targets.
pub const DIRECTOR_SERVICE_PORT: i32 = 80;

#[cfg(test)]
mod tests {
    use super::*;

    const HTML: &str = include_str!("../../../web/director.html");
    const OPERATOR: &str = include_str!("../../../deploy/nprd-apps/operator.yaml");

    fn html_fn(name: &str) -> &'static str {
        let needle = format!("function {name}(");
        let start = HTML
            .find(&needle)
            .unwrap_or_else(|| panic!("missing {name}"));
        let rest = &HTML[start + needle.len()..];
        let rel_fn = rest.find("\nfunction ");
        let rel_async = rest.find("\nasync function ");
        let rel = match (rel_fn, rel_async) {
            (Some(a), Some(b)) => a.min(b),
            (Some(a), None) => a,
            (None, Some(b)) => b,
            (None, None) => panic!("no next fn after {name}"),
        };
        &HTML[start..start + needle.len() + rel]
    }

    #[test]
    fn public_host_is_bolster_apex() {
        assert_eq!(DIRECTOR_PUBLIC_HOST, "bolster.dataknife.net");
        assert!(!DIRECTOR_PUBLIC_HOST.contains("friday"));
        assert!(!DIRECTOR_PUBLIC_HOST.contains("hermes.dataknife.net"));
        assert!(OPERATOR.contains("name: bolster-operator"));
        assert!(OPERATOR.contains("serviceAccountName: bolster-operator"));
        assert!(OPERATOR.contains("AUTHENTIK_URL"));
        assert!(OPERATOR.contains("name: bolster-authentik"));
        assert!(OPERATOR.contains("optional: true"));
        assert!(OPERATOR.contains("key: AUTHENTIK_URL"));
        assert!(!OPERATOR.contains("https://auth.dataknife.net"));
        assert!(!OPERATOR.contains("BOLSTER_OIDC_USERS"));
        assert!(!OPERATOR.to_ascii_lowercase().contains("friday"));
    }

    #[test]
    fn chrome_is_self_contained_director() {
        assert!(HTML.contains("<title>Bolster · Director</title>"));
        assert!(HTML.contains("data-logout"));
        assert!(HTML.contains("data-signin"));
        assert!(HTML.contains("function logout()"));
        assert!(HTML.contains("function signin()"));
        assert!(HTML.contains("Authentik"));
        assert!(HTML.contains("fetch(\"/api/spaces\""));
        assert!(HTML.contains("fetch(\"/api/workers\""));
        assert!(HTML.contains("credentials: \"same-origin\""));
        assert!(HTML.contains("fetch(\"/api/me\""));
        assert!(HTML.contains("let spaces = []"));
        assert!(!HTML.contains("NOUS-4K2P"));
        assert!(!HTML.contains("inferge-1"));
        assert!(!HTML.contains("throw new Error(\"empty\")"));
        assert!(HTML.contains("method: \"DELETE\""));
        assert!(HTML.contains("/api/spaces/\" + encodeURIComponent(name) + \"/toggle\""));
        assert!(HTML.contains("/api/settings"));
        assert!(HTML.contains("s.web || s.url"));
        assert!(HTML.contains("if (!w) location.href"));
        assert!(
            !HTML.contains("https://hermes.dataknife.net"),
            "Hermes Web is s.web || s.url (hash host), not hardcoded apex"
        );
    }

    #[test]
    fn chrome_uses_hash_host_not_long_slug_dns() {
        assert!(HTML.contains("function hostFor(hash)"));
        assert!(HTML.contains(".hermes.dataknife.net"));
        assert!(HTML.contains("hermes-db121"));
        assert!(HTML.contains("function tlsCell("));
        assert!(HTML.contains("isWorker ? loadWorkers() : loadSpaces()"));
        assert!(HTML.contains("Create Space"));
        assert!(HTML.contains("createBusy"));
        assert!(HTML.contains("Creating space"));
        assert!(HTML.contains("pluspin"));
        assert!(HTML.contains("armSpacesPoll"));
        assert!(HTML.contains("provisionStepLabel"));
        assert!(HTML.contains("inspectTitle"));
        assert!(HTML.contains("p.killable"));
        assert!(HTML.contains("\"Hermes \" + h"));
        assert!(HTML.contains("data-audit=\"${esc(x.name)}\""));
        assert!(HTML.contains("obj.diskCap || t.disk"));
        assert!(!HTML.contains("Hermes - "));
        assert!(!HTML.contains("return s.hash || s.name;"));
        assert!(HTML.contains("function nextHash()"));
        assert!(HTML.contains("space hash collision"));
        assert!(
            !HTML.contains("hermes-db121353fc0292ba"),
            "Ingress DNS label is 5 hex, not the 16-hex Authentik leftover"
        );
        assert!(
            !HTML.contains("hermes-db121.hermes"),
            "host is hash only: db121.hermes.dataknife.net"
        );
    }

    #[test]
    fn chrome_keeps_friday_as_desktop_label_only() {
        for line in HTML.lines() {
            let lower = line.to_ascii_lowercase();
            if !lower.contains("friday") {
                continue;
            }
            assert!(
                lower.contains("label friday")
                    || lower.contains("desktop label")
                    || lower.contains("friday is desktop"),
                "Friday must not appear as backend identity: {line}"
            );
        }
    }

    #[test]
    fn chrome_stop_delete_are_space_or_worker() {
        assert!(HTML.contains("Stop ${label}"));
        assert!(HTML.contains("Delete ${label}"));
        assert!(!HTML.contains("Stop Hermes"));
        assert!(!HTML.contains("Delete Hermes"));
        assert!(HTML.contains("You will lose your data on"));
        assert!(!HTML.contains("your Hermes data"));
        assert!(HTML.contains("This cannot be undone"));
        assert!(HTML.contains("data-size-req"));
        assert!(HTML.contains("class=\"audit-h\""));
        assert!(HTML.contains("function esc("));
        assert!(HTML.contains("s.kind !== \"template\" && (auditFilter"));
        assert!(HTML.contains("No spaces yet"));
        assert!(!HTML.contains("No rows"));
        assert!(HTML.contains("data-sizes class=\"fields\""));
        assert!(HTML.contains("Each size is the hard limit"));
        assert!(HTML.contains("sizes-rule"));
        assert!(HTML.contains("<summary>Template settings</summary>"));
        assert!(HTML.contains("SPACE_STEPS"));
        assert!(HTML.contains("u.cpuHist || []"));
        assert!(HTML.contains("/api/spaces/\" + encodeURIComponent(s.name) + \"/models"));
        assert!(HTML.contains("OpenAI-compatible"));
        assert!(HTML.contains("data-openai-url"));
        assert!(HTML.contains("/models/probe"));
        assert!(!HTML.contains("Request space"));
        assert!(HTML.contains("function patchLive"));
        assert!(HTML.contains("function histPctCap"));
        assert!(HTML.contains("spark(values, histPctCap())"));
        assert!(HTML.contains("function sparkSample"));
        assert!(HTML.contains("function qtyGi"));
        assert!(HTML.contains("data-cap="));
        assert!(HTML.contains("obj.mem || t.mem"));
        assert!(HTML.contains("function resetModel"));
        assert!(HTML.contains("function heads(force)"));
        assert!(!HTML.contains("aria-label=\"Hermes Desktop\""));
    }

    #[test]
    fn chrome_hermes_update_is_latest_at_create() {
        assert!(HTML.contains("function resolveHermes()"));
        assert!(HTML.contains("function hermesSelect()"));
        assert!(HTML.contains("!tags.includes(hermesChannel)"));
        assert!(HTML.contains("data-image"));
        assert!(HTML.contains("IMAGE_STEPS"));
        assert!(HTML.contains("ic.get"));
        assert!(HTML.contains("<span class=\"tag\">update available</span>"));
        assert!(HTML.contains("/api/spaces/\" + encodeURIComponent(name) + \"/image\""));
        assert!(HTML.contains("/api/updates/roll"));
        assert!(HTML.contains("data-image-all-ask"));
        assert!(!HTML.contains("const MOCK"));
        assert!(!HTML.contains("MOCK_SEED"));
        assert!(!HTML.contains("requestSpaceDemo"));
        assert!(HTML.contains("function upgradePanel"));
        assert!(HTML.contains("function patchUpgrade"));
        assert!(HTML.contains("/assets/hermes-girl-panel.mp4"));
        assert!(HTML.contains("upgrade-mascot"));
        assert!(HTML.contains("Unleash Hermes"));
        assert!(HTML.contains("/assets/hermes-girl-bench.mp4"));
        assert!(HTML.contains("/assets/hermes-girl-snap.mp4"));
        assert!(HTML.contains("/api/me"));
        assert!(HTML.contains("/auth/login"));
        assert!(HTML.contains("function startSso"));
        assert!(HTML.contains("function afterSnap"));
        assert!(HTML.contains("startSso();"));
        assert!(HTML.contains("f.src = \"/auth/login\""));
        assert!(HTML.contains("if (signedIn) { finishAuthed(); return; }"));
        assert!(HTML.contains("location.href = \"/auth/login\""));
        assert!(!HTML.contains("function ssoFramedIdp"));
        assert!(!HTML.contains("let signedIn = true;"));
        assert!(!HTML.contains("const me = \"lee\";"));
    }

    #[test]
    fn chrome_phone_is_list_then_inspect() {
        assert!(HTML.contains("viewport-fit=cover"));
        assert!(HTML.contains("class=\"dock\""));
        assert!(HTML.contains("html.phone-inspect"));
        assert!(HTML.contains("data-back"));
        assert!(HTML.contains("overflow-x: clip"));
        assert!(HTML.contains("\"back plus title who\""));
        assert!(HTML.contains(".who .tag { display: none; }"));
        assert!(HTML.contains("class=\"audit-tools\""));
        assert!(HTML.contains("class=\"audit-req\""));
        assert!(HTML.contains("s ? inspect(s, true)"));
        assert!(HTML.contains("data-audit=\"${esc(x.name)}\""));
        assert!(HTML.contains("data-for=\"${s ? s.name : \"\"}\""));
        assert!(!HTML.contains("data-for=\"${s ? esc(s.name)"));
        assert!(!HTML.contains("data-audit=\"${x.name}\""));
        assert!(!HTML.contains("class=\"audit-table\""));
        assert!(!HTML.contains("const MOCK"));
        assert!(!HTML.contains("MOCK_SEED"));
    }

    #[test]
    fn chrome_reset_hermes() {
        assert!(HTML.contains("function extraSpaces()"));
        assert!(HTML.contains("const list = mine();"));
        assert!(HTML.contains("const pick = mine();"));
        assert!(!HTML.contains("isAdmin ? extraSpaces() : mine()"));
        assert!(HTML.contains("Reset Hermes"));
        assert!(HTML.contains("aria-label=\"Reset Hermes\""));
        assert!(HTML.contains("${ic.reset}"));
        assert!(HTML.contains("data-reset"));
        assert!(HTML.contains("function confirmReset"));
        assert!(HTML.contains("function resetModel"));
        assert!(HTML.contains("JSON.stringify({ model: \"-\", provider: \"\" })"));
        assert!(HTML.contains("Restores clone-template"));
        assert!(!HTML.contains("Reset Model"));
        assert!(!HTML.contains("${modelSelect(s)}"));
        assert!(!HTML.contains("mineIt || admin ? advanced(s)"));
        assert!(!HTML.contains("mineIt || admin ? ttsPanel"));
        assert!(!HTML.contains("data-tab=\"models\""));
        assert!(!HTML.contains("function modelSpaces()"));
        assert!(!HTML.contains("const list = modelSpaces();"));
        assert!(!HTML.contains("This space only."));
        assert!(!HTML.contains("data-detach"));
        assert!(!HTML.contains("from template"));
        assert!(!HTML.contains("function patchModels"));
        assert!(!HTML.contains("Attach one on Models"));
        assert!(!HTML.contains("Common Desktop settings"));
        assert!(!HTML.contains("const MOCK"));
    }

    #[test]
    fn chrome_inspect_drops_tts_and_advanced() {
        assert!(!HTML.contains("<summary>TTS</summary>"));
        assert!(!HTML.contains("<summary>Advanced</summary>"));
        assert!(!HTML.contains("data-tts="));
        assert!(!HTML.contains("function ttsPanel("));
        assert!(!HTML.contains("function saveTts("));
        assert!(!HTML.contains("data-tts-pick"));
        assert!(!HTML.contains("aria-label=\"Save TTS\""));
        assert!(!HTML.contains("aria-label=\"Save config\""));
        assert!(!HTML.contains("<label>Personality</label>"));
        assert!(!HTML.contains("defaultTts"));
        assert!(HTML.contains("function sizeSelect(s)"));
        assert!(HTML.contains("select[data-admin-size]"));
        assert!(HTML.contains("${admin ? sizeSelect(s) : \"\"}"));
        assert!(!HTML.contains("${admin ? sizeControls(s, true) : \"\"}"));
        assert!(!HTML.contains("const MOCK"));
        assert!(!HTML.contains("MOCK_SEED"));
    }

    #[test]
    fn chrome_inspect_drops_tts_preview() {
        assert!(!HTML.contains("data-tts-preview"));
        assert!(!HTML.contains("function previewTts("));
        assert!(!HTML.contains("Preview voice"));
        assert!(!HTML.contains("/tts/preview"));
        assert!(!HTML.contains("Stop preview"));
        assert!(!HTML.contains("classList.add(\"busy\")"));
    }

    #[test]
    fn chrome_start_and_upgrade_reuse_mascot() {
        assert!(HTML.contains("function markRestarting"));
        assert!(HTML.contains("const updatingMode = {}"));
        assert!(HTML.contains("updatingMode[name] = \"restart\""));
        assert!(HTML.contains("const RESTART_STEPS"));
        assert!(HTML.contains("function updateSteps"));
        assert!(HTML.contains("obj._mode === \"restart\""));
        assert!(HTML.contains("<span class=\"to\">Restart</span>"));
        assert!(HTML.contains("if (s.phase === \"stopped\") markRestarting(name)"));
        assert!(HTML.contains("function isFirstCreate"));
        assert!(HTML.contains("s.updating ? \"\" : `<div class=\"actions\">"));
        assert!(HTML.contains("w.updating ? \"\" : `<div class=\"actions\">"));
        assert!(HTML.contains(
            "s.updating || s.phase === \"provisioning\" ? \"\" : (mineIt || admin ? usagePanel(s)"
        ));
        assert!(HTML.contains(
            "w.updating || w.phase === \"provisioning\" ? \"\" : `<div class=\"stats\">"
        ));
        assert!(HTML.contains(".btn.primary.icon.busy svg { animation: pluspin"));
        assert!(!HTML.contains(".btn.icon.busy svg { animation: pluspin"));
        assert!(!HTML.contains("class=\"btn icon busy\""));
        assert!(HTML.contains("const steps = updateSteps(obj)"));
        assert!(!HTML.contains("const MOCK"));
        assert!(!HTML.contains("MOCK_SEED"));
        assert!(!HTML.contains("MOCK_PLAY"));
    }

    #[test]
    fn chrome_upgrade_is_mascot_and_phase() {
        assert!(
            !HTML.contains("window.MOCK"),
            "product director must not ship mock replay"
        );
        let panel = html_fn("upgradePanel");
        assert!(
            panel.contains("${hermesMascot()}"),
            "upgrade keeps the mascot"
        );
        assert!(
            panel.contains("upgrade-status"),
            "upgrade status is the current phase line"
        );
        assert!(!panel.contains("upgrade-track"), "no fill bar on upgrade");
        assert!(!panel.contains("<ol"), "no step bullets on upgrade");
        assert!(
            HTML.contains(
                r#"root.querySelectorAll(".progress, ol.steps, .upgrade-track").forEach(n => n.remove());"#
            ),
            "patchUpgrade strips leftover create chrome and the old track"
        );
        assert!(
            HTML.contains(
                r#"const IMAGE_STEPS = ["Pull image", "Restart instance", "Health check"];"#
            ),
            "upgrade phases stay Pull image → Restart instance → Health check"
        );
        assert!(
            HTML.contains(r#"const RESTART_STEPS = ["Start instance", "Health check"];"#),
            "restart skips pull"
        );
    }

    #[test]
    fn chrome_create_bar_is_first_create_only() {
        assert!(HTML.contains("function isFirstCreate"));
        assert!(HTML.contains("function noteReady"));
        assert!(HTML.contains("const seenReady"));
        assert!(HTML.contains("if (!obj || !isFirstCreate(obj)) return \"\";"));
        assert!(HTML.contains(
            r#"${s.updating ? upgradePanel(s) : isFirstCreate(s) ? provisionPanel(s, SPACE_STEPS) : ""}"#
        ));
        assert!(HTML.contains(
            r#"${w.updating ? upgradePanel(w) : isFirstCreate(w) ? provisionPanel(w, WORKER_STEPS) : ""}"#
        ));
        assert!(
            HTML.contains("return spaces.some(s => s.kind !== \"template\" && isFirstCreate(s));")
        );
        assert!(HTML.contains("if (!isFirstCreate(obj)) return;"));
        assert!(!HTML.contains("window.MOCK"));
        assert!(!HTML.contains("MOCK_TIME_SCALE"));
    }

    #[test]
    fn chrome_audit_patches_upgrade_in_place() {
        assert!(
            !HTML.contains("if (on.id === \"audit\") { renderAudit(); return; }"),
            "audit must patch upgrade in place, not remount"
        );
        assert!(HTML.contains("if (on.id === \"audit\") {"));
        assert!(HTML.contains("patchList(on, rows, auditPick, \"data-audit\""));
        assert!(HTML.contains("data-for=\"${s ? s.name : \"\"}\""));
        assert!(!HTML.contains("data-for=\"${s ? esc(s.name)"));
        assert!(HTML.contains("listEl.dataset.names = namesKey(rows);"));
        assert!(HTML.contains("if (s) applyUpdating(s);"));
        assert!(!HTML.contains("age > 90000"));
        assert!(HTML.contains("function restoreMs(obj)"));
        assert!(HTML.contains("if (vid && vid.paused) vid.play()"));
        assert!(!HTML.contains("window.MOCK"));
    }
}
