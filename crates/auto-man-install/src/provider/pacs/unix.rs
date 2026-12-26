use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use super::layout::Layout;
use crate::contract::{Code, InstallError, Result};
use crate::store::{ProfileLock, LOCK_TIMEOUT};

fn launcher_error(path: &Path, error: io::Error) -> InstallError {
    InstallError::new(Code::ProviderFailed, format!("{}: {error}", path.display()))
}

fn launcher_script(id: &str) -> Vec<u8> {
    format!(
        "#!/bin/sh\n\
# auto-pacs-launcher/1\n\
set -eu\n\
BIN_DIR=$(CDPATH= cd -- \"$(dirname -- \"$0\")\" && pwd)\n\
APP_DIR=\"$BIN_DIR/../apps/{id}\"\n\
TARGET_FILE=\"$APP_DIR/.auto-launch-target\"\n\
[ -f \"$TARGET_FILE\" ] || {{ echo \"AutoPacs could not launch {id}: missing target\" >&2; exit 1; }}\n\
ENTRYPOINT=$(cat -- \"$TARGET_FILE\")\n\
case \"$ENTRYPOINT\" in\n\
  \"\"|/*|*../*|*/..|..|*\\\\*) echo \"AutoPacs could not launch {id}: invalid entrypoint\" >&2; exit 1 ;;\n\
esac\n\
exec \"$APP_DIR/$ENTRYPOINT\" \"$@\"\n"
    )
    .into_bytes()
}

pub fn check_launcher(bin: &Path, id: &str) -> Result<bool> {
    if !super::index::is_id(id) || !super::index::valid_path(id) {
        return Err(InstallError::new(
            Code::InvalidSchema,
            "invalid Unix launcher name",
        ));
    }
    let path = bin.join(id);
    let expected = launcher_script(id);
    match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(launcher_error(&path, e)),
        Ok(info) if info.file_type().is_file() && info.len() == expected.len() as u64 => {
            if fs::read(&path).map_err(|e| launcher_error(&path, e))? == expected {
                return Ok(true);
            }
        }
        Ok(_) => {}
    }
    Err(InstallError::new(
        Code::StateChanged,
        format!("launcher path is already occupied: {}", path.display()),
    ))
}

pub(super) fn ensure_launcher(layout: &Layout, id: &str) -> Result<()> {
    let bin = layout.bin();
    fs::create_dir_all(&bin).map_err(|e| launcher_error(&bin, e))?;
    let path = bin.join(id);
    if check_launcher(&bin, id)? {
        return Ok(());
    }
    let script = launcher_script(id);
    let mut temporary =
        tempfile::NamedTempFile::new_in(&bin).map_err(|e| launcher_error(&path, e))?;
    temporary
        .write_all(&script)
        .and_then(|_| temporary.as_file().sync_all())
        .map_err(|e| launcher_error(&path, e))?;
    let mut perms = temporary
        .as_file()
        .metadata()
        .map_err(|e| launcher_error(&path, e))?
        .permissions();
    perms.set_mode(0o755);
    fs::set_permissions(temporary.path(), perms).map_err(|e| launcher_error(&path, e))?;
    temporary
        .persist_noclobber(&path)
        .map_err(|e| launcher_error(&path, e.error))?;
    Ok(())
}

pub(super) fn desktop_dir(layout: &Layout) -> PathBuf {
    if let Ok(default) = super::default_root() {
        if layout.root == default {
            return layout
                .root
                .parent()
                .unwrap_or(&layout.root)
                .join("applications");
        }
    }
    layout.root.join("applications")
}

fn desktop_entry_path(layout: &Layout, id: &str) -> PathBuf {
    desktop_dir(layout).join(format!("auto-pacs-{id}.desktop"))
}

fn map_xdg_categories(category: Option<&str>) -> &'static str {
    match category.unwrap_or("") {
        "browser" => "Network;WebBrowser;",
        "editor" => "Utility;TextEditor;Development;",
        "system" => "System;Utility;",
        _ => "Utility;",
    }
}

fn sanitize_desktop_value(raw: &str) -> String {
    raw.chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .to_owned()
}

