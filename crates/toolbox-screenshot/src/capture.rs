//! Cross-platform multi-monitor screen capture and visible top-level window
//! geometry discovery.

use crate::model::{CapturedScreen, MonitorInfo, RectI, WindowRect};
use std::path::PathBuf;

/// Fast non-freezing desktop topology (monitor rectangles + visible top-level
/// windows in virtual physical coordinates) used to open a live transparent
/// screenshot overlay instantaneously without capturing the full screen first.
#[derive(Debug, Clone)]
pub struct DesktopLayout {
    pub origin_x: i32,
    pub origin_y: i32,
    pub width: u32,
    pub height: u32,
    pub monitors: Vec<MonitorInfo>,
    pub windows: Vec<WindowRect>,
}

/// Query monitors and visible top-level windows without taking a full screenshot.
pub fn query_desktop_layout() -> Result<DesktopLayout, String> {
    #[cfg(windows)]
    {
        windows::query_desktop_layout()
    }
    #[cfg(target_os = "linux")]
    {
        linux::query_desktop_layout()
    }
    #[cfg(target_os = "macos")]
    {
        macos::query_desktop_layout()
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        Err("Desktop layout query is not supported on this platform".into())
    }
}

/// Capture the entire virtual desktop along with monitor bounds and visible
/// top-level window rectangles (in local image coordinates).
pub fn capture_desktop() -> Result<CapturedScreen, String> {
    #[cfg(windows)]
    {
        windows::capture_desktop()
    }
    #[cfg(target_os = "linux")]
    {
        linux::capture_desktop()
    }
    #[cfg(target_os = "macos")]
    {
        macos::capture_desktop()
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        Err("Screen capture is not supported on this platform".into())
    }
}

