//! Recent-projects launcher window placement, native focus tracking, and project search/open.
use crate::{Controller, ProjectOpenTarget, with_controller, worker::Work};
use slint::{
    ComponentHandle, Model, ModelRc, Timer,
    winit_030::{WinitWindowAccessor, winit},
};
use std::{sync::atomic::Ordering, time::Duration};
use toolbox_core::UiPage;
use toolbox_i18n::messages;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DisplayArea {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub monitor_origin: (i32, i32),
}

pub(crate) fn centered_position(area: DisplayArea, width: u32, height: u32) -> (i32, i32) {
    (
        area.x + (area.width.saturating_sub(width) / 2) as i32,
        area.y + (area.height.saturating_sub(height) / 2) as i32,
    )
}

#[cfg(windows)]
pub(crate) fn active_display_area() -> Option<DisplayArea> {
    use windows_sys::Win32::{
        Graphics::Gdi::{
            GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
        },
        UI::WindowsAndMessaging::GetForegroundWindow,
    };
    // Capture the user's foreground display before showing/focusing our popup.
    let monitor = unsafe { MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if monitor.is_null() || unsafe { GetMonitorInfoW(monitor, &mut info) } == 0 {
        return None;
    }
    Some(DisplayArea {
        x: info.rcWork.left,
        y: info.rcWork.top,
        width: (info.rcWork.right - info.rcWork.left).max(0) as u32,
        height: (info.rcWork.bottom - info.rcWork.top).max(0) as u32,
        monitor_origin: (info.rcMonitor.left, info.rcMonitor.top),
    })
}

#[cfg(not(windows))]
pub(crate) fn active_display_area() -> Option<DisplayArea> {
    None
}

#[cfg(target_os = "linux")]
mod x11_focus {
    use slint::winit_030::winit;
    use std::cell::RefCell;
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt};
    use x11rb::rust_connection::RustConnection;

    struct CachedX11 {
        connection: RustConnection,
        net_active_window: u32,
    }

    impl CachedX11 {
        fn connect() -> Option<Self> {
            let (connection, _) = x11rb::connect(None).ok()?;
            let net_active_window = connection
                .intern_atom(true, b"_NET_ACTIVE_WINDOW")
                .ok()?
                .reply()
                .ok()?
                .atom;
            Some(Self {
                connection,
                net_active_window,
            })
        }

        fn window_has_focus(&self, id: u32) -> Result<Option<bool>, ()> {
            // Keyboard grabs synthesize FocusOut without moving the actual input
            // focus. Query the server first: the WM's _NET_ACTIVE_WINDOW can still
            // name us after a real FocusOut, with no later event to correct that read.
            let mut focus = self
                .connection
                .get_input_focus()
                .map_err(|_| ())?
                .reply()
                .map_err(|_| ())?
                .focus;
            if focus == id {
                return Ok(Some(true));
            }
            if focus == x11rb::NONE {
                return Ok(Some(false));
            }
            let root = self
                .connection
                .query_tree(id)
                .map_err(|_| ())?
                .reply()
                .map_err(|_| ())?
                .root;
            // PointerRoot (1) has no concrete focus window; only this case needs the
            // WM's active-window hint. Otherwise include native child windows in the
            // same focus family, with a bounded walk for malformed window trees.
            if focus != 1 {
                for _ in 0..32 {
                    if focus == id {
                        return Ok(Some(true));
                    }
                    if focus == root || focus == x11rb::NONE {
                        return Ok(Some(false));
                    }
                    focus = self
                        .connection
                        .query_tree(focus)
                        .map_err(|_| ())?
                        .reply()
                        .map_err(|_| ())?
                        .parent;
                }
                return Ok(None);
            }
            if self.net_active_window != 0 {
                let property = self
                    .connection
                    .get_property(false, root, self.net_active_window, AtomEnum::WINDOW, 0, 1)
                    .map_err(|_| ())?
                    .reply()
                    .map_err(|_| ())?;
                if let Some(active) = property.value32().and_then(|mut values| values.next()) {
                    return Ok(Some(active == id));
                }
            }
            Ok(None)
        }
    }

    thread_local! {
        static X11_CONNECTION: RefCell<Option<CachedX11>> = const { RefCell::new(None) };
    }

    /// Reuse a cached X11 connection and `_NET_ACTIVE_WINDOW` atom on the UI
    /// thread instead of opening a fresh socket on every focus transition.
    pub(crate) fn window_has_focus(window: &winit::window::Window) -> Option<bool> {
        let id = match window.window_handle().ok()?.as_raw() {
            RawWindowHandle::Xlib(handle) => u32::try_from(handle.window).ok()?,
            RawWindowHandle::Xcb(handle) => handle.window.get(),
            _ => return None,
        };
        X11_CONNECTION.with(|slot| {
            let mut guard = slot.borrow_mut();
            if guard.is_none() {
                *guard = CachedX11::connect();
            }
            if let Some(cached) = guard.as_ref()
                && let Ok(result) = cached.window_has_focus(id)
            {
                return result;
            }
            // Reconnect once if the cached X11 connection was reset.
            *guard = CachedX11::connect();
            guard
                .as_ref()
                .and_then(|cached| cached.window_has_focus(id).ok().flatten())
        })
    }
}

