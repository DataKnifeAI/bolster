//! Bolster operator entrypoint.
//!
//! Serves director HTTP (`bolster.dataknife.net`) and SSA-applies that
//! Service/Ingress. `authentik-ensure` applies optional OIDC for one Agent.
//! M1+: kube-rs reconcile loops for AgentClass, Agent, AgentFleet, AgentTask,
//! SandboxProfile, DependencyBundle.

use bolster_crd::{API_GROUP, API_VERSION};

mod authentik;
mod director;
mod hermes_image;
mod session;
mod spaces;
mod stats;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("authentik-ensure") => {
            authentik::run_ensure().await?;
        }
        Some("director-ensure") => {
            director::ensure_once().await?;
        }
        Some("stats") => {
            stats::run().await?;
        }
        Some(other) => anyhow::bail!("unknown command {other}"),
        None => {
            tracing::info!(
                group = API_GROUP,
                version = API_VERSION,
                "bolster operator — director HTTP + ensure"
            );
            director::run().await?;
        }
    }
    Ok(())
}
