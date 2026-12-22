//! Live non-frozen transparent screenshot overlay controller (V1),
//! vector annotation editor, standalone OCR/QR popup (V2), and Pin handoff (V3).

use crate::{
    Controller, OcrModelRow, OcrResultWindow, ScreenshotOverlayWindow, format_bytes,
    with_controller,
    worker::{Event, Work},
};
use slint::{
    ComponentHandle, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, Timer, VecModel,
    winit_030::{WinitWindowAccessor, winit},
};
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use toolbox_core::{OcrModel, Platform, ScreenshotFormat};
use toolbox_i18n::{Locale, messages};
use toolbox_screenshot::{
    Annotation, AnnotationDoc, AnnotationKind, ImageFormat, MosaicKind, OcrOutput, OcrPackId,
    OcrPackStatus, OcrRunOptions, PointF, QrCodeResult, RectI, RgbaColor, SystemOcrLanguage,
    ToolKind, WindowRect, render_annotations_layer, render_export,
};

const STROKE_SIZES: [f32; 3] = [2.0, 4.0, 7.0];
const FONT_SIZES: [f32; 3] = [16.0, 22.0, 30.0];
const MOSAIC_STRENGTHS: [u32; 3] = [8, 12, 18];
const STEP_RADII: [f32; 3] = [12.0, 15.0, 19.0];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ResizeHandle {
    TopLeft,
    Top,
    TopRight,
    Right,
    BottomRight,
    Bottom,
    BottomLeft,
    Left,
}

