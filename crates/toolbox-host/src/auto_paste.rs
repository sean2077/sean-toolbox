//! Cross-platform clipboard read/write and paste keystroke injection for memos.
//!
//! - Windows: `SendInput` (`Ctrl+V` / `Ctrl+Shift+V`)
//! - macOS: `CGEvent` (`Cmd+V` / `Cmd+Shift+V`)
//! - Linux X11: `XTest` (`Ctrl+V` / `Ctrl+Shift+V`)
//! - Linux Wayland: `xdg-desktop-portal` `RemoteDesktop` with persisted restore token

use std::path::PathBuf;
#[cfg(target_os = "linux")]
use std::{
    io::Write,
    process::{Command, Stdio},
    sync::{Mutex, OnceLock},
};

#[cfg(target_os = "linux")]
fn is_wayland_session() -> bool {
    crate::wayland::is_wayland()
}

#[cfg(target_os = "linux")]
fn persistent_arboard() -> &'static Mutex<Option<arboard::Clipboard>> {
    static CLIP: OnceLock<Mutex<Option<arboard::Clipboard>>> = OnceLock::new();
    CLIP.get_or_init(|| Mutex::new(None))
}

/// Read current UTF-8 clipboard text (best-effort for `{{clipboard}}` expansion).
pub fn read_clipboard_text() -> Option<String> {
    #[cfg(target_os = "linux")]
    if is_wayland_session()
        && let Ok(out) = Command::new("wl-paste")
            .arg("--no-newline")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
        && out.status.success()
    {
        return String::from_utf8(out.stdout).ok();
    }

    #[cfg(target_os = "linux")]
    if let Ok(mut guard) = persistent_arboard().lock() {
        if guard.is_none() {
            *guard = arboard::Clipboard::new().ok();
        }
        if let Some(cb) = guard.as_mut()
            && let Ok(text) = cb.get_text()
        {
            return Some(text);
        }
    }

    arboard::Clipboard::new()
        .ok()
        .and_then(|mut cb| cb.get_text().ok())
}

/// Write UTF-8 text to the system clipboard.
pub fn write_clipboard_text(text: &str) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    if is_wayland_session() && wl_copy_bytes(None, text.as_bytes()).is_ok() {
        return Ok(());
    }

    #[cfg(target_os = "linux")]
    if let Ok(mut guard) = persistent_arboard().lock() {
        if guard.is_none() {
            *guard = arboard::Clipboard::new().ok();
        }
        if let Some(cb) = guard.as_mut()
            && cb.set_text(text).is_ok()
        {
            return Ok(());
        }
    }

    arboard::Clipboard::new()
        .and_then(|mut cb| cb.set_text(text))
        .map_err(|e| format!("Failed to write clipboard text: {e}"))
}

/// Write PNG image bytes to the system clipboard.
pub fn write_clipboard_png(png_bytes: &[u8]) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    if is_wayland_session() && wl_copy_bytes(Some("image/png"), png_bytes).is_ok() {
        return Ok(());
    }

    let decoded = image::load_from_memory(png_bytes)
        .map_err(|e| format!("Failed to decode memo image: {e}"))?
        .into_rgba8();
    let img_data = arboard::ImageData {
        width: decoded.width() as usize,
        height: decoded.height() as usize,
        bytes: std::borrow::Cow::Borrowed(decoded.as_raw()),
    };

    #[cfg(target_os = "linux")]
    if let Ok(mut guard) = persistent_arboard().lock() {
        if guard.is_none() {
            *guard = arboard::Clipboard::new().ok();
        }
        if let Some(cb) = guard.as_mut()
            && cb.set_image(img_data.clone()).is_ok()
        {
            return Ok(());
        }
    }

    arboard::Clipboard::new()
        .and_then(|mut cb| cb.set_image(img_data))
        .map_err(|e| format!("Failed to write clipboard image: {e}"))
}

