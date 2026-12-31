use std::io::IsTerminal;
use std::time::Duration;

use auto_man_install::contract::{Code, InstallError, Plan, Task, TaskState};
use auto_man_install::provider::InstallProgress;
use console::style;
use dialoguer::theme::{ColorfulTheme, SimpleTheme, Theme};
use indicatif::{HumanBytes, ProgressBar, ProgressDrawTarget, ProgressStyle};

pub(super) struct InstallTerminal {
    animated: bool,
    color: bool,
    active: Option<ProgressBar>,
    checkpoint: u64,
}

impl InstallTerminal {
    pub(super) fn new(interactive: bool) -> Self {
        let interactive = interactive && std::io::stderr().is_terminal();
        Self {
            animated: interactive && !ProgressDrawTarget::stderr().is_hidden(),
            color: interactive
                && console::colors_enabled_stderr()
                && std::env::var_os("NO_COLOR").is_none(),
            active: None,
            checkpoint: 0,
        }
    }

    fn with_theme<T>(&self, prompt: impl FnOnce(&dyn Theme) -> T) -> T {
        if self.color {
            prompt(&ColorfulTheme::default())
        } else {
            prompt(&SimpleTheme)
        }
    }

    fn line(text: &str) {
        eprintln!("  {text}");
    }

    pub(super) fn preview(&self, plan: &Plan) {
        let version = plan.target_version.as_deref().unwrap_or("latest");
        eprintln!();
        eprintln!(
            "  {}  {}",
            style(format!(" {} ", plan.op.as_str().to_uppercase()))
                .for_stderr()
                .black()
                .on_cyan()
                .bold()
                .force_styling(self.color),
            style(format!("{}  {version}", plan.title))
                .for_stderr()
                .bold()
                .force_styling(self.color)
        );
        eprintln!(
            "  │ Provider   {} · {}",
            plan.target.provider,
            plan.target.scope.as_str()
        );
        if let Some(path) = &plan.install_path {
            eprintln!("  │ Folder     {}", path.display());
        }
        if let Some(size) = plan.estimated_download_bytes {
            eprintln!("  │ Download   {}", HumanBytes(size));
        }
        if plan.requires_elevation {
            Self::line("│ Requires administrator confirmation");
        }
        Self::line("└");
    }

    pub(super) fn confirm(&self, message: &str) -> auto_man_install::Result<bool> {
        self.with_theme(|theme| {
            dialoguer::Confirm::with_theme(theme)
                .with_prompt(message)
                .default(false)
                .interact_opt()
                .map(|answer| answer.unwrap_or(false))
                .map_err(prompt_error)
        })
    }

    #[cfg(windows)]
    pub(super) fn install_root(&self) -> auto_man_install::Result<std::path::PathBuf> {
        use std::path::PathBuf;

        use auto_man_install::provider::pacs;
        use dialoguer::{Input, Select};

        let drives = pacs::drives();
        let default = pacs::default_root()?;
        if drives.is_empty() {
            return Err(InstallError::new(
                Code::ReadFailed,
                "No local fixed drive is available",
            ));
        }
        let suggested = |drive| {
            if pacs::drive_letter(&default) == Some(drive) {
                default.clone()
            } else {
                PathBuf::from(format!(r"{drive}:\auto"))
            }
        };
        let initial = drives
            .iter()
            .position(|drive| Some(*drive) == pacs::drive_letter(&default))
            .unwrap_or(0);
        let options = drives
            .iter()
            .map(|&drive| format!("{drive}:"))
            .collect::<Vec<_>>();
        eprintln!();
        eprintln!(
            "  {}  First install",
            style("AutoPacs")
                .for_stderr()
                .cyan()
                .bold()
                .force_styling(self.color)
        );
        eprintln!("  Choose a drive with ↑ / ↓ and Enter. Esc cancels.");
        self.with_theme(|theme| {
            let index = Select::with_theme(theme)
                .with_prompt("1. Installation drive")
                .items(&options)
                .default(initial)
                .interact_opt()
                .map_err(prompt_error)?
                .ok_or_else(|| InstallError::new(Code::Interrupted, "Installation cancelled"))?;
            let drive = drives[index];
            eprintln!("  The installation root will contain apps and bin.");
            let folder: String = Input::with_theme(theme)
                .with_prompt("2. Unified installation root")
                .default(suggested(drive).display().to_string())
                .validate_with(|input: &String| {
                    let path = PathBuf::from(input.trim().trim_matches('"'));
                    if pacs::drive_letter(&path) == Some(drive)
                        && pacs::validate_root(&path).is_ok()
                    {
                        Ok(())
                    } else {
                        Err(format!("Enter an absolute directory on {drive}:."))
                    }
                })
                .interact_text()
                .map_err(prompt_error)?;
            Ok(PathBuf::from(folder.trim().trim_matches('"')))
        })
    }

