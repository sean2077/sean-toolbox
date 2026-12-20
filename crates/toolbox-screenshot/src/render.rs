//! Pure-Rust 2D software renderer and compositor for screenshot overlays,
//! vector annotations, pixelation/blur redaction, and pixel loupe magnifier.

use crate::model::{
    Annotation, AnnotationDoc, AnnotationKind, CapturedScreen, MosaicKind, RectI, RgbaColor,
};
use ab_glyph::{Font, FontArc, PxScale, ScaleFont};
use std::sync::OnceLock;
use tiny_skia::{
    BlendMode, Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, PixmapMut, Rect,
    Stroke, Transform,
};

static SYSTEM_FONT: OnceLock<Option<FontArc>> = OnceLock::new();

fn load_system_font() -> Option<&'static FontArc> {
    SYSTEM_FONT
        .get_or_init(|| {
            let mut db = fontdb::Database::new();
            db.load_system_fonts();
            // Prefer crisp CJK-capable sans-serif fonts so Chinese + English + code render cleanly.
            let preferred_families = [
                "Noto Sans CJK SC",
                "Noto Sans SC",
                "Source Han Sans SC",
                "WenQuanYi Micro Hei",
                "Microsoft YaHei UI",
                "Microsoft YaHei",
                "PingFang SC",
                "Hiragino Sans GB",
                "Segoe UI",
                "DejaVu Sans",
                "Liberation Sans",
                "Arial",
            ];
            for family in preferred_families {
                let query = fontdb::Query {
                    families: &[fontdb::Family::Name(family)],
                    ..Default::default()
                };
                if let Some(id) = db.query(&query)
                    && let Some(font) = font_from_face(&db, id)
                {
                    return Some(font);
                }
            }
            let fallback = fontdb::Query {
                families: &[fontdb::Family::SansSerif],
                ..Default::default()
            };
            if let Some(id) = db.query(&fallback)
                && let Some(font) = font_from_face(&db, id)
            {
                return Some(font);
            }
            db.faces()
                .next()
                .and_then(|face| font_from_face(&db, face.id))
        })
        .as_ref()
}

fn font_from_face(db: &fontdb::Database, id: fontdb::ID) -> Option<FontArc> {
    let mut loaded = None;
    db.with_face_data(id, |data, index| {
        if let Ok(font) = FontArc::try_from_vec(data.to_vec()) {
            let _ = index;
            loaded = Some(font);
        }
    });
    loaded
}

/// Render the final cropped screenshot with all annotations baked in.
pub fn render_export(
    screen: &CapturedScreen,
    selection: RectI,
    doc: &AnnotationDoc,
    preview: Option<&Annotation>,
) -> image::RgbaImage {
    let bounds = screen.bounds();
    let crop_rect = selection.intersect(bounds).unwrap_or(bounds);
    if crop_rect.is_empty() {
        return image::RgbaImage::new(1, 1);
    }
    let mut canvas = image::imageops::crop_imm(
        &screen.image,
        crop_rect.x as u32,
        crop_rect.y as u32,
        crop_rect.width,
        crop_rect.height,
    )
    .to_image();

    let offset_x = -crop_rect.x as f32;
    let offset_y = -crop_rect.y as f32;

    for item in doc.items() {
        draw_annotation(&mut canvas, item, offset_x, offset_y);
    }
    if let Some(item) = preview {
        draw_annotation(&mut canvas, item, offset_x, offset_y);
    }
    canvas
}

/// Render all vector annotations (plus selected-item dashed outline) onto a
/// transparent RGBA buffer (`[0, 0, 0, 0]`) for a live non-frozen transparent
/// overlay. Mosaic/Blur items display a crisp frosted-checker redaction preview
/// on the live overlay and bake real pixelation/Gaussian blur upon capture.
pub fn render_annotations_layer(
    width: u32,
    height: u32,
    offset_x: f32,
    offset_y: f32,
    doc: &AnnotationDoc,
    draft: Option<&Annotation>,
) -> image::RgbaImage {
    let mut canvas =
        image::RgbaImage::from_pixel(width.max(1), height.max(1), image::Rgba([0, 0, 0, 0]));
    for item in doc.items() {
        draw_live_annotation(&mut canvas, item, offset_x, offset_y);
    }
    if let Some(item) = draft {
        draw_live_annotation(&mut canvas, item, offset_x, offset_y);
    }
    if let Some(selected_item) = doc.selected() {
        let bbox = selected_item
            .bounding_box()
            .translate(offset_x.round() as i32, offset_y.round() as i32);
        draw_dashed_rect(&mut canvas, bbox, RgbaColor::rgb(56, 189, 248));
    }
    canvas
}

fn draw_live_annotation(canvas: &mut image::RgbaImage, item: &Annotation, ox: f32, oy: f32) {
    match &item.kind {
        AnnotationKind::Mosaic {
            start,
            end,
            style,
            strength,
        } => {
            let rect = RectI::from_points(
                (start.x + ox).floor() as i32,
                (start.y + oy).floor() as i32,
                (end.x + ox).ceil() as i32,
                (end.y + oy).ceil() as i32,
            );
            draw_live_redaction_preview(canvas, rect, *style, (*strength).clamp(6, 24));
        }
        _ => draw_annotation(canvas, item, ox, oy),
    }
}

