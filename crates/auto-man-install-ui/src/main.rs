//! `auto-install-ui-host`: loopback HTTP bridge over `auto-man-install`.

use std::path::PathBuf;
use std::sync::Arc;

use auto_man_install::service::{default_catalog_path, default_state_dir, InstallService};
use auto_man_install_ui::{http_host, InstallUiSession, PolicyConfig};
use tokio::net::TcpListener;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let state_dir = default_state_dir();
    let catalog_path = default_catalog_path();
    let port: u16 = std::env::var("AUTO_INSTALL_PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(17851);
    let policy_path = std::env::var_os("AUTO_INSTALL_POLICY")
        .map(PathBuf::from)
        .unwrap_or_else(|| state_dir.join("policy.json"));
    let policy = PolicyConfig::load(&policy_path)?;
    let service = InstallService::open(state_dir, catalog_path)?;
    let session = Arc::new(InstallUiSession::new(Arc::new(service), Arc::new(policy)));
    let listener = TcpListener::bind(("127.0.0.1", port)).await?;
    eprintln!("[auto-install-ui-host] listening on http://127.0.0.1:{port} (auto.install/1)");
    http_host::serve(listener, session).await?;
    Ok(())
}
