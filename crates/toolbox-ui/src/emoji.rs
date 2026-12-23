//! Floating Emoji smart search window, native color rasterization, two-tier lexical +
//! ONNX semantic RRF retrieval, personal state management, and Settings UI bindings.

use crate::{
    Controller, EmojiCategoryTab, EmojiCustomAliasRow, EmojiGridRow, EmojiSemanticModelRow,
    EmojiTile,
    launcher::{DisplayArea, active_display_area, centered_position},
    with_controller,
    worker::Work,
};
use slint::{
    ComponentHandle, Image, ModelRc, Rgba8Pixel, SharedPixelBuffer, Timer, TimerMode, VecModel,
    winit_030::{WinitWindowAccessor, winit},
};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use toolbox_core::{EmojiOutputMode, EmojiSemanticModel, UiPage};
use toolbox_emoji::{
    BrowseTab, Catalog, ColorEmojiRasterizer, EmojiCategory, EmojiState, MatchSource,
    OutputOutcome, SearchHit, SemanticModelInfo, SkinTone, all_model_statuses, browse,
    default_models_root, default_state_path, delete_model, lexical_search, now_epoch_secs,
    resolve_installed_model, rrf_fuse, should_run_semantic,
};
use toolbox_i18n::{Locale, messages};

const GRID_COLUMNS: usize = 9;
const MAX_VISIBLE_ITEMS: usize = 126;
const RASTER_PX: u32 = 48;
const SEMANTIC_DEBOUNCE_MS: u64 = 150;

pub(crate) struct EmojiUiState {
    pub visible: bool,
    pub emitting: bool,
    pub had_focus: bool,
    pub session: u64,
    pub placement_pending: bool,
    pub placement_attempts: u8,
    pub display: Option<DisplayArea>,
    pub query: String,
    pub active_tab: BrowseTab,
    pub selected_index: usize,
    pub continuous_mode: bool,
    pub lexical_hits: Vec<SearchHit>,
    pub displayed_hits: Vec<SearchHit>,
    pub search_generation: u64,
    pub state_path: PathBuf,
    pub personal_state: Option<EmojiState>,
    pub rasterizer: Option<ColorEmojiRasterizer>,
    pub semantic_installed: bool,
    pub semantic_active_model: Option<EmojiSemanticModel>,
    pub semantic_loaded: bool,
    pub semantic_downloading: bool,
    pub semantic_downloading_model: Option<EmojiSemanticModel>,
    pub semantic_download_percent: i32,
    pub semantic_download_file: String,
    pub semantic_busy: bool,
    pub semantic_cancel: Option<Arc<AtomicBool>>,
    pub last_status: Option<String>,
    pub last_status_error: bool,
}

impl Default for EmojiUiState {
    fn default() -> Self {
        Self {
            visible: false,
            emitting: false,
            had_focus: false,
            session: 0,
            placement_pending: false,
            placement_attempts: 0,
            display: None,
            query: String::new(),
            active_tab: BrowseTab::Recent,
            selected_index: 0,
            continuous_mode: false,
            lexical_hits: Vec::new(),
            displayed_hits: Vec::new(),
            search_generation: 0,
            state_path: default_state_path(),
            personal_state: None,
            rasterizer: None,
            semantic_installed: false,
            semantic_active_model: None,
            semantic_loaded: false,
            semantic_downloading: false,
            semantic_downloading_model: None,
            semantic_download_percent: 0,
            semantic_download_file: String::new(),
            semantic_busy: false,
            semantic_cancel: None,
            last_status: None,
            last_status_error: false,
        }
    }
}

impl EmojiUiState {
    pub fn ensure_loaded(&mut self) -> &mut EmojiState {
        if self.personal_state.is_none() {
            let loaded = EmojiState::load(&self.state_path).unwrap_or_default();
            self.personal_state = Some(loaded);
        }
        self.personal_state.as_mut().expect("personal state loaded")
    }

    pub fn ensure_rasterizer(&mut self) -> &mut ColorEmojiRasterizer {
        self.rasterizer
            .get_or_insert_with(ColorEmojiRasterizer::new)
    }

    pub fn save_state(&self) {
        if let Some(state) = &self.personal_state {
            let _ = state.save(&self.state_path);
        }
    }
}

fn rasterize_slint_image(rasterizer: &mut ColorEmojiRasterizer, glyph: &str) -> Option<Image> {
    let img = rasterizer.rasterize(glyph, RASTER_PX)?;
    let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(img.width, img.height);
    buf.make_mut_bytes().copy_from_slice(&img.rgba);
    Some(Image::from_rgba8(buf))
}

