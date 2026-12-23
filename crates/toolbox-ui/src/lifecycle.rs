//! Window visibility, page navigation, dismissal, and idle-release eligibility.
use crate::{
    ConfirmAction, Controller, model::page_from_index, model::page_index, with_controller,
    worker::Work,
};
use slint::{ComponentHandle, Timer, TimerMode, winit_030::WinitWindowAccessor};
use std::{sync::atomic::Ordering, time::Duration};
use toolbox_core::UiPage;
use toolbox_i18n::messages;

/// Mirrors `min-width` / `min-height` in `ui/main.slint`. Displays below this
/// supported layout minimum would clip the manager, so the window is never
/// resized below these values.
const MIN_WINDOW_WIDTH: f32 = 800.0;
const MIN_WINDOW_HEIGHT: f32 = 580.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct UnloadGuard {
    pub exit_requested: bool,
    pub visible: bool,
    pub launcher_visible: bool,
    pub emoji_visible: bool,
    pub emoji_emitting: bool,
    pub emoji_semantic_downloading: bool,
    pub emoji_semantic_loaded: bool,
    pub memo_panel_visible: bool,
    pub memo_editing: bool,
    pub devtools_visible: bool,
    pub screenshot_active: bool,
    pub has_pins: bool,
    pub ocr_downloading: bool,
    pub toggling: bool,
    pub dialog_open: bool,
    pub skills_submitting: bool,
    pub shortcut_capture_active: bool,
    pub shortcut_ending: bool,
    pub project_opening: bool,
    pub saving: bool,
    pub dirty: bool,
    pub import_visible: bool,
    pub confirm_visible: bool,
    pub pending_skill_import: bool,
    pub release_requested: bool,
    pub idle_seconds: u64,
}

/// Pure idle-release calculation: any visible surface, draft, open modal or
/// in-flight operation defers exit; explicit dismissal of the last surface
/// skips the configured warm-cache delay.
pub(crate) fn compute_unload_delay(guard: UnloadGuard) -> Option<Duration> {
    if guard.exit_requested
        || guard.visible
        || guard.launcher_visible
        || guard.emoji_visible
        || guard.emoji_emitting
        || guard.emoji_semantic_downloading
        || guard.emoji_semantic_loaded
        || guard.memo_panel_visible
        || guard.memo_editing
        || guard.devtools_visible
        || guard.screenshot_active
        || guard.has_pins
        || guard.ocr_downloading
        || guard.toggling
        || guard.dialog_open
        || guard.skills_submitting
        || guard.shortcut_capture_active
        || guard.shortcut_ending
        || guard.project_opening
        || guard.saving
        || guard.dirty
        || guard.import_visible
        || guard.confirm_visible
        || guard.pending_skill_import
    {
        return None;
    }
    Some(Duration::from_secs(if guard.release_requested {
        0
    } else {
        guard.idle_seconds
    }))
}

impl Controller {
    pub(crate) fn dirty(&self) -> bool {
        let ui = self.ui();
        ui.get_settings_dirty()
            || ui.get_profile_dirty()
            || self.state.borrow().skills.has_pending_import()
    }

    pub(crate) fn show(&self, page: UiPage, refresh: bool) -> Result<(), String> {
        self.show_request(page, None, false, refresh)
    }

    pub(crate) fn show_request(
        &self,
        page: UiPage,
        devtools_tool: Option<&str>,
        paste_clipboard: bool,
        refresh: bool,
    ) -> Result<(), String> {
        if self.state.borrow().exit_requested {
            // quit_event_loop queues a terminal event; showing a window cannot
            // retract it. Let the supervisor replace us after confirmed exit.
            return Err("UI is closing".into());
        }
        let ui = self.ui();
        self.end_shortcut_capture();
        // Activation must not move the page underneath an open modal dialog.
        let modal = ui.get_confirm_visible() || ui.get_import_visible() || ui.get_dialog_busy();
        if page == UiPage::Screenshot && !modal {
            return self.start_screenshot(false);
        }
        if page == UiPage::Emoji && !modal {
            return self.show_emoji();
        }
        if page == UiPage::Projects && !modal {
            return self.show_launcher(refresh);
        }
        if page == UiPage::Memos && !modal {
            return self.show_memo_panel();
        }
        if page == UiPage::DevTools && !modal {
            if let Some(tool_id) = devtools_tool {
                if let Some(tool) = toolbox_devtools::ToolId::parse(tool_id) {
                    return self.show_devtools_tool(tool, paste_clipboard);
                }
                return Err(format!("Unknown DevTools tool: {tool_id}"));
            }
            return self.show_devtools();
        }
        self.show_manager_page_inner(page, refresh, modal)
    }

