//! Pure cross-platform helpers for window-bounds stabilization, work-area
//! intersection, path/process normalization, and Accessibility error handling.
//! Kept target-independent so Windows, macOS, and Linux X11 edge cases run
//! under the default `cargo test` suite on every platform.

use crate::backend::WindowRect;

pub(crate) const EXACT_BOUNDS_TOLERANCE: i64 = 4;
#[cfg(any(windows, target_os = "macos", test))]
pub(crate) const CELL_STEP_TOLERANCE: u32 = 64;

/// Evaluate whether an observed outer window rect satisfies a Quake/maximize
/// placement request once the window has settled.
///
/// Immediate acceptance holds when all four coordinates match within ±4 px.
/// Otherwise, once the target application reports the same dimensions across
/// consecutive polls (`settled == true`), accept constrained dimensions caused
/// by terminal character-cell increments (up to 64 px smaller) or application
/// minimum sizes (`WM_GETMINMAXINFO` / `PMinSize` / macOS menu bar & min size)
/// provided the window sits in/near the requested region.
#[cfg(any(windows, target_os = "macos", test))]
pub(crate) fn bounds_acceptable(
    actual: WindowRect,
    expected: WindowRect,
    settled: bool,
    work_area: Option<WindowRect>,
) -> bool {
    let close = |a: i64, b: i64| (a - b).abs() <= EXACT_BOUNDS_TOLERANCE;
    if close(i64::from(actual.x), i64::from(expected.x))
        && close(i64::from(actual.y), i64::from(expected.y))
        && close(i64::from(actual.width), i64::from(expected.width))
        && close(i64::from(actual.height), i64::from(expected.height))
    {
        return true;
    }
    if !settled || actual.width == 0 || actual.height == 0 {
        return false;
    }

    // Width/height may be slightly smaller due to terminal cell increments or
    // larger due to an application's minimum window size (clamped to display).
    let max_width = work_area
        .map(|area| area.width.max(expected.width))
        .unwrap_or(expected.width)
        .saturating_add(CELL_STEP_TOLERANCE);
    let max_height = work_area
        .map(|area| area.height.max(expected.height))
        .unwrap_or(expected.height)
        .saturating_add(CELL_STEP_TOLERANCE);
    let width_ok = expected.width.saturating_sub(actual.width) <= CELL_STEP_TOLERANCE
        && actual.width <= max_width;
    let height_ok = expected.height.saturating_sub(actual.height) <= CELL_STEP_TOLERANCE
        && actual.height <= max_height;
    if !(width_ok && height_ok) {
        return false;
    }

    // Position may shift slightly when a window manager clamps a minimum-sized
    // window to stay on-screen, or pushes it below a menu bar.
    let dx = (i64::from(actual.x) - i64::from(expected.x)).abs();
    let dy = (i64::from(actual.y) - i64::from(expected.y)).abs();
    let max_dx = i64::from(actual.width.saturating_sub(expected.width))
        .max(i64::from(CELL_STEP_TOLERANCE))
        + EXACT_BOUNDS_TOLERANCE;
    let max_dy = i64::from(actual.height.saturating_sub(expected.height))
        .max(i64::from(CELL_STEP_TOLERANCE))
        + EXACT_BOUNDS_TOLERANCE;
    dx <= max_dx && dy <= max_dy
}

/// Evaluate X11 outer bounds against `expected`, honoring both ICCCM
/// `PResizeInc` (`width_step`, `height_step`) and `PMinSize` (`min_width`,
/// `min_height`, including frame extents).
#[cfg(any(target_os = "linux", test))]
pub(crate) fn x11_bounds_fit(
    actual: WindowRect,
    expected: WindowRect,
    width_step: u32,
    height_step: u32,
    min_outer_width: u32,
    min_outer_height: u32,
) -> bool {
    let target_width = expected.width.max(min_outer_width);
    let target_height = expected.height.max(min_outer_height);
    let fits_axis = |actual: u32, target: u32, step: u32| {
        actual <= target.saturating_add(4) && target.saturating_sub(actual) <= step
    };
    if !fits_axis(actual.width, target_width, width_step)
        || !fits_axis(actual.height, target_height, height_step)
    {
        return false;
    }
    let extra_x = i64::from(target_width.saturating_sub(expected.width)) + EXACT_BOUNDS_TOLERANCE;
    let extra_y = i64::from(target_height.saturating_sub(expected.height)) + EXACT_BOUNDS_TOLERANCE;
    (i64::from(actual.x) - i64::from(expected.x)).abs() <= extra_x
        && (i64::from(actual.y) - i64::from(expected.y)).abs() <= extra_y
}