fn draw_live_redaction_preview(
    canvas: &mut image::RgbaImage,
    rect: RectI,
    style: MosaicKind,
    cell: u32,
) {
    let bounds = RectI::new(0, 0, canvas.width(), canvas.height());
    let Some(area) = rect.intersect(bounds) else {
        return;
    };
    match style {
        MosaicKind::Pixelate => {
            let step = cell.max(6) as i32;
            for y in area.y..area.bottom() {
                for x in area.x..area.right() {
                    let even = (((x - area.x) / step) + ((y - area.y) / step)) % 2 == 0;
                    let px = if even {
                        image::Rgba([226, 232, 240, 175])
                    } else {
                        image::Rgba([148, 163, 184, 175])
                    };
                    canvas.put_pixel(x as u32, y as u32, px);
                }
            }
        }
        MosaicKind::GaussianBlur => {
            for y in area.y..area.bottom() {
                for x in area.x..area.right() {
                    canvas.put_pixel(x as u32, y as u32, image::Rgba([203, 213, 225, 165]));
                }
            }
        }
    }
    draw_rect_outline(canvas, area, RgbaColor::rgba(148, 163, 184, 220), 1);
}

/// Parameters for rendering an interactive full-screen overlay frame.
pub struct OverlayRenderState<'a> {
    pub hover_rect: Option<RectI>,
    pub selection: Option<RectI>,
    pub cursor: Option<(i32, i32)>,
    pub show_loupe: bool,
    pub doc: &'a AnnotationDoc,
    pub draft_annotation: Option<&'a Annotation>,
    pub ocr_boxes: &'a [RectI],
}

/// Composite an interactive overlay frame into a freshly allocated RGBA buffer
/// matching `screen.image`'s dimensions.
pub fn render_overlay_frame(
    screen: &CapturedScreen,
    state: &OverlayRenderState<'_>,
) -> image::RgbaImage {
    let w = screen.image.width();
    let h = screen.image.height();
    let mut frame = screen.image.clone();

    let active_rect = state.selection.or(state.hover_rect);

    // 1. Dim everything outside the active selection / smart hover region.
    apply_dim_veil(&mut frame, active_rect);

    // 2. Render vector annotations clipped to the selection (when present).
    if let Some(sel) = state.selection {
        let clipped = sel.intersect(screen.bounds());
        if let Some(sel_rect) = clipped {
            let mut region = image::imageops::crop_imm(
                &screen.image,
                sel_rect.x as u32,
                sel_rect.y as u32,
                sel_rect.width,
                sel_rect.height,
            )
            .to_image();
            let ox = -sel_rect.x as f32;
            let oy = -sel_rect.y as f32;
            for item in state.doc.items() {
                draw_annotation(&mut region, item, ox, oy);
            }
            if let Some(draft) = state.draft_annotation {
                draw_annotation(&mut region, draft, ox, oy);
            }
            // Blit annotated selection back into full overlay frame.
            blit_subimage(&mut frame, &region, sel_rect.x as u32, sel_rect.y as u32);
        }
    }

    // 3. Draw OCR detected box highlights inside selection.
    if let Some(sel) = state.selection
        && !state.ocr_boxes.is_empty()
    {
        for box_rect in state.ocr_boxes {
            let global = box_rect.translate(sel.x, sel.y);
            draw_filled_rect_alpha(&mut frame, global, RgbaColor::rgba(59, 130, 246, 52));
            draw_rect_outline(&mut frame, global, RgbaColor::rgba(59, 130, 246, 210), 1);
        }
    }

    // 4. Draw selected vector annotation bounding box indicator.
    if let Some(selected_item) = state.doc.selected() {
        let bbox = selected_item.bounding_box();
        draw_dashed_rect(&mut frame, bbox, RgbaColor::rgb(56, 189, 248));
    }

    // 5. Draw selection border + 8 resize handles (or smart-hover highlight).
    if let Some(sel) = state.selection {
        draw_rect_outline(&mut frame, sel, RgbaColor::rgb(37, 150, 255), 2);
        draw_resize_handles(&mut frame, sel);
    } else if let Some(hover) = state.hover_rect {
        draw_rect_outline(&mut frame, hover, RgbaColor::rgb(37, 150, 255), 3);
    }

    // 6. Draw pixel loupe magnifier + color preview during hover/initial selection.
    if state.show_loupe
        && let Some((cx, cy)) = state.cursor
        && cx >= 0
        && cy >= 0
        && (cx as u32) < w
        && (cy as u32) < h
    {
        draw_pixel_loupe(&mut frame, &screen.image, cx, cy, state.selection);
    }

    frame
}

fn apply_dim_veil(frame: &mut image::RgbaImage, clear_rect: Option<RectI>) {
    let w = frame.width() as i32;
    let h = frame.height() as i32;
    let clear = clear_rect.unwrap_or(RectI::new(0, 0, 0, 0));
    let cl = clear.x.clamp(0, w) as usize;
    let cr = clear.right().clamp(0, w) as usize;
    let ct = clear.y.clamp(0, h) as usize;
    let cb = clear.bottom().clamp(0, h) as usize;
    let row_bytes = (w as usize) * 4;
    let buf = frame.as_mut();

    for y in 0..(h as usize) {
        let row = &mut buf[y * row_bytes..(y + 1) * row_bytes];
        if y < ct || y >= cb || cl >= cr {
            dim_slice(row);
        } else {
            if cl > 0 {
                dim_slice(&mut row[..cl * 4]);
            }
            if cr < w as usize {
                dim_slice(&mut row[cr * 4..]);
            }
        }
    }
}

