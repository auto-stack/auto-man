//! Reading the uninstall registry through the Win32 API (Windows only).
//!
//! `reg.exe` is not used: it stalled for minutes under load on the target
//! and prints console-codepage text, which garbles non-ASCII names. The API
//! returns UTF-16 and cannot block on a console.

use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE,
    KEY_READ, RRF_RT_REG_SZ, REG_EXPAND_SZ, REG_SZ,
};

use super::winget::{Arp, ArpEntry};

const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";
const WOW_UNINSTALL: &str = r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall";

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the handle came from `RegOpenKeyExW` and is closed once.
            unsafe { RegCloseKey(self.0) };
        }
    }
}

impl Key {
    fn open(root: HKEY, path: &str) -> Option<Key> {
        let wide: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
        let mut handle: HKEY = std::ptr::null_mut();
        // SAFETY: `wide` is NUL-terminated and lives for the call.
        let status = unsafe { RegOpenKeyExW(root, wide.as_ptr(), 0, KEY_READ, &mut handle) };
        (status == ERROR_SUCCESS).then(|| Key(handle))
    }

    /// Values of one direct child, read as strings.
    fn child(&self, name: &[u16]) -> ArpEntry {
        let mut entry = ArpEntry::default();
        let value = |field: &str| -> Option<String> {
            let subkey: Vec<u16> = name.iter().copied().chain(Some(0)).collect();
            let field: Vec<u16> = field.encode_utf16().chain(Some(0)).collect();
            let mut kind: u32 = 0;
            let mut bytes: u32 = 0;
            // SAFETY: all pointers reference live, NUL-terminated buffers.
            let status = unsafe {
                RegGetValueW(self.0, subkey.as_ptr(), field.as_ptr(), RRF_RT_REG_SZ, &mut kind, std::ptr::null_mut(), &mut bytes)
            };
            if status != ERROR_SUCCESS || bytes < 2 {
                return None;
            }
            let mut buffer: Vec<u16> = vec![0; (bytes / 2) as usize];
            let status = unsafe {
                RegGetValueW(self.0, subkey.as_ptr(), field.as_ptr(), RRF_RT_REG_SZ, &mut kind, buffer.as_mut_ptr().cast(), &mut bytes)
            };
            if status != ERROR_SUCCESS {
                return None;
            }
            // `bytes` now counts what was written; drop the terminator.
            buffer.truncate((bytes / 2) as usize);
            while buffer.last() == Some(&0) {
                buffer.pop();
            }
            let text = String::from_utf16_lossy(&buffer).trim().to_string();
            (!text.is_empty()).then_some(text)
        };
        entry.display_name = value("DisplayName").unwrap_or_default();
        entry.display_version = value("DisplayVersion");
        entry.publisher = value("Publisher");
        entry.install_location = value("InstallLocation");
        entry.uninstall_string = value("UninstallString");
        entry
    }

    /// Named entries of the direct children that have a display name.
    fn entries(&self) -> Vec<(String, ArpEntry)> {
        let mut out = Vec::new();
        for index in 0.. {
            let mut name = [0u16; 256];
            let mut len = name.len() as u32;
            // SAFETY: `name`/`len` describe the buffer; unused outputs are optional.
            let status = unsafe {
                RegEnumKeyExW(
                    self.0,
                    index,
                    name.as_mut_ptr(),
                    &mut len,
                    std::ptr::null(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            // `index` does not advance on an error, so anything but success
            // must end the loop or it never ends.
            if status != ERROR_SUCCESS || len == 0 {
                break;
            }
            let name = &name[..len as usize];
            let entry = self.child(name);
            if !entry.display_name.is_empty() {
                out.push((String::from_utf16_lossy(name), entry));
            }
        }
        out
    }
}

/// Read the three uninstall views.
pub fn read_registry() -> crate::contract::Result<Arp> {
    // A fresh per-user profile may not have created its Uninstall key yet;
    // that is an empty user list, not a failed registry read.
    let user = Key::open(HKEY_CURRENT_USER, UNINSTALL)
        .map(|k| k.entries())
        .unwrap_or_default();
    let machine = Key::open(HKEY_LOCAL_MACHINE, UNINSTALL)
        .map(|k| k.entries())
        .ok_or_else(|| crate::contract::InstallError::new(crate::contract::Code::ReadFailed, "cannot open HKLM Uninstall"))?;
    // The 32-bit view is optional on ARM64 and absent views are empty.
    let wow = Key::open(HKEY_LOCAL_MACHINE, WOW_UNINSTALL).map(|k| k.entries()).unwrap_or_default();
    Ok(Arp {
        user: user.into_iter().collect(),
        machine: machine.into_iter().chain(wow).collect(),
    })
}

/// Keep the type-level link to the registry value kinds this reader accepts.
#[allow(dead_code)]
const ACCEPTED_KINDS: [u32; 2] = [REG_SZ as u32, REG_EXPAND_SZ as u32];
