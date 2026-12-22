//! `autonix-install`: command-line entry over the shared `auto-man-install`
//! core (auto.install/1), packaged for Aunix x86-64 next to
//! `auto-install-ui-host` (OS-108 Phase 2 / D05-A). Same state directory,
//! tasks and profile as the host bridge; JSON output mirrors the contract.

use std::process::ExitCode;

use auto_man_install::contract::*;
type StdResult<T, E> = std::result::Result<T, E>;
use auto_man_install::service::{default_catalog_path, default_state_dir, InstallService};
use serde::Serialize;

const USAGE: &str = "\
autonix-install — user-scope software manager (auto.install/1)

Usage:
  autonix-install catalog [query]
  autonix-install inventory
  autonix-install plan --op <install|update|uninstall> --id <item> [--scope user|system]
  autonix-install submit --plan <plan_id> [--key <idempotency_key>] [--detach]
  autonix-install run
  autonix-install task <task_id>
  autonix-install tasks
  autonix-install install <item> [--key <key>]
  autonix-install update <item> [--key <key>]
  autonix-install uninstall <item> [--key <key>]
";

fn error_json(e: &InstallError) -> String {
    serde_json::json!({
        "schema_version": SCHEMA_VERSION,
        "interface": INTERFACE,
        "error": e,
    })
    .to_string()
}

fn emit<T: Serialize>(value: &T) {
    println!(
        "{}",
        serde_json::to_string_pretty(value).unwrap_or_default()
    );
}

fn open() -> StdResult<InstallService, String> {
    InstallService::open(default_state_dir(), default_catalog_path()).map_err(|e| error_json(&e))
}

fn parse_op(s: &str) -> StdResult<Op, String> {
    match s {
        "install" | "add" => Ok(Op::Install),
        "update" | "upgrade" => Ok(Op::Update),
        "uninstall" | "remove" => Ok(Op::Uninstall),
        other => Err(format!(
            "unknown op `{other}` (install | update | uninstall)"
        )),
    }
}

fn parse_scope(s: &str) -> StdResult<Scope, String> {
    match s {
        "user" => Ok(Scope::User),
        "system" => Ok(Scope::System),
        other => Err(format!("unknown scope `{other}` (user | system)")),
    }
}

fn flags(args: &[String]) -> StdResult<(Vec<String>, Vec<(String, Option<String>)>), String> {
    let mut positional = Vec::new();
    let mut opts = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if let Some(name) = a.strip_prefix("--") {
            if name == "detach" {
                opts.push((name.to_string(), None));
                i += 1;
                continue;
            }
            let (key, val) = match name.split_once('=') {
                Some((k, v)) => (k.to_string(), v.to_string()),
                None => {
                    let v = args
                        .get(i + 1)
                        .ok_or_else(|| format!("missing value for --{name}"))?;
                    i += 1;
                    (name.to_string(), v.clone())
                }
            };
            opts.push((key, Some(val)));
        } else {
            positional.push(a.clone());
        }
        i += 1;
    }
    Ok((positional, opts))
}

fn opt<'a>(opts: &'a [(String, Option<String>)], key: &str) -> Option<&'a str> {
    opts.iter()
        .find(|(k, _)| k == key)
        .and_then(|(_, v)| v.as_deref())
}

fn has(opts: &[(String, Option<String>)], key: &str) -> bool {
    opts.iter().any(|(k, _)| k == key)
}