#[cfg(target_os = "linux")]
pub(crate) use x11_focus::window_has_focus as x11_window_has_focus;

impl Controller {
    pub(crate) fn sync_launcher(&self) {
        let ui = self.ui();
        let launcher = self.launcher();
        let locale = self.locale();
        let (
            launcher_visible,
            launcher_query,
            launcher_status_error,
            launcher_status_message,
            rendered_generation,
            last_revealed,
        ) = {
            let state = self.state.borrow();
            (
                state.launcher_visible,
                state.launcher_query.clone(),
                state.launcher_status_error,
                state.launcher_status_message.clone(),
                state.rendered_generation,
                state.launcher_revealed,
            )
        };
        launcher.set_loaded(ui.get_loaded());
        launcher.set_projects_enabled(ui.get_projects_enabled());
        launcher.set_projects(ui.get_projects());
        launcher.set_query(launcher_query);
        let selected = ui.get_selected_project();
        launcher.set_selected_project(selected);
        launcher.set_project_message(ui.get_project_message());
        launcher.set_project_loading(ui.get_project_loading());
        launcher.set_project_opening(ui.get_project_opening());
        launcher.set_project_error(ui.get_project_error());
        launcher.set_project_total(ui.get_project_total());
        if launcher_status_error {
            launcher.set_status_error(true);
            if let Some(message) = launcher_status_message {
                launcher.set_status_message(message.render(locale).into());
            } else {
                launcher.set_status_message("".into());
            }
        } else {
            launcher.set_status_error(false);
            // Never leak an unrelated AppWindow error message into the launcher.
            if ui.get_status_error() {
                launcher.set_status_message("".into());
            } else {
                launcher.set_status_message(ui.get_status_message());
            }
        }
        // Reveal selection only while the launcher is visible and the selected
        // row or result generation actually changed, so unrelated background
        // events do not snap a mouse-scrolled launcher list back to selection.
        let current_reveal = (selected, rendered_generation);
        if launcher_visible && current_reveal != last_revealed {
            self.state.borrow_mut().launcher_revealed = current_reveal;
            launcher.invoke_reveal_selection();
        }
    }

    pub(crate) fn show_launcher(&self, refresh: bool) -> Result<(), String> {
        self.idle_timer.stop();
        let ui = self.ui();
        {
            let mut state = self.state.borrow_mut();
            state.launcher_had_focus &= state.launcher_visible;
            state.launcher_visible = true;
            state.release_requested = false;
            state.launcher_session = state.launcher_session.wrapping_add(1);
            state.launcher_placement_pending = true;
            state.launcher_placement_attempts = 0;
            state.launcher_display = active_display_area();
            state.launcher_query = "".into();
            state.launcher_status_error = false;
            state.launcher_status_message = None;
            state.launcher_revealed = (-1, 0);
        }
        ui.set_selected_project(-1);
        self.query_generation.fetch_add(1, Ordering::Relaxed);
        self.sync_launcher();
        let launcher = self.launcher();
        launcher.window().set_minimized(false);
        if let Err(error) = launcher.show() {
            self.state.borrow_mut().launcher_visible = false;
            self.schedule_unload();
            return Err(error.to_string());
        }
        self.activate_launcher();
        // The native window may not exist until the first event-loop turn.
        // A stale scheduled activation must never resurrect a dismissed popup.
        let session = self.state.borrow().launcher_session;
        Timer::single_shot(Duration::ZERO, move || {
            with_controller(|controller| {
                if controller.state.borrow().launcher_session == session {
                    controller.activate_launcher();
                }
            });
        });
        if refresh {
            self.send(Work::Load { force: false });
        } else if ui.get_loaded() {
            self.refresh_projects();
        }
        self.sync_launcher();
        launcher.invoke_focus_search();
        Ok(())
    }

