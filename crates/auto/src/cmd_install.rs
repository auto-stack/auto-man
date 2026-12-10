//! PLAN-006 T-02: `auto install` — application install through the shared
//! install core (`auto-man-install`).
//!
//! `auto install <app>` is the user-facing entry for applications; `auto env
//! install <file>` keeps installing an `am.at` configuration file.
//!
//! Structured subcommands print the versioned `auto.install/1` documents:
//! `catalog`, `inventory`, `plan`, `submit`, `task`, `tasks`, `run`. `auto
//! install <app>` previews and, after confirmation, submits one operation.
//! Nothing here knows about Nix or WinGet: the core dispatches by the trusted
//! catalog and reports actual state read back from the host manager.
//!
//! Exit codes: 0 = done; 1 = refused, failed or interrupted; 2 = usage.

use std::io::{IsTerminal, Read};
use std::time::Instant;

use clap::Subcommand;
use serde::Serialize;

use auto_man_install::contract::*;
use auto_man_install::service::{default_catalog_path, default_state_dir, InstallService};
#[cfg(windows)]
use auto_man_install::provider::pacs;

pub const EXIT_OK: i32 = 0;
pub const EXIT_FAILED: i32 = 1;
pub const EXIT_USAGE: i32 = 2;

#[derive(Subcommand, Debug)]
pub enum InstallAction {
    /// Search the trusted catalog; shows actual state and available actions
    Catalog {
        /// Words matched against id, title, summary and keywords
        query: Option<String>,
    },
    /// Read back installed software and who manages it
    Inventory,
    /// Produce a preview of one operation (writes nothing to the system)
    Plan {
        /// install | update | uninstall
        #[arg(long)]
        op: String,
        /// Catalog item id
        #[arg(long)]
        id: String,
        /// Required scope; must be the catalog's declared scope
        #[arg(long)]
        scope: Option<String>,
    },
    /// Submit a preview as a task
    Submit {
        /// Id returned by `plan`
        #[arg(long)]
        plan: String,
        /// Reuse of the same key yields the same task
        #[arg(long)]
        key: Option<String>,
        /// Only enqueue; a worker (`auto install run`) drives the task
        #[arg(long)]
        detach: bool,
    },
    /// Show one task
    Task {
        /// Task id returned by `submit`
        task_id: String,
    },
    /// List tasks
    Tasks,
    /// Drive queued tasks (the background worker entry)
    Run
}

fn parse_op(s: &str) -> std::result::Result<Op, String> {
    match s {
        "install" => Ok(Op::Install),
        "update" | "upgrade" => Ok(Op::Update),
        "uninstall" | "remove" => Ok(Op::Uninstall),
        other => Err(format!("unknown op `{other}` (install | update | uninstall)")),
    }
}

fn parse_scope(s: &str) -> std::result::Result<Scope, String> {
    match s {
        "user" => Ok(Scope::User),
        "system" => Ok(Scope::System),
        other => Err(format!("unknown scope `{other}` (user | system)")),
    }
}

fn service() -> InstallService {
    InstallService::open(default_state_dir(), default_catalog_path()).unwrap_or_else(|e| {
        eprintln!("{}", error_json(&e));
        std::process::exit(EXIT_FAILED);
    })
}

/// The error document: the same `code` the library returns, on stderr.
fn error_json(e: &InstallError) -> String {
    serde_json::json!({
        "schema_version": SCHEMA_VERSION,
        "interface": INTERFACE,
        "error": e,
    })
    .to_string()
}

fn emit(value: &impl Serialize, format: Option<crate::OutputFormat>) {
    match format {
        Some(crate::OutputFormat::Text) => println!("{}", render_text(value)),
        _ => println!("{}", serde_json::to_string_pretty(value).unwrap_or_default()),
    }
}

/// Human summary for `--format text`; JSON is the stable contract surface.
fn render_text(value: &impl Serialize) -> String {
    let v = serde_json::to_value(value).unwrap_or_default();
    let mut out = String::new();
    if let Some(entries) = v.get("entries").and_then(|e| e.as_array()) {
        for e in entries {
            let state = match &e["installed"] {
                serde_json::Value::Null => "not installed".to_string(),
                i => format!(
                    "{} {} ({})",
                    i["ownership"].as_str().unwrap_or("external"),
                    i["version"].as_str().unwrap_or("?"),
                    i["package"]["scope"].as_str().unwrap_or("?")
                ),
            };
            let actions: Vec<&str> = e["actions"].as_array().map(|a| a.iter().filter_map(|x| x.as_str()).collect()).unwrap_or_default();
            out.push_str(&format!(
                "{}  {}  [{}]  {}  actions: {}\n",
                e["id"].as_str().unwrap_or("?"),
                e["title"].as_str().unwrap_or(""),
                e["item_kind"].as_str().unwrap_or("?"),
                state,
                if actions.is_empty() { e["reason"].as_str().unwrap_or("-").to_string() } else { actions.join(",") }
            ));
        }
        return out;
    }
    if let Some(tasks) = v.get("tasks").and_then(|t| t.as_array()) {
        for t in tasks {
            out.push_str(&format!(
                "{}  {} {} {}  {}\n",
                t["task_id"].as_str().unwrap_or("?"),
                t["op"].as_str().unwrap_or("?"),
                t["id"].as_str().unwrap_or("?"),
                t["state"].as_str().unwrap_or("?"),
                t["failure"]["message"].as_str().unwrap_or("")
            ));
        }
        return out;
    }
    if let Some(t) = v.get("task_id") {
        return format!("{}  {}", t.as_str().unwrap_or("?"), v["state"].as_str().unwrap_or("queued"));
    }
    serde_json::to_string_pretty(&v).unwrap_or_default()
}

