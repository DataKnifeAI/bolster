//! In-pod disk/net sidecar. Bind is cluster-internal; Ingress stays 9120.
//!
//! `GET /stats` reports this container's `/opt/data` (statvfs) and non-loopback
//! `/proc/net/dev` counters. Director scrapes `http://{name}.{ns}.svc:9121`.

use std::net::SocketAddr;

use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::get;
use axum::{Json, Router};
use serde::Serialize;

pub const STATS_CONTAINER: &str = "stats";
pub const STATS_PORT: i32 = 9121;
pub const STATS_PULL_SECRET: &str = "harbor-registry-secret";
pub const DEFAULT_STATS_IMAGE: &str = "harbor.dataknife.net/library/bolster-operator:latest";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Stats {
    disk_used: u64,
    disk_cap: u64,
    rx_bytes: u64,
    tx_bytes: u64,
}

pub async fn run() -> anyhow::Result<()> {
    let bind =
        std::env::var("BOLSTER_STATS_BIND").unwrap_or_else(|_| format!("0.0.0.0:{STATS_PORT}"));
    let addr: SocketAddr = bind.parse()?;
    tracing::info!(%addr, "space stats sidecar");
    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, router()).await?;
    Ok(())
}

fn router() -> Router {
    Router::new().route("/stats", get(stats_get))
}

async fn stats_get() -> impl IntoResponse {
    let dir = std::env::var("BOLSTER_STATS_DIR").unwrap_or_else(|_| "/opt/data".into());
    if dir.contains("..") || !dir.starts_with('/') {
        return (StatusCode::INTERNAL_SERVER_ERROR, Json(Stats::empty())).into_response();
    }
    let (disk_used, disk_cap) = disk_bytes(&dir).unwrap_or((0, 0));
    let (rx_bytes, tx_bytes) = net_bytes().unwrap_or((0, 0));
    Json(Stats {
        disk_used,
        disk_cap,
        rx_bytes,
        tx_bytes,
    })
    .into_response()
}

impl Stats {
    fn empty() -> Self {
        Self {
            disk_used: 0,
            disk_cap: 0,
            rx_bytes: 0,
            tx_bytes: 0,
        }
    }
}

fn disk_bytes(path: &str) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        let c = std::ffi::CString::new(path).ok()?;
        let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
            return None;
        }
        let fr = s.f_frsize as u64;
        if fr == 0 {
            return None;
        }
        let cap = (s.f_blocks as u64).saturating_mul(fr);
        let used = (s.f_blocks as u64)
            .saturating_sub(s.f_bfree as u64)
            .saturating_mul(fr);
        Some((used, cap))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

fn net_bytes() -> Option<(u64, u64)> {
    let text = std::fs::read_to_string("/proc/net/dev").ok()?;
    Some(parse_net_dev(&text))
}

pub fn parse_net_dev(text: &str) -> (u64, u64) {
    let mut rx = 0u64;
    let mut tx = 0u64;
    for line in text.lines() {
        let line = line.trim();
        let Some((iface, rest)) = line.split_once(':') else {
            continue;
        };
        if iface.trim() == "lo" {
            continue;
        }
        let mut nums = rest.split_whitespace();
        let Some(r) = nums.next().and_then(|s| s.parse::<u64>().ok()) else {
            continue;
        };
        let Some(t) = nums.nth(7).and_then(|s| s.parse::<u64>().ok()) else {
            continue;
        };
        rx = rx.saturating_add(r);
        tx = tx.saturating_add(t);
    }
    (rx, tx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_net_dev_skips_lo_and_sums_eth() {
        let text = "\
Inter-|   Receive                                                |  Transmit
 face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed
    lo: 100 1 0 0 0 0 0 0 100 1 0 0 0 0 0 0
  eth0: 11118090 10 0 0 0 0 0 0 3574796 8 0 0 0 0 0 0
";
        assert_eq!(parse_net_dev(text), (11118090, 3574796));
    }
}
