//! In-pod disk/net sidecar. Bind is cluster-internal; Ingress stays 9120.
//!
//! `GET /stats` reports this container's `/opt/data` (statvfs), non-loopback
//! `/proc/net/dev` counters, and a capped `/proc` process list (needs
//! `shareProcessNamespace` so the sidecar sees the Hermes container). Director
//! scrapes `http://{name}.{ns}.svc:9121`.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::get;
use axum::{Json, Router};
use serde::Serialize;

pub const STATS_CONTAINER: &str = "stats";
pub const STATS_PORT: i32 = 9121;
pub const STATS_PULL_SECRET: &str = "harbor-registry-secret";

const PROC_CAP: usize = 16;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Stats {
    disk_used: u64,
    disk_cap: u64,
    rx_bytes: u64,
    tx_bytes: u64,
    procs: Vec<ProcView>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ProcView {
    id: String,
    kind: String,
    name: String,
    cpu: String,
    mem: String,
    age: String,
}

struct CpuSnap {
    ticks: u64,
    at: Instant,
}

static CPU_PREV: LazyLock<Mutex<HashMap<i32, CpuSnap>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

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
        procs: list_procs(),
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
            procs: Vec::new(),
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

fn list_procs() -> Vec<ProcView> {
    #[cfg(unix)]
    {
        list_procs_from("/proc")
    }
    #[cfg(not(unix))]
    {
        Vec::new()
    }
}

fn list_procs_from(root: &str) -> Vec<ProcView> {
    let self_pid = std::process::id() as i32;
    let clk = clk_tck();
    let page = page_size();
    let uptime = proc_uptime(root).unwrap_or(0.0);
    let Ok(rd) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut out: Vec<(u64, ProcView)> = Vec::new();
    let now = Instant::now();
    let mut prev = CPU_PREV.lock().unwrap_or_else(|e| e.into_inner());
    let mut seen = Vec::new();
    for ent in rd.flatten() {
        let name = ent.file_name();
        let Some(pid) = name.to_str().and_then(|s| s.parse::<i32>().ok()) else {
            continue;
        };
        if pid <= 1 || pid == self_pid {
            continue;
        }
        let dir = ent.path();
        let Ok(stat) = std::fs::read_to_string(dir.join("stat")) else {
            continue;
        };
        let Some(p) = parse_proc_stat(&stat) else {
            continue;
        };
        if skip_comm(&p.comm) {
            continue;
        }
        let cmdline = std::fs::read(dir.join("cmdline")).unwrap_or_default();
        if cmdline.is_empty() {
            continue;
        }
        let cmd = decode_cmdline(&cmdline);
        let ticks = p.utime.saturating_add(p.stime);
        let cpu = cpu_pct(&mut prev, p.pid, ticks, now, clk);
        seen.push(p.pid);
        let start_secs = (p.starttime as f64) / clk as f64;
        let age_secs = uptime.max(start_secs) - start_secs;
        out.push((
            p.rss.saturating_mul(page),
            ProcView {
                id: p.pid.to_string(),
                kind: proc_kind(&p.comm, &cmd).into(),
                name: display_proc_name(&p.comm, &cmd),
                cpu,
                mem: format_rss(p.rss, page),
                age: format_age(age_secs as u64),
            },
        ));
    }
    prev.retain(|pid, _| seen.contains(pid));
    drop(prev);
    out.sort_by_key(|a| std::cmp::Reverse(a.0));
    out.truncate(PROC_CAP);
    out.into_iter().map(|(_, p)| p).collect()
}

pub struct ParsedProc {
    pub pid: i32,
    pub comm: String,
    pub utime: u64,
    pub stime: u64,
    pub starttime: u64,
    pub rss: u64,
}

pub fn parse_proc_stat(line: &str) -> Option<ParsedProc> {
    let start = line.find('(')?;
    let end = line.rfind(')')?;
    if end <= start {
        return None;
    }
    let pid = line[..start].trim().parse().ok()?;
    let comm = line[start + 1..end].to_string();
    let rest: Vec<&str> = line[end + 1..].split_whitespace().collect();
    Some(ParsedProc {
        pid,
        comm,
        utime: rest.get(11)?.parse().ok()?,
        stime: rest.get(12)?.parse().ok()?,
        starttime: rest.get(19)?.parse().ok()?,
        rss: rest.get(21)?.parse().ok()?,
    })
}

pub fn skip_comm(comm: &str) -> bool {
    matches!(
        comm,
        "pause" | "catatonit" | "stats" | "bolster-operator" | "kthreadd" | "kube-pause"
    )
}

pub fn proc_kind(comm: &str, cmdline: &str) -> &'static str {
    let blob = format!("{comm} {cmdline}").to_ascii_lowercase();
    if blob.contains("hermes") || blob.contains("gateway") {
        "hermes"
    } else {
        "proc"
    }
}