#[cfg(target_os = "linux")]
fn wl_copy_bytes(mime: Option<&str>, bytes: &[u8]) -> Result<(), String> {
    let mut cmd = Command::new("wl-copy");
    if let Some(mime) = mime {
        cmd.args(["--type", mime]);
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(bytes).map_err(|e| e.to_string())?;
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("wl-copy exited with {status}"))
    }
}

/// Long-lived platform paste injector held by the host's memos worker.
pub struct AutoPaster {
    #[cfg(target_os = "linux")]
    wayland_portal: wayland_portal::PortalPaster,
    #[cfg(not(target_os = "linux"))]
    _token_path: PathBuf,
}

impl AutoPaster {
    pub fn new(token_path: PathBuf) -> Self {
        #[cfg(target_os = "linux")]
        {
            Self {
                wayland_portal: wayland_portal::PortalPaster::new(token_path),
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            Self {
                _token_path: token_path,
            }
        }
    }

    pub fn supported(&self) -> bool {
        true
    }

    pub fn wayland_portal_ready(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            if is_wayland_session() {
                return self.wayland_portal.is_ready();
            }
            false
        }
        #[cfg(not(target_os = "linux"))]
        {
            false
        }
    }

    /// Explicitly request Wayland RemoteDesktop portal authorization.
    pub fn authorize(&mut self) -> Result<String, String> {
        #[cfg(target_os = "linux")]
        {
            if !is_wayland_session() {
                return Ok("Auto-paste ready (X11)".into());
            }
            self.wayland_portal.authorize()?;
            Ok("Wayland auto-paste authorized".into())
        }
        #[cfg(not(target_os = "linux"))]
        {
            Ok("Auto-paste ready".into())
        }
    }

    /// Simulate Ctrl+V (or Cmd+V on macOS), or Ctrl+Shift+V when `shift_paste` is true.
    pub fn paste(&mut self, shift_paste: bool) -> Result<(), String> {
        #[cfg(windows)]
        {
            win32_send_paste(shift_paste)
        }
        #[cfg(target_os = "macos")]
        {
            macos_send_paste(shift_paste)
        }
        #[cfg(target_os = "linux")]
        {
            if is_wayland_session() {
                self.wayland_portal.paste(shift_paste)
            } else {
                x11_send_paste(shift_paste)
            }
        }
    }
}

#[cfg(windows)]
fn win32_send_paste(shift_paste: bool) -> Result<(), String> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VK_CONTROL,
        VK_SHIFT, VK_V,
    };

    let key = |vk: u16, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if up { KEYEVENTF_KEYUP } else { 0 },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };

    let mut inputs = Vec::with_capacity(6);
    inputs.push(key(VK_CONTROL, false));
    if shift_paste {
        inputs.push(key(VK_SHIFT, false));
    }
    inputs.push(key(VK_V, false));
    inputs.push(key(VK_V, true));
    if shift_paste {
        inputs.push(key(VK_SHIFT, true));
    }
    inputs.push(key(VK_CONTROL, true));

    let sent = unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        )
    };
    if sent as usize == inputs.len() {
        Ok(())
    } else {
        Err("SendInput did not deliver all paste key events".into())
    }
}

