//! "Start with Windows" support using the per-user Run registry key.
//!
//! Only `HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Run` is
//! touched (no machine-wide changes, no elevation needed). The stored command
//! quotes the current executable path and appends `--hidden`, so the app starts
//! in the tray at sign-in instead of popping the window up.

use std::path::Path;

/// Per-user Run key (relative to `HKEY_CURRENT_USER`).
pub const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Name of the registry value written for PastePigeon.
pub const VALUE_NAME: &str = "PastePigeon";

/// Command line stored in the registry: quoted executable path plus `--hidden`.
pub fn startup_command(exe: &Path) -> String {
    format!("\"{}\" --hidden", exe.display())
}

/// Whether the startup value exists and matches the running executable.
/// A stale value from a moved/old build reports `false`; turning the toggle on
/// rewrites it with the current path.
pub fn is_enabled() -> bool {
    let Ok(command) = imp::current_command() else {
        return false;
    };
    matches!(imp::read_run_value(VALUE_NAME), Ok(Some(value)) if value == command)
}

/// Add or remove the startup entry for the current executable.
pub fn set_enabled(enabled: bool) -> Result<(), String> {
    if enabled {
        let command = imp::current_command()?;
        imp::write_run_value(VALUE_NAME, &command)
    } else {
        imp::delete_run_value(VALUE_NAME)
    }
}

