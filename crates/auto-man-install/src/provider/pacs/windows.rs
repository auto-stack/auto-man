#[path = "user_path.rs"]
mod user_path;

use std::path::{Component, Path, PathBuf, Prefix};
use std::{
    fs,
    io::{self, Write},
    os::windows::fs::MetadataExt,
};

use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::Storage::FileSystem::{
    GetDriveTypeW, GetLogicalDrives, FILE_ATTRIBUTE_REPARSE_POINT,
};
use windows_sys::Win32::System::Registry::{
    RegGetValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
    RRF_SUBKEY_WOW6432KEY, RRF_SUBKEY_WOW6464KEY,
};
use windows_sys::Win32::System::WindowsProgramming::DRIVE_FIXED;

use super::index::RuntimeRequirement;
use super::layout::Layout;
use crate::contract::{Code, InstallError, Result};
use crate::store::{ProfileLock, LOCK_TIMEOUT};

const LAUNCHER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/auto-pacs-launcher.exe"));

// Separate builds of the same launcher can have different linker timestamps
// and CodeView PDB identities. Derive offsets solely from our embedded image,
// never from an existing file in the user's bin directory.
fn launcher_build_fields() -> Option<Vec<std::ops::Range<usize>>> {
    use object::{pe, pod, LittleEndian as LE};
    use std::mem::{offset_of, size_of};

    #[cfg(target_pointer_width = "64")]
    let image = object::read::pe::PeFile64::parse(LAUNCHER).ok()?;
    #[cfg(target_pointer_width = "32")]
    let image = object::read::pe::PeFile32::parse(LAUNCHER).ok()?;
    let coff = image.dos_header().nt_headers_offset() as usize + 4;
    let stamp = coff + offset_of!(pe::ImageFileHeader, time_date_stamp);
    let mut fields = vec![stamp..stamp + 4];
    if let Some(directory) = image.data_directory(pe::IMAGE_DIRECTORY_ENTRY_DEBUG) {
        let sections = image.section_table();
        let (base, _) = directory.file_range(&sections).ok()?;
        let data = directory.data(LAUNCHER, &sections).ok()?;
        let records = pod::slice_from_all_bytes::<pe::ImageDebugDirectory>(data).ok()?;
        for (i, record) in records.iter().enumerate() {
            let offset = base as usize + i * size_of::<pe::ImageDebugDirectory>();
            let stamp = offset + offset_of!(pe::ImageDebugDirectory, time_date_stamp);
            fields.push(stamp..stamp + 4);
            if record.typ.get(LE) == pe::IMAGE_DEBUG_TYPE_CODEVIEW {
                let start = record.pointer_to_raw_data.get(LE) as usize;
                if record.size_of_data.get(LE) >= 24 && LAUNCHER.get(start..start + 4)? == b"RSDS" {
                    // GUID (16) and age (4). Keep the signature and PDB name.
                    fields.push(start + 4..start + 24);
                }
            }
        }
    }
    Some(fields)
}

fn is_our_launcher(mut bytes: Vec<u8>) -> bool {
    if bytes.len() != LAUNCHER.len() {
        return false;
    }
    if bytes == LAUNCHER {
        return true;
    }
    let Some(fields) = launcher_build_fields() else {
        return false;
    };
    for field in fields {
        let Some(expected) = LAUNCHER.get(field.clone()) else {
            return false;
        };
        bytes[field].copy_from_slice(expected);
    }
    bytes == LAUNCHER
}

fn launcher_error(path: &Path, error: io::Error) -> InstallError {
    InstallError::new(Code::ProviderFailed, format!("{}: {error}", path.display()))
}

