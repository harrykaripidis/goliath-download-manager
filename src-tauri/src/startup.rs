//! Windows "launch at startup" registration (HKCU Run key).
//!
//! The desktop app is currently packaged for Windows only. The registry
//! helpers are cfg-gated so the crate still compiles on other platforms; the
//! command reports a clear error there instead of silently doing nothing.

use std::path::Path;

#[cfg(windows)]
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(windows)]
const RUN_VALUE: &str = "GoliathDownloadManager";

/// Command line stored in the Run key. Quoted so paths with spaces work.
pub fn launch_command(exe: &Path) -> String {
    let raw = exe.to_string_lossy();
    let path = raw.trim().trim_matches('"');
    format!("\"{path}\"")
}

#[cfg(windows)]
fn read_run_value(key_path: &str, value_name: &str) -> Option<String> {
    let key = winreg::HKCU.open_subkey(key_path).ok()?;
    key.get_value::<String, _>(value_name).ok()
}

#[cfg(windows)]
fn write_run_value(
    key_path: &str,
    value_name: &str,
    enabled: bool,
    command: &str,
) -> Result<(), String> {
    if enabled {
        let (key, _disposition) = winreg::HKCU
            .create_subkey(key_path)
            .map_err(|e| format!("Could not open the Windows startup registry key: {e}"))?;
        key.set_value(value_name, &command.to_string())
            .map_err(|e| format!("Could not update the Windows startup entry: {e}"))?;
        return Ok(());
    }

    let key = match winreg::HKCU.open_subkey_with_flags(key_path, winreg::enums::KEY_SET_VALUE) {
        Ok(key) => key,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => {
            return Err(format!(
                "Could not open the Windows startup registry key: {err}"
            ))
        }
    };
    match key.delete_value(value_name) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(format!(
            "Could not remove the Windows startup entry: {err}"
        )),
    }
}

#[cfg(windows)]
/// True when a startup entry exists for Goliath in the current user's Run key.
pub fn is_enabled() -> bool {
    read_run_value(RUN_KEY, RUN_VALUE).is_some()
}

#[cfg(not(windows))]
pub fn is_enabled() -> bool {
    false
}

/// Add, update or remove the current user's startup entry.
#[cfg(windows)]
pub fn set_enabled(enabled: bool, exe: &Path) -> Result<(), String> {
    write_run_value(RUN_KEY, RUN_VALUE, enabled, &launch_command(exe))
}

#[cfg(not(windows))]
pub fn set_enabled(_enabled: bool, _exe: &Path) -> Result<(), String> {
    Err("Launch at startup is only supported on Windows.".to_string())
}

/// Reconcile the Run key with the persisted setting at app startup. Keeps the
/// command pointing at the current executable (useful for portable builds or
/// after moving the app) and removes stale entries when the option is off.
pub fn sync(enabled: bool, exe: &Path) {
    #[cfg(windows)]
    {
        let result = if enabled {
            set_enabled(true, exe)
        } else if is_enabled() {
            set_enabled(false, exe)
        } else {
            Ok(())
        };
        if let Err(err) = result {
            eprintln!("[goliath] startup registration failed: {err}");
        }
    }
    #[cfg(not(windows))]
    let _ = (enabled, exe);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_command_quotes_paths_with_spaces() {
        let exe = Path::new(r"C:\Program Files\Goliath Download Manager\goliath-download-manager.exe");
        assert_eq!(
            launch_command(exe),
            "\"C:\\Program Files\\Goliath Download Manager\\goliath-download-manager.exe\""
        );
        assert_eq!(
            launch_command(Path::new("\"C:\\Tools\\Goliath\\goliath.exe\"")),
            "\"C:\\Tools\\Goliath\\goliath.exe\""
        );
    }

    #[cfg(windows)]
    #[test]
    fn writes_updates_and_removes_run_entry() {
        let subkey = format!(
            r"Software\GoliathDownloadManagerTest\{}",
            uuid::Uuid::new_v4()
        );
        let exe = Path::new(r"C:\Program Files\Goliath Download Manager\goliath-download-manager.exe");
        let command = launch_command(exe);

        assert_eq!(read_run_value(&subkey, RUN_VALUE), None);
        write_run_value(&subkey, RUN_VALUE, true, &command).unwrap();
        assert_eq!(
            read_run_value(&subkey, RUN_VALUE).as_deref(),
            Some(command.as_str())
        );

        let exe2 = Path::new(r"D:\Portable\Goliath\goliath-download-manager.exe");
        let command2 = launch_command(exe2);
        write_run_value(&subkey, RUN_VALUE, true, &command2).unwrap();
        assert_eq!(
            read_run_value(&subkey, RUN_VALUE).as_deref(),
            Some(command2.as_str())
        );

        write_run_value(&subkey, RUN_VALUE, false, "").unwrap();
        assert_eq!(read_run_value(&subkey, RUN_VALUE), None);
        // Removing again is a no-op.
        write_run_value(&subkey, RUN_VALUE, false, "").unwrap();
        let _ = winreg::HKCU.delete_subkey_all(&subkey);
    }
}
