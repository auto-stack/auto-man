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
    #[command(about = "Run an incremental [DEV] sandbox reload cycle (or --watch daemon)")]
    Dev {
        #[arg(help = "Plugin project directory")]
        dir: PathBuf,
        #[arg(long, help = "Sandbox root directory (never touches production trust.json)")]
        sandbox: PathBuf,
        #[arg(long, default_value_t = false, help = "Watch project files for live safepoint hot-reload")]
        watch: bool,
        #[arg(long, default_value_t = 150, help = "Debounce window in milliseconds for --watch")]
        debounce_ms: u64,
        #[arg(long, help = "Optional max reload cycles before exiting --watch")]
        max_reloads: Option<usize>,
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
        ApeAction::Dev {
            dir,
            sandbox,
            watch,
            debounce_ms,
            max_reloads,
        } => {
            if watch {
                run_dev_watch(&dir, &sandbox, debounce_ms, max_reloads)?;
            } else {
                let outcome =
                    dev_reload_once(&dir, &sandbox).map_err(|e| miette::miette!("{e}"))?;
                println!(
                    "{}",
                    serde_json::to_string_pretty(&outcome).map_err(|e| miette::miette!("{e}"))?
                );
            }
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

fn run_dev_watch(
    dir: &std::path::Path,
    sandbox: &std::path::Path,
    debounce_ms: u64,
    max_reloads: Option<usize>,
) -> Result<()> {
    use notify::{RecursiveMode, Watcher};
    use std::io::Write;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    let initial = dev_reload_once(dir, sandbox).map_err(|e| miette::miette!("{e}"))?;
    println!(
        "{} initial gen={} version={} reloaded={}",
        initial.state.badge,
        initial.state.generation,
        initial.state.active_version,
        initial.reloaded
    );
    let _ = std::io::stdout().flush();

    let (tx, rx) = mpsc::channel();
    let mut watcher =
        notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            if let Ok(ev) = res {
                let _ = tx.send(ev);
            }
        })
        .map_err(|e| miette::miette!("watcher init failed: {e}"))?;
    watcher
        .watch(dir, RecursiveMode::Recursive)
        .map_err(|e| miette::miette!("watch failed: {e}"))?;

    let mut cycles: usize = 0;
    let debounce = Duration::from_millis(debounce_ms.max(20));
    loop {
        if let Some(limit) = max_reloads {
            if cycles >= limit {
                break;
            }
        }
        if rx.recv().is_err() {
            break;
        }
        let deadline = Instant::now() + debounce;
        while let Ok(_) = rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {}
        match dev_reload_once(dir, sandbox) {
            Ok(outcome) => {
                cycles += 1;
                if outcome.reloaded {
                    println!(
                        "{} reloaded gen={} version={}",
                        outcome.state.badge, outcome.state.generation, outcome.state.active_version
                    );
                } else {
                    println!(
                        "{} preserved gen={} diagnostic={}",
                        outcome.state.badge,
                        outcome.state.generation,
                        outcome.diagnostic.as_deref().unwrap_or("")
                    );
                }
                let _ = std::io::stdout().flush();
            }
            Err(err) => {
                cycles += 1;
                eprintln!("[DEV] reload error: {err}");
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

    #[test]
    fn cmd_ape_dev_watch_live_reload_and_broken_recovery() {
        let base = temp_dir("watch");
        let proj = base.join("plugin");
        let sandbox = base.join("sandbox");
        init_plugin_project(&proj, "acme.watch", DevTemplate::Command).unwrap();

        let proj_w = proj.clone();
        let sandbox_w = sandbox.clone();
        let handle = std::thread::spawn(move || {
            run_dev_watch(&proj_w, &sandbox_w, 40, Some(3)).unwrap();
        });

        let state_path = sandbox.join("dev-sandbox").join("state.json");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !state_path.exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(state_path.exists());

        // 1. Bump pac.at to 0.2.0
        let pac_v2 = std::fs::read_to_string(proj.join("pac.at"))
            .unwrap()
            .replace("0.1.0", "0.2.0");
        std::fs::write(proj.join("pac.at"), pac_v2).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200));

        // 2. Introduce broken plugin.at -> preserves 0.2.0 + records diagnostic
        std::fs::write(proj.join("plugin.at"), "fn broken() {\n SYNTAX_ERROR\n").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200));

        // 3. Fix plugin.at -> increments generation & clears diagnostic
        std::fs::write(
            proj.join("plugin.at"),
            "fn run_command(arg str) str {\n    return \"ok\"\n}\n",
        )
        .unwrap();

        handle.join().unwrap();
        let state: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&state_path).unwrap()).unwrap();
        assert_eq!(state["dev_mode"], true);
        assert_eq!(state["badge"], "[DEV]");
        assert_eq!(state["active_version"], "0.2.0");
        assert!(state["generation"].as_u64().unwrap() >= 3);
        assert!(state["last_diagnostic"].is_null());
        assert!(!sandbox.join("trust.json").exists());

        let _ = std::fs::remove_dir_all(&base);
    }
}