/// Intersect an XRandR monitor rectangle with an optional EWMH `_NET_WORKAREA`
/// rectangle. If `_NET_WORKAREA` is absent or an inner-edge strut causes an
/// empty intersection on this monitor, fall back to the monitor's own bounds.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn intersect_monitor_work_area(
    monitor: WindowRect,
    work_area: Option<WindowRect>,
) -> WindowRect {
    let Some(work) = work_area else {
        return monitor;
    };
    let left = i64::from(monitor.x).max(i64::from(work.x));
    let top = i64::from(monitor.y).max(i64::from(work.y));
    let right = (i64::from(monitor.x) + i64::from(monitor.width))
        .min(i64::from(work.x) + i64::from(work.width));
    let bottom = (i64::from(monitor.y) + i64::from(monitor.height))
        .min(i64::from(work.y) + i64::from(work.height));
    if right <= left || bottom <= top {
        return monitor;
    }
    WindowRect {
        x: left as i32,
        y: top as i32,
        width: (right - left) as u32,
        height: (bottom - top) as u32,
    }
}

/// Strip Linux's `" (deleted)"` suffix from `/proc/<pid>/exe` readlink targets
/// when a binary has been upgraded on disk while still running.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn normalize_proc_exe(path: &str) -> &str {
    path.strip_suffix(" (deleted)").unwrap_or(path)
}

