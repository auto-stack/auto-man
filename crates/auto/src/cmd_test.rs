//! PLAN-014 T-03：`auto test`/`auto test:ui` 命令编排（自 main.rs 原样收编）。
//! 职责：.at 测试收集与运行报告；Playwright 一次性 runner 及其
//! PATH/包管理器/子进程 live 输出助手（command_exists/pkg_cmd/
//! run_command_live 随唯一消费者同迁）。行为合同：错误文案/退出码/
//! live stdio 语义零改。
use crate::cli_spec::{init_logger, println_logo};

/// Plan 366a-3 (`auto test:ui`): is a command available in PATH?
pub(crate) fn command_exists(cmd: &str) -> bool {
    #[cfg(windows)]
    let check = std::process::Command::new("where").arg(cmd).output();
    #[cfg(not(windows))]
    let check = std::process::Command::new("which").arg(cmd).output();
    check.map(|o| o.status.success()).unwrap_or(false)
}

/// Plan 366a-3: JS package manager detection (bun > pnpm > npm), same
/// preference order as the vue dev-server tooling.
pub(crate) fn pkg_cmd() -> &'static str {
    if command_exists("bun") {
        "bun"
    } else if command_exists("pnpm") {
        "pnpm"
    } else {
        "npm"
    }
}

/// Plan 366a-3: run a command with live output (inherits stdio). On Windows,
/// cmd.exe /C resolves npm/pnpm/bun .cmd shims from PATH.
pub(crate) fn run_command_live(
    cmd: &str,
    args: &[&str],
    cwd: &std::path::Path,
) -> Result<(), String> {
    use std::process::Stdio;
    #[cfg(windows)]
    let status = {
        let mut full_args = vec!["/C", cmd];
        full_args.extend(args);
        std::process::Command::new("cmd")
            .args(&full_args)
            .current_dir(cwd)
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .status()
            .map_err(|e| format!("Failed to run {}: {}", cmd, e))?
    };
    #[cfg(not(windows))]
    let status = std::process::Command::new(cmd)
        .args(args)
        .current_dir(cwd)
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .map_err(|e| format!("Failed to run {}: {}", cmd, e))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{} exited with code {:?}", cmd, status.code()))
    }
}

pub(crate) fn test(
    dir: Option<String>,
    filter: Option<String>,
    verbose: bool,
) -> miette::Result<()> {
    let _ = (dir, filter, verbose);
    Err(miette::miette!(
        "ace.test/vm-retired: legacy AutoVM `auto test` runner retired by PLAN-1317; use `cargo t` or `auto-case`"
    ))
}

/// TestUi 臂参数（clap 变体字段一一对应）。
pub(crate) struct TestUiArgs {
    pub(crate) dir: Option<String>,
    pub(crate) headed: bool,
    pub(crate) filter: Option<String>,
    pub(crate) report: bool,
}

pub(crate) fn test_ui(ai_mode: bool, a: TestUiArgs) -> miette::Result<()> {
    let TestUiArgs {
        dir,
        headed,
        filter,
        report,
    } = a;
    if !ai_mode {
        init_logger();
        println_logo();
    }
    let project = std::path::PathBuf::from(dir.unwrap_or_else(|| ".".to_string()));
    let tests_dir = project.join("tests");
    let config = tests_dir.join("playwright.config.ts");
    if !config.is_file() {
        eprintln!("error: {} not found", config.display());
        eprintln!("hint: `auto test:ui` expects the 017-chat style tests/ layout:");
        eprintln!("      playwright.config.ts + *.spec.ts + package.json + acceptance.atd");
        std::process::exit(1);
    }

    let pkg = pkg_cmd();
    if !command_exists(pkg) {
        eprintln!(
            "error: '{}' not found in PATH (required to run Playwright)",
            pkg
        );
        std::process::exit(1);
    }

    // First run: install @playwright/test and friends into tests/.
    let package_json = tests_dir.join("package.json");
    if package_json.is_file() && !tests_dir.join("node_modules").is_dir() {
        println!(
            "[test:ui] first run in {}: {} install ...",
            tests_dir.display(),
            pkg
        );
        if let Err(e) = run_command_live(pkg, &["install"], &tests_dir) {
            eprintln!("error: {}", e);
            std::process::exit(1);
        }
    }

    if report {
        // Prefer the project's own `report` script, fall back to npx.
        let has_script = |name: &str| {
            std::fs::read_to_string(&package_json)
                .map(|s| s.contains(&format!("\"{}\":", name)))
                .unwrap_or(false)
        };
        let args: Vec<&str> = if has_script("report") {
            vec!["run", "report"]
        } else {
            vec!["exec", "playwright", "show-report", "playwright-report"]
        };
        if let Err(e) = run_command_live(pkg, &args, &tests_dir) {
            eprintln!("error: {}", e);
            std::process::exit(1);
        }
        return Ok(());
    }

    // Build the playwright argv: `run test -- [--headed] [filter]`.
    let mut extra: Vec<String> = Vec::new();
    if headed {
        extra.push("--headed".to_string());
    }
    if let Some(f) = &filter {
        extra.push(f.clone());
    }
    let has_test_script = std::fs::read_to_string(&package_json)
        .map(|s| s.contains("\"test\":"))
        .unwrap_or(false);
    let mut args: Vec<String> = vec!["run".into(), "test".into(), "--".into()];
    args.extend(extra.clone());
    let arg_refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    if !has_test_script {
        // No package script: run the local playwright binary directly.
        let mut direct: Vec<String> = vec!["exec".into(), "playwright".into(), "test".into()];
        direct.extend(extra);
        let direct_refs: Vec<&str> = direct.iter().map(|s| s.as_str()).collect();
        println!(
            "[test:ui] {} {} (in {})",
            pkg,
            direct.join(" "),
            tests_dir.display()
        );
        if let Err(e) = run_command_live(pkg, &direct_refs, &tests_dir) {
            eprintln!("error: {}", e);
            std::process::exit(1);
        }
        return Ok(());
    }
    println!(
        "[test:ui] {} {} (in {}) — app must be running: auto run {}",
        pkg,
        args.join(" "),
        tests_dir.display(),
        project.display()
    );
    if let Err(e) = run_command_live(pkg, &arg_refs, &tests_dir) {
        eprintln!("error: {}", e);
        std::process::exit(1);
    }
    Ok(())
}
