//! Lease-based shortcut recording coordinated with the resident host.
#[cfg(target_os = "linux")]
use crate::launcher::x11_window_has_focus;
use crate::{Controller, model::recorded_shortcut, with_controller, worker::Work};
use slint::{ComponentHandle, Timer, TimerMode, winit_030::WinitWindowAccessor};
use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use toolbox_core::{HotkeySpec, Platform, Response, ShortcutCaptureAction};
use toolbox_i18n::messages;

#[derive(Clone, Copy)]
pub(crate) struct ShortcutSession {
    pub token: u64,
    pub target: i32,
    pub active: bool,
    pub pending: bool,
    pub requested_at: Instant,
    pub deadline: Instant,
}

// Stay below the host's three-second lease, including one watchdog interval.
pub(crate) const SHORTCUT_CAPTURE_TIMEOUT: Duration = Duration::from_secs(2);

fn next_shortcut_token() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    // A process-unique starting point keeps a delayed response from an old UI
    // from cancelling a recorder created after a UI restart.
    let seed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as u64
        ^ u64::from(std::process::id());
    let _ = NEXT.compare_exchange(0, seed.max(1), Ordering::Relaxed, Ordering::Relaxed);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl Controller {
    pub(crate) fn start_shortcut_capture(&self, target: i32) {
        self.end_shortcut_capture();
        let ui = self.ui();
        if !(target == 1 && ui.get_editing() && ui.get_page() == 1
            || target == 2 && ui.get_page() == 2
            || target == 3 && (ui.get_page() == 2 || ui.get_page() == 6)
            || target == 4 && (ui.get_page() == 2 || ui.get_page() == 7)
            || target == 5 && (ui.get_page() == 2 || ui.get_page() == 8)
            || target == 6 && (ui.get_page() == 2 || ui.get_page() == 9)
            || crate::devtools::devtools_tool_target_index(target).is_some() && ui.get_page() == 9)
            || !ui.get_loaded()
            || ui.get_saving()
            || ui.get_dialog_busy()
            || ui.get_confirm_visible()
            || ui.get_import_visible()
        {
            return;
        }
        let token = next_shortcut_token();
        let requested_at = Instant::now();
        self.state.borrow_mut().shortcut_capture = Some(ShortcutSession {
            token,
            target,
            active: false,
            pending: true,
            requested_at,
            deadline: requested_at + SHORTCUT_CAPTURE_TIMEOUT,
        });
        ui.invoke_focus_shortcut_recorder();
        ui.set_shortcut_pending(target);
        self.idle_timer.stop();
        // Begin can block in IPC too, so supervise it before its acknowledgement.
        self.shortcut_timer
            .start(TimerMode::Repeated, Duration::from_millis(300), || {
                with_controller(Controller::poll_shortcut_capture)
            });
        self.send(Work::ShortcutCapture {
            token,
            action: ShortcutCaptureAction::Begin,
        });
    }

    pub(crate) fn end_shortcut_capture(&self) {
        self.shortcut_timer.stop();
        let session = self.state.borrow_mut().shortcut_capture.take();
        let ui = self.ui();
        ui.set_shortcut_pending(0);
        ui.set_shortcut_recording(0);
        if let Some(session) = session {
            self.state.borrow_mut().shortcut_ending = Some(session.token);
            self.send(Work::ShortcutCapture {
                token: session.token,
                action: ShortcutCaptureAction::End,
            });
        }
    }

    pub(crate) fn poll_shortcut_capture(&self) {
        self.poll_shortcut_capture_at(Instant::now());
    }

    pub(crate) fn poll_shortcut_capture_at(&self, now: Instant) {
        let Some(session) = self.valid_shortcut_capture(now) else {
            return;
        };
        // A pending IPC request never postpones the last confirmed deadline.
        if !session.active || session.pending {
            return;
        }
        let token = {
            let mut state = self.state.borrow_mut();
            let Some(session) = state.shortcut_capture.as_mut() else {
                return;
            };
            session.pending = true;
            session.requested_at = now;
            session.token
        };
        self.send(Work::ShortcutCapture {
            token,
            action: ShortcutCaptureAction::Poll,
        });
    }

    pub(crate) fn receive_shortcut_capture(
        &self,
        token: u64,
        action: ShortcutCaptureAction,
        response: Result<Response, String>,
    ) {
        self.receive_shortcut_capture_at(token, action, response, Instant::now());
    }

    pub(crate) fn receive_shortcut_capture_at(
        &self,
        token: u64,
        action: ShortcutCaptureAction,
        response: Result<Response, String>,
        now: Instant,
    ) {
        if action == ShortcutCaptureAction::End {
            let finished = self.state.borrow().shortcut_ending == Some(token);
            if finished {
                self.state.borrow_mut().shortcut_ending = None;
                self.schedule_unload();
            }
            return;
        }
        let session = self.state.borrow().shortcut_capture;
        let Some(session) = session.filter(|session| session.token == token) else {
            // An End was already queued on cancellation. A late Begin or Poll
            // reply must never recreate the local session or move focus.
            return;
        };
        if now >= session.deadline {
            self.shortcut_capture_failed(session.target, None);
            return;
        }
        let result = match response {
            Ok(response) if response.ok => response.shortcut_capture,
            Ok(response) => {
                self.shortcut_capture_failed(session.target, Some(response.message));
                return;
            }
            Err(error) => {
                self.shortcut_capture_failed(session.target, Some(error));
                return;
            }
        };
        let Some(capture) = result.filter(|capture| capture.active) else {
            self.shortcut_capture_failed(session.target, None);
            return;
        };
        if let Some(current) = self.state.borrow_mut().shortcut_capture.as_mut() {
            current.pending = false;
            current.active = true;
            // Queue/IPC latency must consume the lease, never extend it.
            current.deadline = session.requested_at + SHORTCUT_CAPTURE_TIMEOUT;
        }
        let ui = self.ui();
        ui.set_shortcut_pending(0);
        ui.set_shortcut_recording(session.target);
        if let Some(shortcut) = capture.shortcut {
            self.finish_shortcut_capture(shortcut);
        }
    }

    fn valid_shortcut_capture(&self, now: Instant) -> Option<ShortcutSession> {
        let session = self.state.borrow().shortcut_capture?;
        if now >= session.deadline {
            self.shortcut_capture_failed(session.target, None);
            None
        } else {
            Some(session)
        }
    }

    fn shortcut_capture_failed(&self, target: i32, reason: Option<String>) {
        self.end_shortcut_capture();
        let message = match reason.filter(|reason| !reason.is_empty()) {
            Some(reason) => messages::shortcut_capture_failed(reason),
            None => messages::shortcut_capture_unavailable(),
        };
        let error = message.render(self.locale()).into();
        if target == 1 {
            self.ui().set_form_hotkey_error(error);
        } else if target == 3 {
            self.ui().set_setting_screenshot_hotkey_error(error);
        } else if target == 4 {
            self.ui().set_setting_emoji_hotkey_error(error);
        } else if target == 5 {
            self.ui().set_setting_memos_hotkey_error(error);
        } else if target == 6 {
            self.ui().set_setting_devtools_hotkey_error(error);
        } else if let Some(idx) = crate::devtools::devtools_tool_target_index(target) {
            self.set_devtools_tool_hotkey_error(idx, error);
        } else {
            self.ui().set_setting_hotkey_error(error);
        }
        self.error(message);
    }

    fn finish_shortcut_capture(&self, shortcut: String) {
        let session = self.valid_shortcut_capture(Instant::now());
        let Some(session) = session.filter(|session| session.active) else {
            return;
        };
        let shortcut = if shortcut.is_empty() {
            shortcut
        } else if let Ok(shortcut) = HotkeySpec::parse(&shortcut) {
            shortcut.canonical()
        } else {
            self.shortcut_capture_failed(session.target, None);
            return;
        };
        self.end_shortcut_capture();
        let ui = self.ui();
        if session.target == 1 {
            ui.set_form_hotkey(shortcut.into());
            self.profile_changed();
            ui.invoke_focus_profile_problem(2);
        } else if session.target == 3 {
            ui.set_setting_screenshot_hotkey(shortcut.into());
            self.settings_changed();
            ui.invoke_focus_settings_problem(6);
        } else if session.target == 4 {
            ui.set_setting_emoji_hotkey(shortcut.into());
            self.settings_changed();
            ui.invoke_focus_settings_problem(8);
        } else if session.target == 5 {
            ui.set_setting_memos_hotkey(shortcut.into());
            self.settings_changed();
            ui.invoke_focus_settings_problem(11);
        } else if session.target == 6 {
            ui.set_setting_devtools_hotkey(shortcut.into());
            self.settings_changed();
            ui.invoke_focus_settings_problem(12);
        } else if let Some(idx) = crate::devtools::devtools_tool_target_index(session.target) {
            self.set_devtools_tool_hotkey_from_recorder(idx, shortcut);
        } else {
            ui.set_setting_hotkey(shortcut.into());
            self.settings_changed();
            ui.invoke_focus_settings_problem(0);
        }
    }

    pub(crate) fn queue_manager_focus_loss(&self) {
        let Some(session) = self.state.borrow().shortcut_capture else {
            return;
        };
        // A registered shortcut can briefly grab the keyboard on X11 without
        // changing the foreground window. Resolve that after the native event.
        Timer::single_shot(Duration::from_millis(60), move || {
            with_controller(|controller| {
                if controller
                    .state
                    .borrow()
                    .shortcut_capture
                    .is_none_or(|current| current.token != session.token)
                {
                    return;
                }
                let focused = controller
                    .ui()
                    .window()
                    .with_winit_window(|window| {
                        #[cfg(target_os = "linux")]
                        if let Some(focused) = x11_window_has_focus(window) {
                            return focused;
                        }
                        window.has_focus()
                    })
                    .unwrap_or(false);
                if !focused {
                    controller.end_shortcut_capture();
                }
            });
        });
    }

    pub(crate) fn queue_shortcut_focus_loss(&self) {
        let Some(session) = self.state.borrow().shortcut_capture else {
            return;
        };
        // Finish the pointer action first so the recorder's Cancel button
        // cannot lose focus, clear state, then accidentally start a new lease.
        Timer::single_shot(Duration::ZERO, move || {
            with_controller(|controller| {
                if controller
                    .state
                    .borrow()
                    .shortcut_capture
                    .is_some_and(|current| current.token == session.token)
                    && !controller.ui().get_shortcut_has_focus()
                {
                    controller.end_shortcut_capture();
                }
            });
        });
    }

    pub(crate) fn record_shortcut(
        &self,
        text: &str,
        control: bool,
        alt: bool,
        shift: bool,
        meta: bool,
    ) {
        let ui = self.ui();
        let session = self.valid_shortcut_capture(Instant::now());
        let Some(session) = session.filter(|session| session.active) else {
            return;
        };
        if ui.get_saving() || ui.get_dialog_busy() {
            self.end_shortcut_capture();
            return;
        }
        if !control && !alt && !shift && !meta {
            if text == char::from(slint::platform::Key::Escape).to_string() {
                self.end_shortcut_capture();
                return;
            }
            if [
                slint::platform::Key::Backspace,
                slint::platform::Key::Delete,
            ]
            .into_iter()
            .any(|key| text == char::from(key).to_string())
            {
                self.finish_shortcut_capture(String::new());
                return;
            }
        }
        match recorded_shortcut(text, control, alt, shift, meta, Platform::current()) {
            Ok(Some(key)) => self.finish_shortcut_capture(key),
            Ok(None) => {}
            Err(error) => {
                let error = error.render(self.locale()).into();
                if session.target == 1 {
                    ui.set_form_hotkey_error(error);
                } else if session.target == 3 {
                    ui.set_setting_screenshot_hotkey_error(error);
                } else if session.target == 4 {
                    ui.set_setting_emoji_hotkey_error(error);
                } else if session.target == 5 {
                    ui.set_setting_memos_hotkey_error(error);
                } else if session.target == 6 {
                    ui.set_setting_devtools_hotkey_error(error);
                } else if let Some(idx) =
                    crate::devtools::devtools_tool_target_index(session.target)
                {
                    self.set_devtools_tool_hotkey_error(idx, error);
                } else {
                    ui.set_setting_hotkey_error(error);
                }
            }
        }
    }
}