fn fail(e: InstallError) -> i32 {
    eprintln!("{}", error_json(&e));
    EXIT_FAILED
}

fn task_exit(task: &Task) -> i32 {
    match task.state {
        TaskState::Succeeded | TaskState::Queued => EXIT_OK,
        TaskState::Failed | TaskState::Interrupted => EXIT_FAILED,
        _ => EXIT_OK,
    }
}

/// Entry for the structured subcommands. Returns the exit code.
pub fn run(action: InstallAction, format: Option<crate::OutputFormat>) -> i32 {
    match action {
        InstallAction::Catalog { query } => {
            let svc = service();
            match svc.catalog_view(query.as_deref().unwrap_or("")) {
                Ok(view) => {
                    emit(&view, format);
                    EXIT_OK
                }
                Err(e) => fail(e),
            }
        }
        InstallAction::Inventory => match service().inventory() {
            Ok(inv) => {
                emit(&inv, format);
                EXIT_OK
            }
            Err(e) => fail(e),
        },
        InstallAction::Plan { op, id, scope } => {
            let scope = match scope.as_deref().map(parse_scope).transpose() {
                Ok(s) => s,
                Err(m) => return usage(m),
            };
            let op = match parse_op(&op) {
                Ok(op) => op,
                Err(m) => return usage(m),
            };
            match service().plan(&PlanRequest { op, id, scope }) {
                Ok(plan) => {
                    emit(&plan, format);
                    EXIT_OK
                }
                Err(e) => fail(e),
            }
        }
        InstallAction::Submit { plan, key, detach } => match service().submit(&plan, key.as_deref(), !detach) {
            Ok(receipt) => {
                emit(&receipt, format);
                EXIT_OK
            }
            Err(e) => fail(e),
        },
        InstallAction::Task { task_id } => match service().task(&task_id) {
            Ok(task) => {
                let code = task_exit(&task);
                emit(&task, format);
                code
            }
            Err(e) => fail(e),
        },
        InstallAction::Tasks => match service().tasks() {
            Ok(list) => {
                emit(&list, format);
                EXIT_OK
            }
            Err(e) => fail(e),
        },
        InstallAction::Run => {
            // Only what was waiting for this run decides the exit code; an
            // old settled failure is history, not this run's outcome.
            let before = service().tasks().ok();
            match service().drive() {
                Ok(list) => {
                    let failed = run_failed(before.as_ref().map(|b| b.tasks.as_slice()), &list.tasks);
                    emit(&list, format);
                    if failed {
                        EXIT_FAILED
                    } else {
                        EXIT_OK
                    }
                }
                Err(e) => fail(e),
            }
        }
    }
}

