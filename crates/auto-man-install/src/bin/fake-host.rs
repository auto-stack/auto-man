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

/// Scripted WinGet. The uninstall registry is the JSON file named by
/// `FAKE_WINGET_ARP` (shape: `{"user":{key:entry},"machine":{key:entry}}`).
///
/// * `list --id X -e --scope user`: exit 0 when X has a registry key or is
///   listed in `FAKE_WINGET_LISTED`, else exit 20.
/// * `show --id X -e --versions`: prints `FAKE_WINGET_VERSIONS[X]`, a JSON
///   array, one version per line.
/// * `install --id X -e --scope user --version V`: adds key `fake-X`.
/// * `uninstall --id X -e --scope user`: removes it.
///
/// Faults: `FAKE_WINGET_FAIL=1` (exit 19), `FAKE_WINGET_LIST_EXIT=<n>` (that
/// exit for `list`), `FAKE_WINGET_NO_KEY=1` (install succeeds but nothing is
/// registered), `FAKE_WINGET_TWO_KEYS=1` (two keys appear).
fn winget_fake(args: &[String]) {
    use std::collections::BTreeMap;
    #[derive(serde::Serialize, serde::Deserialize)]
    struct Entry {
        #[serde(default)]
        display_name: String,
        display_version: Option<String>,
    }
    #[derive(serde::Serialize, serde::Deserialize)]
    struct Arp {
        #[serde(default)]
        user: BTreeMap<String, Entry>,
        #[serde(default)]
        machine: BTreeMap<String, Entry>,
    }
    let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let flag = |k: &str| var(k).is_some();
    let arp_path = var("FAKE_WINGET_ARP").expect("FAKE_WINGET_ARP");
    let load = || -> Arp {
        std::fs::read_to_string(&arp_path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Arp {
            user: BTreeMap::new(),
            machine: BTreeMap::new(),
        })
    };
    let save = |arp: &Arp| std::fs::write(&arp_path, serde_json::to_string_pretty(arp).unwrap());
    let value_of = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned());
    let _source = value_of("--source");
    let id = value_of("--id").unwrap_or_default();
    let key = format!("fake-{id}");
    let arp = load();
    match args.first().map(String::as_str).unwrap_or("") {
        "list" => {
            if flag("FAKE_WINGET_AMBIGUOUS_SOURCE") {
                eprintln!("Multiple packages found matching input criteria.");
                std::process::exit(-1978335211);
            }
            if let Some(code) = var("FAKE_WINGET_LIST_EXIT").and_then(|v| v.parse::<i32>().ok()) {
                std::process::exit(code);
            }
            let listed = var("FAKE_WINGET_LISTED").map(|v| v.split(',').map(str::to_string).collect::<Vec<_>>()).unwrap_or_default();
            // Unfiltered: one line per known package, as the real table does.
            if id.is_empty() {
                for key in arp.user.keys() {
                    if let Some(name) = key.strip_prefix("fake-") {
                        println!("name  {name}  1.0.0  winget");
                    }
                }
                for name in &listed {
                    println!("name  {name}  1.0.0  winget");
                }
                return;
            }
            if arp.user.contains_key(&key) || listed.iter().any(|x| x == &id) {
                println!("name  {id}  1.0.0  winget");
                return;
            }
            eprintln!("No installed package found matching input criteria.");
            std::process::exit(20);
        }
        "show" => {
            if flag("FAKE_WINGET_AMBIGUOUS_SOURCE") {
                eprintln!("Multiple packages found matching input criteria.");
                std::process::exit(-1978335211);
            }
            let versions: BTreeMap<String, Vec<String>> = var("FAKE_WINGET_VERSIONS")
                .and_then(|v| serde_json::from_str(&v).ok())
                .unwrap_or_default();
            let versions = versions.get(&id).cloned().unwrap_or_default();
            println!("versions");
            println!("-------");
            for v in versions {
                println!("{v}");
            }
        }
        "install" | "uninstall" => {
            if flag("FAKE_WINGET_MACHINE_ONLY") {
                eprintln!("No applicable installer found; see logs for more details.");
                std::process::exit(-1978335216);
            }
            if flag("FAKE_WINGET_REQUIRES_ADMIN") {
                eprintln!("This installer requires administrator privileges.");
                std::process::exit(-1978335190);
            }
            if flag("FAKE_WINGET_FAIL") {
                eprintln!("fake-host winget: operation refused");
                std::process::exit(19);
            }
            if args[0] == "uninstall" {
                let mut arp = arp;
                arp.user.remove(&key);
                let _ = save(&arp);
                return;
            }
            if flag("FAKE_WINGET_NO_KEY") {
                return;
            }
            let mut arp = arp;
            let version = if flag("FAKE_WINGET_SAME_VERSION") {
                arp.user.get(&key).and_then(|e| e.display_version.clone()).or_else(|| value_of("--version"))
            } else {
                value_of("--version")
            };
            let add = |name: String, version: &Option<String>, arp: &mut Arp| {
                arp.user.insert(name, Entry { display_name: id.clone(), display_version: version.clone() });
            };
            add(key, &version, &mut arp);
            if flag("FAKE_WINGET_TWO_KEYS") {
                add(format!("fake-{id}-helper"), &version, &mut arp);
            }
            let _ = save(&arp);
        }
        other => {
            eprintln!("fake-host winget: unknown command `{other}`");
            std::process::exit(2);
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // The scripted WinGet is selected by a leading `winget` word, or by
    // `FAKE_HOST_AS=winget` when this binary itself stands in for winget.exe.
    if std::env::var_os("FAKE_HOST_AS").is_some_and(|v| v == "winget") {
        winget_fake(&args);
        return;
    }
    if args.first().map(String::as_str) == Some("winget") {
        // `fake-host winget <list|show|install|uninstall> ...`: the scripted
        // WinGet stand-in described in `winget_fake`.
        winget_fake(&args[1..]);
        return;
    }
    let fail = std::env::var_os("FAKE_HOST_FAIL").is_some();
    let garbage = std::env::var_os("FAKE_HOST_GARBAGE").is_some();
    let commit_then_fail = std::env::var_os("FAKE_HOST_COMMIT_THEN_FAIL").is_some();
    let v3 = std::env::var_os("FAKE_HOST_V3").is_some();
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
        } else if v3 {
            let mut by_name = serde_json::Map::new();
            for e in load(&profile) {
                let raw_attr = attr(&e);
                let name = raw_attr
                    .rsplit('#')
                    .next()
                    .and_then(|s| s.rsplit('.').next())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("pkg")
                    .to_string();
                by_name.insert(name, e);
            }
            json!({ "version": 3, "elements": Value::Object(by_name) }).to_string()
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
        "add" | "install" => {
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
                let raw_attr = attr(e);
                let elem_name = raw_attr
                    .rsplit('#')
                    .next()
                    .and_then(|s| s.rsplit('.').next())
                    .unwrap_or("");
                if raw_attr == operand || elem_name == operand {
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
            // Accept both literal store paths (Nix 2.24+/2.34+) and element names.
            let needles: Vec<String> = args[4..].iter().map(|a| a.replace('\\', "")).collect();
            elements.retain(|e| {
                let paths: Vec<String> = e["storePaths"].as_array().map(|a| {
                    a.iter().filter_map(Value::as_str).map(str::to_string).collect()
                }).unwrap_or_default();
                !paths.iter().any(|p| needles.iter().any(|n| n == p || n.contains(p.as_str())))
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