fn quote_exec_path(path: &Path) -> String {
    let raw = sanitize_desktop_value(&path.to_string_lossy());
    let escaped = raw.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

pub(super) fn write_desktop_entry(
    layout: &Layout,
    id: &str,
    title: &str,
    title_zh: Option<&str>,
    summary: &str,
    icon: Option<&str>,
    category: Option<&str>,
    version: &str,
) -> Result<PathBuf> {
    if !super::index::is_id(id) || !super::index::valid_path(id) {
        return Err(InstallError::new(
            Code::InvalidSchema,
            "invalid Unix desktop entry id",
        ));
    }
    let dir = desktop_dir(layout);
    fs::create_dir_all(&dir).map_err(|e| launcher_error(&dir, e))?;
    let path = desktop_entry_path(layout, id);
    let exec_line = format!("{} %U", quote_exec_path(&layout.bin().join(id)));
    let name = sanitize_desktop_value(title);
    let icon_name = icon
        .map(sanitize_desktop_value)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "application-x-executable".to_owned());
    let comment = sanitize_desktop_value(summary);
    let ver = sanitize_desktop_value(version);
    let mut lines = vec![
        "[Desktop Entry]".to_owned(),
        "Type=Application".to_owned(),
        "Version=1.5".to_owned(),
        format!("Name={}", if name.is_empty() { id } else { &name }),
    ];
    if let Some(zh) = title_zh.map(sanitize_desktop_value).filter(|s| !s.is_empty()) {
        lines.push(format!("Name[zh_CN]={zh}"));
    }
    if !comment.is_empty() {
        lines.push(format!("Comment={comment}"));
    }
    lines.push(format!("Exec={exec_line}"));
    lines.push(format!("Icon={icon_name}"));
    lines.push(format!("Categories={}", map_xdg_categories(category)));
    lines.push("Terminal=false".to_owned());
    lines.push("StartupNotify=true".to_owned());
    lines.push(format!("X-AutoPacs-Id={id}"));
    lines.push(format!("X-AutoPacs-Version={ver}"));
    let content = format!("{}\n", lines.join("\n"));

    let mut temp = tempfile::NamedTempFile::new_in(&dir).map_err(|e| launcher_error(&path, e))?;
    temp.write_all(content.as_bytes())
        .and_then(|_| temp.as_file().sync_all())
        .map_err(|e| launcher_error(&path, e))?;
    let mut perms = temp
        .as_file()
        .metadata()
        .map_err(|e| launcher_error(&path, e))?
        .permissions();
    perms.set_mode(0o644);
    fs::set_permissions(temp.path(), perms).map_err(|e| launcher_error(&path, e))?;
    temp.persist(&path).map_err(|e| launcher_error(&path, e.error))?;
    Ok(path)
}

pub(super) fn update_desktop_entry_version(
    layout: &Layout,
    id: &str,
    new_version: &str,
) -> Result<()> {
    let path = desktop_entry_path(layout, id);
    let Ok(existing) = fs::read_to_string(&path) else {
        return Ok(());
    };
    let marker = format!("X-AutoPacs-Id={id}");
    if !existing.lines().any(|line| line == marker) {
        return Ok(());
    }
    let ver = sanitize_desktop_value(new_version);
    let mut updated = Vec::new();
    let mut replaced = false;
    for line in existing.lines() {
        if line.starts_with("X-AutoPacs-Version=") {
            updated.push(format!("X-AutoPacs-Version={ver}"));
            replaced = true;
        } else {
            updated.push(line.to_owned());
        }
    }
    if !replaced {
        updated.push(format!("X-AutoPacs-Version={ver}"));
    }
    let content = format!("{}\n", updated.join("\n"));
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let mut temp = tempfile::NamedTempFile::new_in(dir).map_err(|e| launcher_error(&path, e))?;
    temp.write_all(content.as_bytes())
        .and_then(|_| temp.as_file().sync_all())
        .map_err(|e| launcher_error(&path, e))?;
    temp.persist(&path).map_err(|e| launcher_error(&path, e.error))?;
    Ok(())
}

pub(super) fn remove_desktop_entry(layout: &Layout, id: &str) -> Result<()> {
    let path = desktop_entry_path(layout, id);
    let info = match fs::symlink_metadata(&path) {
        Ok(info) => info,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(launcher_error(&path, e)),
    };
    if !info.file_type().is_file() {
        return Ok(());
    }
    let existing = fs::read_to_string(&path).map_err(|e| launcher_error(&path, e))?;
    let marker = format!("X-AutoPacs-Id={id}");
    if existing.lines().any(|line| line == marker) {
        fs::remove_file(&path).map_err(|e| launcher_error(&path, e))?;
    }
    Ok(())
}

pub(super) fn remove_launcher(layout: &Layout, id: &str) -> Result<()> {
    let bin = layout.bin();
    match check_launcher(&bin, id) {
        Ok(true) => {
            let path = bin.join(id);
            fs::remove_file(&path).map_err(|e| launcher_error(&path, e))?;
            Ok(())
        }
        Ok(false) => Ok(()),
        // Never remove a third-party binary that replaced our launcher.
        Err(err) if err.code == Code::StateChanged => Ok(()),
        Err(err) => Err(err),
    }
}