#[cfg(windows)]
mod imp {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;

    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW,
        RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ,
    };

    use super::RUN_KEY;

    /// Sanity cap for reading a startup command (bytes).
    const MAX_VALUE_BYTES: u32 = 64 * 1024;

    pub fn current_command() -> Result<String, String> {
        let exe = std::env::current_exe()
            .map_err(|error| format!("cannot resolve the executable path: {error}"))?;
        Ok(super::startup_command(&exe))
    }

    fn wide(text: &str) -> Vec<u16> {
        OsStr::new(text)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    /// Opens the per-user Run key. Returns `Ok(None)` when the key itself does
    /// not exist yet (fresh user profiles and CI runners), which callers treat
    /// as "no startup value".
    fn open_run_key(access: u32) -> Result<Option<HKEY>, String> {
        let mut key: HKEY = ptr::null_mut();
        let status = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                wide(RUN_KEY).as_ptr(),
                0,
                access,
                &mut key,
            )
        };
        if status == ERROR_SUCCESS {
            Ok(Some(key))
        } else if status == ERROR_FILE_NOT_FOUND {
            Ok(None)
        } else {
            Err(format!(
                "cannot open HKCU\\{RUN_KEY} (Windows error {status})"
            ))
        }
    }

    struct KeyGuard(HKEY);

    impl Drop for KeyGuard {
        fn drop(&mut self) {
            unsafe {
                RegCloseKey(self.0);
            }
        }
    }

    pub fn read_run_value(name: &str) -> Result<Option<String>, String> {
        let Some(key) = open_run_key(KEY_QUERY_VALUE)? else {
            return Ok(None);
        };
        let key = KeyGuard(key);
        let name_w = wide(name);
        let mut data_type: u32 = 0;
        let mut size: u32 = 0;
        let status = unsafe {
            RegQueryValueExW(
                key.0,
                name_w.as_ptr(),
                ptr::null(),
                &mut data_type,
                ptr::null_mut(),
                &mut size,
            )
        };
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if status != ERROR_SUCCESS {
            return Err(format!(
                "cannot read the startup value '{name}' (Windows error {status})"
            ));
        }
        if data_type != REG_SZ || size == 0 {
            return Ok(None);
        }
        if size > MAX_VALUE_BYTES {
            return Err(format!("startup value '{name}' is unexpectedly large"));
        }
        let mut buffer = vec![0u16; (size as usize).div_ceil(2)];
        let mut actual_size = size;
        let status = unsafe {
            RegQueryValueExW(
                key.0,
                name_w.as_ptr(),
                ptr::null(),
                &mut data_type,
                buffer.as_mut_ptr().cast::<u8>(),
                &mut actual_size,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(format!(
                "cannot read the startup value '{name}' (Windows error {status})"
            ));
        }
        let units = (actual_size as usize / 2).min(buffer.len());
        let slice = &buffer[..units];
        let len = slice
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(slice.len());
        Ok(Some(String::from_utf16_lossy(&slice[..len])))
    }

    pub fn write_run_value(name: &str, command: &str) -> Result<(), String> {
        // `RegCreateKeyW` opens the Run key or creates it when missing (fresh
        // user profiles / CI runners) with full access to the per-user key.
        let mut key: HKEY = ptr::null_mut();
        let status = unsafe { RegCreateKeyW(HKEY_CURRENT_USER, wide(RUN_KEY).as_ptr(), &mut key) };
        if status != ERROR_SUCCESS {
            return Err(format!(
                "cannot create HKCU\\{RUN_KEY} (Windows error {status})"
            ));
        }
        let key = KeyGuard(key);
        let name_w = wide(name);
        let data: Vec<u16> = OsStr::new(command)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let bytes = data.len() * std::mem::size_of::<u16>();
        let bytes: u32 = bytes
            .try_into()
            .map_err(|_| "startup command is too long".to_string())?;
        let status = unsafe {
            RegSetValueExW(
                key.0,
                name_w.as_ptr(),
                0,
                REG_SZ,
                data.as_ptr().cast::<u8>(),
                bytes,
            )
        };
        if status == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(format!(
                "cannot write the startup value '{name}' (Windows error {status})"
            ))
        }
    }

    pub fn delete_run_value(name: &str) -> Result<(), String> {
        // Nothing to remove when the Run key does not exist at all.
        let Some(key) = open_run_key(KEY_SET_VALUE)? else {
            return Ok(());
        };
        let key = KeyGuard(key);
        let name_w = wide(name);
        let status = unsafe { RegDeleteValueW(key.0, name_w.as_ptr()) };
        if status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            Err(format!(
                "cannot remove the startup value '{name}' (Windows error {status})"
            ))
        }
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn current_command() -> Result<String, String> {
        Err("start with Windows is only supported on Windows".to_string())
    }

    pub fn read_run_value(_name: &str) -> Result<Option<String>, String> {
        Ok(None)
    }

    pub fn write_run_value(_name: &str, _command: &str) -> Result<(), String> {
        Err("start with Windows is only supported on Windows".to_string())
    }

    pub fn delete_run_value(_name: &str) -> Result<(), String> {
        Ok(())
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// Restores (or deletes) a test value even if an assertion fails.
    struct Cleanup(String);

    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = imp::delete_run_value(&self.0);
        }
    }

    fn test_value_name(label: &str) -> String {
        format!("PastePigeonTest-{label}-{}", std::process::id())
    }

    #[test]
    fn startup_command_quotes_the_executable_and_starts_hidden() {
        let command = startup_command(Path::new(r"C:\Program Files\PastePigeon\pastepigeon.exe"));
        assert_eq!(
            command,
            "\"C:\\Program Files\\PastePigeon\\pastepigeon.exe\" --hidden"
        );
    }

    #[test]
    fn registry_roundtrip_writes_reads_and_deletes() {
        let name = test_value_name("roundtrip");
        let _cleanup = Cleanup(name.clone());
        let command = r#""C:\Tools\PastePigeon\pastepigeon.exe" --hidden"#;
        assert!(imp::read_run_value(&name).unwrap().is_none());
        imp::write_run_value(&name, command).unwrap();
        assert_eq!(
            imp::read_run_value(&name).unwrap().as_deref(),
            Some(command)
        );
        imp::write_run_value(&name, r#""D:\Moved\pastepigeon.exe" --hidden"#).unwrap();
        assert_eq!(
            imp::read_run_value(&name).unwrap().as_deref(),
            Some(r#""D:\Moved\pastepigeon.exe" --hidden"#)
        );
        imp::delete_run_value(&name).unwrap();
        assert!(imp::read_run_value(&name).unwrap().is_none());
        // Deleting a missing value is not an error.
        imp::delete_run_value(&name).unwrap();
    }

    #[test]
    fn missing_value_reads_as_none() {
        let name = test_value_name("missing");
        let _cleanup = Cleanup(name.clone());
        assert!(imp::read_run_value(&name).unwrap().is_none());
    }
}
