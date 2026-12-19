//! Interactive multi-monitor screenshot overlay controller (V1),
//! vector annotation editor, color loupe, and V2 QR/Offline OCR integration.

use crate::{
    Controller, ScreenshotOverlayWindow, format_bytes, with_controller,
    worker::{Event, Work},
};
use slint::{
    ComponentHandle, Rgba8Pixel, SharedPixelBuffer, Timer,
    winit_030::{WinitWindowAccessor, winit},
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use toolbox_core::ScreenshotFormat;
use toolbox_i18n::messages;
use toolbox_screenshot::{
    Annotation, AnnotationDoc, AnnotationKind, CapturedScreen, ImageFormat, MosaicKind,
    OcrModelInfo, OcrOutput, OverlayRenderState, PointF, QrCodeResult, RectI, RegionSource,
    RgbaColor, ToolKind, detect_region_at, render_export, render_overlay_frame,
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

pub(crate) struct OverlaySurface {
    pub window: ScreenshotOverlayWindow,
    pub screen: CapturedScreen,
    pub monitor_name: Option<String>,
    pub monitor_index: Option<usize>,
    pub logical_size: (f32, f32),
}

pub(crate) struct ScreenshotSession {
    pub surfaces: Vec<OverlaySurface>,
    /// Index of the surface that currently holds the active selection/hover.
    pub active_surface: usize,
    pub hover_rect: Option<RectI>,
    pub hover_source: Option<RegionSource>,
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
    pub ocr_boxes: Vec<RectI>,
    pub ocr_request_id: u64,
    pub qr_results: Vec<QrCodeResult>,
    pub restore_manager_after: bool,
}

pub(crate) struct ScreenshotUiState {
    pub session: Option<ScreenshotSession>,
    pub ocr_model_info: OcrModelInfo,
    pub ocr_downloading: bool,
    pub ocr_download_percent: i32,
    pub ocr_download_cancel: Option<Arc<AtomicBool>>,
    pub ocr_download_auto_run: bool,
    pub ocr_next_request_id: u64,
}

impl Default for ScreenshotUiState {
    fn default() -> Self {
        let root = toolbox_screenshot::default_models_root();
        let ocr_model_info = toolbox_screenshot::model_status(&root);
        Self {
            session: None,
            ocr_model_info,
            ocr_downloading: false,
            ocr_download_percent: 0,
            ocr_download_cancel: None,
            ocr_download_auto_run: false,
            ocr_next_request_id: 1,
        }
    }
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

fn logical_to_image(
    surface: &OverlaySurface,
    mx: f32,
    my: f32,
    win_w: f32,
    win_h: f32,
) -> (i32, i32) {
    let iw = surface.screen.image.width().max(1) as f32;
    let ih = surface.screen.image.height().max(1) as f32;
    let lw = win_w.max(1.0);
    let lh = win_h.max(1.0);
    let x = ((mx * iw) / lw).round() as i32;
    let y = ((my * ih) / lh).round() as i32;
    (
        x.clamp(0, surface.screen.image.width().saturating_sub(1) as i32),
        y.clamp(0, surface.screen.image.height().saturating_sub(1) as i32),
    )
}

fn image_to_logical(surface: &OverlaySurface, ix: i32, iy: i32) -> (f32, f32) {
    let iw = surface.screen.image.width().max(1) as f32;
    let ih = surface.screen.image.height().max(1) as f32;
    let (lw, lh) = surface.logical_size;
    ((ix as f32) * lw / iw, (iy as f32) * lh / ih)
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
    /// Start an interactive screenshot capture session across all monitors.
    pub(crate) fn start_screenshot(&self, from_manager_button: bool) -> Result<(), String> {
        self.idle_timer.stop();
        // Close any existing overlay before capturing fresh pixels.
        self.close_screenshot_overlay(false);
        self.hide_launcher();

        let restore_manager_after = if from_manager_button && self.state.borrow().visible {
            let _ = self.ui().hide();
            self.state.borrow_mut().visible = false;
            true
        } else {
            false
        };

        if restore_manager_after {
            // Give the compositor one frame to unmap the manager window before freezing.
            Timer::single_shot(Duration::from_millis(140), move || {
                with_controller(|controller| {
                    if let Err(err) = controller.capture_and_open_overlay(true) {
                        let _ = controller.show(toolbox_core::UiPage::Settings, false);
                        controller.error(err);
                    }
                });
            });
            return Ok(());
        }

        self.capture_and_open_overlay(false)
    }

    fn capture_and_open_overlay(&self, restore_manager_after: bool) -> Result<(), String> {
        let screen = toolbox_screenshot::capture_desktop()?;
        let wayland = is_wayland_session();

        let slices: Vec<(CapturedScreen, Option<String>, Option<usize>)> =
            if wayland && screen.monitors.len() > 1 {
                screen
                    .monitors
                    .iter()
                    .enumerate()
                    .map(|(idx, monitor)| {
                        (
                            screen.crop_to_rect(monitor.rect),
                            (!monitor.name.is_empty()).then(|| monitor.name.clone()),
                            Some(idx),
                        )
                    })
                    .collect()
            } else {
                let first_name = screen
                    .monitors
                    .first()
                    .filter(|m| !m.name.is_empty())
                    .map(|m| m.name.clone());
                vec![(screen, first_name, None)]
            };

        let mut surfaces = Vec::with_capacity(slices.len());
        for (idx, (slice_screen, monitor_name, monitor_idx)) in slices.into_iter().enumerate() {
            let overlay = ScreenshotOverlayWindow::new().map_err(|e| e.to_string())?;
            #[cfg(windows)]
            overlay.set_platform_font_family("Microsoft YaHei UI".into());
            overlay.set_overlay_index(idx as i32);
            connect_overlay_callbacks(&overlay);

            let img_w = slice_screen.image.width();
            let img_h = slice_screen.image.height();
            let mon_scale = slice_screen
                .monitors
                .first()
                .map_or(1.0_f32, |m| m.scale_factor.max(0.5));
            let target_lw = (img_w as f32 / mon_scale).round().max(100.0);
            let target_lh = (img_h as f32 / mon_scale).round().max(100.0);
            // Set explicit logical window bounds BEFORE setting the HiDPI canvas image,
            // otherwise Slint uses the raw physical pixel count as the logical window size
            // and fractional-scaled displays zoom in by `mon_scale`.
            overlay.set_target_width(target_lw);
            overlay.set_target_height(target_lh);

            let init_frame = render_overlay_frame(
                &slice_screen,
                &OverlayRenderState {
                    hover_rect: None,
                    selection: None,
                    cursor: None,
                    show_loupe: false,
                    doc: &AnnotationDoc::default(),
                    draft_annotation: None,
                    ocr_boxes: &[],
                },
            );
            overlay.set_canvas_image(rgba_to_slint_image(&init_frame));
            overlay
                .window()
                .set_size(slint::LogicalSize::new(target_lw, target_lh));

            overlay.show().map_err(|e| e.to_string())?;

            let mut logical_size = (target_lw, target_lh);
            overlay.window().with_winit_window(|win| {
                win.set_window_level(winit::window::WindowLevel::AlwaysOnTop);
                #[cfg(windows)]
                {
                    use winit::platform::windows::WindowExtWindows;
                    win.set_skip_taskbar(true);
                }
                if wayland {
                    let target_mon = find_winit_monitor(win, monitor_name.as_deref(), monitor_idx);
                    win.set_fullscreen(Some(winit::window::Fullscreen::Borderless(target_mon)));
                } else {
                    win.set_resizable(true);
                    win.set_outer_position(winit::dpi::PhysicalPosition::new(
                        slice_screen.origin_x,
                        slice_screen.origin_y,
                    ));
                    let _ = win.request_inner_size(winit::dpi::PhysicalSize::new(img_w, img_h));
                    #[cfg(windows)]
                    force_windows_topmost_rect(
                        win,
                        slice_screen.origin_x,
                        slice_screen.origin_y,
                        img_w as i32,
                        img_h as i32,
                    );
                }
                let scale = win.scale_factor().max(0.5) as f32;
                let inner = win.inner_size();
                if inner.width > 10 && inner.height > 10 {
                    logical_size = (inner.width as f32 / scale, inner.height as f32 / scale);
                }
                win.focus_window();
            });
            if !wayland {
                overlay
                    .window()
                    .set_size(slint::PhysicalSize::new(img_w, img_h));
            }
            overlay.window().request_redraw();
            overlay.invoke_focus_canvas();

            surfaces.push(OverlaySurface {
                window: overlay,
                screen: slice_screen,
                monitor_name,
                monitor_index: monitor_idx,
                logical_size,
            });
        }

        // Re-apply Wayland fullscreen and refresh logical dimensions after winit maps the surfaces.
        Timer::single_shot(Duration::from_millis(30), move || {
            with_controller(|controller| {
                let mut state = controller.state.borrow_mut();
                if let Some(session) = state.screenshot.session.as_mut() {
                    for surface in &mut session.surfaces {
                        if wayland {
                            let mon_name = surface.monitor_name.as_deref();
                            let mon_idx = surface.monitor_index;
                            surface.window.window().with_winit_window(|win| {
                                let target_mon = find_winit_monitor(win, mon_name, mon_idx);
                                if win.fullscreen().is_none() {
                                    win.set_fullscreen(Some(
                                        winit::window::Fullscreen::Borderless(target_mon),
                                    ));
                                }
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
            hover_source: None,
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
            ocr_boxes: Vec::new(),
            ocr_request_id: 0,
            qr_results: Vec::new(),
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

    fn redraw_overlay_surface(&self, surface_idx: usize) {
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
        let cursor = if is_active { session.cursor } else { None };
        let show_loupe = is_active
            && (selection.is_none()
                || matches!(
                    session.drag,
                    DragMode::NewSelection { .. } | DragMode::ResizeSelection { .. }
                ));
        let draft = match &session.drag {
            DragMode::DrawAnnotation { draft } if is_active => Some(draft),
            _ => None,
        };
        let ocr_boxes: &[RectI] = if is_active { &session.ocr_boxes } else { &[] };

        let frame = render_overlay_frame(
            &surface.screen,
            &OverlayRenderState {
                hover_rect,
                selection,
                cursor,
                show_loupe,
                doc: &session.doc,
                draft_annotation: draft,
                ocr_boxes,
            },
        );
        surface.window.set_canvas_image(rgba_to_slint_image(&frame));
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

        // Dimension & region badge above selection or hover rect.
        let badge_rect = selection.or(hover_rect);
        if let Some(rect) = badge_rect {
            let (lx, ly) = image_to_logical(surface, rect.x, rect.y);
            let badge_y = if ly >= 30.0 { ly - 28.0 } else { ly + 6.0 };
            let badge_x = lx.clamp(6.0, (surface.logical_size.0 - 190.0).max(6.0));
            let label = if selection.is_some() {
                format!("{} × {}", rect.width, rect.height)
            } else {
                let tag = match &session.hover_source {
                    Some(RegionSource::ContentBlock) => {
                        messages::screenshot_region_block().render(locale)
                    }
                    Some(RegionSource::Window(_)) => {
                        messages::screenshot_region_window().render(locale)
                    }
                    _ => messages::screenshot_region_screen().render(locale),
                };
                format!("{} × {} · {}", rect.width, rect.height, tag)
            };
            surface.window.set_dim_badge_visible(true);
            surface.window.set_dim_badge_x(badge_x);
            surface.window.set_dim_badge_y(badge_y);
            surface.window.set_dim_badge_text(label.into());
        } else {
            surface.window.set_dim_badge_visible(false);
        }

        // Floating toolbar placement when selection is committed and not actively dragging box.
        let show_toolbar = selection.is_some()
            && !matches!(
                session.drag,
                DragMode::NewSelection { .. }
                    | DragMode::MoveSelection { .. }
                    | DragMode::ResizeSelection { .. }
            );
        if let (true, Some(sel)) = (show_toolbar, selection) {
            let (lw, lh) = surface.logical_size;
            let (sx1, sy1) = image_to_logical(surface, sel.x, sel.y);
            let (sx2, sy2) = image_to_logical(surface, sel.right(), sel.bottom());
            let est_tb_w = 720.0_f32.min(lw - 16.0);
            let tb_x = (sx2 - est_tb_w)
                .max(sx1)
                .clamp(8.0, (lw - est_tb_w - 8.0).max(8.0));
            let below_y = sy2 + 8.0;
            let above_y = sy1 - 48.0;
            let tb_y = if below_y + 84.0 <= lh {
                below_y
            } else if above_y >= 8.0 {
                above_y
            } else {
                (sy2 - 48.0).clamp(8.0, (lh - 48.0).max(8.0))
            };
            surface.window.set_toolbar_visible(true);
            surface.window.set_toolbar_x(tb_x);
            surface.window.set_toolbar_y(tb_y);

            let show_style = session.tool != ToolKind::Select;
            surface.window.set_stylebar_visible(show_style);
            if show_style {
                let sb_y = if tb_y + 44.0 + 36.0 <= lh {
                    tb_y + 44.0
                } else {
                    (tb_y - 38.0).max(8.0)
                };
                surface.window.set_stylebar_x(tb_x);
                surface.window.set_stylebar_y(sb_y);
            }
        } else {
            surface.window.set_toolbar_visible(false);
            surface.window.set_stylebar_visible(false);
        }
    }

    fn show_overlay_toast(&self, text: String, error: bool) {
        if let Some(session) = self.state.borrow().screenshot.session.as_ref()
            && let Some(surface) = session.surfaces.get(session.active_surface)
        {
            surface.window.set_toast_text(text.into());
            surface.window.set_toast_error(error);
        }
        Timer::single_shot(Duration::from_millis(2000), || {
            with_controller(|controller| {
                if let Some(session) = controller.state.borrow().screenshot.session.as_ref() {
                    for surface in &session.surfaces {
                        surface.window.set_toast_text("".into());
                    }
                }
            });
        });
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
            let (ix, iy) = logical_to_image(surface, mx, my, win_w, win_h);
            let bounds = surface.screen.bounds();

            // Allow seamless switching between monitors while hovering with no selection.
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

            match &mut session.drag {
                DragMode::None => {
                    if session.selection.is_none() {
                        let region = detect_region_at(&surface.screen, ix, iy, true);
                        session.hover_rect = Some(region.rect);
                        session.hover_source = Some(region.source);
                    } else {
                        // Avoid unnecessary full-screen re-render on pure hover when selection is fixed.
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
                }
                DragMode::ResizeSelection { handle, orig_rect } => {
                    session.selection =
                        Some(apply_resize_handle(*orig_rect, *handle, ix, iy, bounds));
                }
                DragMode::MoveAnnotation { last_pt } => {
                    let pt = PointF::new(ix as f32, iy as f32);
                    let dx = pt.x - last_pt.x;
                    let dy = pt.y - last_pt.y;
                    *last_pt = pt;
                    session.doc.translate_selected(dx, dy);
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
                }
            }
        }
        if let Some(prev) = need_redraw_prev {
            self.redraw_overlay_surface(prev);
        }
        self.redraw_overlay_surface(surface_idx);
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
        // Right button: two-stage exit (dismiss editor -> OCR panel -> selection -> overlay).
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
                    1 // redraw only
                } else if session
                    .surfaces
                    .get(session.active_surface)
                    .is_some_and(|s| s.window.get_ocr_panel_visible())
                {
                    if let Some(s) = session.surfaces.get(session.active_surface) {
                        s.window.set_ocr_panel_visible(false);
                    }
                    session.ocr_boxes.clear();
                    1
                } else if session.selection.is_some() {
                    session.selection = None;
                    session.drag = DragMode::None;
                    session.doc.clear();
                    session.ocr_boxes.clear();
                    session.qr_results.clear();
                    session.tool = ToolKind::Select;
                    1
                } else {
                    2 // close overlay
                }
            };
            if action == 2 {
                self.close_screenshot_overlay(true);
            } else {
                self.redraw_overlay_surface(surface_idx);
            }
            return;
        }

        if button != 0 {
            return;
        }

        let mut should_copy_finish = false;
        let mut focus_text = false;
        {
            let mut state = self.state.borrow_mut();
            let Some(session) = state.screenshot.session.as_mut() else {
                return;
            };
            // Commit any open text input before starting a new canvas click.
            if session.text_anchor.is_some() {
                let pending_text = session
                    .surfaces
                    .get(session.active_surface)
                    .map(|s| s.window.get_text_editor_value().to_string())
                    .unwrap_or_default();
                commit_text_into_session(session, pending_text);
            }
            let Some(surface) = session.surfaces.get_mut(surface_idx) else {
                return;
            };
            if win_w > 10.0 && win_h > 10.0 {
                surface.logical_size = (win_w, win_h);
            }
            let (ix, iy) = logical_to_image(surface, mx, my, win_w, win_h);
            session.cursor = Some((ix, iy));

            if session.selection.is_none() {
                session.active_surface = surface_idx;
                let hover_fallback = session
                    .hover_rect
                    .unwrap_or_else(|| detect_region_at(&surface.screen, ix, iy, true).rect);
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

            // 1. Always allow grabbing selection resize handles.
            if let Some(handle) = hit_resize_handle(sel, ix, iy) {
                session.drag = DragMode::ResizeSelection {
                    handle,
                    orig_rect: sel,
                };
                return;
            }

            let pt = PointF::new(ix as f32, iy as f32);

            // 2. Select/Move mode: vector annotation hit-test -> double-click copy -> move selection.
            if session.tool == ToolKind::Select {
                if let Some(hit_id) = session.doc.hit_test(pt, 8.0) {
                    session.doc.select(Some(hit_id));
                    session.doc.begin_mutation();
                    session.drag = DragMode::MoveAnnotation { last_pt: pt };
                } else {
                    session.doc.select(None);
                    // Detect double-click inside selection -> copy & finish!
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
                // Allow clicking an existing annotation even while another tool is selected
                // only when clicking StepNumber/Text? Keep drawing tools crisp: draw immediately.
                match session.tool {
                    ToolKind::StepNumber => {
                        let color = session.active_color();
                        let radius = session.step_radius();
                        session.doc.add_step_number(color, pt, radius);
                    }
                    ToolKind::Text => {
                        session.text_anchor = Some(pt);
                        let (lw, lh) = surface.logical_size;
                        let ex = mx.clamp(8.0, (lw - 290.0).max(8.0));
                        let ey = my.clamp(8.0, (lh - 50.0).max(8.0));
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
                    }
                }
            }
        }

        if should_copy_finish {
            self.overlay_copy_and_finish(surface_idx);
            return;
        }
        self.redraw_overlay_surface(surface_idx);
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
            let (ix, iy) = logical_to_image(surface, mx, my, win_w, win_h);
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
                }
                DragMode::None
                | DragMode::MoveSelection { .. }
                | DragMode::ResizeSelection { .. }
                | DragMode::MoveAnnotation { .. } => {}
            }
        }
        self.redraw_overlay_surface(surface_idx);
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

        if text == esc {
            let had_ocr = self
                .state
                .borrow()
                .screenshot
                .session
                .as_ref()
                .and_then(|s| s.surfaces.get(s.active_surface))
                .is_some_and(|s| s.window.get_ocr_panel_visible());
            if had_ocr {
                self.overlay_close_ocr_panel(surface_idx);
            } else {
                self.close_screenshot_overlay(true);
            }
            return;
        }
        if text == ret {
            self.overlay_copy_and_finish(surface_idx);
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

    fn overlay_copy_cursor_color(&self, surface_idx: usize) {
        let hex = {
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
            surface.screen.pixel_at(cx, cy).map(RgbaColor::to_hex)
        };
        if let Some(hex) = hex {
            match toolbox_screenshot::copy_text_to_clipboard(&hex) {
                Ok(()) => {
                    let msg = messages::screenshot_color_copied(&hex).render(self.locale());
                    self.show_overlay_toast(msg, false);
                }
                Err(err) => self.show_overlay_toast(err, true),
            }
        }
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
        self.redraw_overlay_surface(surface_idx);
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
        self.redraw_overlay_surface(surface_idx);
    }

    pub(crate) fn overlay_select_size(&self, surface_idx: usize, size_index: i32) {
        {
            let mut state = self.state.borrow_mut();
            if let Some(session) = state.screenshot.session.as_mut() {
                session.size_index = (size_index.max(0) as usize).min(2);
            }
        }
        self.redraw_overlay_surface(surface_idx);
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
        self.redraw_overlay_surface(surface_idx);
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
            self.redraw_overlay_surface(surface_idx);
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
            self.redraw_overlay_surface(surface_idx);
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
            self.redraw_overlay_surface(surface_idx);
        }
    }

    pub(crate) fn overlay_commit_text(&self, surface_idx: usize, value: String) {
        {
            let mut state = self.state.borrow_mut();
            if let Some(session) = state.screenshot.session.as_mut() {
                commit_text_into_session(session, value);
            }
        }
        self.redraw_overlay_surface(surface_idx);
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

    fn export_current_selection(&self) -> Option<(image::RgbaImage, RectI, (i32, i32), f32)> {
        let state = self.state.borrow();
        let session = state.screenshot.session.as_ref()?;
        let surface = session.surfaces.get(session.active_surface)?;
        let sel = session
            .selection
            .or(session.hover_rect)
            .unwrap_or_else(|| surface.screen.bounds());
        let img = render_export(&surface.screen, sel, &session.doc, None);
        let screen_pos = (
            surface.screen.origin_x + sel.x,
            surface.screen.origin_y + sel.y,
        );
        let scale = surface
            .screen
            .monitors
            .first()
            .map_or(1.0_f32, |m| m.scale_factor.max(0.5));
        Some((img, sel, screen_pos, scale))
    }

    pub(crate) fn overlay_copy_and_finish(&self, _surface_idx: usize) {
        let Some((img, _, _, _)) = self.export_current_selection() else {
            return;
        };
        match toolbox_screenshot::copy_image_to_clipboard(&img) {
            Ok(()) => {
                self.close_screenshot_overlay(true);
                self.say(messages::screenshot_copied());
            }
            Err(err) => self.show_overlay_toast(err, true),
        }
    }

    pub(crate) fn overlay_quick_save(&self, _surface_idx: usize) {
        let Some((img, _, _, _)) = self.export_current_selection() else {
            return;
        };
        let (custom_dir, format) = {
            let cfg = &self.state.borrow().config.screenshot;
            let fmt = match cfg.quick_save_format {
                ScreenshotFormat::Png => ImageFormat::Png,
                ScreenshotFormat::Jpeg => ImageFormat::Jpeg,
            };
            (cfg.quick_save_dir.clone(), fmt)
        };
        match toolbox_screenshot::quick_save_image(&img, custom_dir.as_deref(), format) {
            Ok(path) => {
                let _ = toolbox_screenshot::copy_image_to_clipboard(&img);
                self.close_screenshot_overlay(true);
                self.say(messages::screenshot_saved(path.display()));
            }
            Err(err) => self.show_overlay_toast(err, true),
        }
    }

    pub(crate) fn overlay_save_as(&self, _surface_idx: usize) {
        let Some((img, _, _, _)) = self.export_current_selection() else {
            return;
        };
        let default_name = format!(
            "Screenshot_{}.png",
            toolbox_screenshot::io::local_timestamp_compact()
        );
        // Close the always-on-top fullscreen overlay before spawning the OS save dialog
        // so the system file picker is never obscured behind the overlay.
        self.close_screenshot_overlay(false);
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

    /// V3: Pin the selected annotated image to an always-on-top floating window.
    pub(crate) fn overlay_pin_selection(&self, _surface_idx: usize) {
        let Some((img, _sel, screen_pos, scale)) = self.export_current_selection() else {
            return;
        };
        self.close_screenshot_overlay(false);
        if let Err(err) = self.open_pin_window(img, Some(screen_pos), scale) {
            self.error(err);
        }
    }

    /// V2: Run QR detection immediately and offline PP-OCRv6 in background.
    pub(crate) fn overlay_run_ocr(&self, surface_idx: usize) {
        let Some((img, sel, _, _)) = self.export_current_selection() else {
            return;
        };
        let qr_results = toolbox_screenshot::decode_qr_codes(&img);
        let root = toolbox_screenshot::default_models_root();
        let model_info = toolbox_screenshot::model_status(&root);

        let (request_id, downloading, dl_pct) = {
            let mut state = self.state.borrow_mut();
            state.screenshot.ocr_model_info = model_info.clone();
            state.screenshot.ocr_next_request_id += 1;
            let req_id = state.screenshot.ocr_next_request_id;
            if let Some(session) = state.screenshot.session.as_mut() {
                session.ocr_request_id = req_id;
                session.qr_results = qr_results.clone();
                session.ocr_boxes.clear();
                if let Some(surface) = session.surfaces.get(surface_idx) {
                    let (lw, lh) = surface.logical_size;
                    let (sx2, sy1) = image_to_logical(surface, sel.right(), sel.y);
                    let px = if sx2 + 372.0 <= lw {
                        sx2 + 10.0
                    } else {
                        (lw - 372.0).max(8.0)
                    };
                    let py = sy1.clamp(8.0, (lh - 316.0).max(8.0));
                    surface.window.set_ocr_panel_x(px);
                    surface.window.set_ocr_panel_y(py);
                    surface.window.set_ocr_panel_visible(true);
                    if let Some(first_qr) = qr_results.first() {
                        surface
                            .window
                            .set_qr_result_text(first_qr.content.clone().into());
                        surface.window.set_qr_is_url(first_qr.is_url);
                    } else {
                        surface.window.set_qr_result_text("".into());
                        surface.window.set_qr_is_url(false);
                    }
                }
            }
            (
                req_id,
                state.screenshot.ocr_downloading,
                state.screenshot.ocr_download_percent,
            )
        };

        let locale = self.locale();
        if downloading {
            self.set_overlay_ocr_ui(
                surface_idx,
                2,
                dl_pct,
                messages::ocr_downloading(dl_pct).render(locale),
                String::new(),
            );
            return;
        }
        if !model_info.installed {
            self.set_overlay_ocr_ui(
                surface_idx,
                1,
                0,
                messages::ocr_model_required().render(locale),
                String::new(),
            );
            return;
        }

        self.set_overlay_ocr_ui(
            surface_idx,
            3,
            0,
            messages::ocr_running().render(locale),
            String::new(),
        );
        self.send(Work::RunOcr {
            request_id,
            target: crate::worker::OcrTarget::Overlay(surface_idx),
            image: img,
        });
    }

    pub(crate) fn overlay_close_ocr_panel(&self, surface_idx: usize) {
        {
            let mut state = self.state.borrow_mut();
            if let Some(session) = state.screenshot.session.as_mut() {
                session.ocr_boxes.clear();
                if let Some(surface) = session.surfaces.get(surface_idx) {
                    surface.window.set_ocr_panel_visible(false);
                    surface.window.invoke_focus_canvas();
                }
            }
        }
        self.redraw_overlay_surface(surface_idx);
    }

    pub(crate) fn overlay_copy_ocr_text(&self, _surface_idx: usize, text: String) {
        if text.is_empty() {
            return;
        }
        match toolbox_screenshot::copy_text_to_clipboard(&text) {
            Ok(()) => self.show_overlay_toast(
                messages::screenshot_text_copied().render(self.locale()),
                false,
            ),
            Err(err) => self.show_overlay_toast(err, true),
        }
    }

    pub(crate) fn overlay_copy_qr_text(&self, _surface_idx: usize) {
        let text = self
            .state
            .borrow()
            .screenshot
            .session
            .as_ref()
            .and_then(|s| s.qr_results.first())
            .map(|qr| qr.content.clone());
        if let Some(text) = text {
            match toolbox_screenshot::copy_text_to_clipboard(&text) {
                Ok(()) => self.show_overlay_toast(
                    messages::screenshot_text_copied().render(self.locale()),
                    false,
                ),
                Err(err) => self.show_overlay_toast(err, true),
            }
        }
    }

    pub(crate) fn overlay_open_qr_url(&self, _surface_idx: usize) {
        let url = self
            .state
            .borrow()
            .screenshot
            .session
            .as_ref()
            .and_then(|s| s.qr_results.first())
            .filter(|qr| qr.is_url)
            .map(|qr| qr.content.clone());
        if let Some(url) = url {
            self.send(Work::OpenTarget(url));
        }
    }

    fn set_overlay_ocr_ui(
        &self,
        surface_idx: usize,
        ocr_state: i32,
        percent: i32,
        status: String,
        result_text: String,
    ) {
        if let Some(session) = self.state.borrow().screenshot.session.as_ref()
            && let Some(surface) = session.surfaces.get(surface_idx)
        {
            surface.window.set_ocr_state(ocr_state);
            surface.window.set_ocr_download_percent(percent);
            surface.window.set_ocr_status_text(status.into());
            if !result_text.is_empty() || ocr_state == 4 {
                surface.window.set_ocr_result_text(result_text.into());
            }
        }
    }

    /// Start downloading PP-OCRv6 offline models on demand (from Settings or Overlay).
    pub(crate) fn start_ocr_model_download(&self, auto_run_overlay: bool) {
        let mirror = {
            let mut state = self.state.borrow_mut();
            if state.screenshot.ocr_downloading {
                return;
            }
            let cancel = Arc::new(AtomicBool::new(false));
            state.screenshot.ocr_downloading = true;
            state.screenshot.ocr_download_percent = 0;
            state.screenshot.ocr_download_cancel = Some(cancel.clone());
            state.screenshot.ocr_download_auto_run = auto_run_overlay;
            let mirror = state.config.screenshot.ocr_mirror.clone();
            (cancel, mirror)
        };
        self.sync_ocr_model_ui();
        if auto_run_overlay
            && let Some(idx) = self
                .state
                .borrow()
                .screenshot
                .session
                .as_ref()
                .map(|s| s.active_surface)
        {
            self.set_overlay_ocr_ui(
                idx,
                2,
                0,
                messages::ocr_downloading(0).render(self.locale()),
                String::new(),
            );
        }
        self.send(Work::DownloadOcrModel {
            mirror: mirror.1,
            cancel: mirror.0,
        });
    }

    pub(crate) fn cancel_ocr_model_download(&self) {
        if let Some(cancel) = self.state.borrow().screenshot.ocr_download_cancel.as_ref() {
            cancel.store(true, Ordering::Release);
        }
    }

    pub(crate) fn delete_ocr_model(&self) {
        let root = toolbox_screenshot::default_models_root();
        match toolbox_screenshot::delete_models(&root) {
            Ok(()) => {
                self.state.borrow_mut().screenshot.ocr_model_info =
                    toolbox_screenshot::model_status(&root);
                self.send(Work::UnloadOcrEngine);
                self.sync_ocr_model_ui();
                self.say(messages::ocr_model_deleted());
            }
            Err(err) => self.error(err),
        }
    }

    pub(crate) fn sync_ocr_model_ui(&self) {
        let locale = self.locale();
        let ui = self.ui();
        let state = self.state.borrow();
        let ss = &state.screenshot;
        ui.set_ocr_model_installed(ss.ocr_model_info.installed);
        ui.set_ocr_model_downloading(ss.ocr_downloading);
        ui.set_ocr_model_percent(ss.ocr_download_percent);
        let status = if ss.ocr_downloading {
            messages::ocr_downloading(ss.ocr_download_percent).render(locale)
        } else if ss.ocr_model_info.installed {
            messages::ocr_model_ready(format_bytes(ss.ocr_model_info.disk_bytes)).render(locale)
        } else {
            messages::ocr_model_not_installed(format_bytes(ss.ocr_model_info.expected_bytes))
                .render(locale)
        };
        ui.set_ocr_model_status(status.into());
    }

    pub(crate) fn receive_ocr_download_progress(&self, percent: i32, file: String) {
        let active_idx = {
            let mut state = self.state.borrow_mut();
            state.screenshot.ocr_download_percent = percent.clamp(0, 100);
            state.screenshot.session.as_ref().map(|s| s.active_surface)
        };
        self.sync_ocr_model_ui();
        if let Some(idx) = active_idx {
            let status = format!(
                "{} ({})",
                messages::ocr_downloading(percent).render(self.locale()),
                file
            );
            self.set_overlay_ocr_ui(idx, 2, percent, status, String::new());
        }
    }

    pub(crate) fn receive_ocr_download_done(&self, result: Result<OcrModelInfo, String>) {
        let (auto_run, active_idx) = {
            let mut state = self.state.borrow_mut();
            state.screenshot.ocr_downloading = false;
            state.screenshot.ocr_download_cancel = None;
            let auto = state.screenshot.ocr_download_auto_run;
            state.screenshot.ocr_download_auto_run = false;
            if let Ok(info) = &result {
                state.screenshot.ocr_model_info = info.clone();
            }
            (
                auto,
                state.screenshot.session.as_ref().map(|s| s.active_surface),
            )
        };
        self.sync_ocr_model_ui();
        match result {
            Ok(_) => {
                self.say(messages::ocr_model_downloaded());
                if auto_run && let Some(idx) = active_idx {
                    self.overlay_run_ocr(idx);
                }
            }
            Err(err) => {
                if let Some(idx) = active_idx {
                    self.set_overlay_ocr_ui(idx, 5, 0, err.clone(), String::new());
                } else {
                    self.error(err);
                }
            }
        }
        self.schedule_unload();
    }

    pub(crate) fn receive_ocr_result(
        &self,
        request_id: u64,
        target: crate::worker::OcrTarget,
        result: Result<OcrOutput, String>,
    ) {
        match target {
            crate::worker::OcrTarget::Overlay(surface_idx) => {
                let is_current = self
                    .state
                    .borrow()
                    .screenshot
                    .session
                    .as_ref()
                    .is_some_and(|s| s.ocr_request_id == request_id);
                if !is_current {
                    return;
                }
                match result {
                    Ok(output) => {
                        let count = output.blocks.len();
                        if let Some(session) = self.state.borrow_mut().screenshot.session.as_mut() {
                            session.ocr_boxes = output.blocks.iter().map(|b| b.rect).collect();
                        }
                        let status = if count == 0 {
                            messages::ocr_no_text_found().render(self.locale())
                        } else {
                            messages::ocr_blocks_found(count).render(self.locale())
                        };
                        self.set_overlay_ocr_ui(surface_idx, 4, 100, status, output.full_text);
                        self.redraw_overlay_surface(surface_idx);
                    }
                    Err(err) => {
                        self.set_overlay_ocr_ui(surface_idx, 5, 0, err, String::new());
                    }
                }
            }
            crate::worker::OcrTarget::Pin(pin_id) => {
                self.receive_pin_ocr_result(pin_id, result);
            }
        }
    }
}

fn find_winit_monitor(
    win: &winit::window::Window,
    name: Option<&str>,
    index: Option<usize>,
) -> Option<winit::monitor::MonitorHandle> {
    if let Some(target_name) = name {
        if let Some(matched) = win
            .available_monitors()
            .find(|m| m.name().as_deref() == Some(target_name))
        {
            return Some(matched);
        }
        if let Some(matched) = win
            .available_monitors()
            .find(|m| m.name().is_some_and(|n| n.contains(target_name)))
        {
            return Some(matched);
        }
    }
    index
        .and_then(|i| win.available_monitors().nth(i))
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
    overlay.on_download_ocr_model(|_idx| {
        with_controller(|c| c.start_ocr_model_download(true));
    });
    overlay.on_cancel_ocr_download(|_idx| {
        with_controller(Controller::cancel_ocr_model_download);
    });
    overlay.on_copy_ocr_text(|idx, text| {
        with_controller(|c| c.overlay_copy_ocr_text(idx as usize, text.into()));
    });
    overlay.on_copy_qr_text(|idx| with_controller(|c| c.overlay_copy_qr_text(idx as usize)));
    overlay.on_open_qr_url(|idx| with_controller(|c| c.overlay_open_qr_url(idx as usize)));
    overlay.on_close_ocr_panel(|idx| with_controller(|c| c.overlay_close_ocr_panel(idx as usize)));
    overlay.on_pin_selection(|idx| with_controller(|c| c.overlay_pin_selection(idx as usize)));
    overlay.on_quick_save(|idx| with_controller(|c| c.overlay_quick_save(idx as usize)));
    overlay.on_save_as(|idx| with_controller(|c| c.overlay_save_as(idx as usize)));
    overlay.on_copy_and_finish(|idx| with_controller(|c| c.overlay_copy_and_finish(idx as usize)));
    overlay.on_cancel_overlay(|_idx| with_controller(|c| c.close_screenshot_overlay(true)));
    overlay.window().on_close_requested(|| {
        with_controller(|c| c.close_screenshot_overlay(true));
        slint::CloseRequestResponse::HideWindow
    });
}

#[cfg(windows)]
fn force_windows_topmost_rect(window: &winit::window::Window, x: i32, y: i32, w: i32, h: i32) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{HWND_TOPMOST, SWP_SHOWWINDOW, SetWindowPos};
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    if let Ok(handle) = window.window_handle()
        && let RawWindowHandle::Win32(win32) = handle.as_raw()
    {
        unsafe {
            SetWindowPos(
                win32.hwnd.get() as _,
                HWND_TOPMOST,
                x,
                y,
                w,
                h,
                SWP_SHOWWINDOW,
            );
        }
    }
}

#[allow(dead_code)]
pub(crate) fn _ensure_event_import(_e: Option<Event>) {}
