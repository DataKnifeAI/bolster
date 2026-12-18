//! Bolster operator entrypoint.
//!
//! M0: boots and logs identity. `authentik-ensure` applies optional OIDC for
//! one Agent (public PKCE). M1+: kube-rs reconcile loops for AgentClass,
//! Agent, AgentFleet, AgentTask, SandboxProfile, DependencyBundle.

use bolster_crd::{API_GROUP, API_VERSION};

mod authentik;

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
        Some(other) => anyhow::bail!("unknown command {other}"),
        None => {
            tracing::info!(
                group = API_GROUP,
                version = API_VERSION,
                "bolster operator bootstrap — reconcile loops not yet implemented (see docs/PLAN.md)"
            );
            tokio::signal::ctrl_c().await?;
            tracing::info!("shutdown signal received");
        }
    }
    Ok(())
}