/// `auto install <app>`: preview, confirm, submit, read back.
pub fn run_app(id: String, op: String, scope: Option<String>, yes: bool, key: Option<String>, format: Option<crate::OutputFormat>) -> i32 {
    let op = match parse_op(&op) {
        Ok(op) => op,
        Err(m) => return usage(m),
    };
    let scope = match scope.as_deref().map(parse_scope).transpose() {
        Ok(s) => s,
        Err(m) => return usage(m),
    };
    let svc = service();
    let request = PlanRequest { op, id, scope };
    let plan = match svc.plan(&request) {
        Ok(p) => p,
        Err(e) => return fail(e),
    };
    if !yes && !std::io::stdin().is_terminal() {
        eprintln!("refused: no terminal to confirm; pass --yes");
        return EXIT_FAILED;
    }
    #[cfg(windows)]
    let plan = if !yes && op == Op::Install && plan.target.provider == pacs::PROVIDER {
        match pacs::configured_root(&svc.store.dir) {
            Ok(None) => {
                let root = match prompt_install_root() {
                    Ok(root) => root,
                    Err(e) => return fail(e),
                };
                if plan.install_path.as_deref().and_then(std::path::Path::parent) == Some(root.as_path()) {
                    plan
                } else {
                    match svc.plan_at(&request, Some(&root)) {
                        Ok(plan) => plan,
                        Err(e) => return fail(e),
                    }
                }
            }
            Ok(Some(_)) => plan,
            Err(e) => return fail(e),
        }
    } else {
        plan
    };
    if !yes {
        let v = serde_json::to_value(&plan).unwrap_or_default();
        eprintln!(
            "{} {} {} {} ({}/{}, {} scope){}",
            op.as_str(),
            v["id"].as_str().unwrap_or("?"),
            if op == Op::Install { "version" } else { "to" },
            v["target_version"].as_str().unwrap_or("latest"),
            v["target"]["provider"].as_str().unwrap_or("?"),
            v["target"]["package_id"].as_str().unwrap_or("?"),
            v["target"]["scope"].as_str().unwrap_or("?"),
            if v["requires_elevation"].as_bool().unwrap_or(false) { ", requires elevation" } else { "" }
        );
        if let Some(path) = &plan.install_path {
            eprintln!("Install to: {}", path.display());
        }
        eprint!("proceed? [y/N] ");
        let mut answer = String::new();
        if std::io::stdin().read_line(&mut answer).is_err() || !answer.trim().eq_ignore_ascii_case("y") {
            eprintln!("cancelled; nothing was changed");
            return EXIT_FAILED;
        }
    }
    let receipt = match svc.submit(&plan.plan_id, key.as_deref(), true) {
        Ok(r) => r,
        Err(e) => return fail(e),
    };
    let task = match svc.task(&receipt.task_id) {
        Ok(t) => t,
        Err(e) => return fail(e),
    };
    let code = task_exit(&task);
    emit(&task, format);
    code
}

#[cfg(windows)]
fn prompt_install_root() -> Result<std::path::PathBuf> {
    use std::io::Write;
    use std::path::PathBuf;

    let ask = |prompt: &str| -> Result<String> {
        eprint!("{prompt}");
        std::io::stderr().flush().map_err(|e| InstallError::new(Code::ReadFailed, e.to_string()))?;
        let mut line = String::new();
        if std::io::stdin().read_line(&mut line).map_err(|e| InstallError::new(Code::ReadFailed, e.to_string()))? == 0 {
            return Err(InstallError::new(Code::Interrupted, "installation cancelled"));
        }
        Ok(line.trim().to_owned())
    };
    let drives = pacs::drives();
    let default = pacs::default_root()?;
    let default_drive = pacs::drive_letter(&default).filter(|drive| drives.contains(drive))
        .or_else(|| drives.first().copied())
        .ok_or_else(|| InstallError::new(Code::ReadFailed, "no local fixed drive is available"))?;
    let options = drives.iter().map(|drive| format!("{drive}:")).collect::<Vec<_>>().join(", ");
    let drive = loop {
        let answer = ask(&format!("AutoPacs install drive ({options}) [{default_drive}:]: "))?;
        if answer.is_empty() {
            break default_drive;
        }
        let letter = answer.trim_end_matches(':').to_ascii_uppercase();
        if let Some(drive) = letter.chars().next().filter(|d| letter.len() == 1 && drives.contains(d)) {
            break drive;
        }
        eprintln!("Enter one of the listed drive letters.");
    };
    let suggested = if pacs::drive_letter(&default) == Some(drive) {
        default
    } else {
        PathBuf::from(format!(r"{drive}:\Auto\Apps"))
    };
    loop {
        let answer = ask(&format!("AutoPacs install directory [{}]: ", suggested.display()))?;
        let directory = if answer.is_empty() { suggested.clone() } else { PathBuf::from(answer.trim_matches('"')) };
        if pacs::drive_letter(&directory) == Some(drive) && pacs::validate_root(&directory).is_ok() {
            return Ok(directory);
        }
        eprintln!("Enter an absolute directory on {drive}:.");
    }
}

/// Whether a run failed: one of the tasks waiting for it ended failed or
/// interrupted. Without the list from before the run, every task counts.
fn run_failed(before: Option<&[Task]>, after: &[Task]) -> bool {
    let waiting: Vec<&str> = match before {
        Some(before) => before
            .iter()
            .filter(|t| matches!(t.state, TaskState::Queued | TaskState::Running))
            .map(|t| t.task_id.as_str())
            .collect(),
        None => return after.iter().any(|t| matches!(t.state, TaskState::Failed | TaskState::Interrupted)),
    };
    waiting.iter().any(|id| {
        after
            .iter()
            .any(|t| t.task_id == *id && matches!(t.state, TaskState::Failed | TaskState::Interrupted))
    })
}