#[cfg(target_os = "macos")]
fn macos_send_paste(shift_paste: bool) -> Result<(), String> {
    use std::ffi::c_void;
    type CGEventRef = *mut c_void;
    const K_CG_HID_EVENT_TAP: u32 = 0;
    const K_CG_EVENT_FLAG_MASK_COMMAND: u64 = 0x0010_0000;
    const K_CG_EVENT_FLAG_MASK_SHIFT: u64 = 0x0002_0000;
    const K_VK_ANSI_V: u16 = 0x09;

    unsafe extern "C" {
        fn CGEventCreateKeyboardEvent(
            source: *const c_void,
            virtual_key: u16,
            key_down: bool,
        ) -> CGEventRef;
        fn CGEventSetFlags(event: CGEventRef, flags: u64);
        fn CGEventPost(tap: u32, event: CGEventRef);
        fn CFRelease(cf: *const c_void);
    }

    let flags = if shift_paste {
        K_CG_EVENT_FLAG_MASK_COMMAND | K_CG_EVENT_FLAG_MASK_SHIFT
    } else {
        K_CG_EVENT_FLAG_MASK_COMMAND
    };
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
            return Err(
                "Failed to create CGEvent for paste (grant Accessibility permission)".into(),
            );
        }
        CGEventSetFlags(down, flags);
        CGEventSetFlags(up, flags);
        CGEventPost(K_CG_HID_EVENT_TAP, down);
        CGEventPost(K_CG_HID_EVENT_TAP, up);
        CFRelease(down);
        CFRelease(up);
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn x11_send_paste(shift_paste: bool) -> Result<(), String> {
    use x11rb::connection::Connection;
    use x11rb::protocol::{xproto, xproto::ConnectionExt as _, xtest::ConnectionExt as _};

    const XK_CONTROL_L: u32 = 0xffe3;
    const XK_SHIFT_L: u32 = 0xffe1;
    const XK_V_LOWER: u32 = 0x0076;

    let (conn, _screen) = x11rb::connect(None).map_err(|e| format!("X11 connect failed: {e}"))?;
    let setup = conn.setup();
    let min_kc = setup.min_keycode;
    let max_kc = setup.max_keycode;
    let count = max_kc.saturating_sub(min_kc).saturating_add(1);
    let mapping = conn
        .get_keyboard_mapping(min_kc, count)
        .map_err(|e| e.to_string())?
        .reply()
        .map_err(|e| e.to_string())?;
    let per = usize::from(mapping.keysyms_per_keycode);
    if per == 0 {
        return Err("X11 keyboard mapping is empty".into());
    }
    let find_kc = |target: u32| -> Option<u8> {
        for (i, chunk) in mapping.keysyms.chunks(per).enumerate() {
            if chunk.contains(&target) {
                return u8::try_from(usize::from(min_kc) + i).ok();
            }
        }
        None
    };

    let ctrl = find_kc(XK_CONTROL_L).ok_or("Cannot resolve Control_L keycode")?;
    let shift = find_kc(XK_SHIFT_L).ok_or("Cannot resolve Shift_L keycode")?;
    let key_v = find_kc(XK_V_LOWER).ok_or("Cannot resolve 'v' keycode")?;

    let send = |event_type: u8, detail: u8| -> Result<(), String> {
        conn.xtest_fake_input(event_type, detail, 0, x11rb::NONE, 0, 0, 0)
            .map_err(|e| e.to_string())?;
        Ok(())
    };

    send(xproto::KEY_PRESS_EVENT, ctrl)?;
    if shift_paste {
        send(xproto::KEY_PRESS_EVENT, shift)?;
    }
    send(xproto::KEY_PRESS_EVENT, key_v)?;
    send(xproto::KEY_RELEASE_EVENT, key_v)?;
    if shift_paste {
        send(xproto::KEY_RELEASE_EVENT, shift)?;
    }
    send(xproto::KEY_RELEASE_EVENT, ctrl)?;
    conn.flush().map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(target_os = "linux")]
mod wayland_portal {
    use std::{
        collections::HashMap,
        fs,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
        time::Duration,
    };
    use zbus::{
        blocking::{Connection, Proxy, connection::Builder},
        zvariant::{OwnedObjectPath, OwnedValue, Value},
    };

    // Linux input-event-codes.h keycodes.
    const KEY_LEFTCTRL: i32 = 29;
    const KEY_LEFTSHIFT: i32 = 42;
    const KEY_V: i32 = 47;
    const DEVICE_TYPE_KEYBOARD: u32 = 1;
    const PERSIST_MODE_UNTIL_REVOKED: u32 = 2;

    static REQ_COUNTER: AtomicU64 = AtomicU64::new(1);

    pub struct PortalPaster {
        token_path: PathBuf,
        connection: Option<Connection>,
        session_handle: Option<OwnedObjectPath>,
        declined_this_run: bool,
    }

    impl PortalPaster {
        pub fn new(token_path: PathBuf) -> Self {
            Self {
                token_path,
                connection: None,
                session_handle: None,
                declined_this_run: false,
            }
        }

