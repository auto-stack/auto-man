use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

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
}