    /// Show the main management window directly on `page` without redirecting to
    /// its standalone floating/tool surface (used by Settings buttons inside
    /// `DevToolsWindow` and `EmojiWindow`).
    pub(crate) fn show_manager_page(&self, page: UiPage, refresh: bool) -> Result<(), String> {
        if self.state.borrow().exit_requested {
            return Err("UI is closing".into());
        }
        let ui = self.ui();
        self.end_shortcut_capture();
        let modal = ui.get_confirm_visible() || ui.get_import_visible() || ui.get_dialog_busy();
        self.show_manager_page_inner(page, refresh, modal)
    }

    fn show_manager_page_inner(
        &self,
        page: UiPage,
        refresh: bool,
        modal: bool,
    ) -> Result<(), String> {
        let ui = self.ui();
        self.idle_timer.stop();
        let was_visible = {
            let mut state = self.state.borrow_mut();
            let previous = state.visible;
            state.visible = true;
            state.release_requested = false;
            previous
        };
        self.hide_launcher();
        self.hide_emoji();
        self.hide_memo_panel();
        if !modal {
            ui.set_page(page_index(page));
        }
        if ui
            .window()
            .with_winit_window(|window| window.is_minimized().unwrap_or(false))
            .unwrap_or(false)
        {
            ui.window().set_minimized(false);
        }
        if let Err(error) = ui.show() {
            self.state.borrow_mut().visible = was_visible;
            self.schedule_unload();
            return Err(error.to_string());
        }
        // Wayland cannot map a window that was created while hidden: winit's
        // set_visible is a no-op there, so the window only appears once it
        // presents a frame. A window first shown after startup gets no initial
        // RedrawRequested, so request one (and retry focus) after the event loop
        // had a chance to create the native window.
        Timer::single_shot(Duration::ZERO, move || {
            with_controller(|controller| {
                if !controller.state.borrow().visible {
                    return;
                }
                let ui = controller.ui();
                ui.window().request_redraw();
                ui.window()
                    .with_winit_window(|window| window.focus_window());
            });
        });
        // A window that was never shown has no native size yet. Checking before
        // `show` would replace Slint's preferred size with the minimum on every
        // first display; only correct a real, already-observed size below it.
        let scale = ui.window().scale_factor();
        let size = ui.window().size().to_logical(scale);
        if size.width > 0.0
            && size.height > 0.0
            && (size.width < MIN_WINDOW_WIDTH || size.height < MIN_WINDOW_HEIGHT)
        {
            ui.window()
                .set_size(slint::LogicalSize::new(MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT));
        }
        self.apply_native_theme();
        ui.window()
            .with_winit_window(|window| window.focus_window());
        ui.invoke_focus_page();
        if modal {
            return Ok(());
        }
        if ui.get_page() == page_index(UiPage::Projects) {
            ui.set_query("".into());
            ui.set_selected_project(-1);
            self.query_generation.fetch_add(1, Ordering::Relaxed);
            if ui.get_loaded() && !refresh {
                self.refresh_projects();
            }
        }
        if refresh {
            self.send(Work::Load { force: false });
        }
        if page == UiPage::Overview {
            self.refresh_status();
            self.render_skills();
            if ui.get_loaded() && !refresh {
                self.refresh_projects();
            }
        } else if page == UiPage::Diagnostics || page == UiPage::Link {
            self.refresh_status();
        } else if page == UiPage::Skills {
            self.render_skills();
            self.refresh_skills();
        } else if page == UiPage::MemosManager {
            self.refresh_memos();
        }
        self.schedule_skills_poll();
        self.schedule_link_poll();
        Ok(())
    }