fn apply(
    svc: &InstallService,
    op: Op,
    id: &str,
    scope: Option<Scope>,
    key: Option<&str>,
) -> ExitCode {
    let plan = match svc.plan(&PlanRequest {
        op,
        id: id.to_string(),
        scope,
    }) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{}", error_json(&e));
            return ExitCode::from(1);
        }
    };
    let receipt = match svc.submit(&plan.plan_id, key, true) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("{}", error_json(&e));
            return ExitCode::from(1);
        }
    };
    match svc.task(&receipt.task_id) {
        Ok(task) => {
            let ok = matches!(task.state, TaskState::Succeeded | TaskState::Queued);
            emit(&task);
            if ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            }
        }
        Err(e) => {
            eprintln!("{}", error_json(&e));
            ExitCode::from(1)
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first() else {
        eprint!("{USAGE}");
        return ExitCode::from(2);
    };
    if matches!(cmd.as_str(), "-h" | "--help" | "help") {
        print!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let (positional, opts) = match flags(&args[1..]) {
        Ok(v) => v,
        Err(m) => {
            eprintln!("{m}");
            return ExitCode::from(2);
        }
    };
    let svc = match open() {
        Ok(s) => s,
        Err(m) => {
            eprintln!("{m}");
            return ExitCode::from(1);
        }
    };
    match cmd.as_str() {
        "catalog" | "search" => {
            let q = positional.first().map(String::as_str).unwrap_or("");
            match svc.catalog_view(q) {
                Ok(v) => {
                    emit(&v);
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("{}", error_json(&e));
                    ExitCode::from(1)
                }
            }
        }
        "inventory" | "installed" => match svc.inventory() {
            Ok(v) => {
                emit(&v);
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("{}", error_json(&e));
                ExitCode::from(1)
            }
        },
        "tasks" => match svc.tasks() {
            Ok(v) => {
                emit(&v);
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("{}", error_json(&e));
                ExitCode::from(1)
            }
        },
        "task" => {
            let Some(id) = positional.first() else {
                eprintln!("usage: autonix-install task <task_id>");
                return ExitCode::from(2);
            };
            match svc.task(id) {
                Ok(t) => {
                    let ok = !matches!(t.state, TaskState::Failed | TaskState::Interrupted);
                    emit(&t);
                    if ok {
                        ExitCode::SUCCESS
                    } else {
                        ExitCode::from(1)
                    }
                }
                Err(e) => {
                    eprintln!("{}", error_json(&e));
                    ExitCode::from(1)
                }
            }
        }
        "run" => match svc.drive() {
            Ok(v) => {
                let failed = v
                    .tasks
                    .iter()
                    .any(|t| matches!(t.state, TaskState::Failed | TaskState::Interrupted));
                emit(&v);
                if failed {
                    ExitCode::from(1)
                } else {
                    ExitCode::SUCCESS
                }
            }
            Err(e) => {
                eprintln!("{}", error_json(&e));
                ExitCode::from(1)
            }
        },
        "plan" => {
            let Some(op_s) = opt(&opts, "op") else {
                eprintln!(
                    "usage: autonix-install plan --op <op> --id <item> [--scope user|system]"
                );
                return ExitCode::from(2);
            };
            let Some(id) = opt(&opts, "id") else {
                eprintln!(
                    "usage: autonix-install plan --op <op> --id <item> [--scope user|system]"
                );
                return ExitCode::from(2);
            };
            let op = match parse_op(op_s) {
                Ok(v) => v,
                Err(m) => {
                    eprintln!("{m}");
                    return ExitCode::from(2);
                }
            };
            let scope = match opt(&opts, "scope").map(parse_scope).transpose() {
                Ok(v) => v,
                Err(m) => {
                    eprintln!("{m}");
                    return ExitCode::from(2);
                }
            };
            match svc.plan(&PlanRequest {
                op,
                id: id.to_string(),
                scope,
            }) {
                Ok(p) => {
                    emit(&p);
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("{}", error_json(&e));
                    ExitCode::from(1)
                }
            }
        }
        "submit" => {
            let Some(plan) = opt(&opts, "plan") else {
                eprintln!("usage: autonix-install submit --plan <plan_id> [--key <k>] [--detach]");
                return ExitCode::from(2);
            };
            match svc.submit(plan, opt(&opts, "key"), !has(&opts, "detach")) {
                Ok(r) => {
                    emit(&r);
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("{}", error_json(&e));
                    ExitCode::from(1)
                }
            }
        }
        "install" | "update" | "uninstall" => {
            let Some(id) = positional.first() else {
                eprintln!("usage: autonix-install {cmd} <item> [--key <key>]");
                return ExitCode::from(2);
            };
            let op = match parse_op(cmd) {
                Ok(v) => v,
                Err(m) => {
                    eprintln!("{m}");
                    return ExitCode::from(2);
                }
            };
            let scope = match opt(&opts, "scope").map(parse_scope).transpose() {
                Ok(v) => v,
                Err(m) => {
                    eprintln!("{m}");
                    return ExitCode::from(2);
                }
            };
            apply(&svc, op, id, scope, opt(&opts, "key"))
        }
        other => {
            eprintln!("unknown command `{other}`\n{USAGE}");
            ExitCode::from(2)
        }
    }
}