#[derive(Clone, Debug)]
enum DragMode {
    None,
    NewSelection {
        anchor: (i32, i32),
        hover_fallback: RectI,
    },
    MoveSelection {
        start_pt: (i32, i32),
        orig_rect: RectI,
    },
    ResizeSelection {
        handle: ResizeHandle,
        orig_rect: RectI,
    },
    MoveAnnotation {
        last_pt: PointF,
    },
    DrawAnnotation {
        draft: Annotation,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PendingAction {
    Copy,
    QuickSave,
    SaveAs,
    Pin,
    SaveMemo,
    Ocr,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct SurfaceMapping {
    /// Physical/layout pixel dimensions represented by this surface.
    physical_size: (u32, u32),
    /// Expected full-surface logical dimensions corresponding to `physical_size`
    /// (KWin logical monitor size on Wayland, or `physical_size / scale` on Win32).
    expected_logical_size: (f32, f32),
    /// Offset of the actual overlay window's top-left corner relative to the surface's
    /// expected screen origin, in physical pixels.
    window_origin_offset: (i32, i32),
}

impl SurfaceMapping {
    fn scales(&self) -> (f32, f32) {
        let sx = self.physical_size.0.max(1) as f32 / self.expected_logical_size.0.max(1.0);
        let sy = self.physical_size.1.max(1) as f32 / self.expected_logical_size.1.max(1.0);
        (sx, sy)
    }

    fn logical_to_physical(&self, mx: f32, my: f32) -> (i32, i32) {
        let (sx, sy) = self.scales();
        let x = self.window_origin_offset.0 + (mx * sx).round() as i32;
        let y = self.window_origin_offset.1 + (my * sy).round() as i32;
        (
            x.clamp(0, self.physical_size.0.saturating_sub(1) as i32),
            y.clamp(0, self.physical_size.1.saturating_sub(1) as i32),
        )
    }

    fn physical_to_logical(&self, px: i32, py: i32) -> (f32, f32) {
        let (sx, sy) = self.scales();
        (
            (px - self.window_origin_offset.0) as f32 / sx,
            (py - self.window_origin_offset.1) as f32 / sy,
        )
    }
}

pub(crate) struct OverlaySurface {
    pub window: ScreenshotOverlayWindow,
    /// Offset of this surface inside the full captured desktop layout (physical/layout pixels).
    pub capture_offset: (i32, i32),
    /// Full desktop layout size matching `capture_offset` and `physical_size`.
    pub layout_size: (u32, u32),
    /// Virtual desktop screen origin of this surface (for positioning Pin/OCR windows).
    pub screen_origin: (i32, i32),
    /// Physical/layout pixel dimensions of this surface.
    pub physical_size: (u32, u32),
    /// Coordinate transform between Slint logical space and surface physical/layout space.
    mapping: SurfaceMapping,
    pub scale_factor: f32,
    /// Individual monitor rectangles clipped to this surface (local physical coords).
    pub monitors: Vec<RectI>,
    /// Visible top-level windows clipped to this surface in local physical coords.
    pub windows: Vec<WindowRect>,
    pub monitor_name: Option<String>,
    pub monitor_index: Option<usize>,
    pub primary: bool,
    /// Current Slint window logical size (used to keep toolbar/badges inside the window).
    pub logical_size: (f32, f32),
}

impl OverlaySurface {
    fn bounds(&self) -> RectI {
        RectI::new(0, 0, self.physical_size.0, self.physical_size.1)
    }
}

pub(crate) struct ScreenshotSession {
    pub surfaces: Vec<OverlaySurface>,
    pub active_surface: usize,
    pub hover_rect: Option<RectI>,
    pub hover_is_window: bool,
    pub selection: Option<RectI>,
    pub cursor: Option<(i32, i32)>,
    drag: DragMode,
    pub tool: ToolKind,
    pub color_index: usize,
    pub size_index: usize,
    pub mosaic_style: MosaicKind,
    pub doc: AnnotationDoc,
    pub text_anchor: Option<PointF>,
    pub last_click: Option<(Instant, (i32, i32))>,
    pub restore_manager_after: bool,
}

pub(crate) struct OcrPopupState {
    pub window: OcrResultWindow,
    pub image: image::RgbaImage,
    pub request_id: u64,
    pub qr_results: Vec<QrCodeResult>,
    pub active_model: OcrModel,
    pub fallback_from: Option<OcrModel>,
    pub popup_models: Vec<OcrModel>,
}

pub(crate) struct ScreenshotUiState {
    pub session: Option<ScreenshotSession>,
    pub ocr_popup: Option<OcrPopupState>,
    pub capture_in_flight: bool,
    pub pending_restore_manager: bool,
    pub pending_wayland_request: Option<u64>,
    pub next_wayland_request_id: u64,
    pub pack_statuses: HashMap<OcrPackId, OcrPackStatus>,
    pub system_languages: Vec<SystemOcrLanguage>,
    pub ocr_downloading: bool,
    pub ocr_downloading_packs: Vec<OcrPackId>,
    pub ocr_downloading_current_pack: Option<OcrPackId>,
    pub ocr_download_percent: i32,
    pub ocr_download_cancel: Option<Arc<AtomicBool>>,
    pub ocr_download_auto_run: bool,
    pub ocr_next_request_id: u64,
}

impl Default for ScreenshotUiState {
    fn default() -> Self {
        let root = toolbox_screenshot::default_models_root();
        let pack_statuses = toolbox_screenshot::all_pack_statuses(&root)
            .into_iter()
            .map(|s| (s.pack, s))
            .collect();
        let system_languages = toolbox_screenshot::available_system_languages();
        Self {
            session: None,
            ocr_popup: None,
            capture_in_flight: false,
            pending_restore_manager: false,
            pending_wayland_request: None,
            next_wayland_request_id: 1,
            pack_statuses,
            system_languages,
            ocr_downloading: false,
            ocr_downloading_packs: Vec::new(),
            ocr_downloading_current_pack: None,
            ocr_download_percent: 0,
            ocr_download_cancel: None,
            ocr_download_auto_run: false,
            ocr_next_request_id: 1,
        }
    }
}

fn ocr_model_name(model: OcrModel, locale: Locale) -> String {
    match model {
        OcrModel::PpOcrV6Medium => messages::ocr_model_name_v6_medium().render(locale),
        OcrModel::PpOcrV6Small => messages::ocr_model_name_v6_small().render(locale),
        OcrModel::PpOcrV6Tiny => messages::ocr_model_name_v6_tiny().render(locale),
        OcrModel::PpOcrV5Mobile => messages::ocr_model_name_v5_mobile().render(locale),
        OcrModel::PpOcrV5Server => messages::ocr_model_name_v5_server().render(locale),
        OcrModel::SystemNative => messages::ocr_model_name_system_native().render(locale),
    }
}

fn ocr_model_desc(model: OcrModel, locale: Locale) -> String {
    match model {
        OcrModel::PpOcrV6Medium => messages::ocr_model_desc_v6_medium().render(locale),
        OcrModel::PpOcrV6Small => messages::ocr_model_desc_v6_small().render(locale),
        OcrModel::PpOcrV6Tiny => messages::ocr_model_desc_v6_tiny().render(locale),
        OcrModel::PpOcrV5Mobile => messages::ocr_model_desc_v5_mobile().render(locale),
        OcrModel::PpOcrV5Server => messages::ocr_model_desc_v5_server().render(locale),
        OcrModel::SystemNative => messages::ocr_model_desc_system_native().render(locale),
    }
}

fn ocr_pack_display_name(pack: OcrPackId, locale: Locale) -> String {
    match pack {
        OcrPackId::PpOcrV6Medium => ocr_model_name(OcrModel::PpOcrV6Medium, locale),
        OcrPackId::PpOcrV6Small => ocr_model_name(OcrModel::PpOcrV6Small, locale),
        OcrPackId::PpOcrV6Tiny => ocr_model_name(OcrModel::PpOcrV6Tiny, locale),
        OcrPackId::PpOcrV5Mobile => ocr_model_name(OcrModel::PpOcrV5Mobile, locale),
        OcrPackId::PpOcrV5Server => ocr_model_name(OcrModel::PpOcrV5Server, locale),
        OcrPackId::DocOrientation => "PP-LCNet doc-ori".into(),
        OcrPackId::TextlineOrientation => "PP-LCNet textline-ori".into(),
    }
}

fn popup_available_models() -> Vec<OcrModel> {
    OcrModel::ALL
        .iter()
        .copied()
        .filter(|m| m.is_available_here())
        .collect()
}

impl ScreenshotSession {
    fn active_color(&self) -> RgbaColor {
        RgbaColor::PRESETS[self.color_index.min(RgbaColor::PRESETS.len() - 1)]
    }

    fn stroke_width(&self) -> f32 {
        STROKE_SIZES[self.size_index.min(STROKE_SIZES.len() - 1)]
    }

    fn font_size(&self) -> f32 {
        FONT_SIZES[self.size_index.min(FONT_SIZES.len() - 1)]
    }

    fn mosaic_strength(&self) -> u32 {
        MOSAIC_STRENGTHS[self.size_index.min(MOSAIC_STRENGTHS.len() - 1)]
    }

    fn step_radius(&self) -> f32 {
        STEP_RADII[self.size_index.min(STEP_RADII.len() - 1)]
    }
}

fn rgba_to_slint_image(img: &image::RgbaImage) -> slint::Image {
    let buffer =
        SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(img.as_raw(), img.width(), img.height());
    slint::Image::from_rgba8(buffer)
}

fn tool_from_index(index: i32) -> ToolKind {
    match index {
        1 => ToolKind::Rect,
        2 => ToolKind::Ellipse,
        3 => ToolKind::Arrow,
        4 => ToolKind::Brush,
        5 => ToolKind::Highlighter,
        6 => ToolKind::Text,
        7 => ToolKind::Mosaic,
        8 => ToolKind::StepNumber,
        _ => ToolKind::Select,
    }
}

fn tool_to_index(tool: ToolKind) -> i32 {
    match tool {
        ToolKind::Select => 0,
        ToolKind::Rect => 1,
        ToolKind::Ellipse => 2,
        ToolKind::Arrow => 3,
        ToolKind::Brush => 4,
        ToolKind::Highlighter => 5,
        ToolKind::Text => 6,
        ToolKind::Mosaic => 7,
        ToolKind::StepNumber => 8,
    }
}

fn logical_to_physical(
    surface: &OverlaySurface,
    mx: f32,
    my: f32,
    _win_w: f32,
    _win_h: f32,
) -> (i32, i32) {
    surface.mapping.logical_to_physical(mx, my)
}

fn physical_to_logical(surface: &OverlaySurface, px: i32, py: i32) -> (f32, f32) {
    surface.mapping.physical_to_logical(px, py)
}

fn hit_resize_handle(sel: RectI, px: i32, py: i32) -> Option<ResizeHandle> {
    let mx = sel.x + (sel.width as i32) / 2;
    let my = sel.y + (sel.height as i32) / 2;
    let r = 10;
    let points = [
        (sel.x, sel.y, ResizeHandle::TopLeft),
        (mx, sel.y, ResizeHandle::Top),
        (sel.right(), sel.y, ResizeHandle::TopRight),
        (sel.right(), my, ResizeHandle::Right),
        (sel.right(), sel.bottom(), ResizeHandle::BottomRight),
        (mx, sel.bottom(), ResizeHandle::Bottom),
        (sel.x, sel.bottom(), ResizeHandle::BottomLeft),
        (sel.x, my, ResizeHandle::Left),
    ];
    for (hx, hy, handle) in points {
        if (px - hx).abs() <= r && (py - hy).abs() <= r {
            return Some(handle);
        }
    }
    None
}

fn cursor_for_handle(handle: ResizeHandle) -> i32 {
    match handle {
        ResizeHandle::TopLeft | ResizeHandle::BottomRight => 2, // nwse
        ResizeHandle::TopRight | ResizeHandle::BottomLeft => 3, // nesw
        ResizeHandle::Top | ResizeHandle::Bottom => 4,          // ns
        ResizeHandle::Left | ResizeHandle::Right => 5,          // ew
    }
}

fn apply_resize_handle(
    orig: RectI,
    handle: ResizeHandle,
    px: i32,
    py: i32,
    bounds: RectI,
) -> RectI {
    let mut left = orig.x;
    let mut top = orig.y;
    let mut right = orig.right();
    let mut bottom = orig.bottom();
    let cx = px.clamp(bounds.x, bounds.right());
    let cy = py.clamp(bounds.y, bounds.bottom());
    match handle {
        ResizeHandle::TopLeft => {
            left = cx;
            top = cy;
        }
        ResizeHandle::Top => top = cy,
        ResizeHandle::TopRight => {
            right = cx;
            top = cy;
        }
        ResizeHandle::Right => right = cx,
        ResizeHandle::BottomRight => {
            right = cx;
            bottom = cy;
        }
        ResizeHandle::Bottom => bottom = cy,
        ResizeHandle::BottomLeft => {
            left = cx;
            bottom = cy;
        }
        ResizeHandle::Left => left = cx,
    }
    let next = RectI::from_points(left, top, right, bottom);
    RectI::new(next.x, next.y, next.width.max(8), next.height.max(8))
}

fn detect_window_in_surface(
    bounds: RectI,
    monitors: &[RectI],
    windows: &[WindowRect],
    px: i32,
    py: i32,
) -> (RectI, bool) {
    for win in windows {
        if win.rect.contains(px, py)
            && let Some(clipped) = win.rect.intersect(bounds)
            && clipped.width >= 24
            && clipped.height >= 24
        {
            return (clipped, true);
        }
    }
    for mon in monitors {
        if mon.contains(px, py)
            && let Some(clipped) = mon.intersect(bounds)
            && !clipped.is_empty()
        {
            return (clipped, false);
        }
    }
    (bounds, false)
}

fn detect_window_at(surface: &OverlaySurface, px: i32, py: i32) -> (RectI, bool) {
    detect_window_in_surface(
        surface.bounds(),
        &surface.monitors,
        &surface.windows,
        px,
        py,
    )
}

fn is_wayland_session() -> bool {
    #[cfg(target_os = "linux")]
    {
        std::env::var("XDG_SESSION_TYPE").is_ok_and(|v| v.eq_ignore_ascii_case("wayland"))
            || std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

impl Controller {
    /// Open the live transparent screenshot overlay instantaneously without freezing the screen.
    pub(crate) fn start_screenshot(&self, from_manager_button: bool) -> Result<(), String> {
        self.idle_timer.stop();
        self.close_screenshot_overlay(false);
        self.hide_launcher();

        if from_manager_button {
            let restore_manager_after = if self.state.borrow().visible {
                let _ = self.ui().hide();
                self.state.borrow_mut().visible = false;
                true
            } else {
                false
            };

            if is_wayland_session() {
                // Route through the host -> KWin script so the Wayland window/monitor
                // snapshot is refreshed *after* the manager window has been hidden.
                let req_id = {
                    let mut state = self.state.borrow_mut();
                    state.screenshot.pending_restore_manager = restore_manager_after;
                    state.screenshot.next_wayland_request_id += 1;
                    let id = state.screenshot.next_wayland_request_id;
                    state.screenshot.pending_wayland_request = Some(id);
                    id
                };
                Timer::single_shot(Duration::from_millis(80), move || {
                    with_controller(|controller| {
                        let still_pending =
                            controller.state.borrow().screenshot.pending_wayland_request
                                == Some(req_id);
                        if still_pending {
                            controller.send(Work::RequestScreenshot(req_id));
                            // Safety fallback if the KWin callback does not arrive promptly.
                            Timer::single_shot(Duration::from_millis(550), move || {
                                with_controller(|c| c.fallback_pending_wayland_screenshot(req_id));
                            });
                        }
                    });
                });
                return Ok(());
            }

            if restore_manager_after {
                Timer::single_shot(Duration::from_millis(80), move || {
                    with_controller(|controller| {
                        if let Err(err) = controller.open_live_overlay(true) {
                            let _ = controller.show(toolbox_core::UiPage::Settings, false);
                            controller.error(err);
                        }
                    });
                });
                return Ok(());
            }

            return self.open_live_overlay(false);
        }

        let restore_manager_after = {
            let mut state = self.state.borrow_mut();
            state.screenshot.pending_wayland_request = None;
            std::mem::take(&mut state.screenshot.pending_restore_manager)
        };
        self.open_live_overlay(restore_manager_after)
    }

    pub(crate) fn receive_screenshot_request_result(
        &self,
        request_id: u64,
        result: Result<toolbox_core::Response, String>,
    ) {
        if result.is_err() {
            self.fallback_pending_wayland_screenshot(request_id);
        }
    }

    fn fallback_pending_wayland_screenshot(&self, request_id: u64) {
        let restore = {
            let mut state = self.state.borrow_mut();
            if state.screenshot.pending_wayland_request != Some(request_id)
                || state.screenshot.session.is_some()
            {
                return;
            }
            state.screenshot.pending_wayland_request = None;
            std::mem::take(&mut state.screenshot.pending_restore_manager)
        };
        if let Err(err) = self.open_live_overlay(restore) {
            if restore {
                let _ = self.show(toolbox_core::UiPage::Settings, false);
            }
            self.error(err);
        }
    }

    fn open_live_overlay(&self, restore_manager_after: bool) -> Result<(), String> {
        let mut layout = toolbox_screenshot::query_desktop_layout()?;
        let wayland = is_wayland_session();

        // When triggered from the manager UI button, suppress any residual "Sean Toolbox"
        // manager window entry that may still be finishing a hide transition.
        if restore_manager_after {
            layout.windows.retain(|w| w.title != "Sean Toolbox");
        }

        // On Wayland, if the KWin snapshot is missing or stale (e.g. monitors were
        // plugged/unplugged since the last hotkey trigger), prefer winit's live monitor
        // list over cached monitor geometry.
        if wayland && !layout.monitors_fresh {
            let mut live_monitors = Vec::new();
            self.ui().window().with_winit_window(|win| {
                for (idx, m) in win.available_monitors().enumerate() {
                    let pos = m.position();
                    let sz = m.size();
                    let scale = m.scale_factor().max(0.5) as f32;
                    if sz.width > 0 && sz.height > 0 {
                        live_monitors.push(toolbox_screenshot::MonitorInfo {
                            name: m.name().unwrap_or_else(|| format!("Screen {}", idx + 1)),
                            rect: RectI::new(pos.x, pos.y, sz.width, sz.height),
                            scale_factor: scale,
                            primary: idx == 0,
                            logical_size: Some((
                                (sz.width as f32 / scale).round().max(1.0) as u32,
                                (sz.height as f32 / scale).round().max(1.0) as u32,
                            )),
                        });
                    }
                }
            });
            if !live_monitors.is_empty() {
                let min_x = live_monitors.iter().map(|m| m.rect.x).min().unwrap_or(0);
                let min_y = live_monitors.iter().map(|m| m.rect.y).min().unwrap_or(0);
                let mut max_r = 1u32;
                let mut max_b = 1u32;
                for m in &mut live_monitors {
                    m.rect = m.rect.translate(-min_x, -min_y);
                    max_r = max_r.max(m.rect.right().max(1) as u32);
                    max_b = max_b.max(m.rect.bottom().max(1) as u32);
                }
                layout.origin_x = 0;
                layout.origin_y = 0;
                layout.width = max_r;
                layout.height = max_b;
                layout.monitors = live_monitors;
                layout.windows.clear();
            }
        }

        struct SurfaceSpec {
            capture_offset: (i32, i32),
            layout_size: (u32, u32),
            screen_origin: (i32, i32),
            physical_size: (u32, u32),
            expected_logical_size: (f32, f32),
            scale_factor: f32,
            monitors: Vec<RectI>,
            windows: Vec<WindowRect>,
            monitor_name: Option<String>,
            monitor_index: Option<usize>,
            primary: bool,
        }

        let layout_size = (layout.width.max(1), layout.height.max(1));
        let per_monitor = (wayland || cfg!(windows)) && layout.monitors.len() > 1;
        let specs: Vec<SurfaceSpec> = if per_monitor {
            layout
                .monitors
                .iter()
                .enumerate()
                .map(|(idx, mon)| {
                    let windows = layout
                        .windows
                        .iter()
                        .filter_map(|w| {
                            let inter = w.rect.intersect(mon.rect)?;
                            if inter.width < 24 || inter.height < 24 {
                                return None;
                            }
                            Some(WindowRect {
                                title: w.title.clone(),
                                rect: inter.translate(-mon.rect.x, -mon.rect.y),
                            })
                        })
                        .collect();
                    let phys = (mon.rect.width.max(1), mon.rect.height.max(1));
                    let scale = mon.scale_factor.max(0.5);
                    let expected_logical = mon.logical_size.map_or_else(
                        || (phys.0 as f32 / scale, phys.1 as f32 / scale),
                        |(lw, lh)| (lw.max(1) as f32, lh.max(1) as f32),
                    );
                    SurfaceSpec {
                        capture_offset: (mon.rect.x, mon.rect.y),
                        layout_size,
                        screen_origin: (layout.origin_x + mon.rect.x, layout.origin_y + mon.rect.y),
                        physical_size: phys,
                        expected_logical_size: expected_logical,
                        scale_factor: scale,
                        monitors: vec![RectI::new(0, 0, phys.0, phys.1)],
                        windows,
                        monitor_name: (!mon.name.is_empty()).then(|| mon.name.clone()),
                        monitor_index: Some(idx),
                        primary: mon.primary,
                    }
                })
                .collect()
        } else {
            let first_mon = layout.monitors.first();
            let scale = first_mon.map_or(1.0, |m| m.scale_factor.max(0.5));
            let expected_logical = first_mon
                .and_then(|m| {
                    (layout.monitors.len() == 1)
                        .then_some(m.logical_size)
                        .flatten()
                })
                .map_or_else(
                    || (layout_size.0 as f32 / scale, layout_size.1 as f32 / scale),
                    |(lw, lh)| (lw.max(1) as f32, lh.max(1) as f32),
                );
            let monitors = if layout.monitors.is_empty() {
                vec![RectI::new(0, 0, layout_size.0, layout_size.1)]
            } else {
                layout.monitors.iter().map(|m| m.rect).collect()
            };
            vec![SurfaceSpec {
                capture_offset: (0, 0),
                layout_size,
                screen_origin: (layout.origin_x, layout.origin_y),
                physical_size: layout_size,
                expected_logical_size: expected_logical,
                scale_factor: scale,
                monitors,
                windows: layout.windows,
                monitor_name: first_mon
                    .filter(|m| !m.name.is_empty())
                    .map(|m| m.name.clone()),
                monitor_index: Some(0),
                primary: true,
            }]
        };

        let mut surfaces = Vec::with_capacity(specs.len());
        let mut claimed_monitors: Vec<winit::monitor::MonitorHandle> = Vec::new();
        for (idx, spec) in specs.into_iter().enumerate() {
            let overlay = ScreenshotOverlayWindow::new().map_err(|e| e.to_string())?;
            self.apply_theme_to_overlay(&overlay);
            #[cfg(windows)]
            overlay.set_platform_font_family("Microsoft YaHei UI".into());
            overlay.set_overlay_index(idx as i32);
            connect_overlay_callbacks(&overlay);

            let target_lw = spec.expected_logical_size.0.round().max(100.0);
            let target_lh = spec.expected_logical_size.1.round().max(100.0);
            overlay.set_target_width(target_lw);
            overlay.set_target_height(target_lh);
            if !wayland {
                // Set initial outer position BEFORE `show()` so Win32/X11 creates the
                // window directly at `screen_origin` instead of `CW_USEDEFAULT` cascade
                // coordinates when `show()` defers winit window creation on cold start.
                overlay.window().set_position(slint::PhysicalPosition::new(
                    spec.screen_origin.0,
                    spec.screen_origin.1,
                ));
            }
            overlay
                .window()
                .set_size(slint::LogicalSize::new(target_lw, target_lh));
            overlay.show().map_err(|e| e.to_string())?;

            let mut logical_size = (target_lw, target_lh);
            let mut mapping = SurfaceMapping {
                physical_size: spec.physical_size,
                expected_logical_size: spec.expected_logical_size,
                window_origin_offset: (0, 0),
            };
            let mut effective_scale = spec.scale_factor;
            let activate = spec.primary || idx == 0;
            let configured_immediately = overlay
                .window()
                .with_winit_window(|win| {
                    apply_overlay_winit_window(
                        win,
                        wayland,
                        spec.screen_origin,
                        spec.physical_size,
                        spec.monitor_name.as_deref(),
                        spec.monitor_index,
                        activate,
                        &mut claimed_monitors,
                        &mut mapping,
                        &mut effective_scale,
                        &mut logical_size,
                    );
                })
                .is_some();

            if !configured_immediately {
                // Cold-start `show()` queues winit window creation until the event loop
                // resumes; wait for the native window handle and apply placement/topmost/
                // skip-taskbar (or Wayland fullscreen) the instant it materializes.
                let weak = overlay.as_weak();
                let _ = slint::spawn_local(async move {
                    let Some(window_handle) = weak.upgrade() else {
                        return;
                    };
                    if let Ok(win) = window_handle.window().winit_window().await {
                        with_controller(|controller| {
                            let mut state = controller.state.borrow_mut();
                            let Some(session) = state.screenshot.session.as_mut() else {
                                return;
                            };
                            let mut claimed: Vec<winit::monitor::MonitorHandle> = Vec::new();
                            if wayland {
                                for (other_idx, other) in session.surfaces.iter().enumerate() {
                                    if other_idx != idx {
                                        other.window.window().with_winit_window(|w| {
                                            if let Some(winit::window::Fullscreen::Borderless(
                                                Some(m),
                                            )) = w.fullscreen()
                                            {
                                                claimed.push(m);
                                            }
                                        });
                                    }
                                }
                            }
                            let Some(surface) = session.surfaces.get_mut(idx) else {
                                return;
                            };
                            let mon_name = surface.monitor_name.clone();
                            apply_overlay_winit_window(
                                &win,
                                wayland,
                                surface.screen_origin,
                                surface.physical_size,
                                mon_name.as_deref(),
                                surface.monitor_index,
                                surface.primary || idx == 0,
                                &mut claimed,
                                &mut surface.mapping,
                                &mut surface.scale_factor,
                                &mut surface.logical_size,
                            );
                            surface.window.window().request_redraw();
                            surface.window.invoke_focus_canvas();
                        });
                    }
                });
            }
            #[cfg(not(windows))]
            if !wayland && configured_immediately {
                overlay.window().set_size(slint::PhysicalSize::new(
                    spec.physical_size.0,
                    spec.physical_size.1,
                ));
            }
            overlay.window().request_redraw();
            overlay.invoke_focus_canvas();

            surfaces.push(OverlaySurface {
                window: overlay,
                capture_offset: spec.capture_offset,
                layout_size: spec.layout_size,
                screen_origin: spec.screen_origin,
                physical_size: spec.physical_size,
                mapping,
                scale_factor: effective_scale,
                monitors: spec.monitors,
                windows: spec.windows,
                monitor_name: spec.monitor_name,
                monitor_index: spec.monitor_index,
                primary: spec.primary,
                logical_size,
            });
        }

        // Re-verify Wayland fullscreen & exact mapped logical size / Win32 rect on the next turn.
        Timer::single_shot(Duration::from_millis(25), move || {
            with_controller(|controller| {
                let mut state = controller.state.borrow_mut();
                if let Some(session) = state.screenshot.session.as_mut() {
                    let mut claimed: Vec<winit::monitor::MonitorHandle> = Vec::new();
                    for (idx, surface) in session.surfaces.iter_mut().enumerate() {
                        if wayland {
                            let mon_name = surface.monitor_name.as_deref();
                            let mon_idx = surface.monitor_index;
                            let expected_logical = surface.mapping.expected_logical_size;
                            surface.window.window().with_winit_window(|win| {
                                let target_mon = find_winit_monitor(
                                    win,
                                    mon_name,
                                    mon_idx,
                                    expected_logical,
                                    &claimed,
                                );
                                if let Some(ref mon) = target_mon {
                                    claimed.push(mon.clone());
                                }
                                if win.fullscreen().is_none() {
                                    win.set_fullscreen(Some(
                                        winit::window::Fullscreen::Borderless(target_mon),
                                    ));
                                }
                            });
                        } else {
                            let screen_origin = surface.screen_origin;
                            let phys = surface.physical_size;
                            let activate = surface.primary || idx == 0;
                            surface.window.window().with_winit_window(|win| {
                                #[cfg(windows)]
                                {
                                    use winit::platform::windows::WindowExtWindows;
                                    win.set_skip_taskbar(true);
                                    let needs_reposition = windows_window_origin(win)
                                        != Some(screen_origin)
                                        || win.inner_size().width != phys.0
                                        || win.inner_size().height != phys.1;
                                    if needs_reposition {
                                        if let Some((ax, ay)) = force_windows_topmost_rect(
                                            win,
                                            screen_origin.0,
                                            screen_origin.1,
                                            phys.0 as i32,
                                            phys.1 as i32,
                                            activate,
                                        ) {
                                            surface.mapping.window_origin_offset =
                                                (ax - screen_origin.0, ay - screen_origin.1);
                                        }
                                    } else if let Some((ax, ay)) = windows_window_origin(win) {
                                        surface.mapping.window_origin_offset =
                                            (ax - screen_origin.0, ay - screen_origin.1);
                                    }
                                }
                                #[cfg(not(windows))]
                                {
                                    let _ = (screen_origin, activate);
                                }
                                let scale = win.scale_factor().max(0.5) as f32;
                                surface.scale_factor = scale;
                                surface.mapping.expected_logical_size =
                                    (phys.0 as f32 / scale, phys.1 as f32 / scale);
                            });
                        }
                        let scale = surface.window.window().scale_factor().max(0.5);
                        let sz = surface.window.window().size().to_logical(scale);
                        if sz.width > 10.0 && sz.height > 10.0 {
                            surface.logical_size = (sz.width, sz.height);
                        }
                        surface.window.window().request_redraw();
                        surface.window.invoke_focus_canvas();
                    }
                }
            });
        });

        self.state.borrow_mut().screenshot.session = Some(ScreenshotSession {
            surfaces,
            active_surface: 0,
            hover_rect: None,
            hover_is_window: false,
            selection: None,
            cursor: None,
            drag: DragMode::None,
            tool: ToolKind::Select,
            color_index: 0,
            size_index: 1,
            mosaic_style: MosaicKind::Pixelate,
            doc: AnnotationDoc::new(),
            text_anchor: None,
            last_click: None,
            restore_manager_after,
        });
        Ok(())
    }

    pub(crate) fn close_screenshot_overlay(&self, allow_restore_manager: bool) {
        let session = self.state.borrow_mut().screenshot.session.take();
        if let Some(session) = session {
            for surface in session.surfaces {
                let _ = surface.window.hide();
            }
            if allow_restore_manager && session.restore_manager_after {
                let _ = self.show(toolbox_core::UiPage::Settings, false);
            }
            self.schedule_unload();
        }
    }

    fn sync_overlay_surface(&self, surface_idx: usize, rerender_annotations: bool) {
        let locale = self.locale();
        let mut state = self.state.borrow_mut();
        let Some(session) = state.screenshot.session.as_mut() else {
            return;
        };
        let Some(surface) = session.surfaces.get_mut(surface_idx) else {
            return;
        };
        let scale = surface.window.window().scale_factor().max(0.5);
        let sz = surface.window.window().size().to_logical(scale);
        if sz.width > 10.0 && sz.height > 10.0 {
            surface.logical_size = (sz.width, sz.height);
        }

        let is_active = surface_idx == session.active_surface;
        let selection = if is_active { session.selection } else { None };
        let hover_rect = if is_active && selection.is_none() {
            session.hover_rect
        } else {
            None
        };
        let active_rect = selection.or(hover_rect);

        if let Some(rect) = active_rect {
            let (lx1, ly1) = physical_to_logical(surface, rect.x, rect.y);
            let (lx2, ly2) = physical_to_logical(surface, rect.right(), rect.bottom());
            surface.window.set_cutout_visible(true);
            surface.window.set_cutout_x(lx1);
            surface.window.set_cutout_y(ly1);
            surface.window.set_cutout_w((lx2 - lx1).max(1.0));
            surface.window.set_cutout_h((ly2 - ly1).max(1.0));

            let badge_y = if ly1 >= 30.0 { ly1 - 28.0 } else { ly1 + 6.0 };
            let badge_x = lx1.clamp(6.0, (surface.logical_size.0 - 180.0).max(6.0));
            let label = if selection.is_some() {
                format!("{} × {}", rect.width, rect.height)
            } else {
                let tag = if session.hover_is_window {
                    messages::screenshot_region_window().render(locale)
                } else {
                    messages::screenshot_region_screen().render(locale)
                };
                format!("{} × {} · {}", rect.width, rect.height, tag)
            };
            surface.window.set_dim_badge_visible(true);
            surface.window.set_dim_badge_x(badge_x);
            surface.window.set_dim_badge_y(badge_y);
            surface.window.set_dim_badge_text(label.into());
        } else {
            surface.window.set_cutout_visible(false);
            surface.window.set_dim_badge_visible(false);
        }

        surface.window.set_has_selection(selection.is_some());
        surface.window.set_active_tool(tool_to_index(session.tool));
        surface.window.set_active_color(session.color_index as i32);
        surface.window.set_active_size(session.size_index as i32);
        surface.window.set_mosaic_style(match session.mosaic_style {
            MosaicKind::Pixelate => 0,
            MosaicKind::GaussianBlur => 1,
        });
        surface.window.set_can_undo(session.doc.can_undo());
        surface.window.set_can_redo(session.doc.can_redo());
        surface
            .window
            .set_has_selected_annotation(session.doc.selected_id().is_some());

        // Render transparent annotation layer ONLY over the selection when annotations exist.
        let draft = match &session.drag {
            DragMode::DrawAnnotation { draft } if is_active => Some(draft),
            _ => None,
        };
        if let Some(sel) = selection
            && (!session.doc.items().is_empty() || draft.is_some())
        {
            if rerender_annotations {
                let layer = render_annotations_layer(
                    sel.width,
                    sel.height,
                    -sel.x as f32,
                    -sel.y as f32,
                    &session.doc,
                    draft,
                );
                surface
                    .window
                    .set_annotations_image(rgba_to_slint_image(&layer));
            }
            surface.window.set_annotations_visible(true);
        } else {
            surface.window.set_annotations_visible(false);
        }

        // Compact icon toolbar vertical placement; horizontal alignment is computed
        // right-flush to the selection edge in Slint from the toolbar's exact preferred-width.
        let show_toolbar = selection.is_some()
            && !matches!(
                session.drag,
                DragMode::NewSelection { .. }
                    | DragMode::MoveSelection { .. }
                    | DragMode::ResizeSelection { .. }
            );
        if let (true, Some(sel)) = (show_toolbar, selection) {
            let (_, lh) = surface.logical_size;
            let (_, sy1) = physical_to_logical(surface, sel.x, sel.y);
            let (_, sy2) = physical_to_logical(surface, sel.right(), sel.bottom());
            let show_style = session.tool != ToolKind::Select;
            let needed_below = if show_style { 84.0 } else { 46.0 };
            let below_y = sy2 + 8.0;
            let above_y = sy1 - 46.0;
            let tb_y = if below_y + needed_below <= lh {
                below_y
            } else if above_y >= 8.0 {
                above_y
            } else {
                (sy2 - 46.0).clamp(8.0, (lh - 46.0).max(8.0))
            };
            let stylebar_above = tb_y + 42.0 + 36.0 > lh;
            surface.window.set_toolbar_visible(true);
            surface.window.set_toolbar_y(tb_y);
            surface.window.set_stylebar_visible(show_style);
            surface.window.set_stylebar_above(stylebar_above);
        } else {
            surface.window.set_toolbar_visible(false);
            surface.window.set_stylebar_visible(false);
        }
    }

    pub(crate) fn overlay_pointer_moved(
        &self,
        surface_idx: usize,
        mx: f32,
        my: f32,
        win_w: f32,
        win_h: f32,
    ) {
        let mut need_redraw_prev = None;
        let mut rerender_annotations = false;
        {
            let mut state = self.state.borrow_mut();
            let Some(session) = state.screenshot.session.as_mut() else {
                return;
            };
            let Some(surface) = session.surfaces.get_mut(surface_idx) else {
                return;
            };
            if win_w > 10.0 && win_h > 10.0 {
                surface.logical_size = (win_w, win_h);
            }
            let (ix, iy) = logical_to_physical(surface, mx, my, win_w, win_h);
            let bounds = surface.bounds();

            if session.selection.is_none()
                && matches!(session.drag, DragMode::None)
                && session.active_surface != surface_idx
            {
                need_redraw_prev = Some(session.active_surface);
                session.active_surface = surface_idx;
            }
            if session.active_surface != surface_idx {
                return;
            }
            session.cursor = Some((ix, iy));

            // Update native mouse cursor based on hover target (handles / move / crosshair).
            let cursor_kind = if let Some(sel) = session.selection {
                if let Some(handle) = hit_resize_handle(sel, ix, iy) {
                    cursor_for_handle(handle)
                } else if session.tool == ToolKind::Select && sel.contains(ix, iy) {
                    1 // move
                } else if session.tool == ToolKind::Select {
                    6 // default
                } else {
                    0 // crosshair
                }
            } else {
                0 // crosshair
            };
            surface.window.set_cursor_kind(cursor_kind);

            match &mut session.drag {
                DragMode::None => {
                    if session.selection.is_none() {
                        let (rect, is_win) = detect_window_at(surface, ix, iy);
                        session.hover_rect = Some(rect);
                        session.hover_is_window = is_win;
                    } else {
                        return;
                    }
                }
                DragMode::NewSelection { anchor, .. } => {
                    let rect = RectI::from_points(anchor.0, anchor.1, ix, iy);
                    session.selection = Some(rect);
                }
                DragMode::MoveSelection {
                    start_pt,
                    orig_rect,
                } => {
                    let dx = ix - start_pt.0;
                    let dy = iy - start_pt.1;
                    session.selection = Some(orig_rect.translate(dx, dy).clamp_within(bounds));
                    rerender_annotations = !session.doc.items().is_empty();
                }
                DragMode::ResizeSelection { handle, orig_rect } => {
                    session.selection =
                        Some(apply_resize_handle(*orig_rect, *handle, ix, iy, bounds));
                    rerender_annotations = !session.doc.items().is_empty();
                }
                DragMode::MoveAnnotation { last_pt } => {
                    let pt = PointF::new(ix as f32, iy as f32);
                    let dx = pt.x - last_pt.x;
                    let dy = pt.y - last_pt.y;
                    *last_pt = pt;
                    session.doc.translate_selected(dx, dy);
                    rerender_annotations = true;
                }
                DragMode::DrawAnnotation { draft } => {
                    let pt = PointF::new(ix as f32, iy as f32);
                    match &mut draft.kind {
                        AnnotationKind::Rect { end, .. }
                        | AnnotationKind::Ellipse { end, .. }
                        | AnnotationKind::Arrow { end, .. }
                        | AnnotationKind::Mosaic { end, .. } => {
                            *end = pt;
                        }
                        AnnotationKind::Brush { points }
                        | AnnotationKind::Highlighter { points }
                            if points.last().is_none_or(|last| last.distance_to(pt) >= 2.0) =>
                        {
                            points.push(pt);
                        }
                        _ => {}
                    }
                    rerender_annotations = true;
                }
            }
        }
        if let Some(prev) = need_redraw_prev {
            self.sync_overlay_surface(prev, false);
        }
        self.sync_overlay_surface(surface_idx, rerender_annotations);
    }

    pub(crate) fn overlay_pointer_pressed(
        &self,
        surface_idx: usize,
        button: i32,
        mx: f32,
        my: f32,
        win_w: f32,
        win_h: f32,
    ) {
        if button == 2 {
            let action = {
                let mut state = self.state.borrow_mut();
                let Some(session) = state.screenshot.session.as_mut() else {
                    return;
                };
                if session.text_anchor.is_some() {
                    session.text_anchor = None;
                    if let Some(s) = session.surfaces.get(session.active_surface) {
                        s.window.set_text_editor_visible(false);
                    }
                    1
                } else if session.selection.is_some() {
                    session.selection = None;
                    session.drag = DragMode::None;
                    session.doc.clear();
                    session.tool = ToolKind::Select;
                    1
                } else {
                    2
                }
            };
            if action == 2 {
                self.close_screenshot_overlay(true);
            } else {
                self.sync_overlay_surface(surface_idx, true);
            }
            return;
        }

        if button != 0 {
            return;
        }

        let mut should_copy_finish = false;
        let mut focus_text = false;
        let mut rerender_annotations = false;
        {
            let mut state = self.state.borrow_mut();
            let Some(session) = state.screenshot.session.as_mut() else {
                return;
            };
            if session.text_anchor.is_some() {
                let pending_text = session
                    .surfaces
                    .get(session.active_surface)
                    .map(|s| s.window.get_text_editor_value().to_string())
                    .unwrap_or_default();
                commit_text_into_session(session, pending_text);
                rerender_annotations = true;
            }
            let Some(surface) = session.surfaces.get_mut(surface_idx) else {
                return;
            };
            if win_w > 10.0 && win_h > 10.0 {
                surface.logical_size = (win_w, win_h);
            }
            let (ix, iy) = logical_to_physical(surface, mx, my, win_w, win_h);
            session.cursor = Some((ix, iy));

            if session.selection.is_none() {
                session.active_surface = surface_idx;
                let hover_fallback = session
                    .hover_rect
                    .unwrap_or_else(|| detect_window_at(surface, ix, iy).0);
                session.drag = DragMode::NewSelection {
                    anchor: (ix, iy),
                    hover_fallback,
                };
                session.last_click = Some((Instant::now(), (ix, iy)));
                return;
            }

            if session.active_surface != surface_idx {
                return;
            }
            let sel = session.selection.expect("checked above");

            if let Some(handle) = hit_resize_handle(sel, ix, iy) {
                session.drag = DragMode::ResizeSelection {
                    handle,
                    orig_rect: sel,
                };
                return;
            }

            let pt = PointF::new(ix as f32, iy as f32);

            if session.tool == ToolKind::Select {
                if let Some(hit_id) = session.doc.hit_test(pt, 8.0) {
                    session.doc.select(Some(hit_id));
                    session.doc.begin_mutation();
                    session.drag = DragMode::MoveAnnotation { last_pt: pt };
                    rerender_annotations = true;
                } else {
                    if session.doc.selected_id().is_some() {
                        session.doc.select(None);
                        rerender_annotations = true;
                    }
                    let now = Instant::now();
                    let is_double = session.last_click.is_some_and(|(t, (lx, ly))| {
                        now.duration_since(t) <= Duration::from_millis(360)
                            && (lx - ix).abs() <= 6
                            && (ly - iy).abs() <= 6
                    });
                    session.last_click = Some((now, (ix, iy)));
                    if is_double && sel.contains(ix, iy) {
                        should_copy_finish = true;
                    } else if sel.contains(ix, iy) {
                        session.drag = DragMode::MoveSelection {
                            start_pt: (ix, iy),
                            orig_rect: sel,
                        };
                    }
                }
            } else if sel.contains(ix, iy) {
                match session.tool {
                    ToolKind::StepNumber => {
                        let color = session.active_color();
                        let radius = session.step_radius();
                        session.doc.add_step_number(color, pt, radius);
                        rerender_annotations = true;
                    }
                    ToolKind::Text => {
                        session.text_anchor = Some(pt);
                        let (lw, lh) = surface.logical_size;
                        let ex = mx.clamp(8.0, (lw - 280.0).max(8.0));
                        let ey = my.clamp(8.0, (lh - 48.0).max(8.0));
                        surface.window.set_text_editor_x(ex);
                        surface.window.set_text_editor_y(ey);
                        surface.window.set_text_editor_value("".into());
                        surface.window.set_text_editor_visible(true);
                        focus_text = true;
                    }
                    tool => {
                        let color = session.active_color();
                        let stroke = session.stroke_width();
                        let kind = match tool {
                            ToolKind::Rect => AnnotationKind::Rect { start: pt, end: pt },
                            ToolKind::Ellipse => AnnotationKind::Ellipse { start: pt, end: pt },
                            ToolKind::Arrow => AnnotationKind::Arrow { start: pt, end: pt },
                            ToolKind::Brush => AnnotationKind::Brush { points: vec![pt] },
                            ToolKind::Highlighter => {
                                AnnotationKind::Highlighter { points: vec![pt] }
                            }
                            ToolKind::Mosaic => AnnotationKind::Mosaic {
                                start: pt,
                                end: pt,
                                style: session.mosaic_style,
                                strength: session.mosaic_strength(),
                            },
                            _ => return,
                        };
                        session.drag = DragMode::DrawAnnotation {
                            draft: Annotation {
                                id: 0,
                                color,
                                stroke_width: stroke,
                                kind,
                            },
                        };
                        rerender_annotations = true;
                    }
                }
            }
        }

        if should_copy_finish {
            self.overlay_copy_and_finish(surface_idx);
            return;
        }
        self.sync_overlay_surface(surface_idx, rerender_annotations);
        if focus_text
            && let Some(session) = self.state.borrow().screenshot.session.as_ref()
            && let Some(surface) = session.surfaces.get(surface_idx)
        {
            surface.window.invoke_focus_text_editor();
        }
    }

    pub(crate) fn overlay_pointer_released(
        &self,
        surface_idx: usize,
        button: i32,
        mx: f32,
        my: f32,
        win_w: f32,
        win_h: f32,
    ) {
        if button != 0 {
            return;
        }
        let mut rerender_annotations = false;
        {
            let mut state = self.state.borrow_mut();
            let Some(session) = state.screenshot.session.as_mut() else {
                return;
            };
            if session.active_surface != surface_idx {
                return;
            }
            let Some(surface) = session.surfaces.get(surface_idx) else {
                return;
            };
            let (ix, iy) = logical_to_physical(surface, mx, my, win_w, win_h);
            let drag = std::mem::replace(&mut session.drag, DragMode::None);
            match drag {
                DragMode::NewSelection {
                    anchor,
                    hover_fallback,
                } => {
                    let dragged = RectI::from_points(anchor.0, anchor.1, ix, iy);
                    if dragged.width < 6 && dragged.height < 6 {
                        session.selection = Some(hover_fallback);
                    } else {
                        session.selection = Some(RectI::new(
                            dragged.x,
                            dragged.y,
                            dragged.width.max(8),
                            dragged.height.max(8),
                        ));
                    }
                }
                DragMode::DrawAnnotation { draft } => {
                    let valid = match &draft.kind {
                        AnnotationKind::Rect { start, end }
                        | AnnotationKind::Ellipse { start, end }
                        | AnnotationKind::Arrow { start, end }
                        | AnnotationKind::Mosaic { start, end, .. } => {
                            start.distance_to(*end) >= 4.0
                        }
                        AnnotationKind::Brush { points }
                        | AnnotationKind::Highlighter { points } => !points.is_empty(),
                        _ => true,
                    };
                    if valid {
                        session.doc.add(draft.color, draft.stroke_width, draft.kind);
                    }
                    rerender_annotations = true;
                }
                DragMode::None
                | DragMode::MoveSelection { .. }
                | DragMode::ResizeSelection { .. }
                | DragMode::MoveAnnotation { .. } => {}
            }
        }
        self.sync_overlay_surface(surface_idx, rerender_annotations);
    }

    pub(crate) fn overlay_key_action(
        &self,
        surface_idx: usize,
        text: &str,
        ctrl: bool,
        shift: bool,
        _alt: bool,
    ) {
        use slint::platform::Key;
        let esc = char::from(Key::Escape).to_string();
        let ret = char::from(Key::Return).to_string();
        let del = char::from(Key::Delete).to_string();
        let back = char::from(Key::Backspace).to_string();
        let up = char::from(Key::UpArrow).to_string();
        let down = char::from(Key::DownArrow).to_string();
        let left = char::from(Key::LeftArrow).to_string();
        let right = char::from(Key::RightArrow).to_string();

        if text == esc {
            self.close_screenshot_overlay(true);
            return;
        }
        if text == ret {
            self.overlay_copy_and_finish(surface_idx);
            return;
        }
        if text == up || text == down || text == left || text == right {
            let (dx, dy) = if text == left {
                (-1, 0)
            } else if text == right {
                (1, 0)
            } else if text == up {
                (0, -1)
            } else {
                (0, 1)
            };
            self.nudge_selection(surface_idx, dx, dy, shift);
            return;
        }
        if ctrl && (text == "c" || text == "C") {
            self.overlay_copy_and_finish(surface_idx);
            return;
        }
        if ctrl && shift && (text == "s" || text == "S") {
            self.overlay_quick_save(surface_idx);
            return;
        }
        if ctrl && (text == "s" || text == "S") {
            self.overlay_save_as(surface_idx);
            return;
        }
        if ctrl && shift && (text == "z" || text == "Z") {
            self.overlay_redo(surface_idx);
            return;
        }
        if ctrl && (text == "z" || text == "Z") {
            self.overlay_undo(surface_idx);
            return;
        }
        if ctrl && (text == "y" || text == "Y") {
            self.overlay_redo(surface_idx);
            return;
        }
        if text == del || text == back {
            self.overlay_delete_annotation(surface_idx);
            return;
        }
        if !ctrl {
            match text {
                "c" | "C" => self.overlay_copy_cursor_color(surface_idx),
                "o" | "O" => self.overlay_run_ocr(surface_idx),
                "p" | "P" => self.overlay_pin_selection(surface_idx),
                "m" | "M" => self.overlay_save_to_memo(surface_idx),
                "1" => self.overlay_select_tool(surface_idx, 0),
                "2" => self.overlay_select_tool(surface_idx, 1),
                "3" => self.overlay_select_tool(surface_idx, 2),
                "4" => self.overlay_select_tool(surface_idx, 3),
                "5" => self.overlay_select_tool(surface_idx, 4),
                "6" => self.overlay_select_tool(surface_idx, 5),
                "7" => self.overlay_select_tool(surface_idx, 6),
                "8" => self.overlay_select_tool(surface_idx, 7),
                "9" => self.overlay_select_tool(surface_idx, 8),
                _ => {}
            }
        }
    }

    fn nudge_selection(&self, surface_idx: usize, dx: i32, dy: i32, resize: bool) {
        let changed = {
            let mut state = self.state.borrow_mut();
            let Some(session) = state.screenshot.session.as_mut() else {
                return;
            };
            let Some(surface) = session.surfaces.get(surface_idx) else {
                return;
            };
            let bounds = surface.bounds();
            if let Some(sel) = session.selection {
                let next = if resize {
                    RectI::new(
                        sel.x,
                        sel.y,
                        (sel.width as i32 + dx).clamp(8, (bounds.right() - sel.x).max(8)) as u32,
                        (sel.height as i32 + dy).clamp(8, (bounds.bottom() - sel.y).max(8)) as u32,
                    )
                } else {
                    sel.translate(dx, dy).clamp_within(bounds)
                };
                session.selection = Some(next);
                true
            } else {
                false
            }
        };
        if changed {
            self.sync_overlay_surface(surface_idx, true);
        }
    }

    fn overlay_copy_cursor_color(&self, surface_idx: usize) {
        let target = {
            let state = self.state.borrow();
            let Some(session) = state.screenshot.session.as_ref() else {
                return;
            };
            let Some(surface) = session.surfaces.get(surface_idx) else {
                return;
            };
            let Some((cx, cy)) = session.cursor else {
                return;
            };
            (
                surface.capture_offset.0 + cx,
                surface.capture_offset.1 + cy,
                surface.layout_size,
            )
        };
        // Temporarily hide overlay to sample the true live desktop pixel cleanly.
        self.close_screenshot_overlay(false);
        self.state.borrow_mut().screenshot.capture_in_flight = true;
        Timer::single_shot(Duration::from_millis(70), move || {
            with_controller(|controller| {
                controller.state.borrow_mut().screenshot.capture_in_flight = false;
                match toolbox_screenshot::capture_desktop() {
                    Ok(screen) => {
                        let (sx, sy) = (
                            screen.image.width() as f64 / f64::from(target.2.0.max(1)),
                            screen.image.height() as f64 / f64::from(target.2.1.max(1)),
                        );
                        let px_x = (f64::from(target.0) * sx).round() as i32;
                        let px_y = (f64::from(target.1) * sy).round() as i32;
                        if let Some(px) = screen.pixel_at(px_x, px_y) {
                            let hex = px.to_hex();
                            match toolbox_screenshot::copy_text_to_clipboard(&hex) {
                                Ok(()) => controller.say(messages::screenshot_color_copied(&hex)),
                                Err(err) => controller.error(err),
                            }
                        }
                    }
                    Err(err) => controller.error(err),
                }
                controller.schedule_unload();
            });
        });
    }

    pub(crate) fn overlay_select_tool(&self, surface_idx: usize, tool_index: i32) {
        {
            let mut state = self.state.borrow_mut();
            if let Some(session) = state.screenshot.session.as_mut() {
                session.tool = tool_from_index(tool_index);
                if session.tool != ToolKind::Select {
                    session.doc.select(None);
                }
            }
        }
        self.sync_overlay_surface(surface_idx, true);
    }

    pub(crate) fn overlay_select_color(&self, surface_idx: usize, color_index: i32) {
        {
            let mut state = self.state.borrow_mut();
            if let Some(session) = state.screenshot.session.as_mut() {
                let idx = (color_index.max(0) as usize).min(RgbaColor::PRESETS.len() - 1);
                session.color_index = idx;
                let color = session.active_color();
                session.doc.update_selected_color(color);
            }
        }
        self.sync_overlay_surface(surface_idx, true);
    }

    pub(crate) fn overlay_select_size(&self, surface_idx: usize, size_index: i32) {
        {
            let mut state = self.state.borrow_mut();
            if let Some(session) = state.screenshot.session.as_mut() {
                session.size_index = (size_index.max(0) as usize).min(2);
            }
        }
        self.sync_overlay_surface(surface_idx, false);
    }

    pub(crate) fn overlay_select_mosaic_style(&self, surface_idx: usize, style_index: i32) {
        {
            let mut state = self.state.borrow_mut();
            if let Some(session) = state.screenshot.session.as_mut() {
                session.mosaic_style = if style_index == 1 {
                    MosaicKind::GaussianBlur
                } else {
                    MosaicKind::Pixelate
                };
            }
        }
        self.sync_overlay_surface(surface_idx, false);
    }

    pub(crate) fn overlay_undo(&self, surface_idx: usize) {
        let changed = self
            .state
            .borrow_mut()
            .screenshot
            .session
            .as_mut()
            .is_some_and(|s| s.doc.undo());
        if changed {
            self.sync_overlay_surface(surface_idx, true);
        }
    }

    pub(crate) fn overlay_redo(&self, surface_idx: usize) {
        let changed = self
            .state
            .borrow_mut()
            .screenshot
            .session
            .as_mut()
            .is_some_and(|s| s.doc.redo());
        if changed {
            self.sync_overlay_surface(surface_idx, true);
        }
    }

    pub(crate) fn overlay_delete_annotation(&self, surface_idx: usize) {
        let changed = self
            .state
            .borrow_mut()
            .screenshot
            .session
            .as_mut()
            .is_some_and(|s| s.doc.delete_selected());
        if changed {
            self.sync_overlay_surface(surface_idx, true);
        }
    }

    pub(crate) fn overlay_commit_text(&self, surface_idx: usize, value: String) {
        {
            let mut state = self.state.borrow_mut();
            if let Some(session) = state.screenshot.session.as_mut() {
                commit_text_into_session(session, value);
            }
        }
        self.sync_overlay_surface(surface_idx, true);
        if let Some(session) = self.state.borrow().screenshot.session.as_ref()
            && let Some(surface) = session.surfaces.get(surface_idx)
        {
            surface.window.invoke_focus_canvas();
        }
    }

    pub(crate) fn overlay_cancel_text(&self, surface_idx: usize) {
        {
            let mut state = self.state.borrow_mut();
            if let Some(session) = state.screenshot.session.as_mut() {
                session.text_anchor = None;
                if let Some(surface) = session.surfaces.get(surface_idx) {
                    surface.window.set_text_editor_visible(false);
                    surface.window.set_text_editor_value("".into());
                    surface.window.invoke_focus_canvas();
                }
            }
        }
    }

    /// Hide the live transparent overlay, capture the real live desktop cleanly,
    /// composite all vector annotations (including real pixelation Mosaic & Gaussian Blur),
    /// and dispatch the requested output action.
    fn finalize_live_capture(&self, action: PendingAction) {
        let plan = {
            let mut state = self.state.borrow_mut();
            let Some(session) = state.screenshot.session.as_mut() else {
                return;
            };
            // Commit any pending text annotation before capturing.
            if session.text_anchor.is_some() {
                let pending_text = session
                    .surfaces
                    .get(session.active_surface)
                    .map(|s| s.window.get_text_editor_value().to_string())
                    .unwrap_or_default();
                commit_text_into_session(session, pending_text);
            }
            let Some(surface) = session.surfaces.get(session.active_surface) else {
                return;
            };
            let local_sel = session
                .selection
                .or(session.hover_rect)
                .unwrap_or_else(|| surface.bounds());
            let abs_sel = local_sel.translate(surface.capture_offset.0, surface.capture_offset.1);
            let screen_pos = (
                surface.screen_origin.0 + local_sel.x,
                surface.screen_origin.1 + local_sel.y,
            );
            let scale = surface.scale_factor;
            let layout_size = surface.layout_size;
            let restore_manager = session.restore_manager_after;

            // Translate annotations from local surface coords to full captured image coords.
            let mut doc = session.doc.clone();
            let (ox, oy) = (
                surface.capture_offset.0 as f32,
                surface.capture_offset.1 as f32,
            );
            if ox != 0.0 || oy != 0.0 {
                let mut shifted = AnnotationDoc::new();
                for mut item in doc.items().iter().cloned() {
                    item.translate(ox, oy);
                    shifted.add(item.color, item.stroke_width, item.kind);
                }
                doc = shifted;
            }
            (
                abs_sel,
                layout_size,
                screen_pos,
                scale,
                doc,
                restore_manager,
            )
        };

        // Hide overlay first so the captured pixels contain zero dim veil or handles.
        self.close_screenshot_overlay(false);
        self.state.borrow_mut().screenshot.capture_in_flight = true;

        let (abs_sel, layout_size, screen_pos, scale, doc, restore_manager) = plan;
        Timer::single_shot(Duration::from_millis(75), move || {
            with_controller(|controller| {
                controller.state.borrow_mut().screenshot.capture_in_flight = false;
                let screen = match toolbox_screenshot::capture_desktop() {
                    Ok(s) => s,
                    Err(err) => {
                        if restore_manager {
                            let _ = controller.show(toolbox_core::UiPage::Settings, false);
                        }
                        controller.error(err);
                        controller.schedule_unload();
                        return;
                    }
                };
                let (scaled_sel, scaled_doc) = rescale_selection_and_doc(
                    abs_sel,
                    &doc,
                    layout_size,
                    (screen.image.width(), screen.image.height()),
                );
                let cropped = render_export(&screen, scaled_sel, &scaled_doc, None);
                match action {
                    PendingAction::Copy => {
                        match toolbox_screenshot::copy_image_to_clipboard(&cropped) {
                            Ok(()) => {
                                if restore_manager {
                                    let _ = controller.show(toolbox_core::UiPage::Settings, false);
                                }
                                controller.say(messages::screenshot_copied());
                            }
                            Err(err) => controller.error(err),
                        }
                        controller.schedule_unload();
                    }
                    PendingAction::QuickSave => {
                        let (custom_dir, format) = {
                            let cfg = &controller.state.borrow().config.screenshot;
                            let fmt = match cfg.quick_save_format {
                                ScreenshotFormat::Png => ImageFormat::Png,
                                ScreenshotFormat::Jpeg => ImageFormat::Jpeg,
                            };
                            (cfg.quick_save_dir.clone(), fmt)
                        };
                        match toolbox_screenshot::quick_save_image(
                            &cropped,
                            custom_dir.as_deref(),
                            format,
                        ) {
                            Ok(path) => {
                                let _ = toolbox_screenshot::copy_image_to_clipboard(&cropped);
                                if restore_manager {
                                    let _ = controller.show(toolbox_core::UiPage::Settings, false);
                                }
                                controller.say(messages::screenshot_saved(path.display()));
                            }
                            Err(err) => controller.error(err),
                        }
                        controller.schedule_unload();
                    }
                    PendingAction::SaveAs => {
                        controller.open_save_as_dialog(cropped);
                    }
                    PendingAction::Pin => {
                        if let Err(err) =
                            controller.open_pin_window(cropped, Some(screen_pos), scale)
                        {
                            controller.error(err);
                        }
                        controller.schedule_unload();
                    }
                    PendingAction::SaveMemo => {
                        let title = format!(
                            "Screenshot {}",
                            toolbox_screenshot::io::local_timestamp_compact()
                        );
                        let tag = if matches!(controller.locale(), toolbox_i18n::Locale::ZhCn) {
                            "截图".to_owned()
                        } else {
                            "screenshot".to_owned()
                        };
                        match controller.save_rgba_to_memo(&cropped, title, vec![tag]) {
                            Ok(()) => {
                                if restore_manager {
                                    let _ =
                                        controller.show(toolbox_core::UiPage::MemosManager, false);
                                }
                            }
                            Err(err) => controller.error(err),
                        }
                        controller.schedule_unload();
                    }
                    PendingAction::Ocr => {
                        if let Err(err) = controller.open_ocr_popup(cropped, Some(screen_pos)) {
                            controller.error(err);
                        }
                        controller.schedule_unload();
                    }
                }
            });
        });
    }

    pub(crate) fn overlay_copy_and_finish(&self, _surface_idx: usize) {
        self.finalize_live_capture(PendingAction::Copy);
    }

    pub(crate) fn overlay_quick_save(&self, _surface_idx: usize) {
        self.finalize_live_capture(PendingAction::QuickSave);
    }

    pub(crate) fn overlay_save_as(&self, _surface_idx: usize) {
        self.finalize_live_capture(PendingAction::SaveAs);
    }

    pub(crate) fn overlay_pin_selection(&self, _surface_idx: usize) {
        self.finalize_live_capture(PendingAction::Pin);
    }

    pub(crate) fn overlay_save_to_memo(&self, _surface_idx: usize) {
        self.finalize_live_capture(PendingAction::SaveMemo);
    }

    pub(crate) fn overlay_run_ocr(&self, _surface_idx: usize) {
        self.finalize_live_capture(PendingAction::Ocr);
    }

    fn open_save_as_dialog(&self, img: image::RgbaImage) {
        let default_name = format!(
            "Screenshot_{}.png",
            toolbox_screenshot::io::local_timestamp_compact()
        );
        self.state.borrow_mut().dialog_open = true;
        self.ui().set_dialog_busy(true);
        let spawned = slint::spawn_local(async move {
            let handle = rfd::AsyncFileDialog::new()
                .add_filter("PNG", &["png"])
                .add_filter("JPEG", &["jpg", "jpeg"])
                .set_file_name(&default_name)
                .save_file()
                .await;
            with_controller(|controller| {
                controller.state.borrow_mut().dialog_open = false;
                controller.ui().set_dialog_busy(false);
                if let Some(file) = handle {
                    match toolbox_screenshot::save_image_to_path(&img, file.path()) {
                        Ok(path) => controller.say(messages::screenshot_saved(path.display())),
                        Err(err) => controller.error(err),
                    }
                }
                controller.schedule_unload();
            });
        });
        if spawned.is_err() {
            self.state.borrow_mut().dialog_open = false;
            self.ui().set_dialog_busy(false);
            self.schedule_unload();
        }
    }

    /// V2: Open standalone movable OCR & QR result window for `img`.
    pub(crate) fn open_ocr_popup(
        &self,
        img: image::RgbaImage,
        screen_pos: Option<(i32, i32)>,
    ) -> Result<(), String> {
        self.close_ocr_popup();
        let popup = OcrResultWindow::new().map_err(|e| e.to_string())?;
        self.apply_theme_to_ocr_popup(&popup);
        #[cfg(windows)]
        popup.set_platform_font_family("Microsoft YaHei UI".into());
        connect_ocr_popup_callbacks(&popup);

        let qr_results = toolbox_screenshot::decode_qr_codes(&img);
        if let Some(first_qr) = qr_results.first() {
            popup.set_qr_result_text(first_qr.content.clone().into());
            popup.set_qr_is_url(first_qr.is_url);
        }

        if let Some((px, py)) = screen_pos {
            popup
                .window()
                .set_position(slint::PhysicalPosition::new(px, py));
        }
        popup.show().map_err(|e| e.to_string())?;
        let configured = popup
            .window()
            .with_winit_window(|win| {
                win.set_window_level(winit::window::WindowLevel::AlwaysOnTop);
                #[cfg(windows)]
                {
                    use winit::platform::windows::WindowExtWindows;
                    win.set_skip_taskbar(true);
                }
                if let Some((px, py)) = screen_pos {
                    win.set_outer_position(winit::dpi::PhysicalPosition::new(px, py));
                }
                win.focus_window();
            })
            .is_some();
        if !configured {
            let weak = popup.as_weak();
            let _ = slint::spawn_local(async move {
                let Some(handle) = weak.upgrade() else {
                    return;
                };
                if let Ok(win) = handle.window().winit_window().await {
                    win.set_window_level(winit::window::WindowLevel::AlwaysOnTop);
                    #[cfg(windows)]
                    {
                        use winit::platform::windows::WindowExtWindows;
                        win.set_skip_taskbar(true);
                    }
                    if let Some((px, py)) = screen_pos {
                        win.set_outer_position(winit::dpi::PhysicalPosition::new(px, py));
                    }
                    win.focus_window();
                }
            });
        }
        popup.window().request_redraw();

        self.refresh_ocr_pack_statuses();
        let popup_models = popup_available_models();
        {
            let mut state = self.state.borrow_mut();
            let configured_model = state.config.screenshot.ocr_model;
            let (active_model, fell_back) = configured_model.resolve_for(Platform::current());
            state.screenshot.ocr_next_request_id += 1;
            let req_id = state.screenshot.ocr_next_request_id;
            state.screenshot.ocr_popup = Some(OcrPopupState {
                window: popup,
                image: img,
                request_id: req_id,
                qr_results,
                active_model,
                fallback_from: fell_back.then_some(configured_model),
                popup_models,
            });
        }

        self.sync_ocr_popup_models();
        self.dispatch_ocr_popup_work();
        Ok(())
    }

    fn refresh_ocr_pack_statuses(&self) {
        let root = toolbox_screenshot::default_models_root();
        let statuses: HashMap<OcrPackId, OcrPackStatus> =
            toolbox_screenshot::all_pack_statuses(&root)
                .into_iter()
                .map(|s| (s.pack, s))
                .collect();
        self.state.borrow_mut().screenshot.pack_statuses = statuses;
    }

    fn sync_ocr_popup_models(&self) {
        let locale = self.locale();
        let state = self.state.borrow();
        let Some(popup) = state.screenshot.ocr_popup.as_ref() else {
            return;
        };
        let labels: Vec<SharedString> = popup
            .popup_models
            .iter()
            .map(|&model| {
                let name = ocr_model_name(model, locale);
                let ready = match OcrPackId::from_model(model) {
                    Some(pack) => state
                        .screenshot
                        .pack_statuses
                        .get(&pack)
                        .is_some_and(|s| s.installed),
                    None => true,
                };
                if ready {
                    format!("{name} ✓").into()
                } else {
                    format!("{name} ↓").into()
                }
            })
            .collect();
        let selected_index = popup
            .popup_models
            .iter()
            .position(|&m| m == popup.active_model)
            .unwrap_or(0) as i32;
        popup
            .window
            .set_model_labels(ModelRc::new(VecModel::from(labels)));
        popup.window.set_selected_model_index(selected_index);
    }

    pub(crate) fn select_ocr_popup_model(&self, index: i32) {
        let changed = {
            let mut state = self.state.borrow_mut();
            let next_req = state.screenshot.ocr_next_request_id + 1;
            let Some(popup) = state.screenshot.ocr_popup.as_mut() else {
                return;
            };
            let Some(&model) = usize::try_from(index)
                .ok()
                .and_then(|i| popup.popup_models.get(i))
            else {
                return;
            };
            if popup.active_model == model {
                false
            } else {
                popup.active_model = model;
                popup.fallback_from = None;
                popup.request_id = next_req;
                state.screenshot.ocr_next_request_id = next_req;
                true
            }
        };
        if changed {
            self.refresh_ocr_pack_statuses();
            self.sync_ocr_popup_models();
            self.dispatch_ocr_popup_work();
        }
    }

    fn dispatch_ocr_popup_work(&self) {
        let locale = self.locale();
        let root = toolbox_screenshot::default_models_root();
        let snapshot = {
            let state = self.state.borrow();
            let Some(popup) = state.screenshot.ocr_popup.as_ref() else {
                return;
            };
            (
                popup.request_id,
                popup.image.clone(),
                popup.active_model,
                state.config.screenshot.ocr_doc_orientation,
                state.config.screenshot.ocr_textline_orientation,
                state.config.screenshot.ocr_system_language.clone(),
                state.screenshot.ocr_downloading,
                state.screenshot.ocr_downloading_packs.clone(),
                state.screenshot.ocr_download_percent,
            )
        };
        let (
            req_id,
            img,
            active_model,
            doc_ori,
            textline_ori,
            sys_lang,
            downloading,
            dl_packs,
            dl_pct,
        ) = snapshot;

        let model_name = ocr_model_name(active_model, locale);
        let missing = toolbox_screenshot::missing_packs(
            &root,
            active_model,
            doc_ori,
            textline_ori,
            Platform::current(),
        );
        if downloading && missing.iter().any(|p| dl_packs.contains(p)) {
            self.set_ocr_popup_ui(
                2,
                dl_pct,
                messages::ocr_downloading_named(model_name, dl_pct).render(locale),
                String::new(),
            );
            return;
        }
        if !missing.is_empty() {
            let total_missing_bytes: u64 = missing.iter().map(|p| p.expected_bytes()).sum();
            let size_label = format_bytes(total_missing_bytes);
            if let Some(popup) = self.state.borrow().screenshot.ocr_popup.as_ref() {
                popup.window.set_download_button_label(
                    messages::ocr_download_popup_action(model_name.clone(), size_label.clone())
                        .render(locale)
                        .into(),
                );
            }
            self.set_ocr_popup_ui(
                1,
                0,
                messages::ocr_model_required_named(model_name, size_label).render(locale),
                String::new(),
            );
            return;
        }
        self.set_ocr_popup_ui(
            3,
            0,
            messages::ocr_running_named(model_name).render(locale),
            String::new(),
        );
        self.send(Work::RunOcr {
            request_id: req_id,
            image: img,
            options: OcrRunOptions {
                model: active_model,
                doc_orientation: doc_ori,
                textline_orientation: textline_ori,
                system_language: sys_lang,
            },
        });
    }

    pub(crate) fn retry_ocr_popup(&self) {
        self.refresh_ocr_pack_statuses();
        let has_popup = {
            let mut state = self.state.borrow_mut();
            state.screenshot.ocr_next_request_id += 1;
            let req_id = state.screenshot.ocr_next_request_id;
            if let Some(popup) = state.screenshot.ocr_popup.as_mut() {
                popup.request_id = req_id;
                true
            } else {
                false
            }
        };
        if has_popup {
            self.sync_ocr_popup_models();
            self.dispatch_ocr_popup_work();
        }
    }

    pub(crate) fn close_ocr_popup(&self) {
        if let Some(popup) = self.state.borrow_mut().screenshot.ocr_popup.take() {
            let _ = popup.window.hide();
        }
        self.schedule_unload();
    }

    pub(crate) fn drag_ocr_popup(&self) {
        if let Some(popup) = self.state.borrow().screenshot.ocr_popup.as_ref() {
            popup.window.window().with_winit_window(|win| {
                let _ = win.drag_window();
            });
        }
    }

    pub(crate) fn ocr_popup_copy_text(&self, text: String) {
        if text.is_empty() {
            return;
        }
        match toolbox_screenshot::copy_text_to_clipboard(&text) {
            Ok(()) => {
                self.set_ocr_popup_status(messages::screenshot_text_copied().render(self.locale()))
            }
            Err(err) => self.set_ocr_popup_status(err),
        }
    }

    pub(crate) fn ocr_popup_copy_qr(&self) {
        let text = self
            .state
            .borrow()
            .screenshot
            .ocr_popup
            .as_ref()
            .and_then(|p| p.qr_results.first())
            .map(|q| q.content.clone());
        if let Some(text) = text {
            match toolbox_screenshot::copy_text_to_clipboard(&text) {
                Ok(()) => self
                    .set_ocr_popup_status(messages::screenshot_text_copied().render(self.locale())),
                Err(err) => self.set_ocr_popup_status(err),
            }
        }
    }

    pub(crate) fn ocr_popup_open_qr(&self) {
        let url = self
            .state
            .borrow()
            .screenshot
            .ocr_popup
            .as_ref()
            .and_then(|p| p.qr_results.first())
            .filter(|q| q.is_url)
            .map(|q| q.content.clone());
        if let Some(url) = url {
            self.send(Work::OpenTarget(url));
        }
    }

    fn set_ocr_popup_status(&self, status: String) {
        if let Some(popup) = self.state.borrow().screenshot.ocr_popup.as_ref() {
            popup.window.set_ocr_status_text(status.into());
        }
    }

    fn set_ocr_popup_ui(&self, ocr_state: i32, percent: i32, status: String, result_text: String) {
        if let Some(popup) = self.state.borrow().screenshot.ocr_popup.as_ref() {
            popup.window.set_ocr_state(ocr_state);
            popup.window.set_ocr_download_percent(percent);
            popup.window.set_ocr_status_text(status.into());
            if !result_text.is_empty() || ocr_state == 4 {
                popup.window.set_ocr_result_text(result_text.into());
            }
        }
    }

    pub(crate) fn select_setting_ocr_model(&self, model_id: &str) {
        let Some(model) = OcrModel::from_id(model_id) else {
            return;
        };
        if !model.is_available_here() {
            return;
        }
        let ui = self.ui();
        if ui.get_setting_screenshot_ocr_model().as_str() == model.id() {
            return;
        }
        ui.set_setting_screenshot_ocr_model(model.id().into());
        self.instant_setting_changed();
        self.sync_ocr_model_ui();
    }

    /// Download all missing packs required by the currently selected popup model
    /// (including enabled orientation classifiers) and auto-run OCR on completion.
    pub(crate) fn start_ocr_popup_download(&self) {
        let root = toolbox_screenshot::default_models_root();
        let missing = {
            let state = self.state.borrow();
            let Some(popup) = state.screenshot.ocr_popup.as_ref() else {
                return;
            };
            toolbox_screenshot::missing_packs(
                &root,
                popup.active_model,
                state.config.screenshot.ocr_doc_orientation,
                state.config.screenshot.ocr_textline_orientation,
                Platform::current(),
            )
        };
        if missing.is_empty() {
            self.retry_ocr_popup();
            return;
        }
        self.start_ocr_packs_download(missing, true);
    }

    /// Download a single pack triggered from Settings / Screenshot page.
    pub(crate) fn start_ocr_pack_download_by_id(&self, pack_id: &str) {
        let Some(pack) = OcrPackId::from_id(pack_id) else {
            return;
        };
        self.start_ocr_packs_download(vec![pack], false);
    }

    fn effective_ocr_mirror(&self) -> Option<String> {
        let draft = self.ui().get_setting_screenshot_ocr_mirror().to_string();
        let trimmed = draft.trim();
        if !trimmed.is_empty()
            && (trimmed.starts_with("https://") || trimmed.starts_with("http://"))
            && trimmed.len() <= 512
            && !trimmed.bytes().any(|b| b == 0 || b.is_ascii_control())
        {
            return Some(trimmed.to_owned());
        }
        self.state.borrow().config.screenshot.ocr_mirror.clone()
    }

    fn start_ocr_packs_download(&self, packs: Vec<OcrPackId>, auto_run_popup: bool) {
        if packs.is_empty() {
            return;
        }
        let mirror = self.effective_ocr_mirror();
        let cancel = {
            let mut state = self.state.borrow_mut();
            if state.screenshot.ocr_downloading {
                return;
            }
            let cancel = Arc::new(AtomicBool::new(false));
            state.screenshot.ocr_downloading = true;
            state.screenshot.ocr_downloading_packs = packs.clone();
            state.screenshot.ocr_downloading_current_pack = packs.first().copied();
            state.screenshot.ocr_download_percent = 0;
            state.screenshot.ocr_download_cancel = Some(cancel.clone());
            state.screenshot.ocr_download_auto_run = auto_run_popup;
            cancel
        };
        self.sync_ocr_model_ui();
        if auto_run_popup {
            let label = packs
                .first()
                .map(|&p| ocr_pack_display_name(p, self.locale()))
                .unwrap_or_default();
            self.set_ocr_popup_ui(
                2,
                0,
                messages::ocr_downloading_named(label, 0).render(self.locale()),
                String::new(),
            );
        }
        self.send(Work::DownloadOcrPacks {
            packs,
            mirror,
            cancel,
        });
    }

    pub(crate) fn cancel_ocr_model_download(&self) {
        if let Some(cancel) = self.state.borrow().screenshot.ocr_download_cancel.as_ref() {
            cancel.store(true, Ordering::Release);
        }
    }

    pub(crate) fn delete_ocr_pack_by_id(&self, pack_id: &str) {
        if self.state.borrow().screenshot.ocr_downloading {
            return;
        }
        let Some(pack) = OcrPackId::from_id(pack_id) else {
            return;
        };
        let root = toolbox_screenshot::default_models_root();
        match toolbox_screenshot::delete_pack(&root, pack) {
            Ok(()) => {
                self.refresh_ocr_pack_statuses();
                self.send(Work::UnloadOcrEngine(Some(pack)));
                self.sync_ocr_model_ui();
                self.say(messages::ocr_model_deleted());
            }
            Err(err) => self.error(err),
        }
    }

    pub(crate) fn sync_ocr_model_ui(&self) {
        let locale = self.locale();
        let ui = self.ui();
        let selected_model = OcrModel::from_id(&ui.get_setting_screenshot_ocr_model())
            .unwrap_or_else(|| self.state.borrow().config.screenshot.ocr_model);

        let (rows, any_downloading, show_sys_langs, sys_lang_labels, doc_ori, textline_ori) = {
            let state = self.state.borrow();
            let ss = &state.screenshot;
            let rows: Vec<OcrModelRow> = OcrModel::ALL
                .iter()
                .map(|&model| {
                    let available = model.is_available_here();
                    let selected = model == selected_model;
                    let name = ocr_model_name(model, locale);
                    let summary = ocr_model_desc(model, locale);
                    if let Some(pack) = OcrPackId::from_model(model) {
                        let st = ss.pack_statuses.get(&pack);
                        let installed = st.is_some_and(|s| s.installed);
                        let disk_bytes = st.map_or(0, |s| s.disk_bytes);
                        let expected_bytes = pack.expected_bytes();
                        let downloading =
                            ss.ocr_downloading && ss.ocr_downloading_packs.contains(&pack);
                        let percent = if downloading {
                            if ss.ocr_downloading_current_pack == Some(pack)
                                || ss.ocr_downloading_packs.len() == 1
                            {
                                ss.ocr_download_percent
                            } else {
                                0
                            }
                        } else {
                            0
                        };
                        let status = if downloading {
                            messages::ocr_downloading_named(name.clone(), percent).render(locale)
                        } else if installed {
                            messages::ocr_model_ready(format_bytes(disk_bytes)).render(locale)
                        } else {
                            messages::ocr_model_not_installed(format_bytes(expected_bytes))
                                .render(locale)
                        };
                        let action_label =
                            messages::ocr_download_action(format_bytes(expected_bytes))
                                .render(locale);
                        OcrModelRow {
                            id: model.id().into(),
                            name: name.into(),
                            summary: summary.into(),
                            status: status.into(),
                            action_label: action_label.into(),
                            selected,
                            available,
                            downloadable: true,
                            installed,
                            downloading,
                            percent,
                        }
                    } else {
                        let status = if available {
                            messages::ocr_model_system_ready().render(locale)
                        } else {
                            messages::ocr_model_system_unavailable().render(locale)
                        };
                        OcrModelRow {
                            id: model.id().into(),
                            name: name.into(),
                            summary: summary.into(),
                            status: status.into(),
                            action_label: "".into(),
                            selected,
                            available,
                            downloadable: false,
                            installed: available,
                            downloading: false,
                            percent: 0,
                        }
                    }
                })
                .collect();

            let show_sys_langs = cfg!(windows)
                && selected_model == OcrModel::SystemNative
                && ss.system_languages.len() > 1;
            let mut sys_lang_labels: Vec<SharedString> =
                vec![messages::ocr_system_language_auto().render(locale).into()];
            for lang in &ss.system_languages {
                sys_lang_labels.push(format!("{} ({})", lang.display_name, lang.tag).into());
            }

            let pack_tuple = |pack: OcrPackId| {
                let st = ss.pack_statuses.get(&pack);
                let installed = st.is_some_and(|s| s.installed);
                let disk_bytes = st.map_or(0, |s| s.disk_bytes);
                let expected = pack.expected_bytes();
                let downloading = ss.ocr_downloading && ss.ocr_downloading_packs.contains(&pack);
                let percent = if downloading {
                    ss.ocr_download_percent
                } else {
                    0
                };
                let status = if downloading {
                    messages::ocr_downloading(percent).render(locale)
                } else if installed {
                    messages::ocr_pack_ready_short(format_bytes(disk_bytes)).render(locale)
                } else {
                    messages::ocr_pack_not_installed_short(format_bytes(expected)).render(locale)
                };
                let action = messages::ocr_download_action(format_bytes(expected)).render(locale);
                (status, action, installed, downloading, percent)
            };

            (
                rows,
                ss.ocr_downloading,
                show_sys_langs,
                sys_lang_labels,
                pack_tuple(OcrPackId::DocOrientation),
                pack_tuple(OcrPackId::TextlineOrientation),
            )
        };

        ui.set_ocr_models(ModelRc::new(VecModel::from(rows)));
        ui.set_ocr_any_downloading(any_downloading);
        ui.set_ocr_show_system_languages(show_sys_langs);
        ui.set_ocr_system_language_labels(ModelRc::new(VecModel::from(sys_lang_labels)));

        ui.set_ocr_doc_ori_status(doc_ori.0.into());
        ui.set_ocr_doc_ori_action_label(doc_ori.1.into());
        ui.set_ocr_doc_ori_installed(doc_ori.2);
        ui.set_ocr_doc_ori_downloading(doc_ori.3);
        ui.set_ocr_doc_ori_percent(doc_ori.4);

        ui.set_ocr_textline_ori_status(textline_ori.0.into());
        ui.set_ocr_textline_ori_action_label(textline_ori.1.into());
        ui.set_ocr_textline_ori_installed(textline_ori.2);
        ui.set_ocr_textline_ori_downloading(textline_ori.3);
        ui.set_ocr_textline_ori_percent(textline_ori.4);

        self.sync_ocr_popup_models();
    }

    pub(crate) fn receive_ocr_download_progress(
        &self,
        pack: OcrPackId,
        percent: i32,
        file: String,
    ) {
        let clamped = percent.clamp(0, 100);
        let popup_matches = {
            let mut state = self.state.borrow_mut();
            state.screenshot.ocr_download_percent = clamped;
            state.screenshot.ocr_downloading_current_pack = Some(pack);
            state.screenshot.ocr_popup.as_ref().is_some_and(|p| {
                OcrPackId::from_model(p.active_model)
                    .is_some_and(|pk| state.screenshot.ocr_downloading_packs.contains(&pk))
                    || state.screenshot.ocr_download_auto_run
            })
        };
        self.sync_ocr_model_ui();
        if popup_matches {
            let name = ocr_pack_display_name(pack, self.locale());
            let status = format!(
                "{} ({})",
                messages::ocr_downloading_named(name, clamped).render(self.locale()),
                file
            );
            self.set_ocr_popup_ui(2, clamped, status, String::new());
        }
    }

    pub(crate) fn receive_ocr_download_done(
        &self,
        _packs: Vec<OcrPackId>,
        result: Result<Vec<OcrPackStatus>, String>,
    ) {
        let auto_run = {
            let mut state = self.state.borrow_mut();
            state.screenshot.ocr_downloading = false;
            state.screenshot.ocr_downloading_packs.clear();
            state.screenshot.ocr_downloading_current_pack = None;
            state.screenshot.ocr_download_cancel = None;
            let auto = state.screenshot.ocr_download_auto_run;
            state.screenshot.ocr_download_auto_run = false;
            auto
        };
        self.refresh_ocr_pack_statuses();
        self.sync_ocr_model_ui();
        match result {
            Ok(_) => {
                self.say(messages::ocr_model_downloaded());
                if auto_run {
                    self.retry_ocr_popup();
                }
            }
            Err(err) => {
                if auto_run && self.state.borrow().screenshot.ocr_popup.is_some() {
                    self.set_ocr_popup_ui(5, 0, err, String::new());
                } else {
                    self.error(err);
                }
            }
        }
        self.schedule_unload();
    }

    pub(crate) fn receive_ocr_result(&self, request_id: u64, result: Result<OcrOutput, String>) {
        let fallback_from = {
            let state = self.state.borrow();
            let Some(popup) = state.screenshot.ocr_popup.as_ref() else {
                return;
            };
            if popup.request_id != request_id {
                return;
            }
            popup.fallback_from
        };
        match result {
            Ok(output) => {
                let locale = self.locale();
                let model_name = ocr_model_name(output.used_model, locale);
                let count = output.blocks.len();
                let mut status = if count == 0 {
                    messages::ocr_no_text_found_with_model(model_name.clone()).render(locale)
                } else {
                    messages::ocr_blocks_found_with_model(count, model_name.clone()).render(locale)
                };
                if output.fell_back_from.is_some() || fallback_from.is_some() {
                    status
                        .push_str(&messages::ocr_linux_fallback_suffix(model_name).render(locale));
                }
                self.set_ocr_popup_ui(4, 100, status, output.full_text);
            }
            Err(err) => self.set_ocr_popup_ui(5, 0, err, String::new()),
        }
    }

    pub(crate) fn open_screenshot_save_dir(&self) {
        let configured = self.ui().get_setting_screenshot_save_dir().to_string();
        let trimmed = configured.trim();
        let dir = if trimmed.is_empty() {
            toolbox_screenshot::default_quick_save_dir()
        } else {
            std::path::PathBuf::from(trimmed)
        };
        if let Err(err) = std::fs::create_dir_all(&dir) {
            self.error(format!(
                "Cannot create save directory {}: {err}",
                dir.display()
            ));
            return;
        }
        self.send(Work::OpenTarget(dir.to_string_lossy().into_owned()));
    }
}

fn rescale_selection_and_doc(
    sel: RectI,
    doc: &AnnotationDoc,
    from_size: (u32, u32),
    to_size: (u32, u32),
) -> (RectI, AnnotationDoc) {
    if from_size == to_size || from_size.0 == 0 || from_size.1 == 0 {
        return (sel, doc.clone());
    }
    let sx = f64::from(to_size.0) / f64::from(from_size.0);
    let sy = f64::from(to_size.1) / f64::from(from_size.1);
    let left = (f64::from(sel.x) * sx).round() as i32;
    let top = (f64::from(sel.y) * sy).round() as i32;
    let right = (f64::from(sel.right()) * sx).round() as i32;
    let bottom = (f64::from(sel.bottom()) * sy).round() as i32;
    let scaled_sel = RectI::new(
        left,
        top,
        (right - left).max(1) as u32,
        (bottom - top).max(1) as u32,
    );

    let fsx = sx as f32;
    let fsy = sy as f32;
    let avg = (fsx + fsy) * 0.5;
    let mut scaled_doc = AnnotationDoc::new();
    for item in doc.items() {
        let kind = match &item.kind {
            AnnotationKind::Rect { start, end } => AnnotationKind::Rect {
                start: PointF::new(start.x * fsx, start.y * fsy),
                end: PointF::new(end.x * fsx, end.y * fsy),
            },
            AnnotationKind::Ellipse { start, end } => AnnotationKind::Ellipse {
                start: PointF::new(start.x * fsx, start.y * fsy),
                end: PointF::new(end.x * fsx, end.y * fsy),
            },
            AnnotationKind::Arrow { start, end } => AnnotationKind::Arrow {
                start: PointF::new(start.x * fsx, start.y * fsy),
                end: PointF::new(end.x * fsx, end.y * fsy),
            },
            AnnotationKind::Brush { points } => AnnotationKind::Brush {
                points: points
                    .iter()
                    .map(|p| PointF::new(p.x * fsx, p.y * fsy))
                    .collect(),
            },
            AnnotationKind::Highlighter { points } => AnnotationKind::Highlighter {
                points: points
                    .iter()
                    .map(|p| PointF::new(p.x * fsx, p.y * fsy))
                    .collect(),
            },
            AnnotationKind::Text {
                position,
                content,
                font_size,
            } => AnnotationKind::Text {
                position: PointF::new(position.x * fsx, position.y * fsy),
                content: content.clone(),
                font_size: font_size * avg,
            },
            AnnotationKind::Mosaic {
                start,
                end,
                style,
                strength,
            } => AnnotationKind::Mosaic {
                start: PointF::new(start.x * fsx, start.y * fsy),
                end: PointF::new(end.x * fsx, end.y * fsy),
                style: *style,
                strength: ((f64::from(*strength) * (sx + sy) * 0.5).round().max(4.0)) as u32,
            },
            AnnotationKind::StepNumber {
                center,
                number,
                radius,
            } => AnnotationKind::StepNumber {
                center: PointF::new(center.x * fsx, center.y * fsy),
                number: *number,
                radius: radius * avg,
            },
        };
        scaled_doc.add(item.color, item.stroke_width * avg, kind);
    }
    (scaled_sel, scaled_doc)
}

#[allow(clippy::too_many_arguments)]
fn apply_overlay_winit_window(
    win: &winit::window::Window,
    wayland: bool,
    screen_origin: (i32, i32),
    physical_size: (u32, u32),
    monitor_name: Option<&str>,
    monitor_index: Option<usize>,
    activate: bool,
    claimed_monitors: &mut Vec<winit::monitor::MonitorHandle>,
    mapping: &mut SurfaceMapping,
    effective_scale: &mut f32,
    logical_size: &mut (f32, f32),
) {
    win.set_window_level(winit::window::WindowLevel::AlwaysOnTop);
    #[cfg(windows)]
    {
        use winit::platform::windows::WindowExtWindows;
        win.set_skip_taskbar(true);
    }
    if wayland {
        let target_mon = find_winit_monitor(
            win,
            monitor_name,
            monitor_index,
            mapping.expected_logical_size,
            claimed_monitors,
        );
        if let Some(ref mon) = target_mon {
            claimed_monitors.push(mon.clone());
        }
        win.set_fullscreen(Some(winit::window::Fullscreen::Borderless(target_mon)));
    } else {
        win.set_resizable(true);
        win.set_outer_position(winit::dpi::PhysicalPosition::new(
            screen_origin.0,
            screen_origin.1,
        ));
        let _ = win.request_inner_size(winit::dpi::PhysicalSize::new(
            physical_size.0,
            physical_size.1,
        ));
        #[cfg(windows)]
        if let Some((actual_x, actual_y)) = force_windows_topmost_rect(
            win,
            screen_origin.0,
            screen_origin.1,
            physical_size.0 as i32,
            physical_size.1 as i32,
            activate,
        ) {
            mapping.window_origin_offset = (actual_x - screen_origin.0, actual_y - screen_origin.1);
        }
    }
    let scale = win.scale_factor().max(0.5) as f32;
    if !wayland {
        *effective_scale = scale;
        mapping.expected_logical_size = (
            physical_size.0 as f32 / scale,
            physical_size.1 as f32 / scale,
        );
    }
    let inner = win.inner_size();
    if inner.width > 10 && inner.height > 10 {
        *logical_size = (inner.width as f32 / scale, inner.height as f32 / scale);
    }
    if activate {
        win.focus_window();
    }
}

fn find_winit_monitor(
    win: &winit::window::Window,
    name: Option<&str>,
    index: Option<usize>,
    expected_logical_size: (f32, f32),
    claimed: &[winit::monitor::MonitorHandle],
) -> Option<winit::monitor::MonitorHandle> {
    let available: Vec<_> = win.available_monitors().collect();
    let unclaimed = |m: &&winit::monitor::MonitorHandle| !claimed.iter().any(|c| c == *m);

    if let Some(target_name) = name {
        if let Some(matched) = available
            .iter()
            .filter(unclaimed)
            .find(|m| m.name().as_deref() == Some(target_name))
        {
            return Some(matched.clone());
        }
        if let Some(matched) = available
            .iter()
            .filter(unclaimed)
            .find(|m| m.name().is_some_and(|n| n.contains(target_name)))
        {
            return Some(matched.clone());
        }
    }
    // Match by logical dimensions when connector names are unavailable or formatted differently.
    if let Some(matched) = available.iter().filter(unclaimed).find(|m| {
        let s = m.scale_factor().max(0.5) as f32;
        let sz = m.size();
        let lw = sz.width as f32 / s;
        let lh = sz.height as f32 / s;
        (lw - expected_logical_size.0).abs() <= 4.0 && (lh - expected_logical_size.1).abs() <= 4.0
    }) {
        return Some(matched.clone());
    }
    index
        .and_then(|i| available.get(i).filter(unclaimed).cloned())
        .or_else(|| available.iter().find(unclaimed).cloned())
        .or_else(|| win.current_monitor())
        .or_else(|| win.primary_monitor())
}

fn commit_text_into_session(session: &mut ScreenshotSession, value: String) {
    let anchor = session.text_anchor.take();
    if let Some(surface) = session.surfaces.get(session.active_surface) {
        surface.window.set_text_editor_visible(false);
        surface.window.set_text_editor_value("".into());
    }
    let trimmed = value.trim().to_owned();
    if let Some(position) = anchor
        && !trimmed.is_empty()
    {
        let color = session.active_color();
        let font_size = session.font_size();
        session.doc.add(
            color,
            2.0,
            AnnotationKind::Text {
                position,
                content: trimmed,
                font_size,
            },
        );
    }
}

fn connect_overlay_callbacks(overlay: &ScreenshotOverlayWindow) {
    overlay.on_pointer_moved(|idx, x, y, w, h| {
        with_controller(|c| c.overlay_pointer_moved(idx as usize, x, y, w, h));
    });
    overlay.on_pointer_pressed(|idx, btn, x, y, w, h| {
        with_controller(|c| c.overlay_pointer_pressed(idx as usize, btn, x, y, w, h));
    });
    overlay.on_pointer_released(|idx, btn, x, y, w, h| {
        with_controller(|c| c.overlay_pointer_released(idx as usize, btn, x, y, w, h));
    });
    overlay.on_key_action(|idx, text, ctrl, shift, alt| {
        with_controller(|c| c.overlay_key_action(idx as usize, &text, ctrl, shift, alt));
    });
    overlay.on_select_tool(|idx, tool| {
        with_controller(|c| c.overlay_select_tool(idx as usize, tool));
    });
    overlay.on_select_color(|idx, color| {
        with_controller(|c| c.overlay_select_color(idx as usize, color));
    });
    overlay.on_select_size(|idx, size| {
        with_controller(|c| c.overlay_select_size(idx as usize, size));
    });
    overlay.on_select_mosaic_style(|idx, style| {
        with_controller(|c| c.overlay_select_mosaic_style(idx as usize, style));
    });
    overlay.on_undo(|idx| with_controller(|c| c.overlay_undo(idx as usize)));
    overlay.on_redo(|idx| with_controller(|c| c.overlay_redo(idx as usize)));
    overlay.on_delete_annotation(|idx| {
        with_controller(|c| c.overlay_delete_annotation(idx as usize));
    });
    overlay.on_commit_text_editor(|idx, text| {
        with_controller(|c| c.overlay_commit_text(idx as usize, text.into()));
    });
    overlay.on_cancel_text_editor(|idx| {
        with_controller(|c| c.overlay_cancel_text(idx as usize));
    });
    overlay.on_run_ocr(|idx| with_controller(|c| c.overlay_run_ocr(idx as usize)));
    overlay.on_pin_selection(|idx| with_controller(|c| c.overlay_pin_selection(idx as usize)));
    overlay.on_save_to_memo(|idx| with_controller(|c| c.overlay_save_to_memo(idx as usize)));
    overlay.on_quick_save(|idx| with_controller(|c| c.overlay_quick_save(idx as usize)));
    overlay.on_save_as(|idx| with_controller(|c| c.overlay_save_as(idx as usize)));
    overlay.on_copy_and_finish(|idx| with_controller(|c| c.overlay_copy_and_finish(idx as usize)));
    overlay.on_cancel_overlay(|_idx| with_controller(|c| c.close_screenshot_overlay(true)));
    overlay.window().on_close_requested(|| {
        with_controller(|c| c.close_screenshot_overlay(true));
        slint::CloseRequestResponse::HideWindow
    });
}

fn connect_ocr_popup_callbacks(popup: &OcrResultWindow) {
    popup.on_drag_window(|| with_controller(Controller::drag_ocr_popup));
    popup.on_select_ocr_model(|idx| with_controller(|c| c.select_ocr_popup_model(idx)));
    popup.on_download_ocr_model(|| with_controller(Controller::start_ocr_popup_download));
    popup.on_cancel_ocr_download(|| with_controller(Controller::cancel_ocr_model_download));
    popup.on_retry_ocr(|| with_controller(Controller::retry_ocr_popup));
    popup.on_copy_ocr_text(|text| with_controller(|c| c.ocr_popup_copy_text(text.into())));
    popup.on_copy_qr_text(|| with_controller(Controller::ocr_popup_copy_qr));
    popup.on_open_qr_url(|| with_controller(Controller::ocr_popup_open_qr));
    popup.on_close_window(|| with_controller(Controller::close_ocr_popup));
    popup.window().on_close_requested(|| {
        with_controller(Controller::close_ocr_popup);
        slint::CloseRequestResponse::HideWindow
    });
}

#[cfg(windows)]
fn windows_window_origin(window: &winit::window::Window) -> Option<(i32, i32)> {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect;
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    if let Ok(handle) = window.window_handle()
        && let RawWindowHandle::Win32(win32) = handle.as_raw()
    {
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        if unsafe { GetWindowRect(win32.hwnd.get() as _, &mut rect) } != 0 {
            return Some((rect.left, rect.top));
        }
    }
    None
}

#[cfg(windows)]
fn force_windows_topmost_rect(
    window: &winit::window::Window,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    activate: bool,
) -> Option<(i32, i32)> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOSENDCHANGING, SWP_SHOWWINDOW, SetWindowPos,
    };
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    if let Ok(handle) = window.window_handle()
        && let RawWindowHandle::Win32(win32) = handle.as_raw()
    {
        let mut flags = SWP_NOSENDCHANGING | SWP_SHOWWINDOW;
        if !activate {
            flags |= SWP_NOACTIVATE;
        }
        unsafe {
            SetWindowPos(win32.hwnd.get() as _, HWND_TOPMOST, x, y, w, h, flags);
        }
        return windows_window_origin(window);
    }
    None
}

#[allow(dead_code)]
pub(crate) fn _ensure_event_import(_e: Option<Event>) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surface_mapping_does_not_distort_when_window_is_smaller_than_full_monitor() {
        // KWin 2560x1440 @ 1.25x (logical 2048x1152). Even if the overlay window is
        // temporarily clamped to work-area height (1106px) above a 46px panel, using
        // expected_logical_size preserves exact 1.25x pixel density without shifting up.
        let mapping = SurfaceMapping {
            physical_size: (2560, 1440),
            expected_logical_size: (2048.0, 1152.0),
            window_origin_offset: (0, 0),
        };
        assert_eq!(mapping.logical_to_physical(460.0, 143.0), (575, 179));
        let (lx, ly) = mapping.physical_to_logical(575, 179);
        assert!((lx - 460.0).abs() < 0.5);
        assert!((ly - 143.2).abs() < 0.5);
    }

    #[test]
    fn surface_mapping_compensates_for_non_zero_window_origin_offset() {
        // If OS shifts a borderless window 40 physical px down on a 2.0x monitor,
        // a window rect at physical y=200 maps to logical y=(200 - 40)/2 = 80.
        let mapping = SurfaceMapping {
            physical_size: (2880, 1800),
            expected_logical_size: (1440.0, 900.0),
            window_origin_offset: (0, 40),
        };
        assert_eq!(mapping.logical_to_physical(100.0, 80.0), (200, 200));
        assert_eq!(mapping.physical_to_logical(200, 200), (100.0, 80.0));
    }

    #[test]
    fn detect_window_in_surface_falls_back_to_cursor_monitor_not_whole_virtual_desktop() {
        let bounds = RectI::new(0, 0, 4800, 1800);
        let monitors = vec![
            RectI::new(0, 0, 1920, 1080),
            RectI::new(1920, 0, 2880, 1800),
        ];
        let windows = vec![WindowRect {
            title: "Editor".into(),
            rect: RectI::new(2000, 100, 1200, 900),
        }];

        // Inside window hits window.
        assert_eq!(
            detect_window_in_surface(bounds, &monitors, &windows, 2200, 300),
            (RectI::new(2000, 100, 1200, 900), true)
        );
        // Empty desktop on left monitor snaps to left monitor, not 4800x1800 virtual desktop.
        assert_eq!(
            detect_window_in_surface(bounds, &monitors, &windows, 500, 500),
            (RectI::new(0, 0, 1920, 1080), false)
        );
        // Empty desktop on right monitor snaps to right monitor.
        assert_eq!(
            detect_window_in_surface(bounds, &monitors, &windows, 4000, 1500),
            (RectI::new(1920, 0, 2880, 1800), false)
        );
    }

    #[test]
    fn rescale_selection_and_doc_aligns_layout_space_to_actual_capture_dimensions() {
        let mut doc = AnnotationDoc::new();
        doc.add(
            RgbaColor::RED,
            4.0,
            AnnotationKind::Rect {
                start: PointF::new(125.0, 250.0),
                end: PointF::new(625.0, 500.0),
            },
        );
        let (sel, scaled) = rescale_selection_and_doc(
            RectI::new(125, 250, 1000, 500),
            &doc,
            (5120, 1440),
            (4096, 1152),
        );
        assert_eq!(sel, RectI::new(100, 200, 800, 400));
        match &scaled.items()[0].kind {
            AnnotationKind::Rect { start, end } => {
                assert!((start.x - 100.0).abs() < 0.01);
                assert!((start.y - 200.0).abs() < 0.01);
                assert!((end.x - 500.0).abs() < 0.01);
                assert!((end.y - 400.0).abs() < 0.01);
            }
            other => panic!("unexpected kind: {other:?}"),
        }
    }
}