pub fn check_launcher(bin: &Path, id: &str) -> Result<bool> {
    if !super::index::valid_path(id) {
        return Err(InstallError::new(
            Code::InvalidSchema,
            "invalid Windows launcher name",
        ));
    }
    let path = bin.join(format!("{id}.exe"));
    match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(launcher_error(&path, e)),
        Ok(info)
            if info.is_file()
                && info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
                && info.len() == LAUNCHER.len() as u64 =>
        {
            if is_our_launcher(fs::read(&path).map_err(|e| launcher_error(&path, e))?) {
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

pub(super) fn ensure_launcher(
    layout: &Layout,
    id: &str,
    register_user_path: bool,
) -> Result<()> {
    let bin = layout.bin();
    fs::create_dir_all(&bin).map_err(|e| launcher_error(&bin, e))?;
    let path = bin.join(format!("{id}.exe"));
    if check_launcher(&bin, id)? {
        if register_user_path {
            user_path::register_bin(&bin)?;
        }
        return Ok(());
    }
    if register_user_path {
        user_path::register_bin(&bin)?;
    }
    let mut temporary =
        tempfile::NamedTempFile::new_in(&bin).map_err(|e| launcher_error(&path, e))?;
    temporary
        .write_all(LAUNCHER)
        .and_then(|_| temporary.as_file().sync_all())
        .map_err(|e| launcher_error(&path, e))?;
    temporary
        .persist_noclobber(&path)
        .map_err(|e| launcher_error(&path, e.error))?;
    Ok(())
}

pub(super) fn remove_launcher(layout: &Layout, id: &str) -> Result<()> {
    let bin = layout.bin();
    match check_launcher(&bin, id) {
        Ok(true) => {
            let path = bin.join(format!("{id}.exe"));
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
    register_user_path: bool,
) -> Result<()> {
    activate_inner(layout, id, payload, destination, register_user_path, false).map(|_| ())
}

pub(super) fn activate_or_replace(
    layout: &Layout,
    id: &str,
    payload: &Path,
    destination: &Path,
    register_user_path: bool,
) -> Result<bool> {
    activate_inner(layout, id, payload, destination, register_user_path, true)
}

fn verify_managed_dir(destination: &Path, id: &str) -> Result<()> {
    let meta = fs::symlink_metadata(destination).map_err(|e| launcher_error(destination, e))?;
    if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(InstallError::new(
            Code::StateChanged,
            format!(
                "refusing to replace unmanaged directory: {}",
                destination.display()
            ),
        ));
    }
    let receipt_path = destination.join(super::archive::RECEIPT);
    let receipt = super::index::read_json::<super::archive::Receipt>(&receipt_path)?;
    if !receipt.is_some_and(|r| r.id == id) {
        return Err(InstallError::new(
            Code::StateChanged,
            format!(
                "refusing to replace unmanaged directory: {}",
                destination.display()
            ),
        ));
    }
    Ok(())
}

fn activate_inner(
    layout: &Layout,
    id: &str,
    payload: &Path,
    destination: &Path,
    register_user_path: bool,
    allow_replace: bool,
) -> Result<bool> {
    let _lock = ProfileLock::acquire(&layout.root.join(".auto-pacs.lock"), LOCK_TIMEOUT)?;
    let bin = layout.bin();
    let path = bin.join(format!("{id}.exe"));
    let already_linked = check_launcher(&bin, id)?;

    let existing = match fs::symlink_metadata(destination) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        Err(e) => return Err(launcher_error(destination, e)),
        Ok(_) if allow_replace => {
            verify_managed_dir(destination, id)?;
            true
        }
        Ok(_) => {
            return Err(InstallError::new(
                Code::StateChanged,
                format!(
                    "installation path already exists: {}",
                    destination.display()
                ),
            ));
        }
    };

    if register_user_path {
        user_path::register_bin(&bin)?;
    }
    if !already_linked {
        let mut temporary =
            tempfile::NamedTempFile::new_in(&bin).map_err(|e| launcher_error(&path, e))?;
        temporary
            .write_all(LAUNCHER)
            .and_then(|_| temporary.as_file().sync_all())
            .map_err(|e| launcher_error(&path, e))?;
        temporary
            .persist_noclobber(&path)
            .map_err(|e| launcher_error(&path, e.error))?;
    }

    if existing {
        let backup = layout.apps().join(format!(
            ".auto-backup-{id}-{}-{}",
            std::process::id(),
            crate::util::now_ms()
        ));
        if let Err(e) = fs::rename(destination, &backup) {
            if !already_linked && check_launcher(&bin, id).is_ok_and(|found| found) {
                let _ = fs::remove_file(&path);
            }
            if e.kind() == io::ErrorKind::PermissionDenied {
                return Err(InstallError::new(
                    Code::ProviderFailed,
                    format!(
                        "cannot replace {} (is `{id}` currently running?): {e}",
                        destination.display()
                    ),
                ));
            }
            return Err(launcher_error(destination, e));
        }
        if let Err(e) = fs::rename(payload, destination) {
            let _ = fs::rename(&backup, destination);
            if !already_linked && check_launcher(&bin, id).is_ok_and(|found| found) {
                let _ = fs::remove_file(&path);
            }
            return Err(launcher_error(destination, e));
        }
        let _ = fs::remove_dir_all(&backup);
        return Ok(true);
    }

    if let Err(e) = fs::rename(payload, destination) {
        if !already_linked && check_launcher(&bin, id).is_ok_and(|found| found) {
            fs::remove_file(&path).map_err(|e| launcher_error(&path, e))?;
        }
        return Err(launcher_error(destination, e));
    }
    Ok(false)
}

pub fn drive_letter(path: &Path) -> Option<char> {
    match path.components().next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::Disk(letter) => Some(char::from(letter).to_ascii_uppercase()),
            _ => None,
        },
        _ => None,
    }
}

pub fn drives() -> Vec<char> {
    // SAFETY: GetLogicalDrives takes no arguments.
    let mask = unsafe { GetLogicalDrives() };
    (b'A'..=b'Z')
        .filter(|&letter| {
            let root = [u16::from(letter), b':' as u16, b'\\' as u16, 0];
            // SAFETY: root is a live, NUL-terminated drive-root string.
            mask & (1 << (letter - b'A')) != 0
                && unsafe { GetDriveTypeW(root.as_ptr()) } == DRIVE_FIXED
        })
        .map(char::from)
        .collect()
}

fn get_value(root: HKEY, path: &str, name: &str, kind: u32, buffer: &mut [u8]) -> Option<usize> {
    let path: Vec<u16> = path.encode_utf16().chain([0]).collect();
    let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
    let mut bytes = buffer.len() as u32;
    // SAFETY: both names are NUL terminated, and bytes describes the supplied buffer.
    let status = unsafe {
        RegGetValueW(
            root,
            path.as_ptr(),
            name.as_ptr(),
            kind,
            std::ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    (status == ERROR_SUCCESS && bytes as usize <= buffer.len()).then_some(bytes as usize)
}

fn webview2() -> bool {
    const KEY: &str =
        r"Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}";
    [
        (HKEY_CURRENT_USER, 0),
        (HKEY_LOCAL_MACHINE, RRF_SUBKEY_WOW6432KEY),
        (HKEY_LOCAL_MACHINE, RRF_SUBKEY_WOW6464KEY),
    ]
    .into_iter()
    .any(|(root, view)| {
        let mut buffer = [0; 128];
        let Some(len) = get_value(root, KEY, "pv", view | RRF_RT_REG_SZ, &mut buffer) else {
            return false;
        };
        let value: Vec<_> = buffer[..len]
            .chunks_exact(2)
            .map(|part| u16::from_le_bytes([part[0], part[1]]))
            .collect();
        String::from_utf16_lossy(&value)
            .trim_end_matches('\0')
            .split('.')
            .any(|part| part.parse::<u32>().is_ok_and(|n| n != 0))
    })
}

fn vc_runtime() -> bool {
    const KEY: &str = r"Software\Microsoft\VisualStudio\14.0\VC\Runtimes\x64";
    [RRF_SUBKEY_WOW6464KEY, RRF_SUBKEY_WOW6432KEY]
        .into_iter()
        .any(|view| {
            let read = |name| {
                let mut buffer = [0; 4];
                get_value(
                    HKEY_LOCAL_MACHINE,
                    KEY,
                    name,
                    view | RRF_RT_REG_DWORD,
                    &mut buffer,
                )
                .filter(|&len| len == 4)
                .map(|_| u32::from_le_bytes(buffer))
            };
            read("Installed") == Some(1)
                && read("Major")
                    .zip(read("Minor"))
                    .is_some_and(|version| version >= (14, 20))
        })
        || std::env::var_os("SystemRoot").is_some_and(|root| {
            let directory = PathBuf::from(root).join("System32");
            directory.join("vcruntime140.dll").is_file()
                && directory.join("vcruntime140_1.dll").is_file()
        })
}

pub fn verify_runtime(requirements: &[RuntimeRequirement]) -> Result<()> {
    for requirement in requirements {
        let available = match requirement.id.as_str() {
            "windows-webview2" => webview2(),
            "windows-vc-runtime-x64" => vc_runtime(),
            _ => false,
        };
        if !available {
            return Err(InstallError::new(
                Code::ProviderUnavailable,
                format!("required runtime unavailable: {}", requirement.name),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_build_of_our_launcher_can_be_reused_and_uninstalled() {
        let temp = tempfile::tempdir().unwrap();
        let layout = Layout::new(temp.path().join("auto"));
        fs::create_dir_all(layout.bin()).unwrap();
        let path = layout.bin().join("test-tool.exe");
        let mut previous = LAUNCHER.to_vec();
        for field in launcher_build_fields().unwrap() {
            previous[field.start] ^= 1;
        }
        assert_ne!(previous, LAUNCHER);
        fs::write(&path, &previous).unwrap();
        assert!(check_launcher(&layout.bin(), "test-tool").unwrap());
        ensure_launcher(&layout, "test-tool", false).unwrap();
        assert_eq!(fs::read(&path).unwrap(), previous);
        remove_launcher(&layout, "test-tool").unwrap();
        assert!(!path.exists());

        // A same-size replacement with modified contents remains untouched.
        let middle = previous.len() / 2;
        previous[middle] ^= 1;
        fs::write(&path, &previous).unwrap();
        assert_eq!(
            check_launcher(&layout.bin(), "test-tool").unwrap_err().code,
            Code::StateChanged
        );
        remove_launcher(&layout, "test-tool").unwrap();
        assert_eq!(fs::read(&path).unwrap(), previous);
    }

    #[test]
    fn launcher_forwards_arguments_and_exit_status() {
        let temporary = tempfile::tempdir().unwrap();
        let layout = Layout::new(temporary.path().join("Test Tools").join("auto"));
        let package = "test-tool";
        let staging = temporary.path().join("payload");
        let destination = layout.apps().join(package);
        fs::create_dir_all(staging.join("app files")).unwrap();
        fs::create_dir_all(layout.apps()).unwrap();
        fs::create_dir_all(layout.bin()).unwrap();
        let test_program = std::env::current_exe().unwrap();
        fs::copy(&test_program, staging.join(r"app files\probe.exe")).unwrap();
        fs::write(
            staging.join(super::super::launcher_target::TARGET_FILE),
            "app files/probe.exe",
        )
        .unwrap();

        activate(&layout, package, &staging, &destination, false).unwrap();
        let launcher = layout.bin().join("test-tool.exe");
        let args = [
            "--exact",
            "provider::pacs::windows::tests::launcher_collision_preserves_the_existing_file",
        ];
        let output = std::process::Command::new(&launcher)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "launcher result: {output:?}");
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));

        let invalid = "--auto-pacs-test-invalid-flag";
        let direct = std::process::Command::new(test_program)
            .arg(invalid)
            .output()
            .unwrap();
        let launched = std::process::Command::new(launcher)
            .arg(invalid)
            .output()
            .unwrap();
        assert!(!direct.status.success());
        assert_eq!(launched.status.code(), direct.status.code());
    }

    #[test]
    fn launcher_collision_preserves_the_existing_file() {
        let bin = tempfile::tempdir().unwrap();
        let occupied = bin.path().join("test-tool.exe");
        fs::write(&occupied, "existing program").unwrap();
        let error = check_launcher(bin.path(), "test-tool").unwrap_err();
        assert_eq!(error.code, Code::StateChanged);
        assert_eq!(fs::read_to_string(occupied).unwrap(), "existing program");
    }
}
