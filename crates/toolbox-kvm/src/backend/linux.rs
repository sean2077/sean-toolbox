//! Linux KVM backend selection (Wayland Portal+EIS primary, X11 fallback/CI).

use crate::backend::{CaptureBackend, EmulateBackend};

fn use_wayland() -> bool {
    if let Ok(forced) = std::env::var("SEAN_TOOLBOX_KVM_BACKEND") {
        match forced.trim().to_ascii_lowercase().as_str() {
            "x11" => return false,
            "wayland" => return true,
            _ => {}
        }
    }
    if std::env::var("XDG_SESSION_TYPE")
        .map(|s| s.eq_ignore_ascii_case("wayland"))
        .unwrap_or(false)
    {
        return true;
    }
    std::env::var("WAYLAND_DISPLAY")
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false)
}

pub fn capture_backend() -> Result<Box<dyn CaptureBackend>, String> {
    if use_wayland() {
        Ok(Box::new(super::linux_wayland::WaylandCaptureBackend::new()?))
    } else {
        Ok(Box::new(super::linux_x11::X11CaptureBackend::new(None)?))
    }
}

pub fn emulate_backend() -> Result<Box<dyn EmulateBackend>, String> {
    if use_wayland() {
        Ok(Box::new(super::linux_wayland::WaylandEmulateBackend::new()?))
    } else {
        Ok(Box::new(super::linux_x11::X11EmulateBackend::new(None)?))
    }
}

/// D-Bus `org.freedesktop.ScreenSaver` inhibit helper shared by Wayland & X11.
pub(crate) struct ScreenSaverInhibitor {
    cookie: Option<u32>,
}

impl ScreenSaverInhibitor {
    pub fn new() -> Self {
        Self { cookie: None }
    }

    pub fn set_active(&mut self, active: bool) {
        if active && self.cookie.is_none() {
            if let Ok(conn) = zbus::blocking::Connection::session()
                && let Ok(reply) = conn.call_method(
                    Some("org.freedesktop.ScreenSaver"),
                    "/ScreenSaver",
                    Some("org.freedesktop.ScreenSaver"),
                    "Inhibit",
                    &("Sean Toolbox", "Cross-machine KVM active"),
                )
                && let Ok(cookie) = reply.body().deserialize::<u32>()
            {
                self.cookie = Some(cookie);
            }
        } else if !active
            && let Some(cookie) = self.cookie.take()
            && let Ok(conn) = zbus::blocking::Connection::session()
        {
            let _ = conn.call_method(
                Some("org.freedesktop.ScreenSaver"),
                "/ScreenSaver",
                Some("org.freedesktop.ScreenSaver"),
                "UnInhibit",
                &(cookie,),
            );
        }
    }
}

impl Drop for ScreenSaverInhibitor {
    fn drop(&mut self) {
        self.set_active(false);
    }
}