fn category_tabs(locale: Locale, rasterizer: &mut ColorEmojiRasterizer) -> Vec<EmojiCategoryTab> {
    let entries: [(BrowseTab, String, &str, bool); 11] = [
        (
            BrowseTab::Recent,
            messages::emoji_cat_recent().render(locale),
            "★",
            false,
        ),
        (
            BrowseTab::Category(EmojiCategory::Smileys),
            messages::emoji_cat_smileys().render(locale),
            "😀",
            true,
        ),
        (
            BrowseTab::Category(EmojiCategory::People),
            messages::emoji_cat_people().render(locale),
            "👋",
            true,
        ),
        (
            BrowseTab::Category(EmojiCategory::Animals),
            messages::emoji_cat_animals().render(locale),
            "🐱",
            true,
        ),
        (
            BrowseTab::Category(EmojiCategory::Food),
            messages::emoji_cat_food().render(locale),
            "☕",
            true,
        ),
        (
            BrowseTab::Category(EmojiCategory::Travel),
            messages::emoji_cat_travel().render(locale),
            "🚀",
            true,
        ),
        (
            BrowseTab::Category(EmojiCategory::Activities),
            messages::emoji_cat_activities().render(locale),
            "🎉",
            true,
        ),
        (
            BrowseTab::Category(EmojiCategory::Objects),
            messages::emoji_cat_objects().render(locale),
            "💻",
            true,
        ),
        (
            BrowseTab::Category(EmojiCategory::Symbols),
            messages::emoji_cat_symbols().render(locale),
            "✅",
            true,
        ),
        (
            BrowseTab::Category(EmojiCategory::Flags),
            messages::emoji_cat_flags().render(locale),
            "🏁",
            true,
        ),
        (
            BrowseTab::Category(EmojiCategory::Extras),
            messages::emoji_cat_extras().render(locale),
            "⌘",
            false,
        ),
    ];
    entries
        .into_iter()
        .map(|(tab, label, short, try_color)| {
            let icon_opt = if try_color {
                rasterize_slint_image(rasterizer, short)
            } else {
                None
            };
            let (has_image, icon) = match icon_opt {
                Some(img) => (true, img),
                None => (false, Image::default()),
            };
            EmojiCategoryTab {
                index: tab.index() as i32,
                label: label.into(),
                short_label: short.into(),
                has_image,
                icon,
            }
        })
        .collect()
}

fn format_mib(bytes: u64) -> String {
    let mib = bytes as f64 / (1024.0 * 1024.0);
    format!("{mib:.1} MB")
}

fn semantic_model_name(model: EmojiSemanticModel, locale: Locale) -> String {
    match model {
        EmojiSemanticModel::ArcticEmbedMV2 => {
            messages::emoji_semantic_model_name_arctic_v2().render(locale)
        }
        EmojiSemanticModel::BgeM3 => messages::emoji_semantic_model_name_bge_m3().render(locale),
        EmojiSemanticModel::MultilingualE5Small => {
            messages::emoji_semantic_model_name_e5_small().render(locale)
        }
    }
}

fn semantic_model_desc(model: EmojiSemanticModel, locale: Locale) -> String {
    match model {
        EmojiSemanticModel::ArcticEmbedMV2 => {
            messages::emoji_semantic_model_desc_arctic_v2().render(locale)
        }
        EmojiSemanticModel::BgeM3 => messages::emoji_semantic_model_desc_bge_m3().render(locale),
        EmojiSemanticModel::MultilingualE5Small => {
            messages::emoji_semantic_model_desc_e5_small().render(locale)
        }
    }
}

impl Controller {
    pub(crate) fn show_emoji(&self) -> Result<(), String> {
        self.idle_timer.stop();
        self.hide_launcher();
        let locale = self.locale();
        let configured_model = self.state.borrow().config.emoji.semantic_model;
        let active_model = resolve_installed_model(&default_models_root(), configured_model);
        {
            let mut state = self.state.borrow_mut();
            let emoji = &mut state.emoji;
            emoji.had_focus &= emoji.visible;
            emoji.visible = true;
            emoji.session = emoji.session.wrapping_add(1);
            emoji.placement_pending = true;
            emoji.placement_attempts = 0;
            emoji.display = active_display_area();
            emoji.query.clear();
            emoji.active_tab = BrowseTab::Recent;
            emoji.selected_index = 0;
            emoji.semantic_active_model = active_model;
            emoji.semantic_installed = active_model.is_some();
            emoji.semantic_busy = false;
            emoji.last_status = None;
            emoji.last_status_error = false;
            state.release_requested = false;
        }
        let win = self.emoji_window();
        win.set_query("".into());
        win.set_active_tab(0);
        win.set_context_open(false);
        win.set_grid_nav_active(false);
        win.set_status_message("".into());
        win.set_status_error(false);
        let tabs = {
            let mut state = self.state.borrow_mut();
            category_tabs(locale, state.emoji.ensure_rasterizer())
        };
        win.set_tabs(ModelRc::new(VecModel::from(tabs)));
        self.sync_emoji_semantic_pill();
        self.refresh_emoji_results(false);

        win.window().set_minimized(false);
        if let Err(error) = win.show() {
            self.state.borrow_mut().emoji.visible = false;
            self.schedule_unload();
            return Err(error.to_string());
        }
        self.activate_emoji();
        let session = self.state.borrow().emoji.session;
        Timer::single_shot(Duration::ZERO, move || {
            with_controller(|controller| {
                if controller.state.borrow().emoji.session == session {
                    controller.activate_emoji();
                }
            });
        });

        // Pre-warm the semantic engine in the background if installed so first natural-language
        // query finishes almost instantaneously.
        if let Some(model) = active_model {
            self.send(Work::WarmEmojiSemantic(model));
        }
        Ok(())
    }