fn usage(message: String) -> i32 {
    eprintln!(
        "{}",
        serde_json::json!({
            "schema_version": SCHEMA_VERSION,
            "interface": INTERFACE,
            "error": { "code": Code::InvalidArgument, "message": message }
        })
    );
    EXIT_USAGE
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli_spec::{Cli, Commands};
    use clap::Parser;

    fn parse(args: &[&str]) -> InstallAction {
        match Cli::try_parse_from(args.iter().copied()).expect("parses").command.expect("command") {
            Commands::Install { action: Some(action), .. } => action,
            other => panic!("not a structured install command: {other:?}"),
        }
    }

    fn shorthand(args: &[&str]) -> (Option<String>, String, bool, Option<String>) {
        match Cli::try_parse_from(args.iter().copied()).expect("parses").command.expect("command") {
            Commands::Install { action: None, app, op, yes, key, .. } => (app, op, yes, key),
            other => panic!("not the install shorthand: {other:?}"),
        }
    }

    fn task(id: &str, state: TaskState) -> Task {
        let mut t: Task = serde_json::from_value(serde_json::json!({
            "schema_version": SCHEMA_VERSION, "interface": INTERFACE, "task_id": id,
            "idempotency_key": null, "plan_id": "p", "op": "install", "id": "helix", "title": "Helix",
            "target": {"provider": "nix", "package_id": "helix", "scope": "user"},
            "created_at_ms": 0, "updated_at_ms": 0, "attempts": 0, "state": "queued", "recovered": false, "events": []
        }))
        .unwrap();
        t.state = state;
        t
    }

    #[test]
    fn run_exit_code_judges_only_what_waited_for_this_run() {
        let t = Instant::now();
        let old_failure = task("job_old", TaskState::Failed);
        let ran = task("job_new", TaskState::Succeeded);
        // An old failure is history once its task is settled.
        assert!(!run_failed(Some(&[old_failure.clone()]), &[old_failure.clone(), ran]));
        // What waited and failed decides the exit code.
        let waiting = task("job_x", TaskState::Queued);
        assert!(run_failed(Some(&[waiting.clone()]), &[task("job_x", TaskState::Failed), old_failure.clone()]));
        // Without the earlier list every failure counts.
        assert!(run_failed(None, &[old_failure]));
        eprintln!("run_exit_code {} ms", t.elapsed().as_millis());
    }

    #[test]
    fn install_route_parses_structured_subcommands() {
        let t = Instant::now();
        assert!(matches!(parse(&["auto", "install", "catalog", "编辑器"]), InstallAction::Catalog { query: Some(_) }));
        assert!(matches!(parse(&["auto", "install", "inventory"]), InstallAction::Inventory));
        assert!(matches!(
            parse(&["auto", "install", "plan", "--op", "uninstall", "--id", "helix", "--scope", "user"]),
            InstallAction::Plan { op, id, scope } if scope.as_deref() == Some("user") && op == "uninstall" && id == "helix"
        ));
        assert!(matches!(
            parse(&["auto", "install", "submit", "--plan", "plan_1", "--key", "k", "--detach"]),
            InstallAction::Submit { plan, key: Some(key), detach: true } if plan == "plan_1" && key == "k"
        ));
        assert!(matches!(parse(&["auto", "install", "task", "job_1"]), InstallAction::Task { task_id } if task_id == "job_1"));
        assert!(matches!(parse(&["auto", "install", "tasks"]), InstallAction::Tasks));
        assert!(matches!(parse(&["auto", "install", "run"]), InstallAction::Run));
        let (app, op, yes, key) = shorthand(&["auto", "install", "helix", "--op", "update", "--yes"]);
        assert_eq!((app.as_deref(), op.as_str(), yes, key), (Some("helix"), "update", true, None));
        let (app, _, _, _) = shorthand(&["auto", "install"]);
        assert_eq!(app, None, "no item and no subcommand is a usage error, not an install");
        // The configuration-file install keeps its own route.
        assert!(matches!(
            Cli::try_parse_from(["auto", "env", "install", "am.at"]).unwrap().command,
            Some(Commands::Env { action: crate::cli_spec::EnvAction::Install { file } }) if file == "am.at"
        ));
        eprintln!("route-parse {} ms", t.elapsed().as_millis());
    }

    #[test]
    fn ops_and_scopes_are_closed_sets() {
        let t = Instant::now();
        assert_eq!(parse_op("install"), Ok(Op::Install));
        assert_eq!(parse_op("upgrade"), Ok(Op::Update));
        assert_eq!(parse_op("remove"), Ok(Op::Uninstall));
        assert!(parse_op("install; rm -rf /").is_err());
        assert!(parse_op("").is_err());
        assert_eq!(parse_scope("user"), Ok(Scope::User));
        assert!(parse_scope("admin").is_err());
        eprintln!("ops {} ms", t.elapsed().as_millis());
    }
}
