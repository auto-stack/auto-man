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
    // The trusted launcher chooses a non-default free loopback port through
    // AUTO_INSTALL_PORT and only hands the address and session identity to the
    // Store after confirming this instance bound and answers the interface.
    // Legacy callers keep the default port. Reject malformed overrides rather
    // than silently falling back to a port the launcher did not select.
    let port: u16 = match std::env::var("AUTO_INSTALL_PORT") {
        Ok(raw) => {
            let parsed: u16 = raw.trim().parse().map_err(|_| {
                format!("invalid AUTO_INSTALL_PORT `{raw}`; expected an integer 1-65535")
            })?;
            if parsed == 0 {
                return Err("invalid AUTO_INSTALL_PORT `0`; expected an integer 1-65535".into());
            }
            parsed
        }
        Err(std::env::VarError::NotPresent) => 17851,
        Err(std::env::VarError::NotUnicode(_)) => {
            return Err("invalid AUTO_INSTALL_PORT; expected UTF-8 text".into())
        }
    };
    let policy_path = std::env::var_os("AUTO_INSTALL_POLICY")
        .map(PathBuf::from)
        .unwrap_or_else(|| state_dir.join("policy.json"));
    let policy = PolicyConfig::load(&policy_path)?;
    let service = InstallService::open(state_dir, catalog_path)?;
    let session = Arc::new(InstallUiSession::new(Arc::new(service), Arc::new(policy)));
    let listener = TcpListener::bind(("127.0.0.1", port)).await?;
    let address = listener.local_addr()?;
    eprintln!("[auto-install-ui-host] listening on http://{address} (auto.install/1)");
    http_host::serve(listener, session).await?;
    Ok(())
}
