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
    Run,
    /// Preview and run one operation on one catalog item
    App {
        /// Catalog item id
        id: String,
        /// install | update | uninstall
        #[arg(long, default_value = "install")]
        op: String,
        /// Required scope
        #[arg(long)]
        scope: Option<String>,
        /// Skip the confirmation prompt
        #[arg(long)]
        yes: bool,
        /// Idempotency key passed to `submit`
        #[arg(long)]
        key: Option<String>,
    },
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
        InstallAction::Run => match service().drive() {
            Ok(list) => {
                let failed = list.tasks.iter().any(|t| matches!(t.state, TaskState::Failed | TaskState::Interrupted));
                emit(&list, format);
                if failed {
                    EXIT_FAILED
                } else {
                    EXIT_OK
                }
            }
            Err(e) => fail(e),
        },
        InstallAction::App { id, op, scope, yes, key } => {
            let op = match parse_op(&op) {
                Ok(op) => op,
                Err(m) => return usage(m),
            };
            let scope = match scope.as_deref().map(parse_scope).transpose() {
                Ok(s) => s,
                Err(m) => return usage(m),
            };
            app(id, op, scope, yes, key, format)
        }
    }
}

/// `auto install <app>`: preview, confirm, submit, read back.
fn app(id: String, op: Op, scope: Option<Scope>, yes: bool, key: Option<String>, format: Option<crate::OutputFormat>) -> i32 {
    let svc = service();
    let plan = match svc.plan(&PlanRequest { op, id, scope }) {
        Ok(p) => p,
        Err(e) => return fail(e),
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
        if !std::io::stdin().is_terminal() {
            eprintln!("refused: no terminal to confirm; pass --yes");
            return EXIT_FAILED;
        }
        eprint!("proceed? [y/N] ");
        let mut answer = String::new();
        if std::io::stdin().read_to_string(&mut answer).is_err() || !answer.trim().eq_ignore_ascii_case("y") {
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

fn usage(message: String) -> i32 {
    eprintln!(
        "{}",
        serde_json::json!({
            "schema_version": SCHEMA_VERSION,
            "interface": INTERFACE,
            "error": { "code": "invalid_argument", "message": message }
        })
    );
    EXIT_USAGE
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli_spec::{Cli, Commands};

    fn parse(args: &[&str]) -> InstallAction {
        match Cli::try_parse_from(args).expect("parses").command.expect("command") {
            Commands::Install { action } => action,
            other => panic!("not install: {other:?}"),
        }
    }

    #[test]
    fn install_route_parses_structured_subcommands() {
        let t = Instant::now();
        assert!(matches!(parse(&["auto", "install", "catalog", "编辑器"]), InstallAction::Catalog { query: Some(_) }));
        assert!(matches!(parse(&["auto", "install", "inventory"]), InstallAction::Inventory));
        assert!(matches!(
            parse(&["auto", "install", "plan", "--op", "uninstall", "--id", "helix", "--scope", "user"]),
            InstallAction::Plan { op, id, scope: Some(Scope::User) } if op == "uninstall" && id == "helix"
        ));
        assert!(matches!(
            parse(&["auto", "install", "submit", "--plan", "plan_1", "--key", "k", "--detach"]),
            InstallAction::Submit { plan, key: Some(key), detach: true } if plan == "plan_1" && key == "k"
        ));
        assert!(matches!(parse(&["auto", "install", "task", "job_1"]), InstallAction::Task { task_id } if task_id == "job_1"));
        assert!(matches!(parse(&["auto", "install", "tasks"]), InstallAction::Tasks));
        assert!(matches!(parse(&["auto", "install", "run"]), InstallAction::Run));
        assert!(matches!(
            parse(&["auto", "install", "helix", "--op", "update", "--yes"]),
            InstallAction::App { id, op, yes, .. } if id == "helix" && op == "update" && yes
        ));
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