pub(super) fn activate(
    layout: &Layout,
    id: &str,
    payload: &Path,
    destination: &Path,
) -> Result<()> {
    let _lock = ProfileLock::acquire(&layout.root.join(".auto-pacs.lock"), LOCK_TIMEOUT)?;
    let bin = layout.bin();
    let path = bin.join(id);
    let already_linked = check_launcher(&bin, id)?;
    if !already_linked {
        let script = launcher_script(id);
        let mut temporary =
            tempfile::NamedTempFile::new_in(&bin).map_err(|e| launcher_error(&path, e))?;
        temporary
            .write_all(&script)
            .and_then(|_| temporary.as_file().sync_all())
            .map_err(|e| launcher_error(&path, e))?;
        let mut perms = temporary
            .as_file()
            .metadata()
            .map_err(|e| launcher_error(&path, e))?
            .permissions();
        perms.set_mode(0o755);
        fs::set_permissions(temporary.path(), perms).map_err(|e| launcher_error(&path, e))?;
        temporary
            .persist_noclobber(&path)
            .map_err(|e| launcher_error(&path, e.error))?;
    }
    if let Err(e) = fs::rename(payload, destination) {
        if !already_linked && check_launcher(&bin, id).is_ok_and(|found| found) {
            fs::remove_file(&path).map_err(|e| launcher_error(&path, e))?;
        }
        return Err(launcher_error(destination, e));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unix_launcher_forwards_arguments_spaces_and_exit_status() {
        let temporary = tempfile::tempdir().unwrap();
        let layout = Layout::new(temporary.path().join("Test Tools").join("auto"));
        let package = "test-tool";
        let staging = temporary.path().join("payload");
        let destination = layout.apps().join(package);
        let app_files = staging.join("app files");
        fs::create_dir_all(&app_files).unwrap();
        fs::create_dir_all(layout.apps()).unwrap();
        fs::create_dir_all(layout.bin()).unwrap();

        let probe = app_files.join("probe");
        fs::write(
            &probe,
            "#!/bin/sh\nif [ \"${1:-}\" = \"--fail\" ]; then exit 42; fi\nprintf 'ARGS:'\nfor a in \"$@\"; do printf '[%s]' \"$a\"; done\nprintf '\\n'\n",
        )
        .unwrap();
        let mut perms = fs::metadata(&probe).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&probe, perms).unwrap();
        fs::write(
            staging.join(super::super::launcher_target::TARGET_FILE),
            "app files/probe",
        )
        .unwrap();

        activate(&layout, package, &staging, &destination).unwrap();
        let launcher = layout.bin().join("test-tool");
        let outside = temporary.path().join("outside");
        fs::create_dir_all(&outside).unwrap();

        let output = std::process::Command::new(&launcher)
            .args(["hello world", "中文参数"])
            .current_dir(&outside)
            .output()
            .unwrap();
        assert!(output.status.success(), "launcher result: {output:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            "ARGS:[hello world][中文参数]\n"
        );

        let failed = std::process::Command::new(&launcher)
            .arg("--fail")
            .current_dir(&outside)
            .output()
            .unwrap();
        assert_eq!(failed.status.code(), Some(42));
    }

    #[test]
    fn unix_launcher_collision_preserves_existing_file() {
        let bin = tempfile::tempdir().unwrap();
        let occupied = bin.path().join("test-tool");
        fs::write(&occupied, "existing program").unwrap();
        let error = check_launcher(bin.path(), "test-tool").unwrap_err();
        assert_eq!(error.code, Code::StateChanged);
        assert_eq!(fs::read_to_string(occupied).unwrap(), "existing program");
    }

    #[test]
    fn unix_desktop_entry_install_update_and_uninstall_lifecycle() {
        let tmp = tempfile::tempdir().unwrap();
        let layout = Layout::new(tmp.path().join("Custom Root"));
        let path = write_desktop_entry(
            &layout,
            "auto-scape",
            "AutoScape",
            Some("AutoScape 浏览器"),
            "Desktop browser\nwith newline",
            Some("globe"),
            Some("browser"),
            "1.0.0",
        )
        .unwrap();
        assert_eq!(path, tmp.path().join("Custom Root").join("applications").join("auto-pacs-auto-scape.desktop"));
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("Name=AutoScape\n"));
        assert!(text.contains("Name[zh_CN]=AutoScape 浏览器\n"));
        assert!(text.contains("Comment=Desktop browserwith newline\n"));
        assert!(text.contains("Categories=Network;WebBrowser;\n"));
        assert!(text.contains("Icon=globe\n"));
        assert!(text.contains("X-AutoPacs-Id=auto-scape\n"));
        assert!(text.contains("X-AutoPacs-Version=1.0.0\n"));

        update_desktop_entry_version(&layout, "auto-scape", "1.1.0").unwrap();
        let updated = fs::read_to_string(&path).unwrap();
        assert!(updated.contains("X-AutoPacs-Version=1.1.0\n"));

        remove_desktop_entry(&layout, "auto-scape").unwrap();
        assert!(!path.exists());

        // Never delete a foreign file lacking our marker.
        fs::write(&path, "[Desktop Entry]\nName=Foreign\n").unwrap();
        remove_desktop_entry(&layout, "auto-scape").unwrap();
        assert!(path.exists());
    }
}
