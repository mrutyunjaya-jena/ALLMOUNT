//! Windows "launch on startup" support.
//!
//! The per-user `Run` registry entry is used instead of a machine-wide service so
//! that no administrator rights are required. The entry points at the currently
//! running executable and passes `--autostart`, which lets the app start hidden in
//! the system tray instead of opening a window at login.

use std::ffi::OsString;
use std::path::Path;

#[cfg(windows)]
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(windows)]
const STARTUP_APPROVED_RUN_KEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
#[cfg(windows)]
const VALUE_NAME: &str = "ALLMOUNT";
const AUTOSTART_ARG: &str = "--autostart";
#[cfg(windows)]
const STARTUP_APPROVED_ENABLED_BYTES: [u8; 12] = [0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];

/// Returns `true` when the process was started by the Windows startup entry.
pub fn launched_from_autostart() -> bool {
    launched_from_autostart_args(std::env::args_os())
}

fn launched_from_autostart_args<I>(args: I) -> bool
where
    I: IntoIterator<Item = OsString>,
{
    args.into_iter().any(|arg| arg.to_string_lossy() == AUTOSTART_ARG)
}

fn clean_executable_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    raw.strip_prefix(r"\\?\").unwrap_or(&raw).to_string()
}

fn format_autostart_command(executable: &Path) -> String {
    format!("\"{}\" {}", clean_executable_path(executable), AUTOSTART_ARG)
}

/// Creates or removes the per-user startup entry that points at this executable and ensures
/// Windows Task Manager's `StartupApproved\Run` state allows launch on boot.
#[cfg(windows)]
pub fn set_enabled(enabled: bool) -> std::io::Result<()> {
    use winreg::enums::{HKEY_CURRENT_USER, REG_BINARY};
    use winreg::{RegKey, RegValue};

    let current_user = RegKey::predef(HKEY_CURRENT_USER);
    let (run_key, _) = current_user.create_subkey(RUN_KEY)?;

    if enabled {
        let executable = std::env::current_exe()?;
        let command = format_autostart_command(&executable);
        run_key.set_value(VALUE_NAME, &command)?;

        // Clear any prior Task Manager "Disabled" state in StartupApproved\Run.
        if let Ok((approved_key, _)) = current_user.create_subkey(STARTUP_APPROVED_RUN_KEY) {
            let approved = RegValue {
                bytes: std::borrow::Cow::Borrowed(&STARTUP_APPROVED_ENABLED_BYTES),
                vtype: REG_BINARY,
            };
            let _ = approved_key.set_raw_value(VALUE_NAME, &approved);
        }
    } else {
        match run_key.delete_value(VALUE_NAME) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        if let Ok(approved_key) = current_user.open_subkey_with_flags(
            STARTUP_APPROVED_RUN_KEY,
            winreg::enums::KEY_SET_VALUE,
        ) {
            match approved_key.delete_value(VALUE_NAME) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
    }

    Ok(())
}

/// Non-Windows platforms do not have a startup registry, so the setting is a no-op.
#[cfg(not(windows))]
pub fn set_enabled(_enabled: bool) -> std::io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_quoted_autostart_command_without_verbatim_prefix() {
        let cmd = format_autostart_command(Path::new(r"\\?\C:\Program Files\ALLMOUNT\allmount-desktop.exe"));
        assert_eq!(
            cmd,
            r#""C:\Program Files\ALLMOUNT\allmount-desktop.exe" --autostart"#
        );
    }

    #[test]
    fn detects_autostart_cli_flag() {
        assert!(launched_from_autostart_args([
            OsString::from("allmount-desktop.exe"),
            OsString::from("--autostart"),
        ]));
        assert!(!launched_from_autostart_args([OsString::from(
            "allmount-desktop.exe",
        )]));
    }
}