/// Extract the executable filename from a Win32 or NT device image path
/// (`\Device\HarddiskVolume3\Windows\System32\Taskmgr.exe`).
#[cfg(any(windows, test))]
pub(crate) fn windows_image_basename(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn apply_macos_visible_insets(
    display: WindowRect,
    menu_bars: &[WindowRect],
    docks: &[WindowRect],
) -> WindowRect {
    let disp_l = i64::from(display.x);
    let disp_t = i64::from(display.y);
    let disp_w = i64::from(display.width);
    let disp_h = i64::from(display.height);
    let disp_r = disp_l + disp_w;
    let disp_b = disp_t + disp_h;
    let mut left = disp_l;
    let mut top = disp_t;
    let mut right = disp_r;
    let mut bottom = disp_b;

    let overlaps_display = |rect: WindowRect| -> bool {
        let rl = i64::from(rect.x);
        let rt = i64::from(rect.y);
        let rr = rl + i64::from(rect.width);
        let rb = rt + i64::from(rect.height);
        rr > disp_l && rl < disp_r && rb > disp_t && rt < disp_b
    };

    // Trim top menu bar windows (typically 22–44 pt high, spanning display width).
    for &bar in menu_bars {
        if !overlaps_display(bar) || bar.height == 0 || bar.height > 80 {
            continue;
        }
        let bar_top = i64::from(bar.y);
        let bar_bottom = bar_top + i64::from(bar.height);
        let bar_left = i64::from(bar.x).max(left);
        let bar_right = (i64::from(bar.x) + i64::from(bar.width)).min(right);
        let covers_width = (bar_right - bar_left) * 2 >= disp_w;
        if covers_width && (bar_top - disp_t).abs() <= 4 && bar_bottom < bottom {
            top = top.max(bar_bottom);
        }
    }

    // Trim visible Dock anchored to bottom, left, or right edge of this display.
    // Ignore auto-hidden Docks parked outside the display or oversized overlays.
    for &dock in docks {
        if !overlaps_display(dock) || dock.width == 0 || dock.height == 0 {
            continue;
        }
        let dl = i64::from(dock.x);
        let dt = i64::from(dock.y);
        let dr = dl + i64::from(dock.width);
        let db = dt + i64::from(dock.height);
        let dw = i64::from(dock.width);
        let dh = i64::from(dock.height);

        if dh < disp_h / 2 && (db - disp_b).abs() <= 8 && dt > top {
            bottom = bottom.min(dt);
        } else if dw < disp_w / 2 && (dl - disp_l).abs() <= 8 && dr < right {
            left = left.max(dr);
        } else if dw < disp_w / 2 && (dr - disp_r).abs() <= 8 && dl > left {
            right = right.min(dl);
        }
    }

    if right <= left || bottom <= top {
        return display;
    }
    WindowRect {
        x: left as i32,
        y: top as i32,
        width: (right - left) as u32,
        height: (bottom - top) as u32,
    }
}

/// Classification of macOS Accessibility (`AXError`) status codes.
#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AxStatus {
    Ok,
    Empty,
    Transient,
    PermissionDenied,
    Fatal,
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn classify_ax_status(status: i32, optional: bool) -> AxStatus {
    const AX_FAILURE: i32 = -25200;
    const AX_INVALID_UI_ELEMENT: i32 = -25202;
    const AX_CANNOT_COMPLETE: i32 = -25204;
    const AX_UNSUPPORTED: i32 = -25205;
    const AX_NOT_IMPLEMENTED: i32 = -25208;
    const AX_API_DISABLED: i32 = -25211;
    const AX_NO_VALUE: i32 = -25212;

    match status {
        0 => AxStatus::Ok,
        AX_NO_VALUE => AxStatus::Empty,
        AX_UNSUPPORTED if optional => AxStatus::Empty,
        AX_CANNOT_COMPLETE
        | AX_NOT_IMPLEMENTED
        | AX_INVALID_UI_ELEMENT
        | AX_FAILURE
        | AX_UNSUPPORTED => AxStatus::Transient,
        AX_API_DISABLED => AxStatus::PermissionDenied,
        _ => AxStatus::Fatal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounds_acceptable_handles_exact_cell_snapping_and_min_size() {
        let area = WindowRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1040,
        };
        let expected = WindowRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 520,
        };
        // Exact within 4px passes immediately without waiting for settlement.
        assert!(bounds_acceptable(
            WindowRect {
                height: 517,
                ..expected
            },
            expected,
            false,
            Some(area),
        ));
        // Terminal cell snap (20px smaller) waits for settlement, then passes.
        let snapped = WindowRect {
            height: 500,
            ..expected
        };
        assert!(!bounds_acceptable(snapped, expected, false, Some(area)));
        assert!(bounds_acceptable(snapped, expected, true, Some(area)));

        // Minimum window width (500px > requested 200px) with right-edge shift passes when settled.
        let narrow = WindowRect {
            x: 1720,
            y: 0,
            width: 200,
            height: 520,
        };
        let clamped = WindowRect {
            x: 1420,
            y: 0,
            width: 500,
            height: 520,
        };
        assert!(bounds_acceptable(clamped, narrow, true, Some(area)));

        // Completely wrong monitor / unmoved window is rejected even when settled.
        let wrong_monitor = WindowRect {
            x: -1600,
            y: 0,
            width: 800,
            height: 520,
        };
        assert!(!bounds_acceptable(
            wrong_monitor,
            expected,
            true,
            Some(area)
        ));
    }

    #[test]
    fn x11_bounds_fit_respects_min_size_and_cell_increments() {
        let expected = WindowRect {
            x: 1620,
            y: 0,
            width: 300,
            height: 500,
        };
        // Clamped to 500px min width and shifted left by 200px by WM.
        let actual = WindowRect {
            x: 1420,
            y: 0,
            width: 500,
            height: 484,
        };
        assert!(x11_bounds_fit(actual, expected, 16, 20, 500, 200));
        assert!(!x11_bounds_fit(actual, expected, 16, 20, 0, 0));
    }

    #[test]
    fn monitor_work_area_intersection_falls_back_on_missing_or_disjoint_ewmh_workarea() {
        let right_monitor = WindowRect {
            x: 1920,
            y: 0,
            width: 1920,
            height: 1080,
        };
        // No _NET_WORKAREA (e.g. tiling WM) -> monitor bounds.
        assert_eq!(
            intersect_monitor_work_area(right_monitor, None),
            right_monitor
        );
        // Inner-edge panel shrank _NET_WORKAREA to left monitor only -> fallback to right_monitor.
        let left_only = WindowRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1040,
        };
        assert_eq!(
            intersect_monitor_work_area(right_monitor, Some(left_only)),
            right_monitor
        );
        // Normal spanning _NET_WORKAREA trims taskbar height on the right monitor.
        let spanning = WindowRect {
            x: 0,
            y: 32,
            width: 3840,
            height: 1008,
        };
        assert_eq!(
            intersect_monitor_work_area(right_monitor, Some(spanning)),
            WindowRect {
                x: 1920,
                y: 32,
                width: 1920,
                height: 1008,
            }
        );
    }

    #[test]
    fn proc_exe_and_windows_nt_path_normalization_work() {
        assert_eq!(
            normalize_proc_exe("/usr/bin/wezterm-gui (deleted)"),
            "/usr/bin/wezterm-gui"
        );
        assert_eq!(normalize_proc_exe("/usr/bin/code"), "/usr/bin/code");
        assert_eq!(
            windows_image_basename(r"\Device\HarddiskVolume3\Windows\System32\Taskmgr.exe"),
            "Taskmgr.exe"
        );
    }

    #[test]
    fn ax_error_classification_separates_transient_from_permission_denied() {
        assert_eq!(classify_ax_status(0, false), AxStatus::Ok);
        assert_eq!(classify_ax_status(-25212, false), AxStatus::Empty);
        assert_eq!(classify_ax_status(-25205, true), AxStatus::Empty);
        assert_eq!(classify_ax_status(-25204, false), AxStatus::Transient);
        assert_eq!(classify_ax_status(-25208, true), AxStatus::Transient);
        assert_eq!(
            classify_ax_status(-25211, false),
            AxStatus::PermissionDenied
        );
    }

    #[test]
    fn macos_visible_insets_trim_menu_bar_and_dock_per_display() {
        let primary = WindowRect {
            x: 0,
            y: 0,
            width: 1728,
            height: 1117,
        };
        let secondary = WindowRect {
            x: 1728,
            y: 0,
            width: 1920,
            height: 1080,
        };
        // Notched MacBook menu bar (38pt) + secondary menu bar (25pt).
        let bars = [
            WindowRect {
                x: 0,
                y: 0,
                width: 1728,
                height: 38,
            },
            WindowRect {
                x: 1728,
                y: 0,
                width: 1920,
                height: 25,
            },
        ];
        // Bottom Dock (72pt) on primary display only.
        let bottom_dock = [WindowRect {
            x: 200,
            y: 1045,
            width: 1328,
            height: 72,
        }];
        assert_eq!(
            apply_macos_visible_insets(primary, &bars, &bottom_dock),
            WindowRect {
                x: 0,
                y: 38,
                width: 1728,
                height: 1007,
            }
        );
        assert_eq!(
            apply_macos_visible_insets(secondary, &bars, &bottom_dock),
            WindowRect {
                x: 1728,
                y: 25,
                width: 1920,
                height: 1055,
            }
        );
        // Left Dock (64pt) trims left edge.
        let left_dock = [WindowRect {
            x: 0,
            y: 120,
            width: 64,
            height: 800,
        }];
        assert_eq!(
            apply_macos_visible_insets(primary, &bars, &left_dock),
            WindowRect {
                x: 64,
                y: 38,
                width: 1664,
                height: 1079,
            }
        );
        // Right Dock (60pt) trims right edge.
        let right_dock = [WindowRect {
            x: 1668,
            y: 120,
            width: 60,
            height: 800,
        }];
        assert_eq!(
            apply_macos_visible_insets(primary, &bars, &right_dock),
            WindowRect {
                x: 0,
                y: 38,
                width: 1668,
                height: 1079,
            }
        );
        // Off-screen auto-hidden Dock leaves full area below menu bar.
        let hidden_dock = [WindowRect {
            x: 200,
            y: 1117,
            width: 1328,
            height: 72,
        }];
        assert_eq!(
            apply_macos_visible_insets(primary, &bars, &hidden_dock),
            WindowRect {
                x: 0,
                y: 38,
                width: 1728,
                height: 1079,
            }
        );
    }
}