    fn activate_emoji(&self) {
        if !self.state.borrow().emoji.visible {
            return;
        }
        self.place_emoji();
        self.apply_native_theme();
        let win = self.emoji_window();
        win.window().request_redraw();
        let focused = win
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
            self.state.borrow_mut().emoji.had_focus = true;
        }
        win.invoke_focus_search();
    }

    pub(crate) fn place_emoji(&self) {
        let (visible, pending, requested_area, attempts) = {
            let state = self.state.borrow();
            (
                state.emoji.visible,
                state.emoji.placement_pending,
                state.emoji.display,
                state.emoji.placement_attempts,
            )
        };
        if !visible || !pending {
            return;
        }
        let win = self.emoji_window();
        let mut resize_request = None;
        let mut deferred_for_scale = false;
        let scale_overridden = std::env::var_os("SLINT_SCALE_FACTOR").is_some()
            || std::env::var_os("WINIT_X11_SCALE_FACTOR").is_some();
        let placed = win.window().with_winit_window(|window| {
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
                f64::from(win.window().scale_factor())
            } else {
                monitor.scale_factor()
            };
            let width = ((f64::from(win.get_panel_width()) * scale).round() as u32).min(area.width);
            let height =
                ((f64::from(win.get_panel_height()) * scale).round() as u32).min(area.height);
            let target_size = winit::dpi::PhysicalSize::new(width, height);
            if window.inner_size() != target_size {
                window.set_resizable(true);
            }
            let (x, y) = centered_position(area, width, height);
            window.set_outer_position(winit::dpi::PhysicalPosition::new(x, y));
            if !scale_overridden && attempts < 4 && (window.scale_factor() - scale).abs() > 1e-3 {
                deferred_for_scale = true;
                return false;
            }
            if window.inner_size() != target_size {
                if attempts < 4 {
                    resize_request = Some(slint::PhysicalSize::new(width, height));
                    return false;
                }
                let actual = window.inner_size();
                let (x, y) = centered_position(area, actual.width, actual.height);
                window.set_outer_position(winit::dpi::PhysicalPosition::new(x, y));
            }
            window.set_resizable(false);
            true
        });
        if resize_request.is_some() || deferred_for_scale {
            self.state.borrow_mut().emoji.placement_attempts += 1;
        }
        if let Some(size) = resize_request {
            win.window().set_size(size);
        }
        if placed == Some(true) {
            self.state.borrow_mut().emoji.placement_pending = false;
        }
    }

    pub(crate) fn queue_emoji_placement(&self) {
        let session = {
            let mut state = self.state.borrow_mut();
            if !state.emoji.visible {
                return;
            }
            if !state.emoji.placement_pending {
                state.emoji.placement_attempts = 0;
            }
            state.emoji.placement_pending = true;
            state.emoji.session
        };
        Timer::single_shot(Duration::ZERO, move || {
            with_controller(|controller| {
                if controller.state.borrow().emoji.session == session {
                    controller.place_emoji();
                }
            });
        });
    }

    pub(crate) fn emoji_focus_changed(&self, focused: bool) {
        if focused {
            self.state.borrow_mut().emoji.had_focus = true;
            return;
        }
        let (visible, had_focus) = {
            let state = self.state.borrow();
            (state.emoji.visible, state.emoji.had_focus)
        };
        if visible && had_focus {
            self.hide_emoji();
        }
    }

    pub(crate) fn queue_emoji_focus_loss(&self) {
        let session = {
            let state = self.state.borrow();
            if !state.emoji.visible || !state.emoji.had_focus {
                return;
            }
            state.emoji.session
        };
        Timer::single_shot(Duration::from_millis(80), move || {
            with_controller(|controller| {
                let state = controller.state.borrow();
                if !state.emoji.visible || !state.emoji.had_focus || state.emoji.session != session
                {
                    return;
                }
                drop(state);
                let focused = controller
                    .emoji_window()
                    .window()
                    .with_winit_window(|window| {
                        #[cfg(target_os = "linux")]
                        if let Some(focused) = crate::launcher::x11_window_has_focus(window) {
                            return focused;
                        }
                        window.has_focus()
                    })
                    .unwrap_or(false);
                if !focused {
                    controller.hide_emoji();
                }
            });
        });
    }

    pub(crate) fn hide_emoji(&self) {
        self.emoji_debounce_timer.stop();
        let was_visible = {
            let mut state = self.state.borrow_mut();
            let prev = state.emoji.visible;
            state.emoji.visible = false;
            state.emoji.had_focus = false;
            state.emoji.placement_pending = false;
            state.emoji.semantic_busy = false;
            prev
        };
        if !was_visible {
            return;
        }
        let _ = self.emoji_window().hide();
        self.schedule_unload();
    }

    pub(crate) fn close_emoji(&self) {
        self.emoji_debounce_timer.stop();
        let last_surface = {
            let state = self.state.borrow();
            !state.visible && !state.launcher_visible
        };
        {
            let mut state = self.state.borrow_mut();
            state.emoji.visible = false;
            state.emoji.had_focus = false;
            state.emoji.placement_pending = false;
            state.emoji.semantic_busy = false;
            if last_surface && !state.emoji.semantic_loaded {
                state.release_requested = true;
            }
        }
        let _ = self.emoji_window().hide();
        self.schedule_unload();
    }

    pub(crate) fn open_emoji_settings(&self) {
        self.hide_emoji();
        if let Err(err) = self.show_manager_page(UiPage::Emoji, false) {
            self.error(err);
            return;
        }
        self.sync_emoji_settings_extras();
    }

    pub(crate) fn emoji_query_changed(&self, query: String) {
        self.emoji_debounce_timer.stop();
        let generation = {
            let mut state = self.state.borrow_mut();
            state.emoji.query = query.clone();
            state.emoji.selected_index = 0;
            state.emoji.search_generation = state.emoji.search_generation.wrapping_add(1);
            state.emoji.last_status = None;
            state.emoji.last_status_error = false;
            state.emoji.semantic_busy = false;
            state.emoji.search_generation
        };
        let win = self.emoji_window();
        win.set_status_message("".into());
        win.set_status_error(false);
        self.refresh_emoji_results(false);

        let semantic_model = {
            let mut state = self.state.borrow_mut();
            let model = state
                .emoji
                .semantic_active_model
                .filter(|_| should_run_semantic(&query, &state.emoji.lexical_hits));
            state.emoji.semantic_busy = model.is_some();
            model
        };
        self.sync_emoji_semantic_pill();

        if let Some(model) = semantic_model {
            self.emoji_debounce_timer.start(
                TimerMode::SingleShot,
                Duration::from_millis(SEMANTIC_DEBOUNCE_MS),
                move || {
                    with_controller(|controller| {
                        let state = controller.state.borrow();
                        if !state.emoji.visible || state.emoji.search_generation != generation {
                            return;
                        }
                        let q = state.emoji.query.clone();
                        drop(state);
                        if !q.trim().is_empty() {
                            controller.send(Work::EmojiSemanticSearch {
                                generation,
                                model,
                                query: q,
                            });
                        }
                    });
                },
            );
        }
    }

    pub(crate) fn emoji_select_tab(&self, tab_index: i32) {
        let tab = BrowseTab::from_index(tab_index.max(0) as usize);
        {
            let mut state = self.state.borrow_mut();
            state.emoji.active_tab = tab;
            state.emoji.selected_index = 0;
        }
        self.emoji_window().set_active_tab(tab.index() as i32);
        self.refresh_emoji_results(false);
    }

    pub(crate) fn emoji_select_index(&self, index: i32) {
        let count = self.state.borrow().emoji.displayed_hits.len();
        if count == 0 {
            return;
        }
        let idx = (index.max(0) as usize).min(count - 1);
        self.state.borrow_mut().emoji.selected_index = idx;
        self.emoji_window().set_selected_index(idx as i32);
        self.sync_emoji_preview();
    }

    pub(crate) fn emoji_move_selection(&self, dx: i32, dy: i32) {
        let (count, current) = {
            let state = self.state.borrow();
            (state.emoji.displayed_hits.len(), state.emoji.selected_index)
        };
        if count == 0 {
            return;
        }
        let delta = dx + dy * (GRID_COLUMNS as i32);
        let next = (current as i32 + delta).clamp(0, (count - 1) as i32) as usize;
        self.state.borrow_mut().emoji.selected_index = next;
        let win = self.emoji_window();
        win.set_selected_index(next as i32);
        self.sync_emoji_preview();
        win.invoke_reveal_selection();
    }

    pub(crate) fn emoji_toggle_continuous(&self) {
        let enabled = {
            let mut state = self.state.borrow_mut();
            state.emoji.continuous_mode = !state.emoji.continuous_mode;
            state.emoji.continuous_mode
        };
        self.emoji_window().set_continuous_mode(enabled);
    }

    pub(crate) fn emoji_open_context(&self, index: i32) {
        self.emoji_select_index(index);
        let win = self.emoji_window();
        win.set_context_index(self.state.borrow().emoji.selected_index as i32);
        win.set_context_open(true);
    }

    pub(crate) fn emoji_toggle_favorite(&self, index: i32) {
        let catalog = Catalog::global();
        let (entry_id, now_fav, glyph) = {
            let mut state = self.state.borrow_mut();
            let Some(hit) = state.emoji.displayed_hits.get(index.max(0) as usize) else {
                return;
            };
            let Some(entry) = catalog.get(hit.index) else {
                return;
            };
            let id = entry.id.clone();
            let glyph = entry.glyph.clone();
            let personal = state.emoji.ensure_loaded();
            let fav = personal.toggle_favorite(&id);
            state.emoji.save_state();
            (id, fav, glyph)
        };
        let _ = entry_id;
        let locale = self.locale();
        let msg = if now_fav {
            messages::emoji_favorited(glyph).render(locale)
        } else {
            messages::emoji_unfavorited(glyph).render(locale)
        };
        self.set_emoji_status(msg, false);
        self.refresh_emoji_results(true);
        self.sync_emoji_settings_extras();
    }

    pub(crate) fn emoji_copy_shortcode(&self, index: i32) {
        let catalog = Catalog::global();
        let text = {
            let state = self.state.borrow();
            let tone = SkinTone::from_config(state.config.emoji.skin_tone);
            let Some(hit) = state.emoji.displayed_hits.get(index.max(0) as usize) else {
                return;
            };
            let Some(entry) = catalog.get(hit.index) else {
                return;
            };
            entry
                .primary_shortcode()
                .unwrap_or_else(|| entry.codepoints_label(tone))
        };
        let locale = self.locale();
        match toolbox_emoji::copy_text(&text) {
            Ok(()) => {
                self.set_emoji_status(messages::emoji_copied_value(text).render(locale), false)
            }
            Err(err) => self.set_emoji_status(err, true),
        }
    }

    pub(crate) fn emoji_copy_codepoints(&self, index: i32) {
        let catalog = Catalog::global();
        let text = {
            let state = self.state.borrow();
            let tone = SkinTone::from_config(state.config.emoji.skin_tone);
            let Some(hit) = state.emoji.displayed_hits.get(index.max(0) as usize) else {
                return;
            };
            let Some(entry) = catalog.get(hit.index) else {
                return;
            };
            entry.codepoints_label(tone)
        };
        let locale = self.locale();
        match toolbox_emoji::copy_text(&text) {
            Ok(()) => {
                self.set_emoji_status(messages::emoji_copied_value(text).render(locale), false)
            }
            Err(err) => self.set_emoji_status(err, true),
        }
    }

    pub(crate) fn emoji_pick(
        &self,
        index: i32,
        force_copy_only: bool,
        keep_open: bool,
        tone_override: Option<SkinTone>,
    ) {
        let catalog = Catalog::global();
        let (glyph, auto_paste) = {
            let mut state = self.state.borrow_mut();
            let tone = tone_override
                .unwrap_or_else(|| SkinTone::from_config(state.config.emoji.skin_tone));
            let default_auto = matches!(state.config.emoji.output_mode, EmojiOutputMode::AutoPaste);
            let Some(hit) = state.emoji.displayed_hits.get(index.max(0) as usize) else {
                return;
            };
            let Some(entry) = catalog.get(hit.index) else {
                return;
            };
            let glyph = entry.glyph_with_tone(tone).to_owned();
            let id = entry.id.clone();
            let personal = state.emoji.ensure_loaded();
            personal.record_use(&id, now_epoch_secs());
            state.emoji.save_state();
            // Auto-paste only makes sense when dismissing the popup back to the previous app.
            let auto_paste = !force_copy_only && default_auto && !keep_open;
            (glyph, auto_paste)
        };

        self.sync_emoji_settings_extras();
        self.state.borrow_mut().emoji.emitting = true;
        if !keep_open {
            self.hide_emoji();
        }
        self.send(Work::EmitEmoji {
            text: glyph,
            auto_paste,
            keep_open,
        });
    }

    pub(crate) fn handle_emoji_emitted(
        &self,
        text: String,
        keep_open: bool,
        result: Result<OutputOutcome, String>,
    ) {
        self.state.borrow_mut().emoji.emitting = false;
        let locale = self.locale();
        match result {
            Ok(outcome) => {
                let msg = match outcome {
                    OutputOutcome::Pasted => messages::emoji_pasted_value(text),
                    OutputOutcome::Copied | OutputOutcome::CopiedFallback => {
                        messages::emoji_copied_value(text)
                    }
                };
                if keep_open && self.state.borrow().emoji.visible {
                    self.set_emoji_status(msg.render(locale), false);
                } else {
                    self.say(msg);
                }
            }
            Err(err) => {
                if self.state.borrow().emoji.visible {
                    self.set_emoji_status(err, true);
                } else {
                    self.error(err);
                }
            }
        }
        self.schedule_unload();
    }

    pub(crate) fn handle_emoji_semantic_ready(&self, ready: bool) {
        {
            let mut state = self.state.borrow_mut();
            state.emoji.semantic_loaded = ready;
        }
        if ready {
            self.reset_emoji_semantic_idle_timer();
        }
        self.sync_emoji_semantic_pill();
    }

    pub(crate) fn handle_emoji_semantic_results(
        &self,
        generation: u64,
        result: Result<Vec<(usize, f32)>, String>,
    ) {
        let should_update = {
            let mut state = self.state.borrow_mut();
            state.emoji.semantic_busy = false;
            if let Ok(ref hits) = result {
                state.emoji.semantic_loaded = true;
                if state.emoji.search_generation == generation
                    && !state.emoji.query.trim().is_empty()
                {
                    let fused = rrf_fuse(&state.emoji.lexical_hits, hits, MAX_VISIBLE_ITEMS);
                    state.emoji.displayed_hits = fused;
                    state.emoji.selected_index = state
                        .emoji
                        .selected_index
                        .min(state.emoji.displayed_hits.len().saturating_sub(1));
                    true
                } else {
                    false
                }
            } else {
                false
            }
        };
        if result.is_ok() {
            self.reset_emoji_semantic_idle_timer();
        }
        self.emoji_window().set_semantic_busy(false);
        self.sync_emoji_semantic_pill();
        if should_update {
            self.render_emoji_grid();
            self.sync_emoji_preview();
        }
    }

    pub(crate) fn reset_emoji_semantic_idle_timer(&self) {
        self.emoji_semantic_idle_timer.stop();
        let minutes = self.state.borrow().config.emoji.semantic_idle_minutes;
        if minutes == 0 {
            self.unload_emoji_semantic();
            return;
        }
        self.emoji_semantic_idle_timer.start(
            TimerMode::SingleShot,
            Duration::from_secs(u64::from(minutes) * 60),
            || {
                with_controller(Controller::unload_emoji_semantic);
            },
        );
    }

    pub(crate) fn unload_emoji_semantic(&self) {
        self.emoji_semantic_idle_timer.stop();
        let was_loaded = {
            let mut state = self.state.borrow_mut();
            let prev = state.emoji.semantic_loaded;
            state.emoji.semantic_loaded = false;
            prev
        };
        if was_loaded {
            self.send(Work::UnloadEmojiSemantic);
            self.sync_emoji_semantic_pill();
            self.schedule_unload();
        }
    }

    fn set_emoji_status(&self, msg: String, error: bool) {
        {
            let mut state = self.state.borrow_mut();
            state.emoji.last_status = Some(msg.clone());
            state.emoji.last_status_error = error;
        }
        let win = self.emoji_window();
        win.set_status_message(msg.into());
        win.set_status_error(error);
    }

    pub(crate) fn refresh_emoji_results(&self, preserve_selection: bool) {
        let catalog = Catalog::global();
        let now = now_epoch_secs();
        {
            let mut state = self.state.borrow_mut();
            let query = state.emoji.query.clone();
            let tab = state.emoji.active_tab;
            let personal = state.emoji.ensure_loaded().clone();
            let hits = if query.trim().is_empty() {
                browse(catalog, &personal, tab, now)
                    .into_iter()
                    .take(MAX_VISIBLE_ITEMS)
                    .collect()
            } else {
                lexical_search(catalog, &personal, &query, now, MAX_VISIBLE_ITEMS)
            };
            state.emoji.lexical_hits = hits.clone();
            state.emoji.displayed_hits = hits;
            if preserve_selection {
                state.emoji.selected_index = state
                    .emoji
                    .selected_index
                    .min(state.emoji.displayed_hits.len().saturating_sub(1));
            } else {
                state.emoji.selected_index = 0;
            }
        }
        self.render_emoji_grid();
        self.sync_emoji_preview();
    }

    fn render_emoji_grid(&self) {
        let catalog = Catalog::global();
        let (rows, total, selected) = {
            let mut state = self.state.borrow_mut();
            let tone = SkinTone::from_config(state.config.emoji.skin_tone);
            let hits = state.emoji.displayed_hits.clone();
            let selected = state.emoji.selected_index;
            let favorites = state.emoji.ensure_loaded().favorites.clone();
            let rasterizer = state.emoji.ensure_rasterizer();

            let mut grid_rows: Vec<EmojiGridRow> = Vec::new();
            for (row_idx, chunk) in hits.chunks(GRID_COLUMNS).enumerate() {
                let mut cells = Vec::with_capacity(chunk.len());
                for (col_idx, hit) in chunk.iter().enumerate() {
                    let flat_idx = row_idx * GRID_COLUMNS + col_idx;
                    let Some(entry) = catalog.get(hit.index) else {
                        continue;
                    };
                    let glyph = entry.glyph_with_tone(tone);
                    let icon_opt = if entry.is_extra {
                        None
                    } else {
                        rasterize_slint_image(rasterizer, glyph)
                    };
                    let (has_image, icon) = match icon_opt {
                        Some(img) => (true, img),
                        None => (false, Image::default()),
                    };
                    cells.push(EmojiTile {
                        index: flat_idx as i32,
                        id: entry.id.clone().into(),
                        glyph: glyph.into(),
                        has_image,
                        icon,
                        is_favorite: favorites.iter().any(|f| f == &entry.id),
                        is_extra: entry.is_extra,
                    });
                }
                grid_rows.push(EmojiGridRow {
                    cells: ModelRc::new(VecModel::from(cells)),
                });
            }
            (grid_rows, hits.len(), selected)
        };
        let win = self.emoji_window();
        win.set_total_count(total as i32);
        win.set_selected_index(if total == 0 { -1 } else { selected as i32 });
        win.set_rows(ModelRc::new(VecModel::from(rows)));
    }

    fn sync_emoji_preview(&self) {
        let catalog = Catalog::global();
        let locale = self.locale();
        let win = self.emoji_window();

        let mut state = self.state.borrow_mut();
        let tone = SkinTone::from_config(state.config.emoji.skin_tone);
        let Some(hit) = state
            .emoji
            .displayed_hits
            .get(state.emoji.selected_index)
            .cloned()
        else {
            win.set_preview_glyph("".into());
            win.set_preview_has_image(false);
            win.set_preview_name("".into());
            win.set_preview_secondary("".into());
            win.set_preview_shortcode("".into());
            win.set_preview_codepoints("".into());
            win.set_preview_badge("".into());
            win.set_preview_is_favorite(false);
            win.set_preview_has_skins(false);
            return;
        };
        let Some(entry) = catalog.get(hit.index) else {
            return;
        };
        let glyph = entry.glyph_with_tone(tone).to_owned();
        let is_fav = state.emoji.ensure_loaded().is_favorite(&entry.id);
        let icon_opt = if entry.is_extra {
            None
        } else {
            rasterize_slint_image(state.emoji.ensure_rasterizer(), &glyph)
        };
        drop(state);

        let (primary, secondary) = match locale {
            Locale::ZhCn => (entry.zh_name.clone(), entry.en_name.clone()),
            Locale::En => (entry.en_name.clone(), entry.zh_name.clone()),
        };
        let badge = match hit.source {
            MatchSource::Semantic => messages::emoji_badge_semantic().render(locale),
            MatchSource::Hybrid => messages::emoji_badge_hybrid().render(locale),
            _ => String::new(),
        };

        win.set_preview_glyph(glyph.into());
        if let Some(img) = icon_opt {
            win.set_preview_has_image(true);
            win.set_preview_image(img);
        } else {
            win.set_preview_has_image(false);
            win.set_preview_image(Image::default());
        }
        win.set_preview_name(primary.into());
        win.set_preview_secondary(secondary.into());
        win.set_preview_shortcode(entry.primary_shortcode().unwrap_or_default().into());
        win.set_preview_codepoints(entry.codepoints_label(tone).into());
        win.set_preview_badge(badge.into());
        win.set_preview_is_favorite(is_fav);
        win.set_preview_has_skins(entry.supports_skin_tone());
        win.set_preview_skin_tone(tone.index() as i32);
    }

    pub(crate) fn sync_emoji_semantic_pill(&self) {
        let locale = self.locale();
        let (installed, busy) = {
            let state = self.state.borrow();
            (state.emoji.semantic_installed, state.emoji.semantic_busy)
        };
        let label = if busy {
            messages::emoji_pill_ranking().render(locale)
        } else if installed {
            messages::emoji_pill_ai_ready().render(locale)
        } else {
            messages::emoji_pill_lexical_only().render(locale)
        };
        let win = self.emoji_window();
        win.set_semantic_installed(installed);
        win.set_semantic_busy(busy);
        win.set_semantic_label(label.into());
    }

    pub(crate) fn sync_emoji_language(&self) {
        let locale = self.locale();
        let tabs = {
            let mut state = self.state.borrow_mut();
            category_tabs(locale, state.emoji.ensure_rasterizer())
        };
        self.emoji_window()
            .set_tabs(ModelRc::new(VecModel::from(tabs)));
        self.sync_emoji_semantic_pill();
        self.sync_emoji_preview();
        self.sync_emoji_settings_extras();
    }

    // ---- Settings -> Emoji helpers ----

    pub(crate) fn select_setting_emoji_semantic_model(&self, model_id: &str) {
        let Some(model) = EmojiSemanticModel::from_id(model_id) else {
            return;
        };
        let ui = self.ui();
        if ui.get_setting_emoji_semantic_model().as_str() == model.id() {
            return;
        }
        ui.set_setting_emoji_semantic_model(model.id().into());
        self.unload_emoji_semantic();
        self.instant_setting_changed();
        self.sync_emoji_settings_extras();
    }

    pub(crate) fn sync_emoji_settings_extras(&self) {
        let locale = self.locale();
        let ui = self.ui();
        let models_root = default_models_root();
        let statuses = all_model_statuses(&models_root);
        let selected_model = EmojiSemanticModel::from_id(&ui.get_setting_emoji_semantic_model())
            .unwrap_or_else(|| self.state.borrow().config.emoji.semantic_model);
        let active_model = resolve_installed_model(&models_root, selected_model);

        let (model_rows, any_downloading, custom_rows, history_count, fav_count) = {
            let mut state = self.state.borrow_mut();
            state.emoji.semantic_active_model = active_model;
            state.emoji.semantic_installed = active_model.is_some();
            let any_downloading = state.emoji.semantic_downloading;
            let downloading_model = state.emoji.semantic_downloading_model;
            let dl_percent = state.emoji.semantic_download_percent;
            let dl_file = state.emoji.semantic_download_file.clone();

            let model_rows: Vec<EmojiSemanticModelRow> = statuses
                .iter()
                .map(|info| {
                    let downloading = any_downloading && downloading_model == Some(info.model);
                    let percent = if downloading { dl_percent } else { 0 };
                    let status = if downloading {
                        if dl_file.starts_with("index") {
                            messages::emoji_semantic_indexing(percent.clamp(0, 100)).render(locale)
                        } else {
                            messages::emoji_semantic_downloading(percent.clamp(0, 100))
                                .render(locale)
                        }
                    } else if info.installed && info.indexed {
                        messages::emoji_semantic_ready(format_mib(info.disk_bytes)).render(locale)
                    } else if info.installed {
                        messages::emoji_semantic_installed_unindexed(format_mib(info.disk_bytes))
                            .render(locale)
                    } else {
                        messages::emoji_semantic_not_installed(format_mib(info.expected_bytes))
                            .render(locale)
                    };
                    let action_label =
                        messages::emoji_semantic_download_action(format_mib(info.expected_bytes))
                            .render(locale);
                    EmojiSemanticModelRow {
                        id: info.model.id().into(),
                        name: semantic_model_name(info.model, locale).into(),
                        summary: semantic_model_desc(info.model, locale).into(),
                        status: status.into(),
                        action_label: action_label.into(),
                        selected: info.model == selected_model,
                        installed: info.installed,
                        downloading,
                        percent,
                    }
                })
                .collect();

            let personal = state.emoji.ensure_loaded();
            let catalog = Catalog::global();
            let mut rows: Vec<EmojiCustomAliasRow> = personal
                .custom_aliases
                .iter()
                .filter_map(|(id, aliases)| {
                    let entry = catalog.by_id(id)?;
                    let name = match locale {
                        Locale::ZhCn => entry.zh_name.clone(),
                        Locale::En => entry.en_name.clone(),
                    };
                    Some(EmojiCustomAliasRow {
                        id: id.clone().into(),
                        glyph: entry.glyph.clone().into(),
                        name: name.into(),
                        aliases: aliases.join(", ").into(),
                    })
                })
                .collect();
            rows.sort_by(|a, b| a.id.cmp(&b.id));
            (
                model_rows,
                any_downloading,
                rows,
                personal.usage.len(),
                personal.favorites.len(),
            )
        };

        ui.set_emoji_semantic_models(ModelRc::new(VecModel::from(model_rows)));
        ui.set_emoji_semantic_any_downloading(any_downloading);
        ui.set_emoji_custom_aliases(ModelRc::new(VecModel::from(custom_rows)));
        ui.set_emoji_history_summary(
            messages::emoji_history_summary(history_count, fav_count)
                .render(locale)
                .into(),
        );
        self.sync_emoji_semantic_pill();
    }

    pub(crate) fn start_emoji_semantic_download(&self, model_id: &str) {
        let Some(model) = EmojiSemanticModel::from_id(model_id) else {
            return;
        };
        if self.state.borrow().emoji.semantic_downloading {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let mirror = {
            let mut state = self.state.borrow_mut();
            state.emoji.semantic_downloading = true;
            state.emoji.semantic_downloading_model = Some(model);
            state.emoji.semantic_download_percent = 0;
            state.emoji.semantic_download_file.clear();
            state.emoji.semantic_cancel = Some(cancel.clone());
            let ui_mirror = self
                .ui()
                .get_setting_emoji_semantic_mirror()
                .trim()
                .to_owned();
            if !ui_mirror.is_empty() {
                Some(ui_mirror)
            } else {
                state.config.emoji.semantic_mirror.clone()
            }
        };
        self.sync_emoji_settings_extras();
        self.idle_timer.stop();
        self.send(Work::DownloadEmojiSemanticModel {
            model,
            mirror,
            cancel,
        });
    }

    pub(crate) fn cancel_emoji_semantic_download(&self) {
        if let Some(cancel) = self.state.borrow().emoji.semantic_cancel.as_ref() {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    pub(crate) fn handle_emoji_semantic_download_progress(
        &self,
        model: EmojiSemanticModel,
        percent: i32,
        file: String,
    ) {
        {
            let mut state = self.state.borrow_mut();
            if !state.emoji.semantic_downloading
                || state.emoji.semantic_downloading_model != Some(model)
            {
                return;
            }
            state.emoji.semantic_download_percent = percent.clamp(0, 100);
            state.emoji.semantic_download_file = file;
        }
        self.sync_emoji_settings_extras();
    }

    pub(crate) fn handle_emoji_semantic_download_done(
        &self,
        _model: EmojiSemanticModel,
        result: Result<SemanticModelInfo, String>,
    ) {
        {
            let mut state = self.state.borrow_mut();
            state.emoji.semantic_downloading = false;
            state.emoji.semantic_downloading_model = None;
            state.emoji.semantic_download_percent = 0;
            state.emoji.semantic_download_file.clear();
            state.emoji.semantic_cancel = None;
        }
        match result {
            Ok(_) => {
                self.say(messages::emoji_semantic_download_complete());
                self.sync_emoji_settings_extras();
            }
            Err(err) => {
                self.sync_emoji_settings_extras();
                self.error(err);
            }
        }
        self.schedule_unload();
    }

    pub(crate) fn delete_emoji_semantic_model(&self, model_id: &str) {
        let Some(model) = EmojiSemanticModel::from_id(model_id) else {
            return;
        };
        if self.state.borrow().emoji.semantic_downloading {
            return;
        }
        if self.state.borrow().emoji.semantic_active_model == Some(model) {
            self.unload_emoji_semantic();
        }
        match delete_model(&default_models_root(), model) {
            Ok(()) => {
                self.say(messages::emoji_semantic_deleted());
                self.sync_emoji_settings_extras();
            }
            Err(err) => self.error(err),
        }
    }

    pub(crate) fn add_emoji_custom_alias(&self, target: String, aliases_raw: String) {
        let locale = self.locale();
        let target_trimmed = target.trim();
        let aliases: Vec<String> = aliases_raw
            .split([',', '，', ';', '；'])
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();
        if target_trimmed.is_empty() || aliases.is_empty() {
            self.ui()
                .set_emoji_alias_error(messages::emoji_alias_invalid_input().render(locale).into());
            return;
        }
        let catalog = Catalog::global();
        let sc = target_trimmed.trim_matches(':').to_lowercase();
        let found = catalog.by_id(&sc).or_else(|| {
            catalog.entries().iter().find(|e| {
                e.glyph == target_trimmed
                    || e.skins.iter().any(|s| s == target_trimmed)
                    || e.shortcodes.iter().any(|s| s.eq_ignore_ascii_case(&sc))
            })
        });
        let Some(entry) = found else {
            self.ui().set_emoji_alias_error(
                messages::emoji_alias_target_not_found()
                    .render(locale)
                    .into(),
            );
            return;
        };
        let entry_id = entry.id.clone();
        {
            let mut state = self.state.borrow_mut();
            let personal = state.emoji.ensure_loaded();
            for alias in aliases {
                personal.add_custom_alias(&entry_id, &alias);
            }
            state.emoji.save_state();
        }
        let ui = self.ui();
        ui.set_emoji_alias_target("".into());
        ui.set_emoji_alias_input("".into());
        ui.set_emoji_alias_error("".into());
        self.sync_emoji_settings_extras();
        if self.state.borrow().emoji.visible {
            self.refresh_emoji_results(true);
        }
    }

    pub(crate) fn remove_emoji_custom_alias(&self, id: String) {
        {
            let mut state = self.state.borrow_mut();
            let personal = state.emoji.ensure_loaded();
            personal.remove_custom_aliases(&id);
            state.emoji.save_state();
        }
        self.sync_emoji_settings_extras();
        if self.state.borrow().emoji.visible {
            self.refresh_emoji_results(true);
        }
    }

    pub(crate) fn clear_emoji_history(&self) {
        {
            let mut state = self.state.borrow_mut();
            let personal = state.emoji.ensure_loaded();
            personal.clear_history();
            state.emoji.save_state();
        }
        self.say(messages::emoji_history_cleared());
        self.sync_emoji_settings_extras();
        if self.state.borrow().emoji.visible {
            self.refresh_emoji_results(false);
        }
    }
}