        pub fn is_ready(&self) -> bool {
            self.session_handle.is_some() || self.read_token().is_some()
        }

        pub fn authorize(&mut self) -> Result<(), String> {
            self.declined_this_run = false;
            self.close_session();
            self.ensure_session(true)
        }

        pub fn paste(&mut self, shift_paste: bool) -> Result<(), String> {
            if self.session_handle.is_none() {
                let interactive = !self.declined_this_run;
                if let Err(err) = self.ensure_session(interactive) {
                    if err.contains("cancelled") || err.contains("denied") {
                        self.declined_this_run = true;
                    }
                    return Err(err);
                }
            }
            if let Err(first_err) = self.send_paste_keys(shift_paste) {
                // Compositor may have closed an idle session; try a silent restore once.
                self.close_session();
                if self.read_token().is_some() && self.ensure_session(false).is_ok() {
                    return self.send_paste_keys(shift_paste);
                }
                return Err(first_err);
            }
            Ok(())
        }

        fn send_paste_keys(&self, shift_paste: bool) -> Result<(), String> {
            let conn = self
                .connection
                .as_ref()
                .ok_or("Wayland portal connection is not open")?;
            let session = self
                .session_handle
                .as_ref()
                .ok_or("Wayland portal session is not active")?;
            let proxy = Proxy::new(
                conn,
                "org.freedesktop.portal.Desktop",
                "/org/freedesktop/portal/desktop",
                "org.freedesktop.portal.RemoteDesktop",
            )
            .map_err(|e| format!("RemoteDesktop portal proxy error: {e}"))?;

            let empty: HashMap<&str, Value<'_>> = HashMap::new();
            let send = |keycode: i32, state: u32| -> Result<(), String> {
                proxy
                    .call_method("NotifyKeyboardKeycode", &(session, &empty, keycode, state))
                    .map_err(|e| format!("Portal NotifyKeyboardKeycode failed: {e}"))?;
                Ok(())
            };

            send(KEY_LEFTCTRL, 1)?;
            if shift_paste {
                send(KEY_LEFTSHIFT, 1)?;
            }
            send(KEY_V, 1)?;
            send(KEY_V, 0)?;
            if shift_paste {
                send(KEY_LEFTSHIFT, 0)?;
            }
            send(KEY_LEFTCTRL, 0)?;
            Ok(())
        }

        fn ensure_session(&mut self, allow_interactive: bool) -> Result<(), String> {
            let saved_token = self.read_token();
            if saved_token.is_none() && !allow_interactive {
                return Err("Wayland auto-paste not authorized".into());
            }
            let conn = Builder::session()
                .map_err(|e| format!("D-Bus session error: {e}"))?
                .method_timeout(Duration::from_secs(20))
                .build()
                .map_err(|e| format!("D-Bus connect error: {e}"))?;
            let proxy = Proxy::new(
                &conn,
                "org.freedesktop.portal.Desktop",
                "/org/freedesktop/portal/desktop",
                "org.freedesktop.portal.RemoteDesktop",
            )
            .map_err(|e| format!("RemoteDesktop portal unavailable: {e}"))?;

            // 1. CreateSession
            let session_token = next_token("memo_sess");
            let results = portal_call(&conn, &proxy, "CreateSession", |tok| {
                let mut opts: HashMap<&str, Value<'_>> = HashMap::new();
                opts.insert("session_handle_token", Value::from(session_token.as_str()));
                opts.insert("handle_token", Value::from(tok));
                proxy.call_method("CreateSession", &(&opts,))
            })?;
            let session_path_str: String = results
                .get("session_handle")
                .and_then(|v| String::try_from(v.clone()).ok())
                .ok_or("Portal CreateSession returned no session_handle")?;
            let session_handle = OwnedObjectPath::try_from(session_path_str)
                .map_err(|e| format!("Invalid portal session_handle: {e}"))?;

            // 2. SelectDevices (keyboard + persist until revoked + optional restore_token)
            portal_call(&conn, &proxy, "SelectDevices", |tok| {
                let mut opts: HashMap<&str, Value<'_>> = HashMap::new();
                opts.insert("types", Value::from(DEVICE_TYPE_KEYBOARD));
                opts.insert("persist_mode", Value::from(PERSIST_MODE_UNTIL_REVOKED));
                if let Some(saved) = saved_token.as_deref() {
                    opts.insert("restore_token", Value::from(saved));
                }
                opts.insert("handle_token", Value::from(tok));
                proxy.call_method("SelectDevices", &(&session_handle, &opts))
            })?;

            // 3. Start
            let start_results = portal_call(&conn, &proxy, "Start", |tok| {
                let mut opts: HashMap<&str, Value<'_>> = HashMap::new();
                opts.insert("handle_token", Value::from(tok));
                proxy.call_method("Start", &(&session_handle, "", &opts))
            })?;

            if let Some(new_token) = start_results
                .get("restore_token")
                .and_then(|v| String::try_from(v.clone()).ok())
                .filter(|s| !s.trim().is_empty())
            {
                let _ = self.write_token(&new_token);
            }

            self.connection = Some(conn);
            self.session_handle = Some(session_handle);
            Ok(())
        }

