//! Nested-host TLS contract.
//!
//! One Let's Encrypt DNS-01 Certificate `*.hermes.dataknife.net`. Per-space
//! Ingress host is the 5-hex hash only. Overlay GitOps does not publish
//! apex `hermes.dataknife.net`; director Request space owns that Ingress.

use crate::{AgentRef, SPACE_INGRESS_WILDCARD};

/// nprd ClusterIssuer (Cloudflare DNS-01, zone `dataknife.net`).
pub const TLS_CLUSTER_ISSUER: &str = "letsencrypt-dns01";

pub const TLS_CERTIFICATE_NAME: &str = "wildcard-hermes-dataknife-net";

pub const TLS_SECRET_NAME: &str = "wildcard-hermes-dataknife-net-tls";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WildcardTls {
    pub certificate_name: &'static str,
    pub secret_name: &'static str,
    pub issuer: &'static str,
    pub issuer_kind: &'static str,
    pub dns_names: &'static [&'static str],
}

/// Operator-owned wildcard. Does not cover apex `hermes.dataknife.net`.
pub fn wildcard_tls() -> WildcardTls {
    WildcardTls {
        certificate_name: TLS_CERTIFICATE_NAME,
        secret_name: TLS_SECRET_NAME,
        issuer: TLS_CLUSTER_ISSUER,
        issuer_kind: "ClusterIssuer",
        dns_names: &["hermes.dataknife.net", SPACE_INGRESS_WILDCARD],
    }
}

/// Slice 0 nested host after the Certificate is Ready.
pub fn space_ingress_tls_secret(_agent: AgentRef<'_>) -> &'static str {
    TLS_SECRET_NAME
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{space_ingress_host, AgentRef};

    const CERT: &str = include_str!("../../../deploy/nprd-apps/certificate.yaml");
    const KUSTOMIZE: &str = include_str!("../../../deploy/nprd-apps/kustomization.yaml");

    const GATEWAY: AgentRef<'static> = AgentRef {
        cluster: "nprd-apps",
        namespace: "hermes",
        name: "gateway",
    };

    #[test]
    fn overlay_certificate_is_nested_wildcard_dns01() {
        let tls = wildcard_tls();
        assert_eq!(
            tls.dns_names,
            &["hermes.dataknife.net", "*.hermes.dataknife.net"]
        );
        assert_eq!(tls.issuer, "letsencrypt-dns01");
        assert_eq!(tls.issuer_kind, "ClusterIssuer");
        assert!(CERT.contains("kind: Certificate"));
        assert!(CERT.contains("name: wildcard-hermes-dataknife-net"));
        assert!(CERT.contains("secretName: wildcard-hermes-dataknife-net-tls"));
        assert!(CERT.contains("- hermes.dataknife.net"));
        assert!(CERT.contains("- \"*.hermes.dataknife.net\""));
        assert!(
            !CERT.contains("commonName:"),
            "wildcard belongs in dnsNames (SAN), not CN"
        );
        assert!(CERT.contains("name: letsencrypt-dns01"));
        assert!(CERT.contains("kind: ClusterIssuer"));
        assert!(
            !CERT.contains("\"*.dataknife.net\""),
            "nested wildcard, not the one-label *.dataknife.net cert"
        );
        assert!(!CERT.to_ascii_lowercase().contains("friday"));
    }

    #[test]
    fn overlay_does_not_publish_slice0_ingress() {
        assert_eq!(space_ingress_host(GATEWAY), "db121.hermes.dataknife.net");
        assert_eq!(space_ingress_tls_secret(GATEWAY), TLS_SECRET_NAME);
        assert!(
            !KUSTOMIZE.contains("ingress.yaml"),
            "Slice 0 overlay must not republish hermes.dataknife.net"
        );
        assert!(!CERT.to_ascii_lowercase().contains("friday"));
    }
}