    fn phase(&mut self, message: &'static str) {
        self.finish_progress();
        if self.animated {
            let bar = ProgressBar::new_spinner();
            bar.set_draw_target(ProgressDrawTarget::stderr_with_hz(12));
            let template = if self.color {
                "  {spinner:.cyan} {msg}"
            } else {
                "  {spinner} {msg}"
            };
            bar.set_style(
                ProgressStyle::with_template(template).expect("fixed install spinner template"),
            );
            bar.set_message(message);
            bar.enable_steady_tick(Duration::from_millis(100));
            self.active = Some(bar);
        } else {
            Self::line(message);
        }
    }

    pub(super) fn progress(&mut self, event: InstallProgress) {
        match event {
            InstallProgress::CheckingIndex => self.phase("Checking signed AutoPacs index"),
            InstallProgress::Connecting { total } => {
                self.phase("Connecting to GitHub Releases");
                if let Some(bar) = &self.active {
                    bar.set_message(format!(
                        "Connecting to GitHub Releases · {}",
                        HumanBytes(total)
                    ));
                }
            }
            InstallProgress::Downloading { bytes: 0, total } => {
                self.finish_progress();
                self.checkpoint = 0;
                if self.animated {
                    let bar = ProgressBar::new(total);
                    bar.set_draw_target(ProgressDrawTarget::stderr_with_hz(12));
                    let template = if self.color {
                        "  {spinner:.cyan} Downloading {bytes}/{total_bytes} · {bytes_per_sec}\n  [{wide_bar:.cyan/blue}] {percent:>3}% · ETA {eta}"
                    } else {
                        "  {spinner} Downloading {bytes}/{total_bytes} · {bytes_per_sec}\n  [{wide_bar}] {percent:>3}% · ETA {eta}"
                    };
                    bar.set_style(
                        ProgressStyle::with_template(template)
                            .expect("fixed install download template")
                            .progress_chars("━╸─"),
                    );
                    bar.enable_steady_tick(Duration::from_millis(100));
                    self.active = Some(bar);
                } else {
                    Self::line(&format!("Downloading {}", HumanBytes(total)));
                }
            }
            InstallProgress::Downloading { bytes, total } => {
                if let Some(bar) = &self.active {
                    bar.set_position(bytes);
                } else if total != 0 {
                    let checkpoint = bytes.saturating_mul(4) / total;
                    if checkpoint > self.checkpoint {
                        self.checkpoint = checkpoint;
                        Self::line(&format!(
                            "Downloaded {} / {} ({}%)",
                            HumanBytes(bytes),
                            HumanBytes(total),
                            bytes.saturating_mul(100) / total
                        ));
                    }
                }
            }
            InstallProgress::Verifying => self.phase("Verifying download length and SHA-256"),
            InstallProgress::Extracting => self.phase("Extracting and verifying package files"),
            InstallProgress::Activating => self.phase("Finishing installation"),
        }
    }

    pub(super) fn finish_progress(&mut self) {
        if let Some(bar) = self.active.take() {
            bar.finish_and_clear();
        }
    }