        fn close_session(&mut self) {
            if let (Some(conn), Some(session)) =
                (self.connection.take(), self.session_handle.take())
                && let Ok(proxy) = Proxy::new(
                    &conn,
                    "org.freedesktop.portal.Desktop",
                    session,
                    "org.freedesktop.portal.Session",
                )
            {
                let _ = proxy.call_method("Close", &());
            }
        }

        fn read_token(&self) -> Option<String> {
            fs::read_to_string(&self.token_path)
                .ok()
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
        }

        fn write_token(&self, token: &str) -> Result<(), String> {
            toolbox_memos::storage::write_atomic(&self.token_path, token.as_bytes())
        }
    }

    impl Drop for PortalPaster {
        fn drop(&mut self) {
            self.close_session();
        }
    }

    fn next_token(prefix: &str) -> String {
        let seq = REQ_COUNTER.fetch_add(1, Ordering::Relaxed);
        format!("{prefix}_{}_{seq}", std::process::id())
    }

    fn expected_request_path(
        conn: &Connection,
        handle_token: &str,
    ) -> Result<OwnedObjectPath, String> {
        let unique = conn
            .unique_name()
            .ok_or("D-Bus connection has no unique name")?
            .as_str()
            .trim_start_matches(':')
            .replace('.', "_");
        let path = format!("/org/freedesktop/portal/desktop/request/{unique}/{handle_token}");
        OwnedObjectPath::try_from(path).map_err(|e| e.to_string())
    }

    fn portal_call<F>(
        conn: &Connection,
        _proxy: &Proxy<'_>,
        step: &str,
        invoke: F,
    ) -> Result<HashMap<String, OwnedValue>, String>
    where
        F: FnOnce(&str) -> zbus::Result<zbus::Message>,
    {
        let token = next_token("memo_req");
        let req_path = expected_request_path(conn, &token)?;
        let req_proxy = Proxy::new(
            conn,
            "org.freedesktop.portal.Desktop",
            req_path,
            "org.freedesktop.portal.Request",
        )
        .map_err(|e| format!("Portal {step} request proxy error: {e}"))?;
        let mut signals = req_proxy
            .receive_signal("Response")
            .map_err(|e| format!("Portal {step} signal subscribe failed: {e}"))?;

        invoke(&token).map_err(|e| format!("Portal {step} call failed: {e}"))?;

        let msg = signals
            .next()
            .ok_or_else(|| format!("Portal {step} closed before response"))?;
        let (code, results): (u32, HashMap<String, OwnedValue>) = msg
            .body()
            .deserialize()
            .map_err(|e| format!("Portal {step} response decode failed: {e}"))?;
        match code {
            0 => Ok(results),
            1 => Err(format!("Portal {step} cancelled by user")),
            other => Err(format!("Portal {step} denied (code {other})")),
        }
    }
}