    pub(crate) fn navigate(&self, page: i32) {
        let ui = self.ui();
        if ui.get_confirm_visible() || ui.get_import_visible() || ui.get_dialog_busy() {
            return;
        }
        let target = page_index(page_from_index(page));
        let changed = target != ui.get_page();
        self.end_shortcut_capture();
        ui.set_page(target);
        ui.invoke_focus_page();
        if changed && target == page_index(UiPage::Overview) {
            self.refresh_status();
            self.render_skills();
            if ui.get_loaded() {
                self.refresh_projects();
            }
        } else if changed && target == 0 && ui.get_loaded() {
            self.refresh_projects();
        } else if changed && (target == 3 || target == page_index(UiPage::Link)) {
            self.refresh_status();
        } else if changed && target == page_index(UiPage::Skills) {
            self.render_skills();
            self.refresh_skills();
        } else if changed && target == page_index(UiPage::Emoji) {
            self.sync_emoji_settings_extras();
        } else if changed && target == page_index(UiPage::MemosManager) {
            self.refresh_memos();
        }
        self.schedule_skills_poll();
        self.schedule_link_poll();
    }

    pub(crate) fn dismiss(&self) {
        self.end_shortcut_capture();
        let ui = self.ui();
        if ui.get_palette_visible() {
            self.close_command_palette();
            return;
        }
        if ui.get_saving()
            || ui.get_project_opening()
            || self.state.borrow().dialog_open
            || self.state.borrow().skills.submitting
        {
            self.say(messages::status_wait_for_the_current_operation_to_finish());
        } else if ui.get_confirm_visible() {
            self.confirm(false);
        } else if ui.get_import_visible() {
            self.cancel_import();
        } else if self.dirty() {
            self.ask(
                ConfirmAction::Close,
                messages::confirm_discard_unsaved_changes(),
                messages::confirm_closing_releases_the_ui_from_memory_unsaved_changes_will(),
            );
        } else {
            self.close_manager();
        }
    }

    pub(crate) fn close_manager(&self) {
        // Explicit close skips the warm cache only when closing the last
        // visible surface; otherwise a later automatic hide of the other
        // window must still honor `idle_seconds`.
        let last_surface = {
            let state = self.state.borrow();
            !state.launcher_visible
                && !state.emoji.visible
                && !state.memos.panel_visible
                && !state.devtools.visible
        };
        self.hide_manager(last_surface);
    }

    pub(crate) fn hide(&self) {
        self.hide_manager(false);
    }

    fn hide_manager(&self, explicit_close_of_last: bool) {
        self.end_shortcut_capture();
        if let Err(error) = self.ui().hide() {
            self.error(error.to_string());
            return;
        }
        {
            let mut state = self.state.borrow_mut();
            state.visible = false;
            state.release_requested = explicit_close_of_last;
        }
        self.schedule_skills_poll();
        self.schedule_link_poll();
        self.schedule_unload();
    }

    pub(crate) fn unload_delay(&self) -> Option<Duration> {
        let ui = self.ui();
        let state = self.state.borrow();
        let guard = UnloadGuard {
            exit_requested: state.exit_requested,
            visible: state.visible,
            launcher_visible: state.launcher_visible,
            emoji_visible: state.emoji.visible,
            emoji_emitting: state.emoji.emitting,
            emoji_semantic_downloading: state.emoji.semantic_downloading,
            emoji_semantic_loaded: state.emoji.semantic_loaded,
            memo_panel_visible: state.memos.panel_visible,
            memo_editing: state.memos.editing,
            devtools_visible: state.devtools.visible,
            screenshot_active: state.screenshot.session.is_some()
                || state.screenshot.ocr_popup.is_some()
                || state.screenshot.capture_in_flight,
            has_pins: !state.pins.pins.is_empty(),
            ocr_downloading: state.screenshot.ocr_downloading,
            toggling: state.toggling,
            dialog_open: state.dialog_open,
            skills_submitting: state.skills.submitting,
            shortcut_capture_active: state.shortcut_capture.is_some(),
            shortcut_ending: state.shortcut_ending.is_some(),
            project_opening: ui.get_project_opening(),
            saving: ui.get_saving(),
            dirty: ui.get_settings_dirty() || ui.get_profile_dirty(),
            import_visible: ui.get_import_visible() || state.imported.is_some(),
            confirm_visible: ui.get_confirm_visible() || state.confirmation.is_some(),
            pending_skill_import: state.skills.has_pending_import(),
            release_requested: state.release_requested,
            idle_seconds: state.config.ui.idle_seconds,
        };
        compute_unload_delay(guard)
    }