    fn activate_launcher(&self) {
        if !self.state.borrow().launcher_visible {
            return;
        }
        self.place_launcher();
        self.apply_native_theme();
        let launcher = self.launcher();
        // Wayland cannot map a window created hidden at startup until it
        // presents a frame; request a redraw whenever the launcher activates.
        launcher.window().request_redraw();
        let focused = launcher
            .window()
            .with_winit_window(|window| {
                #[cfg(windows)]
                {
                    use winit::platform::windows::WindowExtWindows;
                    window.set_skip_taskbar(true);
                }
                window.focus_window();
                window.has_focus()
            })
            .unwrap_or(false);
        if focused {
            self.state.borrow_mut().launcher_had_focus = true;
        }
        launcher.invoke_focus_search();
    }

    pub(crate) fn place_launcher(&self) {
        let (visible, pending, requested_area, attempts) = {
            let state = self.state.borrow();
            (
                state.launcher_visible,
                state.launcher_placement_pending,
                state.launcher_display,
                state.launcher_placement_attempts,
            )
        };
        if !visible || !pending {
            return;
        }
        let launcher = self.launcher();
        let mut resize_request = None;
        let mut deferred_for_scale = false;
        let scale_overridden = std::env::var_os("SLINT_SCALE_FACTOR").is_some()
            || std::env::var_os("WINIT_X11_SCALE_FACTOR").is_some();
        let placed = launcher.window().with_winit_window(|window| {
            let monitor = requested_area
                .and_then(|area| {
                    window.available_monitors().find(|monitor| {
                        let position = monitor.position();
                        (position.x, position.y) == area.monitor_origin
                    })
                })
                .or_else(|| window.current_monitor())
                .or_else(|| window.primary_monitor());
            let Some(monitor) = monitor else {
                return false;
            };
            let position = monitor.position();
            let size = monitor.size();
            let area = requested_area.unwrap_or(DisplayArea {
                x: position.x,
                y: position.y,
                width: size.width,
                height: size.height,
                monitor_origin: (position.x, position.y),
            });
            let scale = if scale_overridden {
                f64::from(launcher.window().scale_factor())
            } else {
                monitor.scale_factor()
            };
            let width =
                ((f64::from(launcher.get_panel_width()) * scale).round() as u32).min(area.width);
            let height =
                ((f64::from(launcher.get_panel_height()) * scale).round() as u32).min(area.height);
            let size = winit::dpi::PhysicalSize::new(width, height);
            if window.inner_size() != size {
                // X11 locks a non-resizable window to its current physical
                // size. Release that constraint before requesting a new size.
                window.set_resizable(true);
            }
            let (x, y) = centered_position(area, width, height);
            window.set_outer_position(winit::dpi::PhysicalPosition::new(x, y));
            // Move before resizing: Windows rescales the old physical size in
            // WM_DPICHANGED. Resizing on the old display would apply DPI twice.
            // Skip this wait when an explicit scale override is active or after
            // bounded attempts so fractional/X11 scale mismatches never loop.
            if !scale_overridden && attempts < 4 && (window.scale_factor() - scale).abs() > 1e-3 {
                deferred_for_scale = true;
                return false;
            }
            if window.inner_size() != size {
                if attempts < 4 {
                    // Keep placement pending until Resized confirms the size;
                    // locking here would freeze the old minimum on X11.
                    resize_request = Some(slint::PhysicalSize::new(width, height));
                    return false;
                }
                // A small display or the window manager may enforce a larger
                // minimum. Center the actual window without a resize loop.
                let actual = window.inner_size();
                let (x, y) = centered_position(area, actual.width, actual.height);
                window.set_outer_position(winit::dpi::PhysicalPosition::new(x, y));
            }
            window.set_resizable(false);
            true
        });
        if resize_request.is_some() || deferred_for_scale {
            self.state.borrow_mut().launcher_placement_attempts += 1;
        }
        if let Some(size) = resize_request {
            // Slint records an explicit, in-flight size request, preventing a
            // later property update from restoring obsolete logical dimensions.
            launcher.window().set_size(size);
        }
        if placed == Some(true) {
            self.state.borrow_mut().launcher_placement_pending = false;
        }
    }

