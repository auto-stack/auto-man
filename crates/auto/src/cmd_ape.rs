use auto_ape::{
    dev_reload_once, init_plugin_project, publish_plugin_to_tuf_catalog, test_plugin_project,
    ApeHostSdk, DevTemplate, KeyPairFile,
};
use clap::Subcommand;
use miette::Result;
use std::path::PathBuf;

#[derive(Subcommand, Debug)]
pub(crate) enum ApeAction {
    #[command(about = "Scaffold a new APE plugin project (syntax, outline, command, ui-panel, lsp)")]
    Init {
        #[arg(help = "Target plugin directory")]
        dir: PathBuf,
        #[arg(help = "Plugin ID (e.g. acme.hello)")]
        id: String,
        #[arg(short, long, default_value = "command", help = "Template name")]
        template: String,
    },
    #[command(about = "Run manifest, permission-guard, UTF-8/budget, and .apepkg contract tests")]
    Test {
        #[arg(help = "Plugin project directory")]
        dir: PathBuf,
    },
    #[command(about = "Run an incremental [DEV] sandbox reload cycle")]
    Dev {
        #[arg(help = "Plugin project directory")]
        dir: PathBuf,
        #[arg(long, help = "Sandbox root directory (never touches production trust.json)")]
        sandbox: PathBuf,
    },
    #[command(about = "Pack, sign, and publish a plugin into a TUF-lite catalog directory")]
    Publish {
        #[arg(help = "Plugin project directory")]
        dir: PathBuf,
        #[arg(long, help = "Signing keypair JSON path")]
        key: PathBuf,
        #[arg(long, help = "Publisher ID")]
        publisher: String,
        #[arg(long, default_value = "local-dev", help = "Source ID")]
        source: String,
        #[arg(long, help = "Output catalog directory")]
        out: PathBuf,
        #[arg(long, default_value_t = 1, help = "Monotonic catalog version")]
        catalog_version: u64,
    },
    #[command(about = "Install/sideload an .apepkg into the auto-man host")]
    HostInstall {
        #[arg(long, help = "auto-man APE host root")]
        root: PathBuf,
        #[arg(help = "Path to .apepkg archive")]
        apkg: PathBuf,
    },
    #[command(about = "List active plugins registered in the auto-man host")]
    HostList {
        #[arg(long, help = "auto-man APE host root")]
        root: PathBuf,
    },
}

pub(crate) fn run_ape(action: ApeAction) -> Result<()> {
    match action {
        ApeAction::Init { dir, id, template } => {
            let tpl = DevTemplate::parse(&template).map_err(|e| miette::miette!("{e}"))?;
            init_plugin_project(&dir, &id, tpl).map_err(|e| miette::miette!("{e}"))?;
            println!("Initialized APE plugin {} ({}) at {}", id, tpl.as_str(), dir.display());
        }
        ApeAction::Test { dir } => {
            let report = test_plugin_project(&dir).map_err(|e| miette::miette!("{e}"))?;
            println!(
                "{}",
                serde_json::to_string_pretty(&report).map_err(|e| miette::miette!("{e}"))?
            );
        }
        ApeAction::Dev { dir, sandbox } => {
            let outcome = dev_reload_once(&dir, &sandbox).map_err(|e| miette::miette!("{e}"))?;
            println!(
                "{}",
                serde_json::to_string_pretty(&outcome).map_err(|e| miette::miette!("{e}"))?
            );
        }
        ApeAction::Publish {
            dir,
            key,
            publisher,
            source,
            out,
            catalog_version,
        } => {
            let pair = KeyPairFile::load(&key).map_err(|e| miette::miette!("{e}"))?;
            let published = publish_plugin_to_tuf_catalog(
                &dir,
                &pair,
                &publisher,
                &source,
                &out,
                catalog_version,
                4_000_000_000,
            )
            .map_err(|e| miette::miette!("{e}"))?;
            println!(
                "{}",
                serde_json::to_string_pretty(&published).map_err(|e| miette::miette!("{e}"))?
            );
        }
        ApeAction::HostInstall { root, apkg } => {
            let sdk = ApeHostSdk::for_automan(&root).map_err(|e| miette::miette!("{e}"))?;
            let cat = sdk.sideload(&apkg).map_err(|e| miette::miette!("{e}"))?;
            println!("auto-man host catalog revision: {}", cat.revision());
        }
        ApeAction::HostList { root } => {
            let sdk = ApeHostSdk::for_automan(&root).map_err(|e| miette::miette!("{e}"))?;
            let summaries = sdk.active_summaries().map_err(|e| miette::miette!("{e}"))?;
            for s in summaries {
                println!(
                    "{} v{} (gen={}, authorized={})",
                    s.id, s.active_version, s.generation, s.authorized
                );
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli_spec::{Cli, Commands};
    use clap::Parser;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("auto-man-ape-{tag}-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn cmd_ape_cli_parse_and_automan_host_sdk_roundtrip() {
        let cli = Cli::try_parse_from([
            "auto",
            "ape",
            "init",
            "demo_dir",
            "acme.cmd",
            "--template",
            "command",
        ])
        .unwrap();
        assert!(matches!(cli.command, Some(Commands::Ape { .. })));

        let base = temp_dir("e2e");
        let proj = base.join("plugin");
        let pub_dir = base.join("catalog");
        let host_root = base.join("automan-host");
        let key_path = base.join("dev.key.json");

        let pair = KeyPairFile::generate("k1").unwrap();
        pair.save(&key_path).unwrap();

        run_ape(ApeAction::Init {
            dir: proj.clone(),
            id: "acme.mancli".into(),
            template: "command".into(),
        })
        .unwrap();
        run_ape(ApeAction::Test { dir: proj.clone() }).unwrap();
        run_ape(ApeAction::Publish {
            dir: proj,
            key: key_path,
            publisher: "acme".into(),
            source: "local-dev".into(),
            out: pub_dir.clone(),
            catalog_version: 1,
        })
        .unwrap();

        let sdk = ApeHostSdk::for_automan(&host_root).unwrap();
        sdk.store()
            .update_trust(|cfg| cfg.add_publisher_key("acme", "k1", &pair.public_key_hex))
            .unwrap();
        let apkg = pub_dir.join("acme.mancli-0.1.0.apepkg");
        run_ape(ApeAction::HostInstall {
            root: host_root.clone(),
            apkg,
        })
        .unwrap();

        let summaries = sdk.active_summaries().unwrap();
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].id, "acme.mancli");
        assert_eq!(summaries[0].active_version, "0.1.0");
        assert!(summaries[0].authorized);

        let _ = std::fs::remove_dir_all(&base);
    }
}
