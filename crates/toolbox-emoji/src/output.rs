//! Cross-platform emoji output: clipboard copy + best-effort auto-paste / Unicode injection.

use std::thread;
use std::time::Duration;
#[cfg(target_os = "linux")]
use std::{
    io::Write,
    process::{Command, Stdio},
    sync::{Mutex, OnceLock},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputOutcome {
    /// Copied to clipboard and pasted/injected into the previously focused window.
    Pasted,
    /// Copied to clipboard as requested (`CopyOnly` mode or `Shift+Enter` / `Ctrl+C`).
    Copied,
    /// Auto-paste was requested but unavailable on this platform/session (e.g. Linux Wayland);
    /// safely fell back to clipboard copy.
    CopiedFallback,
}

#[cfg(target_os = "linux")]
fn is_wayland_display() -> bool {
    std::env::var("XDG_SESSION_TYPE").is_ok_and(|v| v.eq_ignore_ascii_case("wayland"))
        || std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
}

#[cfg(target_os = "linux")]
fn persistent_clipboard() -> &'static Mutex<Option<arboard::Clipboard>> {
    static CLIPBOARD: OnceLock<Mutex<Option<arboard::Clipboard>>> = OnceLock::new();
    CLIPBOARD.get_or_init(|| Mutex::new(None))
}

#[cfg(target_os = "linux")]
fn copy_text_via_wl_copy(text: &str) -> Result<(), String> {
    let mut child = Command::new("wl-copy")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(text.as_bytes())
            .map_err(|e| e.to_string())?;
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("wl-copy exited with {status}"))
    }
}

/// Copy `text` to the system clipboard (plain UTF-8 text).
///
/// On Linux Wayland, prefers `wl-copy` so the selection persists after the
/// transient popup hides or the on-demand UI process exits. On X11, keeps a
/// process-lifetime `arboard::Clipboard` handle instead of dropping it immediately.
pub fn copy_text(text: &str) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    if is_wayland_display() && copy_text_via_wl_copy(text).is_ok() {
        return Ok(());
    }

    #[cfg(target_os = "linux")]
    if let Ok(mut guard) = persistent_clipboard().lock() {
        if guard.is_none() {
            *guard = arboard::Clipboard::new().ok();
        }
        if let Some(cb) = guard.as_mut()
            && cb.set_text(text.to_owned()).is_ok()
        {
            return Ok(());
        }
    }

    let arboard_err =
        match arboard::Clipboard::new().and_then(|mut cb| cb.set_text(text.to_owned())) {
            Ok(()) => return Ok(()),
            Err(err) => err.to_string(),
        };

    #[cfg(target_os = "linux")]
    if copy_text_via_wl_copy(text).is_ok() {
        return Ok(());
    }

    Err(format!("Failed to copy text to clipboard: {arboard_err}"))
}

/// Output `text` according to `auto_paste`:
/// - Always writes `text` to the clipboard first so the user can always re-paste.
/// - When `auto_paste` is true, attempts platform-native insertion after a short settle delay
///   (allowing the dismissed emoji popup to return focus to the previous window).
pub fn emit_emoji(text: &str, auto_paste: bool) -> Result<OutputOutcome, String> {
    copy_text(text)?;
    if !auto_paste {
        return Ok(OutputOutcome::Copied);
    }
    if try_auto_insert(text) {
        Ok(OutputOutcome::Pasted)
    } else {
        Ok(OutputOutcome::CopiedFallback)
    }
}

#[cfg(windows)]
fn try_auto_insert(text: &str) -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, SendInput,
    };

    // Wait briefly for the hidden popup to hand focus back to the previous window.
    thread::sleep(Duration::from_millis(60));

    let units: Vec<u16> = text.encode_utf16().collect();
    if units.is_empty() {
        return false;
    }

    let mut inputs: Vec<INPUT> = Vec::with_capacity(units.len() * 2);
    for unit in units {
        inputs.push(INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: 0,
                    wScan: unit,
                    dwFlags: KEYEVENTF_UNICODE,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        });
        inputs.push(INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: 0,
                    wScan: unit,
                    dwFlags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        });
    }

    let sent = unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        )
    };
    sent as usize == inputs.len()
}

#[cfg(target_os = "macos")]
fn try_auto_insert(_text: &str) -> bool {
    use std::ffi::c_void;

    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        fn AXIsProcessTrusted() -> bool;
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGEventCreateKeyboardEvent(
            source: *const c_void,
            virtual_key: u16,
            key_down: bool,
        ) -> *mut c_void;
        fn CGEventSetFlags(event: *mut c_void, flags: u64);
        fn CGEventPost(tap: u32, event: *mut c_void);
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(cf: *const c_void);
    }

    const K_CG_HID_EVENT_TAP: u32 = 0;
    const K_CG_EVENT_FLAG_MASK_COMMAND: u64 = 0x0010_0000;
    const K_VK_ANSI_V: u16 = 0x09;

    if !unsafe { AXIsProcessTrusted() } {
        return false;
    }
    thread::sleep(Duration::from_millis(60));
    unsafe {
        let down = CGEventCreateKeyboardEvent(std::ptr::null(), K_VK_ANSI_V, true);
        let up = CGEventCreateKeyboardEvent(std::ptr::null(), K_VK_ANSI_V, false);
        if down.is_null() || up.is_null() {
            if !down.is_null() {
                CFRelease(down);
            }
            if !up.is_null() {
                CFRelease(up);
            }
            return false;
        }
        CGEventSetFlags(down, K_CG_EVENT_FLAG_MASK_COMMAND);
        CGEventSetFlags(up, K_CG_EVENT_FLAG_MASK_COMMAND);
        CGEventPost(K_CG_HID_EVENT_TAP, down);
        CGEventPost(K_CG_HID_EVENT_TAP, up);
        CFRelease(down);
        CFRelease(up);
    }
    true
}

#[cfg(all(unix, not(target_os = "macos")))]
fn try_auto_insert(_text: &str) -> bool {
    // On Linux Wayland, compositors intentionally forbid arbitrary clients from
    // synthesizing keystrokes into other windows; gracefully fall back to clipboard copy.
    let _ = Duration::ZERO;
    let _ = thread::yield_now;
    false
}