    pub(crate) fn queue_launcher_placement(&self) {
        let session = {
            let mut state = self.state.borrow_mut();
            if !state.launcher_visible {
                return;
            }
            if !state.launcher_placement_pending {
                state.launcher_placement_attempts = 0;
            }
            state.launcher_placement_pending = true;
            state.launcher_session
        };
        // Winit filters run before Slint processes DPI/size events. Apply the
        // final logical size and centering after both backends finish the event.
        Timer::single_shot(Duration::ZERO, move || {
            with_controller(|controller| {
                if controller.state.borrow().launcher_session == session {
                    controller.place_launcher();
                }
            });
        });
    }

    pub(crate) fn launcher_focus_changed(&self, focused: bool) {
        self.launcher_focus_changed_inner(focused, true);
    }

    fn launcher_focus_changed_inner(&self, focused: bool, verify_native: bool) {
        let dismiss = {
            let mut state = self.state.borrow_mut();
            if !state.launcher_visible {
                return;
            }
            if focused {
                state.launcher_had_focus = true;
                false
            } else {
                state.launcher_had_focus
            }
        };
        if dismiss {
            #[cfg(target_os = "linux")]
            if verify_native
                && self
                    .launcher()
                    .window()
                    .with_winit_window(x11_window_has_focus)
                    .flatten()
                    == Some(true)
            {
                return;
            }
            let _ = verify_native;
            self.hide_launcher();
        }
    }

    pub(crate) fn queue_launcher_focus_loss(&self) {
        let session = self.state.borrow().launcher_session;
        Timer::single_shot(Duration::ZERO, move || {
            with_controller(|controller| {
                if controller.state.borrow().launcher_session != session {
                    return;
                }
                let focused = controller
                    .launcher()
                    .window()
                    .with_winit_window(|window| {
                        #[cfg(target_os = "linux")]
                        if let Some(focused) = x11_window_has_focus(window) {
                            return focused;
                        }
                        window.has_focus()
                    })
                    .unwrap_or(false);
                // Native focus was just verified above; avoid a redundant second
                // X11 round-trip inside launcher_focus_changed_inner.
                controller.launcher_focus_changed_inner(focused, false);
            });
        });
    }

    pub(crate) fn hide_launcher(&self) {
        self.hide_launcher_inner(false);
    }

    fn hide_launcher_inner(&self, explicit_close_of_last: bool) {
        {
            let mut state = self.state.borrow_mut();
            state.launcher_visible = false;
            state.launcher_had_focus = false;
            state.launcher_placement_pending = false;
            if explicit_close_of_last {
                state.release_requested = true;
            } else if !state.visible {
                state.release_requested = false;
            }
        }
        if let Err(error) = self.launcher().hide() {
            self.error(error.to_string());
        }
        self.schedule_unload();
    }

    pub(crate) fn open_launcher_settings(&self) {
        if let Err(error) = self.show(UiPage::Settings, false) {
            self.error(error);
        }
    }

    pub(crate) fn close_launcher(&self) {
        // Explicit dismissal skips the warm cache only when closing the last
        // visible surface; otherwise a later auto-hide of the manager honors
        // `idle_seconds`.
        let last_surface = !self.state.borrow().visible;
        self.hide_launcher_inner(last_surface);
    }

    pub(crate) fn refresh_projects(&self) {
        let ui = self.ui();
        if !ui.get_loaded() {
            return;
        }
        let state = self.state.borrow();
        let generation = self.query_generation.fetch_add(1, Ordering::Relaxed) + 1;
        ui.set_project_error(false);
        if !state.config.projects.enabled {
            ui.set_projects(ModelRc::default());
            ui.set_selected_project(-1);
            ui.set_project_loading(false);
            ui.set_project_total(0);
            drop(state);
            self.sync_project_message();
            if self.state.borrow().launcher_visible {
                self.sync_launcher();
            }
            return;
        }
        ui.set_project_loading(true);
        ui.set_selected_project(-1);
        let launcher_visible = state.launcher_visible;
        let query = if launcher_visible {
            state.launcher_query.to_string()
        } else {
            ui.get_query().into()
        };
        let code_path = state.config.projects.vscode_path.clone();
        drop(state);
        self.sync_project_message();
        if launcher_visible {
            self.sync_launcher();
        }
        self.send(Work::Discover {
            generation,
            query,
            code_path,
        });
    }