fn display_proc_name(comm: &str, cmdline: &str) -> String {
    let first = cmdline.split_whitespace().next().unwrap_or("");
    let base = std::path::Path::new(first)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(comm);
    let mut s = base.to_string();
    let mut n = 48.min(s.len());
    while n > 0 && !s.is_char_boundary(n) {
        n -= 1;
    }
    s.truncate(n);
    if s.is_empty() {
        comm.chars().take(48).collect()
    } else {
        s
    }
}

fn decode_cmdline(raw: &[u8]) -> String {
    let mut out = String::new();
    for part in raw.split(|b| *b == 0) {
        if part.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&String::from_utf8_lossy(part));
        if out.len() > 160 {
            let mut n = 160.min(out.len());
            while n > 0 && !out.is_char_boundary(n) {
                n -= 1;
            }
            out.truncate(n);
            break;
        }
    }
    out
}

fn cpu_pct(
    prev: &mut HashMap<i32, CpuSnap>,
    pid: i32,
    ticks: u64,
    now: Instant,
    clk: u64,
) -> String {
    let pct = if let Some(old) = prev.get(&pid) {
        let dt = now.saturating_duration_since(old.at).as_secs_f64();
        if dt >= 0.2 && clk > 0 {
            let d = ticks.saturating_sub(old.ticks) as f64 / clk as f64;
            ((d / dt) * 100.0).clamp(0.0, 999.0).round() as u64
        } else {
            0
        }
    } else {
        0
    };
    prev.insert(pid, CpuSnap { ticks, at: now });
    format!("{pct}%")
}

pub fn format_rss(pages: u64, page: u64) -> String {
    format_bytes(pages.saturating_mul(page))
}

pub fn format_age(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m", secs / 60)
    } else if secs < 86400 {
        format!("{}h", secs / 3600)
    } else {
        format!("{}d", secs / 86400)
    }
}

fn format_bytes(n: u64) -> String {
    const K: u64 = 1024;
    if n < K {
        format!("{n}B")
    } else if n < K * K {
        format!("{}Ki", n / K)
    } else if n < K * K * K {
        format!("{}Mi", n / (K * K))
    } else {
        format!("{}Gi", n / (K * K * K))
    }
}

fn clk_tck() -> u64 {
    #[cfg(unix)]
    {
        let n = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
        if n > 0 {
            n as u64
        } else {
            100
        }
    }
    #[cfg(not(unix))]
    {
        100
    }
}

fn page_size() -> u64 {
    #[cfg(unix)]
    {
        let n = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        if n > 0 {
            n as u64
        } else {
            4096
        }
    }
    #[cfg(not(unix))]
    {
        4096
    }
}

fn proc_uptime(root: &str) -> Option<f64> {
    let text = std::fs::read_to_string(format!("{root}/uptime")).ok()?;
    text.split_whitespace().next()?.parse().ok()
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

    #[test]
    fn parse_proc_stat_reads_comm_and_rss() {
        let rest: Vec<String> = (0..22).map(|i| i.to_string()).collect();
        let line = format!("42 (python3.12) {}", rest.join(" "));
        let p = parse_proc_stat(&line).unwrap();
        assert_eq!(p.pid, 42);
        assert_eq!(p.comm, "python3.12");
        assert_eq!(p.utime, 11);
        assert_eq!(p.stime, 12);
        assert_eq!(p.starttime, 19);
        assert_eq!(p.rss, 21);
    }

    #[test]
    fn skip_sidecar_and_pause() {
        assert!(skip_comm("pause"));
        assert!(skip_comm("stats"));
        assert!(!skip_comm("python3.12"));
    }

    #[test]
    fn hermes_kind_from_gateway_argv() {
        assert_eq!(
            proc_kind("python", "/opt/hermes/bin/hermes gateway run"),
            "hermes"
        );
        assert_eq!(proc_kind("bash", "/bin/bash"), "proc");
    }

    #[test]
    fn decode_cmdline_truncates_on_char_boundary() {
        let mut raw = vec![b'x'; 159];
        raw.extend("😀".as_bytes());
        raw.push(0);
        let s = decode_cmdline(&raw);
        assert!(s.len() <= 160);
        assert!(s.is_char_boundary(s.len()));
    }

    #[test]
    fn age_and_rss_units() {
        assert_eq!(format_age(12), "12s");
        assert_eq!(format_age(125), "2m");
        assert_eq!(format_age(7200), "2h");
        assert_eq!(format_rss(1024, 4096), "4Mi");
    }
}
