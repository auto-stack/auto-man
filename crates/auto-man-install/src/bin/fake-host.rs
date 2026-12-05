//! Test support: a scripted stand-in for a host package manager.
//!
//! Speaks the `nix profile` argv family used by the Nix adapter so the core
//! and the adapter can be exercised without Nix. State lives in
//! `<profile>.elements.json` next to the profile path. It is built by the
//! ordinary `cargo test` build (never from inside a test) and is not a
//! product binary.
//!
//! ```text
//! fake-host profile list   --profile <P> --json
//! fake-host profile install --profile <P> <package-id>
//! fake-host profile upgrade --profile <P> <attr-path>
//! fake-host profile remove  --profile <P> <store-path-regex>
//! ```
//!
//! Fault injection: `FAKE_HOST_FAIL=1` (exit 3, no change),
//! `FAKE_HOST_GARBAGE=1` (unreadable listing), `FAKE_HOST_COMMIT_THEN_FAIL=1`
//! (apply the change, then exit 9 without reporting success).

use std::fs;
use std::path::PathBuf;

use serde_json::{json, Value};

fn elements_file(profile: &str) -> PathBuf {
    PathBuf::from(format!("{profile}.elements.json"))
}

fn load(profile: &str) -> Vec<Value> {
    fs::read_to_string(elements_file(profile))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save(profile: &str, elements: &[Value]) {
    if let Some(dir) = elements_file(profile).parent() {
        let _ = fs::create_dir_all(dir);
    }
    let _ = fs::write(elements_file(profile), serde_json::to_string_pretty(elements).unwrap());
    // The profile "exists" once anything was ever installed.
    let _ = fs::write(profile, b"");
}

fn attr(e: &Value) -> String {
    e["attrPath"].as_str().unwrap_or("").to_string()
}

fn version_of(e: &Value) -> String {
    e["storePaths"][0].as_str().unwrap_or("").rsplit('-').next().unwrap_or("").to_string()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let fail = std::env::var_os("FAKE_HOST_FAIL").is_some();
    let garbage = std::env::var_os("FAKE_HOST_GARBAGE").is_some();
    let commit_then_fail = std::env::var_os("FAKE_HOST_COMMIT_THEN_FAIL").is_some();
    let profile = |args: &[String]| {
        args.iter().position(|a| a == "--profile").and_then(|i| args.get(i + 1).cloned()).unwrap_or_default()
    };
    if args.first().map(String::as_str) != Some("profile") {
        eprintln!("fake-host: only the `profile` family is scripted");
        std::process::exit(2);
    }
    let family = args.get(1).map(String::as_str).unwrap_or("");
    let profile = profile(&args);
    if family == "list" {
        if fail {
            eprintln!("fake-host: listing refused");
            std::process::exit(3);
        }
        let text = if garbage {
            "error: profile is locked by another process".to_string()
        } else {
            json!({ "elements": load(&profile) }).to_string()
        };
        println!("{text}");
        return;
    }
    if fail {
        eprintln!("fake-host: write refused");
        std::process::exit(3);
    }
    let mut elements = load(&profile);
    // profile <family> --profile <path> <operand...>
    let operand = args.get(4).cloned().unwrap_or_default();
    match family {
        "install" => {
            let exists = elements.iter().any(|e| attr(e).ends_with(&format!("#{operand}")));
            if !exists {
                elements.push(json!({
                    "attrPath": format!("nixpkgs#{operand}"),
                    "storePaths": [format!("/nix/store/00000000000000000000000000000000-{operand}-1.0.0")],
                    "active": true
                }));
            }
        }
        "upgrade" => {
            for e in elements.iter_mut() {
                if attr(e) == operand {
                    let path = e["storePaths"][0].as_str().unwrap_or("").to_string();
                    let next = match version_of(e).as_str() {
                        "1.0.0" => "2.0.0",
                        _ => "2.0.0",
                    };
                    let base = path.rsplit_once('-').map(|(a, _)| a.to_string()).unwrap_or(path);
                    e["storePaths"] = json!([format!("{base}-{next}")]);
                }
            }
        }
        "remove" => {
            // The real command matches a regex; the scripted one un-escapes.
            let needles: Vec<String> = args[4..].iter().map(|a| a.replace('\\', "")).collect();
            elements.retain(|e| {
                let paths: Vec<String> = e["storePaths"].as_array().map(|a| {
                    a.iter().filter_map(Value::as_str).map(str::to_string).collect()
                }).unwrap_or_default();
                !paths.iter().any(|p| needles.iter().any(|n| n.contains(p.as_str())))
            });
        }
        other => {
            eprintln!("fake-host: unknown family `{other}`");
            std::process::exit(2);
        }
    }
    save(&profile, &elements);
    if commit_then_fail {
        eprintln!("fake-host: changed the profile, then stopped before reporting");
        std::process::exit(9);
    }
}