    pub(crate) fn sync_project_message(&self) {
        let ui = self.ui();
        // Keep an external diagnostic verbatim; a locale preview must not hide it.
        if ui.get_project_error() {
            return;
        }
        let message = if !ui.get_projects_enabled() {
            messages::projects_disabled()
        } else if ui.get_project_loading() {
            messages::common_reading_recent_projects()
        } else if ui.get_projects().row_count() == 0 {
            if ui.get_project_total() == 0 {
                messages::projects_empty()
            } else {
                messages::projects_no_matches()
            }
        } else {
            messages::projects_count(
                ui.get_project_total().max(0) as usize,
                ui.get_projects().row_count(),
            )
        };
        ui.set_project_message(message.render(self.locale()).into());
    }

    pub(crate) fn query_changed(&self, query: String) {
        let ui = self.ui();
        let launcher_visible = self.state.borrow().launcher_visible;
        // A cold launcher accepts typing while its saved configuration loads.
        // Discovery will consume this exact query once the worker is ready.
        if launcher_visible {
            self.state.borrow_mut().launcher_query = query.clone().into();
            self.launcher().set_query(query.clone().into());
        } else {
            ui.set_query(query.clone().into());
        }
        if !ui.get_loaded() || !self.state.borrow().config.projects.enabled {
            return;
        }
        let generation = self.query_generation.fetch_add(1, Ordering::Relaxed) + 1;
        ui.set_selected_project(-1);
        ui.set_project_loading(true);
        ui.set_project_error(false);
        self.sync_project_message();
        if launcher_visible {
            self.sync_launcher();
        }
        self.send(Work::Search { generation, query });
    }

    pub(crate) fn move_project(&self, delta: i32) {
        let ui = self.ui();
        let count = ui.get_projects().row_count() as i32;
        if count == 0 || ui.get_project_loading() {
            return;
        }
        ui.set_selected_project((ui.get_selected_project() + delta).clamp(0, count - 1));
        ui.invoke_reveal_selection();
        if self.state.borrow().launcher_visible {
            self.sync_launcher();
        }
    }

    pub(crate) fn open_project(&self, index: i32) {
        self.request_project_open(index, ProjectOpenTarget::Manager);
    }

    pub(crate) fn select_launcher_project(&self, index: i32) {
        let ui = self.ui();
        if !ui.get_project_loading()
            && index >= 0
            && (index as usize) < ui.get_projects().row_count()
        {
            ui.set_selected_project(index);
            self.sync_launcher();
        }
    }

    pub(crate) fn open_launcher_project(&self, index: i32) {
        let state = self.state.borrow();
        if !state.launcher_visible {
            return;
        }
        let session = state.launcher_session;
        drop(state);
        self.request_project_open(index, ProjectOpenTarget::Launcher(session));
    }

    fn request_project_open(&self, index: i32, target: ProjectOpenTarget) {
        let ui = self.ui();
        if ui.get_project_opening()
            || ui.get_project_loading()
            || !ui.get_loaded()
            || ui.get_saving()
            || ui.get_confirm_visible()
            || ui.get_import_visible()
            || ui.get_dialog_busy()
            || index < 0
            || !self.state.borrow().config.projects.enabled
            || self.state.borrow().rendered_generation
                != self.query_generation.load(Ordering::Relaxed)
        {
            return;
        }
        let Some(item) = ui.get_projects().row_data(index as usize) else {
            return;
        };
        ui.set_selected_project(index);
        ui.set_project_opening(true);
        self.state.borrow_mut().project_open_target = Some(target);
        if self.state.borrow().launcher_visible {
            self.sync_launcher();
        }
        let code_path = self.state.borrow().config.projects.vscode_path.clone();
        self.send(Work::Open {
            id: item.id.into(),
            code_path,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn showing_launcher_preserves_manager_query_and_error_banner_state() {
        crate::tests::with_test_ui(|ui, controller, _| {
            ui.set_page(0);
            ui.set_query("manager-search".into());
            controller.error("save failed in manager");
            assert!(ui.get_status_error());

            controller.show(UiPage::Projects, false).unwrap();
            assert_eq!(controller.launcher().get_query(), "");
            assert!(!controller.launcher().get_status_error());
            assert_eq!(
                controller.launcher().get_status_message(),
                "",
                "unrelated manager error text must not leak into the launcher"
            );
            // Manager's own query and error flag must remain intact.
            assert_eq!(ui.get_query(), "manager-search");
            assert!(ui.get_status_error());
            assert_eq!(ui.get_status_message(), "save failed in manager");
        });
    }
}
