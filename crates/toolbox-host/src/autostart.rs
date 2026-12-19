use std::path::Path;

pub fn set(enabled: bool, executable: &Path) -> Result<(), String> {
    platform_set(enabled, executable).map_err(|e| format!("开机启动设置失败 / Autostart: {e}"))
}

#[cfg(windows)]
fn platform_set(enabled: bool, executable: &Path) -> Result<(), String> {
    use std::{
        os::windows::ffi::OsStrExt,
        ptr::{null, null_mut},
    };
    use windows_sys::Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS},
        System::Registry::*,
    };
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
    let path = wide("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
    let name = wide("SeanToolbox");
    let mut key = null_mut();
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            path.as_ptr(),
            0,
            null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            null(),
            &mut key,
            null_mut(),
        )
    };
    if status != ERROR_SUCCESS {
        return Err(format!("Registry error {status}"));
    }
    let status = if enabled {
        let mut value: Vec<u16> = vec![b'"' as u16];
        value.extend(executable.as_os_str().encode_wide());
        value.extend("\" --background".encode_utf16());
        value.push(0);
        unsafe {
            RegSetValueExW(
                key,
                name.as_ptr(),
                0,
                REG_SZ,
                value.as_ptr().cast(),
                (value.len() * 2) as u32,
            )
        }
    } else {
        unsafe { RegDeleteValueW(key, name.as_ptr()) }
    };
    unsafe {
        RegCloseKey(key);
    }
    if status == ERROR_SUCCESS || (!enabled && status == ERROR_FILE_NOT_FOUND) {
        Ok(())
    } else {
        Err(format!("Registry error {status}"))
    }
}

#[cfg(target_os = "macos")]
fn platform_set(enabled: bool, executable: &Path) -> Result<(), String> {
    let home = std::env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or("HOME is unavailable or not absolute")?;
    let path = home.join("Library/LaunchAgents/com.sean2077.toolbox.plist");
    if !enabled {
        return remove_if_exists(&path);
    }
    let exe = executable
        .to_str()
        .ok_or("Executable path is not Unicode")?;
    let escaped = exe
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;");
    write_entry(
        &path,
        &format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict><key>Label</key><string>com.sean2077.toolbox</string><key>ProgramArguments</key><array><string>{escaped}</string><string>--background</string></array><key>RunAtLoad</key><true/></dict></plist>\n"
        ),
    )
}

#[cfg(not(any(windows, target_os = "macos")))]
const RESTART_DROPIN_PATH: &str =
    "systemd/user/app-sean\\x2dtoolbox@autostart.service.d/restart.conf";
#[cfg(not(any(windows, target_os = "macos")))]
const RESTART_DROPIN: &str = "[Service]\nRestart=on-failure\nRestartSec=3\n";

#[cfg(not(any(windows, target_os = "macos")))]
fn platform_set(enabled: bool, executable: &Path) -> Result<(), String> {
    use std::{env, path::PathBuf};
    let root = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .map(|p| p.join(".config"))
        })
        .ok_or("HOME is unavailable or not absolute")?;
    let path = root.join("autostart/sean-toolbox.desktop");
    let restart_dropin = root.join(RESTART_DROPIN_PATH);
    if !enabled {
        remove_if_exists(&path)?;
        remove_restart_dropin(&restart_dropin)?;
        reload_user_manager();
        return Ok(());
    }
    let exe = executable
        .to_str()
        .ok_or("Executable path is not Unicode")?;
    if exe.contains(['\n', '\r']) {
        return Err("Executable path contains a line break".into());
    }
    // Desktop Entry Exec quoting has two escaping layers; this is never a shell command.
    let quoted = exe
        .replace('\\', "\\\\\\\\")
        .replace('"', "\\\\\"")
        .replace('`', "\\\\`")
        .replace('$', "\\\\$")
        .replace('%', "%%");
    write_entry(
        &path,
        &format!(
            "[Desktop Entry]\nType=Application\nVersion=1.0\nName=Sean Toolbox\nComment=个人工具箱\nExec=\"{quoted}\" --background\nTerminal=false\nCategories=Utility;\n"
        ),
    )?;
    // The xdg-autostart generator owns the unit, so the restart policy comes
    // from a drop-in. `\x2d` is systemd's escape for the hyphen in
    // `sean-toolbox.desktop`.
    if write_if_changed(&restart_dropin, RESTART_DROPIN)? {
        reload_user_manager();
    }
    Ok(())
}

#[cfg(not(windows))]
fn remove_if_exists(path: &Path) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(not(windows))]
fn write_entry(path: &Path, text: &str) -> Result<(), String> {
    use std::io::Write;
    let parent = path.parent().ok_or("Missing autostart directory")?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let mut file = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    file.write_all(text.as_bytes())
        .and_then(|()| file.as_file().sync_all())
        .map_err(|e| e.to_string())?;
    file.persist(path).map_err(|e| e.error.to_string())?;
    Ok(())
}

#[cfg(not(any(windows, target_os = "macos")))]
fn write_if_changed(path: &Path, text: &str) -> Result<bool, String> {
    if matches!(std::fs::read_to_string(path), Ok(current) if current == text) {
        return Ok(false);
    }
    write_entry(path, text)?;
    Ok(true)
}

#[cfg(not(any(windows, target_os = "macos")))]
fn remove_restart_dropin(path: &Path) -> Result<(), String> {
    remove_if_exists(path)?;
    if let Some(parent) = path.parent() {
        match std::fs::remove_dir(parent) {
            Ok(()) => {}
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::DirectoryNotEmpty
                ) => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(())
}

/// Best effort: non-systemd Linux desktops keep the XDG autostart entry.
/// Run asynchronously so `systemctl --user daemon-reload` never blocks the host event loop.
#[cfg(not(any(windows, target_os = "macos")))]
fn reload_user_manager() {
    let _ = std::thread::Builder::new()
        .name("autostart-systemd-reload".into())
        .spawn(|| {
            let _ = std::process::Command::new("systemctl")
                .args(["--user", "daemon-reload"])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        });
}

#[cfg(all(test, not(any(windows, target_os = "macos"))))]
mod tests {
    use super::*;

    #[test]
    fn restart_dropin_is_written_once_and_removed_with_its_directory() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(RESTART_DROPIN_PATH);
        assert!(write_if_changed(&path, RESTART_DROPIN).unwrap());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), RESTART_DROPIN);
        assert!(!write_if_changed(&path, RESTART_DROPIN).unwrap());
        remove_restart_dropin(&path).unwrap();
        assert!(!path.exists());
        assert!(!path.parent().unwrap().exists());
    }
}