#[inline]
fn dim_slice(bytes: &mut [u8]) {
    // Darken by ~45% (multiply RGB by 140/256 ≈ 0.55) without floating point.
    for px in bytes.as_chunks_mut::<4>().0 {
        px[0] = ((u16::from(px[0]) * 140) >> 8) as u8;
        px[1] = ((u16::from(px[1]) * 140) >> 8) as u8;
        px[2] = ((u16::from(px[2]) * 140) >> 8) as u8;
    }
}

fn blit_subimage(dst: &mut image::RgbaImage, src: &image::RgbaImage, dx: u32, dy: u32) {
    let dw = dst.width() as usize;
    let dh = dst.height() as usize;
    let sw = src.width() as usize;
    let sh = src.height() as usize;
    let dst_raw = dst.as_mut();
    let src_raw = src.as_raw();
    for y in 0..sh {
        let dst_y = dy as usize + y;
        if dst_y >= dh {
            break;
        }
        let copy_w = sw.min(dw.saturating_sub(dx as usize));
        let dst_off = (dst_y * dw + dx as usize) * 4;
        let src_off = (y * sw) * 4;
        dst_raw[dst_off..dst_off + copy_w * 4]
            .copy_from_slice(&src_raw[src_off..src_off + copy_w * 4]);
    }
}

/// Draw a single vector annotation onto `canvas`, offsetting coordinates by `(ox, oy)`.
pub fn draw_annotation(canvas: &mut image::RgbaImage, item: &Annotation, ox: f32, oy: f32) {
    match &item.kind {
        AnnotationKind::Mosaic {
            start,
            end,
            style,
            strength,
        } => {
            let rect = RectI::from_points(
                (start.x + ox).floor() as i32,
                (start.y + oy).floor() as i32,
                (end.x + ox).ceil() as i32,
                (end.y + oy).ceil() as i32,
            );
            match style {
                MosaicKind::Pixelate => apply_mosaic(canvas, rect, (*strength).clamp(4, 32)),
                MosaicKind::GaussianBlur => apply_box_blur(canvas, rect, (*strength).clamp(3, 24)),
            }
        }
        AnnotationKind::Text {
            position,
            content,
            font_size,
        } => {
            draw_text_annotation(
                canvas,
                position.x + ox,
                position.y + oy,
                content,
                *font_size,
                item.color,
            );
        }
        AnnotationKind::StepNumber {
            center,
            number,
            radius,
        } => {
            draw_step_badge(
                canvas,
                center.x + ox,
                center.y + oy,
                *number,
                *radius,
                item.color,
            );
        }
        _ => {
            // Use tiny-skia for crisp anti-aliased vector geometry.
            draw_skia_vector(canvas, item, ox, oy);
        }
    }
}