    pub(crate) fn schedule_unload(&self) {
        self.idle_timer.stop();
        if let Some(delay) = self.unload_delay() {
            // Recheck at the event-loop boundary: a new summon or operation may
            // arrive after dismissal but before this timer is dispatched.
            self.idle_timer.start(TimerMode::SingleShot, delay, || {
                with_controller(|controller| {
                    if controller.unload_delay().is_some() {
                        controller.state.borrow_mut().exit_requested = true;
                        if slint::quit_event_loop().is_err() {
                            controller.state.borrow_mut().exit_requested = false;
                        }
                    }
                });
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unload_delay_blocks_on_modals_and_pending_skill_imports() {
        let base = UnloadGuard {
            idle_seconds: 60,
            ..UnloadGuard::default()
        };
        assert_eq!(compute_unload_delay(base), Some(Duration::from_secs(60)));
        assert_eq!(
            compute_unload_delay(UnloadGuard {
                release_requested: true,
                ..base
            }),
            Some(Duration::ZERO)
        );
        for blocked in [
            UnloadGuard {
                import_visible: true,
                ..base
            },
            UnloadGuard {
                confirm_visible: true,
                ..base
            },
            UnloadGuard {
                pending_skill_import: true,
                ..base
            },
            UnloadGuard {
                dirty: true,
                ..base
            },
            UnloadGuard {
                dialog_open: true,
                ..base
            },
            UnloadGuard {
                skills_submitting: true,
                ..base
            },
            UnloadGuard {
                shortcut_capture_active: true,
                ..base
            },
            UnloadGuard {
                shortcut_ending: true,
                ..base
            },
            UnloadGuard {
                screenshot_active: true,
                ..base
            },
            UnloadGuard {
                has_pins: true,
                ..base
            },
            UnloadGuard {
                ocr_downloading: true,
                ..base
            },
            UnloadGuard {
                emoji_emitting: true,
                ..base
            },
        ] {
            assert_eq!(compute_unload_delay(blocked), None);
        }
    }

    #[test]
    fn closing_non_last_surface_does_not_bypass_idle_cache_on_later_auto_hide() {
        crate::tests::with_test_ui(|_ui, controller, _| {
            controller.state.borrow_mut().config.ui.idle_seconds = 60;
            controller.state.borrow_mut().visible = true;
            controller.state.borrow_mut().launcher_visible = true;

            // Explicitly closing the launcher while the manager stays open must
            // NOT poison release_requested for a later automatic manager hide.
            controller.close_launcher();
            assert!(!controller.state.borrow().release_requested);
            assert_eq!(controller.unload_delay(), None);

            controller.hide();
            assert_eq!(controller.unload_delay(), Some(Duration::from_secs(60)));

            // Symmetric case: explicitly closing manager while launcher is open,
            // then launcher auto-hides on focus loss.
            controller.state.borrow_mut().visible = true;
            controller.state.borrow_mut().launcher_visible = true;
            controller.close_manager();
            assert!(!controller.state.borrow().release_requested);
            controller.hide_launcher();
            assert_eq!(controller.unload_delay(), Some(Duration::from_secs(60)));

            // Explicitly closing the LAST visible surface still skips the cache.
            controller.state.borrow_mut().launcher_visible = true;
            controller.close_launcher();
            assert_eq!(controller.unload_delay(), Some(Duration::ZERO));
        });
    }

    #[test]
    fn pending_skill_import_is_protected_from_accidental_close_and_unload() {
        crate::tests::with_test_ui(|ui, controller, _| {
            controller.import_skill_folder(Ok(Some("/tmp/review-me".into())));
            assert!(controller.dirty());
            controller.dismiss();
            assert!(ui.get_confirm_visible());
            controller.confirm(false);
            assert!(controller.state.borrow().skills.has_pending_import());
            controller.hide();
            assert_eq!(controller.unload_delay(), None);
            controller.state.borrow_mut().visible = true;
            controller.dismiss();
            controller.confirm(true);
            assert!(!controller.state.borrow().skills.has_pending_import());
            assert_eq!(controller.unload_delay(), Some(Duration::ZERO));
        });
    }
}
