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

    #[test]
    fn public_host_is_bolster_apex() {
        assert_eq!(DIRECTOR_PUBLIC_HOST, "bolster.dataknife.net");
        assert!(!DIRECTOR_PUBLIC_HOST.contains("friday"));
        assert!(!DIRECTOR_PUBLIC_HOST.contains("hermes.dataknife.net"));
        assert!(OPERATOR.contains("name: bolster-operator"));
        assert!(OPERATOR.contains("serviceAccountName: bolster-operator"));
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
        assert!(HTML.contains("fetch(\"/api/spaces\")"));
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