fn draw_skia_vector(canvas: &mut image::RgbaImage, item: &Annotation, ox: f32, oy: f32) {
    let w = canvas.width();
    let h = canvas.height();
    if w == 0 || h == 0 {
        return;
    }
    let Some(mut pixmap) = PixmapMut::from_bytes(canvas.as_mut(), w, h) else {
        return;
    };
    let mut paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };

    match &item.kind {
        AnnotationKind::Rect { start, end } => {
            let x = (start.x + ox).min(end.x + ox);
            let y = (start.y + oy).min(end.y + oy);
            let rw = (end.x - start.x).abs().max(1.0);
            let rh = (end.y - start.y).abs().max(1.0);
            let Some(rect) = Rect::from_xywh(x, y, rw, rh) else {
                return;
            };
            let path = PathBuilder::from_rect(rect);
            paint.set_color(to_skia_color(item.color));
            let stroke = Stroke {
                width: item.stroke_width.max(1.0),
                line_join: LineJoin::Round,
                ..Stroke::default()
            };
            pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
        }
        AnnotationKind::Ellipse { start, end } => {
            let x = (start.x + ox).min(end.x + ox);
            let y = (start.y + oy).min(end.y + oy);
            let rw = (end.x - start.x).abs().max(1.0);
            let rh = (end.y - start.y).abs().max(1.0);
            let Some(rect) = Rect::from_xywh(x, y, rw, rh) else {
                return;
            };
            let Some(path) = PathBuilder::from_oval(rect) else {
                return;
            };
            paint.set_color(to_skia_color(item.color));
            let stroke = Stroke {
                width: item.stroke_width.max(1.0),
                ..Stroke::default()
            };
            pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
        }
        AnnotationKind::Arrow { start, end } => {
            let sx = start.x + ox;
            let sy = start.y + oy;
            let ex = end.x + ox;
            let ey = end.y + oy;
            let dx = ex - sx;
            let dy = ey - sy;
            let len = (dx * dx + dy * dy).sqrt();
            if len < 2.0 {
                return;
            }
            let ux = dx / len;
            let uy = dy / len;
            let px = -uy;
            let py = ux;

            let head_len = (item.stroke_width * 4.5).max(14.0).min(len * 0.45);
            let head_half_w = head_len * 0.48;
            let shaft_end_x = ex - ux * head_len * 0.72;
            let shaft_end_y = ey - uy * head_len * 0.72;
            let tail_half_w = (item.stroke_width * 0.42).max(1.2).min(head_half_w * 0.45);
            let neck_half_w = (item.stroke_width * 0.95).max(2.4).min(head_half_w * 0.72);

            // Tapered WeChat/Feishu-style filled arrow polygon.
            let mut pb = PathBuilder::new();
            pb.move_to(sx + px * tail_half_w, sy + py * tail_half_w);
            pb.line_to(
                shaft_end_x + px * neck_half_w,
                shaft_end_y + py * neck_half_w,
            );
            pb.line_to(
                ex - ux * head_len + px * head_half_w,
                ey - uy * head_len + py * head_half_w,
            );
            pb.line_to(ex, ey);
            pb.line_to(
                ex - ux * head_len - px * head_half_w,
                ey - uy * head_len - py * head_half_w,
            );
            pb.line_to(
                shaft_end_x - px * neck_half_w,
                shaft_end_y - py * neck_half_w,
            );
            pb.line_to(sx - px * tail_half_w, sy - py * tail_half_w);
            pb.close();

            if let Some(path) = pb.finish() {
                paint.set_color(to_skia_color(item.color));
                pixmap.fill_path(
                    &path,
                    &paint,
                    FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            }
        }
        AnnotationKind::Brush { points } => {
            if points.is_empty() {
                return;
            }
            paint.set_color(to_skia_color(item.color));
            if points.len() == 1 {
                if let Some(path) = PathBuilder::from_circle(
                    points[0].x + ox,
                    points[0].y + oy,
                    (item.stroke_width * 0.5).max(1.0),
                ) {
                    pixmap.fill_path(
                        &path,
                        &paint,
                        FillRule::Winding,
                        Transform::identity(),
                        None,
                    );
                }
                return;
            }
            let mut pb = PathBuilder::new();
            pb.move_to(points[0].x + ox, points[0].y + oy);
            for p in &points[1..] {
                pb.line_to(p.x + ox, p.y + oy);
            }
            if let Some(path) = pb.finish() {
                let stroke = Stroke {
                    width: item.stroke_width.max(1.5),
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Stroke::default()
                };
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        AnnotationKind::Highlighter { points } => {
            if points.is_empty() {
                return;
            }
            let c = Color::from_rgba8(item.color.r, item.color.g, item.color.b, 96);
            paint.set_color(c);
            paint.blend_mode = BlendMode::SourceOver;
            let width = (item.stroke_width * 4.5).clamp(14.0, 42.0);
            let mut pb = PathBuilder::new();
            pb.move_to(points[0].x + ox, points[0].y + oy);
            if points.len() == 1 {
                pb.line_to(points[0].x + ox + 0.5, points[0].y + oy);
            } else {
                for p in &points[1..] {
                    pb.line_to(p.x + ox, p.y + oy);
                }
            }
            if let Some(path) = pb.finish() {
                let stroke = Stroke {
                    width,
                    line_cap: LineCap::Square,
                    line_join: LineJoin::Round,
                    ..Stroke::default()
                };
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        _ => {}
    }
}

fn to_skia_color(c: RgbaColor) -> Color {
    Color::from_rgba8(c.r, c.g, c.b, c.a)
}

fn draw_step_badge(
    canvas: &mut image::RgbaImage,
    cx: f32,
    cy: f32,
    number: u32,
    radius: f32,
    color: RgbaColor,
) {
    let w = canvas.width();
    let h = canvas.height();
    if let Some(mut pixmap) = PixmapMut::from_bytes(canvas.as_mut(), w, h) {
        let mut paint = Paint {
            anti_alias: true,
            ..Paint::default()
        };
        // Subtle white outer ring for contrast on dark backgrounds.
        if let Some(outer) = PathBuilder::from_circle(cx, cy, radius + 1.5) {
            paint.set_color(Color::from_rgba8(255, 255, 255, 230));
            pixmap.fill_path(
                &outer,
                &paint,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
        if let Some(inner) = PathBuilder::from_circle(cx, cy, radius) {
            paint.set_color(to_skia_color(color));
            pixmap.fill_path(
                &inner,
                &paint,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
    }
    let label = number.to_string();
    let font_size = (radius * 1.25).clamp(11.0, 28.0);
    let text_color = if is_light_color(color) {
        RgbaColor::BLACK
    } else {
        RgbaColor::WHITE
    };
    draw_centered_text(canvas, cx, cy, &label, font_size, text_color);
}

fn is_light_color(c: RgbaColor) -> bool {
    let luma = 0.299 * f32::from(c.r) + 0.587 * f32::from(c.g) + 0.114 * f32::from(c.b);
    luma > 185.0
}

fn draw_centered_text(
    canvas: &mut image::RgbaImage,
    cx: f32,
    cy: f32,
    text: &str,
    font_size: f32,
    color: RgbaColor,
) {
    let Some(font) = load_system_font() else {
        return;
    };
    let scale = PxScale::from(font_size);
    let scaled = font.as_scaled(scale);
    let total_w: f32 = text
        .chars()
        .map(|c| scaled.h_advance(font.glyph_id(c)))
        .sum();
    let ascent = scaled.ascent();
    let descent = scaled.descent();
    let start_x = cx - total_w * 0.5;
    let baseline_y = cy + (ascent + descent) * 0.5;
    rasterize_text_line(canvas, font, scale, start_x, baseline_y, text, color);
}

fn draw_text_annotation(
    canvas: &mut image::RgbaImage,
    x: f32,
    y: f32,
    content: &str,
    font_size: f32,
    color: RgbaColor,
) {
    if content.is_empty() {
        return;
    }
    let Some(font) = load_system_font() else {
        return;
    };
    let scale = PxScale::from(font_size.clamp(12.0, 72.0));
    let scaled = font.as_scaled(scale);
    let line_height = (scaled.height() + scaled.line_gap()).max(font_size * 1.25);
    let shadow = if is_light_color(color) {
        RgbaColor::rgba(0, 0, 0, 140)
    } else {
        RgbaColor::rgba(255, 255, 255, 110)
    };
    for (idx, line) in content.lines().enumerate() {
        let baseline_y = y + scaled.ascent() + idx as f32 * line_height;
        // Soft 1px contrast shadow for legibility on busy screenshots.
        rasterize_text_line(canvas, font, scale, x + 1.0, baseline_y + 1.0, line, shadow);
        rasterize_text_line(canvas, font, scale, x, baseline_y, line, color);
    }
}

fn rasterize_text_line(
    canvas: &mut image::RgbaImage,
    font: &FontArc,
    scale: PxScale,
    start_x: f32,
    baseline_y: f32,
    line: &str,
    color: RgbaColor,
) {
    let scaled = font.as_scaled(scale);
    let mut pen_x = start_x;
    let mut prev_id = None;
    let cw = canvas.width() as i32;
    let ch = canvas.height() as i32;

    for ch_val in line.chars() {
        let id = font.glyph_id(ch_val);
        if let Some(prev) = prev_id {
            pen_x += scaled.kern(prev, id);
        }
        let glyph = id.with_scale_and_position(scale, ab_glyph::point(pen_x, baseline_y));
        if let Some(outlined) = font.outline_glyph(glyph) {
            let bounds = outlined.px_bounds();
            let base_x = bounds.min.x.floor() as i32;
            let base_y = bounds.min.y.floor() as i32;
            outlined.draw(|gx, gy, cov| {
                let px = base_x + gx as i32;
                let py = base_y + gy as i32;
                if px < 0 || py < 0 || px >= cw || py >= ch {
                    return;
                }
                let alpha = (cov.clamp(0.0, 1.0) * f32::from(color.a) / 255.0).clamp(0.0, 1.0);
                if alpha <= 0.004 {
                    return;
                }
                let dst = canvas.get_pixel_mut(px as u32, py as u32);
                let inv = 1.0 - alpha;
                dst[0] = (f32::from(color.r) * alpha + f32::from(dst[0]) * inv).round() as u8;
                dst[1] = (f32::from(color.g) * alpha + f32::from(dst[1]) * inv).round() as u8;
                dst[2] = (f32::from(color.b) * alpha + f32::from(dst[2]) * inv).round() as u8;
                dst[3] = 255;
            });
        }
        pen_x += scaled.h_advance(id);
        prev_id = Some(id);
    }
}

/// Apply pixelation mosaic within `rect` by averaging `block x block` cells.
pub fn apply_mosaic(canvas: &mut image::RgbaImage, rect: RectI, block: u32) {
    let bounds = RectI::new(0, 0, canvas.width(), canvas.height());
    let Some(area) = rect.intersect(bounds) else {
        return;
    };
    let step = block.max(4) as i32;
    let mut y = area.y;
    while y < area.bottom() {
        let y_end = (y + step).min(area.bottom());
        let mut x = area.x;
        while x < area.right() {
            let x_end = (x + step).min(area.right());
            let mut sr = 0u64;
            let mut sg = 0u64;
            let mut sb = 0u64;
            let mut count = 0u64;
            for py in y..y_end {
                for px in x..x_end {
                    let p = canvas.get_pixel(px as u32, py as u32);
                    sr += u64::from(p[0]);
                    sg += u64::from(p[1]);
                    sb += u64::from(p[2]);
                    count += 1;
                }
            }
            if let (Some(r), Some(g), Some(b)) = (
                sr.checked_div(count),
                sg.checked_div(count),
                sb.checked_div(count),
            ) {
                let avg = image::Rgba([r as u8, g as u8, b as u8, 255]);
                for py in y..y_end {
                    for px in x..x_end {
                        canvas.put_pixel(px as u32, py as u32, avg);
                    }
                }
            }
            x = x_end;
        }
        y = y_end;
    }
}

/// Apply a fast 3-pass separable box blur (approximating Gaussian blur) inside `rect`.
pub fn apply_box_blur(canvas: &mut image::RgbaImage, rect: RectI, radius: u32) {
    let bounds = RectI::new(0, 0, canvas.width(), canvas.height());
    let Some(area) = rect.intersect(bounds) else {
        return;
    };
    let rw = area.width as usize;
    let rh = area.height as usize;
    if rw < 2 || rh < 2 {
        return;
    }
    let r = (radius as usize).clamp(2, 24);
    let mut buf = vec![0u8; rw * rh * 4];
    for y in 0..rh {
        for x in 0..rw {
            let p = canvas.get_pixel(area.x as u32 + x as u32, area.y as u32 + y as u32);
            let i = (y * rw + x) * 4;
            buf[i..i + 4].copy_from_slice(&p.0);
        }
    }
    let mut tmp = vec![0u8; rw * rh * 4];
    for _ in 0..3 {
        // Horizontal pass
        for y in 0..rh {
            let mut sr = 0u32;
            let mut sg = 0u32;
            let mut sb = 0u32;
            let win = (2 * r + 1) as u32;
            for k in -(r as isize)..=(r as isize) {
                let sx = k.clamp(0, (rw - 1) as isize) as usize;
                let idx = (y * rw + sx) * 4;
                sr += u32::from(buf[idx]);
                sg += u32::from(buf[idx + 1]);
                sb += u32::from(buf[idx + 2]);
            }
            for x in 0..rw {
                let dst = (y * rw + x) * 4;
                tmp[dst] = (sr / win) as u8;
                tmp[dst + 1] = (sg / win) as u8;
                tmp[dst + 2] = (sb / win) as u8;
                tmp[dst + 3] = 255;

                let old_x = (x as isize - r as isize).clamp(0, (rw - 1) as isize) as usize;
                let new_x = (x as isize + r as isize + 1).clamp(0, (rw - 1) as isize) as usize;
                let oi = (y * rw + old_x) * 4;
                let ni = (y * rw + new_x) * 4;
                sr = sr + u32::from(buf[ni]) - u32::from(buf[oi]);
                sg = sg + u32::from(buf[ni + 1]) - u32::from(buf[oi + 1]);
                sb = sb + u32::from(buf[ni + 2]) - u32::from(buf[oi + 2]);
            }
        }
        // Vertical pass
        for x in 0..rw {
            let mut sr = 0u32;
            let mut sg = 0u32;
            let mut sb = 0u32;
            let win = (2 * r + 1) as u32;
            for k in -(r as isize)..=(r as isize) {
                let sy = k.clamp(0, (rh - 1) as isize) as usize;
                let idx = (sy * rw + x) * 4;
                sr += u32::from(tmp[idx]);
                sg += u32::from(tmp[idx + 1]);
                sb += u32::from(tmp[idx + 2]);
            }
            for y in 0..rh {
                let dst = (y * rw + x) * 4;
                buf[dst] = (sr / win) as u8;
                buf[dst + 1] = (sg / win) as u8;
                buf[dst + 2] = (sb / win) as u8;
                buf[dst + 3] = 255;

                let old_y = (y as isize - r as isize).clamp(0, (rh - 1) as isize) as usize;
                let new_y = (y as isize + r as isize + 1).clamp(0, (rh - 1) as isize) as usize;
                let oi = (old_y * rw + x) * 4;
                let ni = (new_y * rw + x) * 4;
                sr = sr + u32::from(tmp[ni]) - u32::from(tmp[oi]);
                sg = sg + u32::from(tmp[ni + 1]) - u32::from(tmp[oi + 1]);
                sb = sb + u32::from(tmp[ni + 2]) - u32::from(tmp[oi + 2]);
            }
        }
    }
    for y in 0..rh {
        for x in 0..rw {
            let i = (y * rw + x) * 4;
            canvas.put_pixel(
                area.x as u32 + x as u32,
                area.y as u32 + y as u32,
                image::Rgba([buf[i], buf[i + 1], buf[i + 2], 255]),
            );
        }
    }
}

fn draw_rect_outline(canvas: &mut image::RgbaImage, rect: RectI, color: RgbaColor, thickness: i32) {
    let w = canvas.width() as i32;
    let h = canvas.height() as i32;
    let px = image::Rgba([color.r, color.g, color.b, 255]);
    for t in 0..thickness.max(1) {
        let l = rect.x + t;
        let r = rect.right() - 1 - t;
        let top = rect.y + t;
        let bot = rect.bottom() - 1 - t;
        if l > r || top > bot {
            break;
        }
        for x in l.max(0)..=r.min(w - 1) {
            if top >= 0 && top < h {
                canvas.put_pixel(x as u32, top as u32, px);
            }
            if bot >= 0 && bot < h {
                canvas.put_pixel(x as u32, bot as u32, px);
            }
        }
        for y in top.max(0)..=bot.min(h - 1) {
            if l >= 0 && l < w {
                canvas.put_pixel(l as u32, y as u32, px);
            }
            if r >= 0 && r < w {
                canvas.put_pixel(r as u32, y as u32, px);
            }
        }
    }
}

fn draw_dashed_rect(canvas: &mut image::RgbaImage, rect: RectI, color: RgbaColor) {
    let w = canvas.width() as i32;
    let h = canvas.height() as i32;
    let px = image::Rgba([color.r, color.g, color.b, 255]);
    let l = rect.x;
    let r = rect.right() - 1;
    let top = rect.y;
    let bot = rect.bottom() - 1;
    for x in l.max(0)..=r.min(w - 1) {
        if ((x - l) / 5) % 2 == 0 {
            if top >= 0 && top < h {
                canvas.put_pixel(x as u32, top as u32, px);
            }
            if bot >= 0 && bot < h {
                canvas.put_pixel(x as u32, bot as u32, px);
            }
        }
    }
    for y in top.max(0)..=bot.min(h - 1) {
        if ((y - top) / 5) % 2 == 0 {
            if l >= 0 && l < w {
                canvas.put_pixel(l as u32, y as u32, px);
            }
            if r >= 0 && r < w {
                canvas.put_pixel(r as u32, y as u32, px);
            }
        }
    }
}

fn draw_filled_rect_alpha(canvas: &mut image::RgbaImage, rect: RectI, color: RgbaColor) {
    let bounds = RectI::new(0, 0, canvas.width(), canvas.height());
    let Some(area) = rect.intersect(bounds) else {
        return;
    };
    let a = f32::from(color.a) / 255.0;
    let inv = 1.0 - a;
    for y in area.y..area.bottom() {
        for x in area.x..area.right() {
            let p = canvas.get_pixel_mut(x as u32, y as u32);
            p[0] = (f32::from(color.r) * a + f32::from(p[0]) * inv).round() as u8;
            p[1] = (f32::from(color.g) * a + f32::from(p[1]) * inv).round() as u8;
            p[2] = (f32::from(color.b) * a + f32::from(p[2]) * inv).round() as u8;
            p[3] = 255;
        }
    }
}

fn draw_resize_handles(canvas: &mut image::RgbaImage, sel: RectI) {
    let mx = sel.x + (sel.width as i32) / 2;
    let my = sel.y + (sel.height as i32) / 2;
    let handles = [
        (sel.x, sel.y),
        (mx, sel.y),
        (sel.right(), sel.y),
        (sel.right(), my),
        (sel.right(), sel.bottom()),
        (mx, sel.bottom()),
        (sel.x, sel.bottom()),
        (sel.x, my),
    ];
    for (hx, hy) in handles {
        let outer = RectI::new(hx - 4, hy - 4, 9, 9);
        let inner = RectI::new(hx - 3, hy - 3, 7, 7);
        draw_filled_rect_alpha(canvas, outer, RgbaColor::rgb(37, 150, 255));
        draw_filled_rect_alpha(canvas, inner, RgbaColor::WHITE);
    }
}

/// Draw a zoomed 13x13 pixel magnifier loupe near the cursor with live coordinates & color readout.
fn draw_pixel_loupe(
    frame: &mut image::RgbaImage,
    source: &image::RgbaImage,
    cx: i32,
    cy: i32,
    selection: Option<RectI>,
) {
    const GRID: i32 = 13;
    const HALF: i32 = GRID / 2;
    const CELL: i32 = 9;
    const VIEW_W: i32 = GRID * CELL; // 117
    const VIEW_H: i32 = GRID * CELL; // 117
    const INFO_H: i32 = 54;
    const BOX_W: i32 = VIEW_W + 2;
    const BOX_H: i32 = VIEW_H + INFO_H + 2;

    let fw = frame.width() as i32;
    let fh = frame.height() as i32;
    let mut bx = cx + 18;
    let mut by = cy + 20;
    if bx + BOX_W > fw - 8 {
        bx = cx - BOX_W - 18;
    }
    if by + BOX_H > fh - 8 {
        by = cy - BOX_H - 20;
    }
    bx = bx.clamp(4, (fw - BOX_W - 4).max(4));
    by = by.clamp(4, (fh - BOX_H - 4).max(4));

    // Background & border
    draw_filled_rect_alpha(
        frame,
        RectI::new(bx, by, BOX_W as u32, BOX_H as u32),
        RgbaColor::rgba(20, 24, 31, 242),
    );
    draw_rect_outline(
        frame,
        RectI::new(bx, by, BOX_W as u32, BOX_H as u32),
        RgbaColor::rgb(148, 163, 184),
        1,
    );

    // Zoomed pixels
    for gy in -HALF..=HALF {
        for gx in -HALF..=HALF {
            let sx = cx + gx;
            let sy = cy + gy;
            let px = if sx >= 0 && sy >= 0 && sx < fw && sy < fh {
                *source.get_pixel(sx as u32, sy as u32)
            } else {
                image::Rgba([15, 23, 42, 255])
            };
            let cell_x = bx + 1 + (gx + HALF) * CELL;
            let cell_y = by + 1 + (gy + HALF) * CELL;
            for dy in 0..CELL {
                for dx in 0..CELL {
                    let tx = cell_x + dx;
                    let ty = cell_y + dy;
                    if tx >= 0 && ty >= 0 && tx < fw && ty < fh {
                        frame.put_pixel(tx as u32, ty as u32, px);
                    }
                }
            }
        }
    }

    // Crosshair lines & center pixel highlight
    let mid_x = bx + 1 + HALF * CELL;
    let mid_y = by + 1 + HALF * CELL;
    draw_filled_rect_alpha(
        frame,
        RectI::new(bx + 1, mid_y + CELL / 2, VIEW_W as u32, 1),
        RgbaColor::rgba(56, 189, 248, 175),
    );
    draw_filled_rect_alpha(
        frame,
        RectI::new(mid_x + CELL / 2, by + 1, 1, VIEW_H as u32),
        RgbaColor::rgba(56, 189, 248, 175),
    );
    draw_rect_outline(
        frame,
        RectI::new(mid_x, mid_y, CELL as u32, CELL as u32),
        RgbaColor::rgb(56, 189, 248),
        1,
    );

    // Info footer: swatch + HEX + coords/size + hint
    let center_px = source.get_pixel(cx as u32, cy as u32);
    let sample = RgbaColor::rgb(center_px[0], center_px[1], center_px[2]);
    let info_y = by + VIEW_H + 6;
    draw_filled_rect_alpha(frame, RectI::new(bx + 8, info_y + 2, 12, 12), sample);
    draw_rect_outline(
        frame,
        RectI::new(bx + 8, info_y + 2, 12, 12),
        RgbaColor::WHITE,
        1,
    );

    let line1 = sample.to_hex();
    let line2 = if let Some(sel) = selection {
        format!("{}×{}", sel.width, sel.height)
    } else {
        format!("{cx}, {cy}")
    };
    let line3 = "C: Copy HEX";
    if let Some(font) = load_system_font() {
        let scale = PxScale::from(12.0);
        let scaled = font.as_scaled(scale);
        rasterize_text_line(
            frame,
            font,
            scale,
            (bx + 25) as f32,
            (info_y + 2) as f32 + scaled.ascent(),
            &line1,
            RgbaColor::WHITE,
        );
        rasterize_text_line(
            frame,
            font,
            scale,
            (bx + 8) as f32,
            (info_y + 18) as f32 + scaled.ascent(),
            &line2,
            RgbaColor::rgb(203, 213, 225),
        );
        let small = PxScale::from(10.5);
        let small_scaled = font.as_scaled(small);
        rasterize_text_line(
            frame,
            font,
            small,
            (bx + 8) as f32,
            (info_y + 34) as f32 + small_scaled.ascent(),
            line3,
            RgbaColor::rgb(148, 163, 184),
        );
    }
}

/// Convert an `image::RgbaImage` directly into a premultiplied `Pixmap` if needed.
#[allow(dead_code)]
fn _ensure_pixmap_link(_p: Option<Pixmap>) {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{MonitorInfo, PointF};

    #[test]
    fn render_export_bakes_shapes_mosaic_blur_and_step_numbers() {
        let mut img = image::RgbaImage::from_pixel(240, 180, image::Rgba([240, 245, 250, 255]));
        for y in 40..100 {
            for x in 40..120 {
                let v = if ((x + y) % 2) == 0 { 20 } else { 230 };
                img.put_pixel(x, y, image::Rgba([v, v, v, 255]));
            }
        }
        let screen = CapturedScreen {
            origin_x: 0,
            origin_y: 0,
            image: img,
            monitors: vec![MonitorInfo {
                name: "Test".into(),
                rect: RectI::new(0, 0, 240, 180),
                scale_factor: 1.0,
                primary: true,
                logical_size: None,
            }],
            windows: Vec::new(),
        };
        let mut doc = AnnotationDoc::new();
        doc.add(
            RgbaColor::RED,
            3.0,
            AnnotationKind::Rect {
                start: PointF::new(10.0, 10.0),
                end: PointF::new(100.0, 90.0),
            },
        );
        doc.add(
            RgbaColor::BLUE,
            3.0,
            AnnotationKind::Arrow {
                start: PointF::new(120.0, 20.0),
                end: PointF::new(180.0, 80.0),
            },
        );
        doc.add(
            RgbaColor::YELLOW,
            4.0,
            AnnotationKind::Highlighter {
                points: vec![PointF::new(20.0, 140.0), PointF::new(140.0, 140.0)],
            },
        );
        doc.add(
            RgbaColor::BLACK,
            10.0,
            AnnotationKind::Mosaic {
                start: PointF::new(40.0, 40.0),
                end: PointF::new(80.0, 80.0),
                style: MosaicKind::Pixelate,
                strength: 10,
            },
        );
        doc.add(
            RgbaColor::BLACK,
            6.0,
            AnnotationKind::Mosaic {
                start: PointF::new(80.0, 40.0),
                end: PointF::new(120.0, 80.0),
                style: MosaicKind::GaussianBlur,
                strength: 6,
            },
        );
        doc.add_step_number(RgbaColor::GREEN, PointF::new(200.0, 140.0), 14.0);

        let exported = render_export(&screen, RectI::new(0, 0, 240, 180), &doc, None);
        assert_eq!(exported.dimensions(), (240, 180));
        // Mosaic cell should average the checkerboard into mid-gray (~125).
        let mosaic_px = exported.get_pixel(55, 55);
        assert!(mosaic_px[0] > 90 && mosaic_px[0] < 160);
        // Step badge center should have high green channel or crisp contrast numeral.
        let badge_rim = exported.get_pixel(200, 129);
        assert!(badge_rim[1] > 150);
    }

    #[test]
    fn render_annotations_layer_handles_zero_and_short_drag_lengths() {
        let doc = AnnotationDoc::new();
        for delta in [0.0_f32, 0.5, 2.0, 4.0, 12.0, 25.0, 80.0] {
            let start = PointF::new(50.0, 50.0);
            let end = PointF::new(50.0 + delta, 50.0 + delta * 0.5);
            let drafts = [
                AnnotationKind::Arrow { start, end },
                AnnotationKind::Rect { start, end },
                AnnotationKind::Ellipse { start, end },
                AnnotationKind::Brush {
                    points: vec![start, end],
                },
                AnnotationKind::Highlighter {
                    points: vec![start, end],
                },
                AnnotationKind::Mosaic {
                    start,
                    end,
                    style: MosaicKind::Pixelate,
                    strength: 10,
                },
                AnnotationKind::Mosaic {
                    start,
                    end,
                    style: MosaicKind::GaussianBlur,
                    strength: 8,
                },
            ];
            for kind in drafts {
                let draft = Annotation {
                    id: 1,
                    color: RgbaColor::RED,
                    stroke_width: 4.0,
                    kind,
                };
                let layer = render_annotations_layer(200, 150, 0.0, 0.0, &doc, Some(&draft));
                assert_eq!(layer.dimensions(), (200, 150));
            }
        }
    }
}