/// Runtime path where the KDE KWin script / host saves the latest window
/// geometry snapshot before triggering a screenshot on Wayland.
pub fn wayland_windows_snapshot_path() -> PathBuf {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(std::env::temp_dir);
    base.join("sean-toolbox-kwin-windows.json")
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WaylandWindowSnapshot {
    pub timestamp_ms: u64,
    pub windows: Vec<WindowRect>,
    #[serde(default)]
    pub monitors: Vec<MonitorInfo>,
}

/// Write a fresh KWin window geometry snapshot (called by host on KDE Wayland).
pub fn write_wayland_window_snapshot(snapshot: &WaylandWindowSnapshot) -> Result<(), String> {
    let path = wayland_windows_snapshot_path();
    let parent = path.parent().ok_or("Missing snapshot directory")?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    serde_json::to_writer(&mut temp, snapshot).map_err(|e| e.to_string())?;
    temp.persist(&path).map_err(|e| e.error.to_string())?;
    Ok(())
}

/// Read the KWin window geometry snapshot. Returns `(monitors, fresh_windows)`
/// where window rects are used only if the snapshot is within 8 seconds, while
/// monitor topology/scale stays reusable even when triggered from the UI directly.
pub fn read_wayland_snapshot_parts() -> (Vec<MonitorInfo>, Vec<WindowRect>) {
    let path = wayland_windows_snapshot_path();
    let Ok(bytes) = std::fs::read(&path) else {
        return (Vec::new(), Vec::new());
    };
    let Ok(snap) = serde_json::from_slice::<WaylandWindowSnapshot>(&bytes) else {
        return (Vec::new(), Vec::new());
    };
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let windows = if now_ms.saturating_sub(snap.timestamp_ms) <= 8_000 {
        snap.windows
    } else {
        Vec::new()
    };
    (snap.monitors, windows)
}

/// Read the KWin window geometry snapshot if it is fresh (within 8 seconds).
pub fn read_fresh_wayland_window_snapshot() -> Option<WaylandWindowSnapshot> {
    let path = wayland_windows_snapshot_path();
    let bytes = std::fs::read(&path).ok()?;
    let snap: WaylandWindowSnapshot = serde_json::from_slice(&bytes).ok()?;
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_millis() as u64;
    if now_ms.saturating_sub(snap.timestamp_ms) <= 8_000 {
        Some(snap)
    } else {
        None
    }
}

#[cfg(windows)]
mod windows {
    use super::*;
    use std::mem::{size_of, zeroed};
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM, RECT},
        Graphics::{
            Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
            Gdi::{
                BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleBitmap,
                CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, EnumDisplayMonitors,
                GetDC, GetDIBits, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW, ReleaseDC,
                SRCCOPY, SelectObject,
            },
        },
        UI::{
            HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
            WindowsAndMessaging::{
                EnumWindows, GWL_EXSTYLE, GetSystemMetrics, GetWindowLongW, GetWindowRect,
                GetWindowTextLengthW, GetWindowTextW, IsIconic, IsWindowVisible,
                MONITORINFOF_PRIMARY, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
                SM_YVIRTUALSCREEN, WS_EX_TOOLWINDOW,
            },
        },
    };
    use windows_sys::core::BOOL;

    pub fn query_desktop_layout() -> Result<DesktopLayout, String> {
        let origin_x = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
        let origin_y = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
        let width = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
        let height = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
        if width <= 0 || height <= 0 {
            return Err("Virtual desktop has zero dimensions".into());
        }
        let (uw, uh) = (width as u32, height as u32);
        let monitors = enum_monitors(origin_x, origin_y, uw, uh);
        let windows = enum_windows(origin_x, origin_y);
        Ok(DesktopLayout {
            origin_x,
            origin_y,
            width: uw,
            height: uh,
            monitors,
            windows,
        })
    }

    pub fn capture_desktop() -> Result<CapturedScreen, String> {
        let origin_x = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
        let origin_y = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
        let width = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
        let height = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
        if width <= 0 || height <= 0 {
            return Err("Virtual desktop has zero dimensions".into());
        }
        let (uw, uh) = (width as u32, height as u32);
        let screen_dc = unsafe { GetDC(std::ptr::null_mut()) };
        if screen_dc.is_null() {
            return Err("GetDC(NULL) failed".into());
        }
        let mem_dc = unsafe { CreateCompatibleDC(screen_dc) };
        if mem_dc.is_null() {
            unsafe { ReleaseDC(std::ptr::null_mut(), screen_dc) };
            return Err("CreateCompatibleDC failed".into());
        }
        let bitmap = unsafe { CreateCompatibleBitmap(screen_dc, width, height) };
        if bitmap.is_null() {
            unsafe {
                DeleteDC(mem_dc);
                ReleaseDC(std::ptr::null_mut(), screen_dc);
            }
            return Err("CreateCompatibleBitmap failed".into());
        }
        let old = unsafe { SelectObject(mem_dc, bitmap) };
        let blt_ok = unsafe {
            BitBlt(
                mem_dc,
                0,
                0,
                width,
                height,
                screen_dc,
                origin_x,
                origin_y,
                SRCCOPY | CAPTUREBLT,
            )
        };
        let mut bmi: BITMAPINFO = unsafe { zeroed() };
        bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = width;
        // Negative height requests a top-down DIB.
        bmi.bmiHeader.biHeight = -height;
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB;
        let mut pixels = vec![0u8; (uw as usize) * (uh as usize) * 4];
        let lines = if blt_ok != 0 {
            unsafe {
                GetDIBits(
                    mem_dc,
                    bitmap,
                    0,
                    uh,
                    pixels.as_mut_ptr().cast(),
                    &mut bmi,
                    DIB_RGB_COLORS,
                )
            }
        } else {
            0
        };
        unsafe {
            SelectObject(mem_dc, old);
            DeleteObject(bitmap);
            DeleteDC(mem_dc);
            ReleaseDC(std::ptr::null_mut(), screen_dc);
        }
        if blt_ok == 0 || lines == 0 {
            return Err("GDI screen capture failed".into());
        }
        // Convert BGRA -> RGBA with opaque alpha.
        for chunk in pixels.as_chunks_mut::<4>().0 {
            chunk.swap(0, 2);
            chunk[3] = 255;
        }
        let image = image::RgbaImage::from_raw(uw, uh, pixels)
            .ok_or_else(|| "Failed to build RGBA image buffer".to_owned())?;

        let monitors = enum_monitors(origin_x, origin_y, uw, uh);
        let windows = enum_windows(origin_x, origin_y);
        Ok(CapturedScreen {
            origin_x,
            origin_y,
            image,
            monitors,
            windows,
        })
    }

    fn enum_monitors(origin_x: i32, origin_y: i32, total_w: u32, total_h: u32) -> Vec<MonitorInfo> {
        struct Context {
            origin_x: i32,
            origin_y: i32,
            monitors: Vec<MonitorInfo>,
        }
        unsafe extern "system" fn callback(
            monitor: HMONITOR,
            _dc: HDC,
            _rect: *mut RECT,
            lparam: LPARAM,
        ) -> BOOL {
            let ctx = unsafe { &mut *(lparam as *mut Context) };
            let mut info: MONITORINFOEXW = unsafe { zeroed() };
            info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
            if unsafe { GetMonitorInfoW(monitor, (&mut info as *mut MONITORINFOEXW).cast()) } != 0 {
                let r = info.monitorInfo.rcMonitor;
                let mut dpi_x = 96u32;
                let mut dpi_y = 96u32;
                let scale = if unsafe {
                    GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y)
                } == 0
                    && dpi_x > 0
                {
                    dpi_x as f32 / 96.0
                } else {
                    1.0
                };
                let end = info
                    .szDevice
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(info.szDevice.len());
                let name = String::from_utf16_lossy(&info.szDevice[..end]);
                ctx.monitors.push(MonitorInfo {
                    name,
                    rect: RectI::new(
                        r.left - ctx.origin_x,
                        r.top - ctx.origin_y,
                        (r.right - r.left).max(0) as u32,
                        (r.bottom - r.top).max(0) as u32,
                    ),
                    scale_factor: scale,
                    primary: (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0,
                });
            }
            1
        }
        let mut ctx = Context {
            origin_x,
            origin_y,
            monitors: Vec::new(),
        };
        unsafe {
            EnumDisplayMonitors(
                std::ptr::null_mut(),
                std::ptr::null(),
                Some(callback),
                (&mut ctx as *mut Context) as LPARAM,
            );
        }
        if ctx.monitors.is_empty() {
            ctx.monitors.push(MonitorInfo {
                name: "Primary".into(),
                rect: RectI::new(0, 0, total_w, total_h),
                scale_factor: 1.0,
                primary: true,
            });
        }
        ctx.monitors
    }

    fn enum_windows(origin_x: i32, origin_y: i32) -> Vec<WindowRect> {
        struct Context {
            origin_x: i32,
            origin_y: i32,
            windows: Vec<WindowRect>,
        }
        unsafe extern "system" fn callback(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let ctx = unsafe { &mut *(lparam as *mut Context) };
            if unsafe { IsWindowVisible(hwnd) } == 0 || unsafe { IsIconic(hwnd) } != 0 {
                return 1;
            }
            let ex_style = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
            if (ex_style & WS_EX_TOOLWINDOW) != 0 {
                return 1;
            }
            let mut cloaked: u32 = 0;
            let _ = unsafe {
                DwmGetWindowAttribute(
                    hwnd,
                    DWMWA_CLOAKED as u32,
                    (&mut cloaked as *mut u32).cast(),
                    size_of::<u32>() as u32,
                )
            };
            if cloaked != 0 {
                return 1;
            }
            let mut rect: RECT = unsafe { zeroed() };
            let got_dwm = unsafe {
                DwmGetWindowAttribute(
                    hwnd,
                    DWMWA_EXTENDED_FRAME_BOUNDS as u32,
                    (&mut rect as *mut RECT).cast(),
                    size_of::<RECT>() as u32,
                )
            } == 0;
            if !got_dwm && unsafe { GetWindowRect(hwnd, &mut rect) } == 0 {
                return 1;
            }
            let w = (rect.right - rect.left).max(0) as u32;
            let h = (rect.bottom - rect.top).max(0) as u32;
            if w < 24 || h < 24 {
                return 1;
            }
            let len = unsafe { GetWindowTextLengthW(hwnd) };
            let mut title = String::new();
            if len > 0 {
                let mut buf = vec![0u16; (len as usize) + 1];
                let copied = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
                if copied > 0 {
                    title = String::from_utf16_lossy(&buf[..copied as usize]);
                }
            }
            if title.starts_with("Sean Toolbox · Screenshot")
                || title.starts_with("Sean Toolbox · Pin")
            {
                return 1;
            }
            ctx.windows.push(WindowRect {
                title,
                rect: RectI::new(rect.left - ctx.origin_x, rect.top - ctx.origin_y, w, h),
            });
            1
        }
        let mut ctx = Context {
            origin_x,
            origin_y,
            windows: Vec::new(),
        };
        unsafe {
            EnumWindows(Some(callback), (&mut ctx as *mut Context) as LPARAM);
        }
        ctx.windows
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::collections::HashMap;
    use std::io::Read;
    use std::os::fd::FromRawFd;
    use std::process::Command;
    use std::time::Duration;
    use zbus::zvariant::{OwnedFd, OwnedValue, Value};

    pub fn query_desktop_layout() -> Result<DesktopLayout, String> {
        let is_wayland = std::env::var("XDG_SESSION_TYPE")
            .is_ok_and(|v| v.eq_ignore_ascii_case("wayland"))
            || std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());

        if is_wayland {
            let (snap_monitors, snap_windows) = read_wayland_snapshot_parts();
            if !snap_monitors.is_empty() {
                let min_x = snap_monitors.iter().map(|m| m.rect.x).min().unwrap_or(0);
                let min_y = snap_monitors.iter().map(|m| m.rect.y).min().unwrap_or(0);
                let mut monitors = Vec::with_capacity(snap_monitors.len());
                let mut max_r = 1u32;
                let mut max_b = 1u32;
                for m in &snap_monitors {
                    let s = f64::from(m.scale_factor.max(0.5));
                    let rx = ((f64::from(m.rect.x - min_x)) * s).round() as i32;
                    let ry = ((f64::from(m.rect.y - min_y)) * s).round() as i32;
                    let rw = (f64::from(m.rect.width) * s).round().max(1.0) as u32;
                    let rh = (f64::from(m.rect.height) * s).round().max(1.0) as u32;
                    max_r = max_r.max((rx.max(0) as u32) + rw);
                    max_b = max_b.max((ry.max(0) as u32) + rh);
                    monitors.push(MonitorInfo {
                        name: m.name.clone(),
                        rect: RectI::new(rx, ry, rw, rh),
                        scale_factor: m.scale_factor,
                        primary: m.primary,
                    });
                }
                let windows = normalize_wayland_windows(snap_windows, &monitors, max_r, max_b);
                return Ok(DesktopLayout {
                    origin_x: 0,
                    origin_y: 0,
                    width: max_r,
                    height: max_b,
                    monitors,
                    windows,
                });
            }
            return Ok(DesktopLayout {
                origin_x: 0,
                origin_y: 0,
                width: 1920,
                height: 1080,
                monitors: vec![MonitorInfo {
                    name: "Primary".into(),
                    rect: RectI::new(0, 0, 1920, 1080),
                    scale_factor: 1.0,
                    primary: true,
                }],
                windows: Vec::new(),
            });
        }

        use x11rb::connection::Connection;
        use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, MapState};
        let (conn, screen_num) =
            x11rb::connect(None).map_err(|e| format!("X11 connect failed: {e}"))?;
        let screen = &conn.setup().roots[screen_num];
        let root = screen.root;
        let width = u32::from(screen.width_in_pixels);
        let height = u32::from(screen.height_in_pixels);
        let mut windows = Vec::new();
        if let Ok(atom_cookie) = conn.intern_atom(true, b"_NET_CLIENT_LIST_STACKING")
            && let Ok(atom_reply) = atom_cookie.reply()
            && atom_reply.atom != 0
            && let Ok(prop_cookie) =
                conn.get_property(false, root, atom_reply.atom, AtomEnum::WINDOW, 0, 512)
            && let Ok(prop_reply) = prop_cookie.reply()
            && let Some(values) = prop_reply.value32()
        {
            let list: Vec<u32> = values.collect();
            for win in list.into_iter().rev() {
                let Some(attrs) = conn
                    .get_window_attributes(win)
                    .ok()
                    .and_then(|c| c.reply().ok())
                else {
                    continue;
                };
                if attrs.map_state != MapState::VIEWABLE {
                    continue;
                }
                let Some(geom) = conn.get_geometry(win).ok().and_then(|c| c.reply().ok()) else {
                    continue;
                };
                let Some(coords) = conn
                    .translate_coordinates(win, root, 0, 0)
                    .ok()
                    .and_then(|c| c.reply().ok())
                else {
                    continue;
                };
                let rect = RectI::new(
                    i32::from(coords.dst_x),
                    i32::from(coords.dst_y),
                    u32::from(geom.width),
                    u32::from(geom.height),
                );
                if rect.width >= 24 && rect.height >= 24 {
                    windows.push(WindowRect {
                        title: String::new(),
                        rect,
                    });
                }
            }
        }
        Ok(DesktopLayout {
            origin_x: 0,
            origin_y: 0,
            width,
            height,
            monitors: vec![MonitorInfo {
                name: "X11".into(),
                rect: RectI::new(0, 0, width, height),
                scale_factor: 1.0,
                primary: true,
            }],
            windows,
        })
    }

    pub fn capture_desktop() -> Result<CapturedScreen, String> {
        let is_wayland = std::env::var("XDG_SESSION_TYPE")
            .is_ok_and(|v| v.eq_ignore_ascii_case("wayland"))
            || std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());

        if is_wayland {
            capture_wayland()
        } else {
            capture_x11()
        }
    }

    fn capture_wayland() -> Result<CapturedScreen, String> {
        let mut errors = Vec::new();

        // 1. Try direct KDE KWin ScreenShot2 D-Bus (zero-popup, raw pixels, fastest).
        let image = match capture_kwin_screenshot2() {
            Ok(img) => img,
            Err(err) => {
                errors.push(format!("KWin.ScreenShot2: {err}"));
                // 2. Try KDE spectacle headless background capture (zero-popup).
                match capture_via_spectacle() {
                    Ok(img) => img,
                    Err(err2) => {
                        errors.push(format!("spectacle: {err2}"));
                        // 3. Try wlroots grim fallback.
                        match capture_via_grim() {
                            Ok(img) => img,
                            Err(err3) => {
                                errors.push(format!("grim: {err3}"));
                                return Err(format!(
                                    "Wayland screen capture failed ({})",
                                    errors.join("; ")
                                ));
                            }
                        }
                    }
                }
            }
        };

        let w = image.width();
        let h = image.height();

        // Load KWin monitor topology and fresh window geometry snapshot if available.
        let (snap_monitors, snap_windows) = read_wayland_snapshot_parts();
        let monitors = if snap_monitors.is_empty() {
            vec![MonitorInfo {
                name: "Primary".into(),
                rect: RectI::new(0, 0, w, h),
                scale_factor: 1.0,
                primary: true,
            }]
        } else {
            normalize_wayland_monitors(snap_monitors, w, h)
        };
        let windows = if snap_windows.is_empty() {
            Vec::new()
        } else {
            normalize_wayland_windows(snap_windows, &monitors, w, h)
        };

        Ok(CapturedScreen {
            origin_x: 0,
            origin_y: 0,
            image,
            monitors,
            windows,
        })
    }

    /// Map KWin logical workspace coordinates to physical captured image pixels.
    fn normalize_wayland_monitors(
        monitors: Vec<MonitorInfo>,
        img_w: u32,
        img_h: u32,
    ) -> Vec<MonitorInfo> {
        let min_x = monitors.iter().map(|m| m.rect.x).min().unwrap_or(0);
        let min_y = monitors.iter().map(|m| m.rect.y).min().unwrap_or(0);
        let max_r = monitors
            .iter()
            .map(|m| m.rect.right())
            .max()
            .unwrap_or(img_w as i32);
        let max_b = monitors
            .iter()
            .map(|m| m.rect.bottom())
            .max()
            .unwrap_or(img_h as i32);
        let logical_w = (max_r - min_x).max(1) as f64;
        let logical_h = (max_b - min_y).max(1) as f64;
        let sx = f64::from(img_w) / logical_w;
        let sy = f64::from(img_h) / logical_h;
        monitors
            .into_iter()
            .map(|mut m| {
                m.rect = RectI::new(
                    (((m.rect.x - min_x) as f64) * sx).round() as i32,
                    (((m.rect.y - min_y) as f64) * sy).round() as i32,
                    ((f64::from(m.rect.width)) * sx).round().max(1.0) as u32,
                    ((f64::from(m.rect.height)) * sy).round().max(1.0) as u32,
                );
                m
            })
            .collect()
    }

    fn normalize_wayland_windows(
        windows: Vec<WindowRect>,
        monitors: &[MonitorInfo],
        img_w: u32,
        img_h: u32,
    ) -> Vec<WindowRect> {
        // Compute scale ratio from average monitor scale when KWin reports logical coordinates.
        let avg_scale = monitors
            .first()
            .map_or(1.0_f64, |m| f64::from(m.scale_factor.max(0.5)));
        let max_win_r = windows.iter().map(|w| w.rect.right()).max().unwrap_or(0);
        let max_win_b = windows.iter().map(|w| w.rect.bottom()).max().unwrap_or(0);
        let needs_scale = avg_scale > 1.05
            && (max_win_r as f64 * avg_scale) <= f64::from(img_w) * 1.15
            && (max_win_b as f64 * avg_scale) <= f64::from(img_h) * 1.15;
        let factor = if needs_scale { avg_scale } else { 1.0 };
        let bounds = RectI::new(0, 0, img_w, img_h);
        windows
            .into_iter()
            .filter_map(|mut w| {
                w.rect = RectI::new(
                    (f64::from(w.rect.x) * factor).round() as i32,
                    (f64::from(w.rect.y) * factor).round() as i32,
                    (f64::from(w.rect.width) * factor).round().max(1.0) as u32,
                    (f64::from(w.rect.height) * factor).round().max(1.0) as u32,
                );
                let clipped = w.rect.intersect(bounds)?;
                w.rect = clipped;
                Some(w)
            })
            .collect()
    }

    fn capture_kwin_screenshot2() -> Result<image::RgbaImage, String> {
        let mut fds = [0i32; 2];
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return Err("pipe() failed".into());
        }
        let mut read_file = unsafe { std::fs::File::from_raw_fd(fds[0]) };
        let write_owned = unsafe { OwnedFd::from(std::os::fd::OwnedFd::from_raw_fd(fds[1])) };

        let connection = zbus::blocking::connection::Builder::session()
            .map_err(|e| e.to_string())?
            .method_timeout(Duration::from_secs(4))
            .build()
            .map_err(|e| e.to_string())?;
        let proxy = zbus::blocking::Proxy::new(
            &connection,
            "org.kde.KWin",
            "/org/kde/KWin/ScreenShot2",
            "org.kde.KWin.ScreenShot2",
        )
        .map_err(|e| e.to_string())?;

        let mut options: HashMap<&str, Value<'_>> = HashMap::new();
        options.insert("include-cursor", Value::Bool(false));
        options.insert("native-resolution", Value::Bool(true));

        let reader = std::thread::spawn(move || -> std::io::Result<Vec<u8>> {
            let mut buf = Vec::new();
            read_file.read_to_end(&mut buf)?;
            Ok(buf)
        });

        let meta_result: Result<HashMap<String, OwnedValue>, zbus::Error> = proxy.call(
            "CaptureWorkspace",
            &(options, zbus::zvariant::Fd::from(&write_owned)),
        );
        drop(write_owned);

        let meta = meta_result.map_err(|e| e.to_string())?;
        let raw = reader
            .join()
            .map_err(|_| "Pipe reader panicked".to_owned())?
            .map_err(|e| e.to_string())?;

        let width = meta_u32(&meta, "width").ok_or("Missing width in ScreenShot2 reply")?;
        let height = meta_u32(&meta, "height").ok_or("Missing height in ScreenShot2 reply")?;
        let stride = meta_u32(&meta, "stride").unwrap_or(width * 4) as usize;
        // Qt QImage::Format values:
        // 4 = Format_RGB32 (0xffRRGGBB in little-endian -> B G R X)
        // 5 = Format_ARGB32 (B G R A)
        // 6 = Format_ARGB32_Premultiplied (B G R A)
        // 17 = Format_RGBX8888 (R G B X)
        // 18 = Format_RGBA8888 (R G B A)
        // 19 = Format_RGBA8888_Premultiplied (R G B A)
        let format = meta_u32(&meta, "format").unwrap_or(5);
        if raw.len() < stride * (height as usize) {
            return Err(format!(
                "Truncated ScreenShot2 buffer: got {} bytes, expected at least {}",
                raw.len(),
                stride * (height as usize)
            ));
        }

        let mut rgba = vec![0u8; (width as usize) * (height as usize) * 4];
        let is_rgba_order = matches!(format, 17..=19);
        for y in 0..(height as usize) {
            let src_row = &raw[y * stride..y * stride + (width as usize) * 4];
            let dst_row = &mut rgba[y * (width as usize) * 4..(y + 1) * (width as usize) * 4];
            if is_rgba_order {
                for (s, d) in src_row
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(dst_row.as_chunks_mut::<4>().0.iter_mut())
                {
                    d[0] = s[0];
                    d[1] = s[1];
                    d[2] = s[2];
                    d[3] = 255;
                }
            } else {
                // BGRA / BGRX little-endian Qt ARGB32
                for (s, d) in src_row
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(dst_row.as_chunks_mut::<4>().0.iter_mut())
                {
                    d[0] = s[2];
                    d[1] = s[1];
                    d[2] = s[0];
                    d[3] = 255;
                }
            }
        }
        image::RgbaImage::from_raw(width, height, rgba)
            .ok_or_else(|| "Invalid ScreenShot2 image dimensions".to_owned())
    }

    fn meta_u32(meta: &HashMap<String, OwnedValue>, key: &str) -> Option<u32> {
        let value = meta.get(key)?;
        if let Ok(v) = u32::try_from(value) {
            return Some(v);
        }
        if let Ok(v) = i32::try_from(value) {
            return u32::try_from(v).ok();
        }
        None
    }

    fn capture_via_spectacle() -> Result<image::RgbaImage, String> {
        let temp = tempfile::Builder::new()
            .prefix("sean-toolbox-shot-")
            .suffix(".png")
            .tempfile()
            .map_err(|e| e.to_string())?;
        let path = temp.path().to_path_buf();
        let output = Command::new("spectacle")
            .args(["-f", "-b", "-n", "-o"])
            .arg(&path)
            .output()
            .map_err(|e| e.to_string())?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!(
                "spectacle exited with {}: {}",
                output.status,
                stderr.trim()
            ));
        }
        let img =
            image::open(&path).map_err(|e| format!("Failed to decode spectacle output: {e}"))?;
        Ok(img.to_rgba8())
    }

    fn capture_via_grim() -> Result<image::RgbaImage, String> {
        let temp = tempfile::Builder::new()
            .prefix("sean-toolbox-grim-")
            .suffix(".png")
            .tempfile()
            .map_err(|e| e.to_string())?;
        let path = temp.path().to_path_buf();
        let output = Command::new("grim")
            .arg(&path)
            .output()
            .map_err(|e| e.to_string())?;
        if !output.status.success() {
            return Err(format!("grim exited with {}", output.status));
        }
        let img = image::open(&path).map_err(|e| e.to_string())?;
        Ok(img.to_rgba8())
    }

    fn capture_x11() -> Result<CapturedScreen, String> {
        use x11rb::connection::Connection;
        use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, ImageFormat, MapState};

        let (conn, screen_num) =
            x11rb::connect(None).map_err(|e| format!("X11 connect failed: {e}"))?;
        let screen = &conn.setup().roots[screen_num];
        let root = screen.root;
        let width = u32::from(screen.width_in_pixels);
        let height = u32::from(screen.height_in_pixels);
        let reply = conn
            .get_image(
                ImageFormat::Z_PIXMAP,
                root,
                0,
                0,
                screen.width_in_pixels,
                screen.height_in_pixels,
                !0u32,
            )
            .map_err(|e| e.to_string())?
            .reply()
            .map_err(|e| e.to_string())?;

        let bpp = (reply.data.len() / ((width as usize) * (height as usize))).max(3);
        let mut rgba = vec![0u8; (width as usize) * (height as usize) * 4];
        if bpp >= 4 {
            for (s, d) in reply
                .data
                .as_chunks::<4>()
                .0
                .iter()
                .zip(rgba.as_chunks_mut::<4>().0.iter_mut())
            {
                d[0] = s[2];
                d[1] = s[1];
                d[2] = s[0];
                d[3] = 255;
            }
        } else {
            for (s, d) in reply
                .data
                .as_chunks::<3>()
                .0
                .iter()
                .zip(rgba.as_chunks_mut::<4>().0.iter_mut())
            {
                d[0] = s[2];
                d[1] = s[1];
                d[2] = s[0];
                d[3] = 255;
            }
        }
        let image = image::RgbaImage::from_raw(width, height, rgba)
            .ok_or_else(|| "Invalid X11 image buffer".to_owned())?;

        let mut windows = Vec::new();
        if let Ok(atom_cookie) = conn.intern_atom(true, b"_NET_CLIENT_LIST_STACKING")
            && let Ok(atom_reply) = atom_cookie.reply()
            && atom_reply.atom != 0
            && let Ok(prop_cookie) =
                conn.get_property(false, root, atom_reply.atom, AtomEnum::WINDOW, 0, 512)
            && let Ok(prop_reply) = prop_cookie.reply()
            && let Some(values) = prop_reply.value32()
        {
            let list: Vec<u32> = values.collect();
            for win in list.into_iter().rev() {
                let Some(attrs) = conn
                    .get_window_attributes(win)
                    .ok()
                    .and_then(|c| c.reply().ok())
                else {
                    continue;
                };
                if attrs.map_state != MapState::VIEWABLE {
                    continue;
                }
                let Some(geom) = conn.get_geometry(win).ok().and_then(|c| c.reply().ok()) else {
                    continue;
                };
                let Some(coords) = conn
                    .translate_coordinates(win, root, 0, 0)
                    .ok()
                    .and_then(|c| c.reply().ok())
                else {
                    continue;
                };
                let rect = RectI::new(
                    i32::from(coords.dst_x),
                    i32::from(coords.dst_y),
                    u32::from(geom.width),
                    u32::from(geom.height),
                );
                if rect.width >= 24 && rect.height >= 24 {
                    windows.push(WindowRect {
                        title: String::new(),
                        rect,
                    });
                }
            }
        }

        Ok(CapturedScreen {
            origin_x: 0,
            origin_y: 0,
            image,
            monitors: vec![MonitorInfo {
                name: "X11".into(),
                rect: RectI::new(0, 0, width, height),
                scale_factor: 1.0,
                primary: true,
            }],
            windows,
        })
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use std::process::Command;

    pub fn query_desktop_layout() -> Result<DesktopLayout, String> {
        let cap = capture_desktop()?;
        Ok(DesktopLayout {
            origin_x: cap.origin_x,
            origin_y: cap.origin_y,
            width: cap.image.width(),
            height: cap.image.height(),
            monitors: cap.monitors,
            windows: cap.windows,
        })
    }

    pub fn capture_desktop() -> Result<CapturedScreen, String> {
        let temp = tempfile::Builder::new()
            .prefix("sean-toolbox-shot-")
            .suffix(".png")
            .tempfile()
            .map_err(|e| e.to_string())?;
        let path = temp.path().to_path_buf();
        let status = Command::new("screencapture")
            .args(["-x", "-t", "png"])
            .arg(&path)
            .status()
            .map_err(|e| e.to_string())?;
        if !status.success() {
            return Err(format!("screencapture exited with {status}"));
        }
        let img = image::open(&path).map_err(|e| e.to_string())?.to_rgba8();
        let (w, h) = img.dimensions();
        Ok(CapturedScreen {
            origin_x: 0,
            origin_y: 0,
            image: img,
            monitors: vec![MonitorInfo {
                name: "Display".into(),
                rect: RectI::new(0, 0, w, h),
                scale_factor: 1.0,
                primary: true,
            }],
            windows: Vec::new(),
        })
    }
}
