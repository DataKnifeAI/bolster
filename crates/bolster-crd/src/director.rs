//! Director chrome contract.
//!
//! `web/director.html` is the approved UI. HTTP serving is a later wave.

#[cfg(test)]
mod tests {
    const HTML: &str = include_str!("../../../web/director.html");

    #[test]
    fn chrome_is_self_contained_director() {
        assert!(HTML.contains("<title>Bolster · Director</title>"));
        assert!(HTML.contains("data-logout"));
        assert!(HTML.contains("data-signin"));
        assert!(HTML.contains("function logout()"));
        assert!(HTML.contains("function signin()"));
        assert!(HTML.contains("Authentik"));
    }

    #[test]
    fn chrome_uses_hash_host_not_long_slug_dns() {
        assert!(HTML.contains("function hostFor(hash)"));
        assert!(HTML.contains(".hermes.dataknife.net"));
        assert!(HTML.contains("hermes-db121"));
        assert!(HTML.contains("DNS-01"));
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
}