    pub(super) fn error(&mut self, title: &str, code: Code, message: &str) {
        self.finish_progress();
        eprintln!();
        eprintln!(
            "  {}  {}",
            style(if code == Code::Interrupted {
                " CANCELLED "
            } else {
                " ERROR "
            })
            .for_stderr()
            .white()
            .on_red()
            .bold()
            .force_styling(self.color),
            style(title).for_stderr().bold().force_styling(self.color)
        );
        eprintln!("  │ {message}");
        if code == Code::ProviderUnavailable
            && (message.contains("github.com") || message.contains("githubusercontent.com"))
            && !message.contains("returned HTTP")
        {
            if let Ok(Some(profile)) = auto_man_install::provider::pacs::active_omega_profile() {
                let label: String = profile.chars().take(64).collect();
                Self::line(&format!("│ Omega profile      {label:?}"));
                Self::line("│ Check Omega rules for github.com and *.githubusercontent.com.");
            } else if let Some(proxy) = auto_man_install::provider::pacs::explicit_proxy_label() {
                Self::line(&format!("│ Configured proxy   {proxy}"));
                Self::line(
                    "│ Check that the proxy can reach GitHub and NO_PROXY leaves GitHub proxied.",
                );
            } else {
                Self::line("│ Set Omega rules for github.com and *.githubusercontent.com,");
                Self::line("│ or set HTTPS_PROXY to your local HTTP proxy.");
                Self::line("│ PowerShell example for v2rayN's HTTP port 10809:");
                Self::line("│   $env:HTTPS_PROXY = 'http://127.0.0.1:10809'");
            }
            Self::line("│ Retry after confirming the connection to GitHub.");
        }
        Self::line(&format!("└ {code}"));
    }

    pub(super) fn result(&mut self, task: &Task) {
        self.finish_progress();
        match task.state {
            TaskState::Succeeded => {
                eprintln!();
                eprintln!(
                    "  {}  {}",
                    style(" DONE ")
                        .for_stderr()
                        .black()
                        .on_green()
                        .bold()
                        .force_styling(self.color),
                    style(&task.title)
                        .for_stderr()
                        .bold()
                        .force_styling(self.color)
                );
                if let Some(installed) = &task.after {
                    if let Some(version) = &installed.version {
                        Self::line(&format!("│ Version     {version}"));
                    }
                    if let Some(path) = &installed.install_path {
                        Self::line(&format!("│ Folder      {}", path.display()));
                        Self::line("│ Downloaded ZIP removed");
                        if task.target.provider == auto_man_install::provider::pacs::PROVIDER {
                            let id = &task.target.package_id;
                            if let Some(root) = path.parent().and_then(std::path::Path::parent) {
                                let bin_dir = root.join("bin");
                                let launcher_name = if cfg!(windows) {
                                    format!("{id}.exe")
                                } else {
                                    id.clone()
                                };
                                let launcher = bin_dir.join(launcher_name);
                                if launcher.is_file() {
                                    Self::line(&format!("│ Launcher    {}", launcher.display()));
                                    if std::env::var_os("AUTO_INSTALL_STATE_DIR").is_none() {
                                        if cfg!(windows) {
                                            Self::line(&format!("│ Run         {id} (open a new terminal to refresh PATH)"));
                                        } else {
                                            Self::line(&format!("│ Run         {} (or add {} to PATH)", launcher.display(), bin_dir.display()));
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                Self::line(&format!("└ Task        {}", task.task_id));
            }
            TaskState::Failed | TaskState::Interrupted => {
                let title = format!("{} {}", task.op.as_str(), task.title);
                if let Some(failure) = &task.failure {
                    self.error(&title, failure.code, &failure.message);
                } else {
                    self.error(
                        &title,
                        Code::Interrupted,
                        "The installation did not finish.",
                    );
                }
                Self::line(&format!("  Task {}", task.task_id));
            }
            _ => Self::line(&format!("Queued {} · {}", task.title, task.task_id)),
        }
    }
}

fn prompt_error(error: dialoguer::Error) -> InstallError {
    InstallError::new(
        Code::ReadFailed,
        format!("Could not read terminal input: {error}"),
    )
}
