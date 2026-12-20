use serde::{Deserialize, Serialize};

/// Integer rectangle in screen or image coordinates.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RectI {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl RectI {
    pub const fn new(x: i32, y: i32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn from_points(x1: i32, y1: i32, x2: i32, y2: i32) -> Self {
        let left = x1.min(x2);
        let top = y1.min(y2);
        let right = x1.max(x2);
        let bottom = y1.max(y2);
        Self {
            x: left,
            y: top,
            width: (right - left).max(0) as u32,
            height: (bottom - top).max(0) as u32,
        }
    }

    pub const fn right(&self) -> i32 {
        self.x.saturating_add(self.width as i32)
    }

    pub const fn bottom(&self) -> i32 {
        self.y.saturating_add(self.height as i32)
    }

    pub const fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }

    pub const fn area(&self) -> u64 {
        self.width as u64 * self.height as u64
    }

    pub const fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && py >= self.y && px < self.right() && py < self.bottom()
    }

    pub fn intersect(&self, other: RectI) -> Option<RectI> {
        let left = self.x.max(other.x);
        let top = self.y.max(other.y);
        let right = self.right().min(other.right());
        let bottom = self.bottom().min(other.bottom());
        if right > left && bottom > top {
            Some(RectI {
                x: left,
                y: top,
                width: (right - left) as u32,
                height: (bottom - top) as u32,
            })
        } else {
            None
        }
    }

    pub fn translate(&self, dx: i32, dy: i32) -> Self {
        Self {
            x: self.x.saturating_add(dx),
            y: self.y.saturating_add(dy),
            width: self.width,
            height: self.height,
        }
    }

    pub fn clamp_within(&self, bounds: RectI) -> Self {
        let max_w = bounds.width;
        let max_h = bounds.height;
        let w = self.width.min(max_w);
        let h = self.height.min(max_h);
        let x = self
            .x
            .clamp(bounds.x, bounds.right().saturating_sub(w as i32));
        let y = self
            .y
            .clamp(bounds.y, bounds.bottom().saturating_sub(h as i32));
        Self {
            x,
            y,
            width: w,
            height: h,
        }
    }
}

/// Floating-point 2D point in image pixel coordinates.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct PointF {
    pub x: f32,
    pub y: f32,
}

impl PointF {
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    pub fn distance_to(self, other: Self) -> f32 {
        let dx = self.x - other.x;
        let dy = self.y - other.y;
        (dx * dx + dy * dy).sqrt()
    }
}

/// RGBA color value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RgbaColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl RgbaColor {
    pub const RED: Self = Self::rgb(239, 68, 68);
    pub const ORANGE: Self = Self::rgb(249, 115, 22);
    pub const YELLOW: Self = Self::rgb(234, 179, 8);
    pub const GREEN: Self = Self::rgb(34, 197, 94);
    pub const BLUE: Self = Self::rgb(59, 130, 246);
    pub const WHITE: Self = Self::rgb(255, 255, 255);
    pub const BLACK: Self = Self::rgb(17, 24, 39);

    pub const PRESETS: [Self; 6] = [
        Self::RED,
        Self::ORANGE,
        Self::YELLOW,
        Self::GREEN,
        Self::BLUE,
        Self::WHITE,
    ];

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub fn to_hex(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }

    pub fn to_rgb_string(self) -> String {
        format!("rgb({}, {}, {})", self.r, self.g, self.b)
    }
}

/// Display monitor bounds in virtual screen coordinates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MonitorInfo {
    pub name: String,
    /// Monitor rectangle in virtual desktop pixels (matching the captured image space).
    pub rect: RectI,
    pub scale_factor: f32,
    pub primary: bool,
    /// Original logical dimensions `(width, height)` when the display server reports
    /// logical coordinates (e.g. KWin Wayland). Kept optional for backward-compatible
    /// snapshot JSON deserialization.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logical_size: Option<(u32, u32)>,
}

/// Visible top-level window rectangle in virtual screen coordinates (front-to-back z-order).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowRect {
    pub title: String,
    pub rect: RectI,
}

/// Snapshot of the frozen desktop ready for interactive selection and annotation.
#[derive(Debug, Clone)]
pub struct CapturedScreen {
    /// Virtual desktop origin in screen coordinates (may be negative on multi-monitor setups).
    pub origin_x: i32,
    pub origin_y: i32,
    /// Full frozen RGBA image covering the virtual desktop.
    pub image: image::RgbaImage,
    /// Individual monitor rectangles in local image coordinates (`0..width, 0..height`).
    pub monitors: Vec<MonitorInfo>,
    /// Visible top-level window rectangles in local image coordinates, front-to-back.
    pub windows: Vec<WindowRect>,
}

impl CapturedScreen {
    pub fn bounds(&self) -> RectI {
        RectI::new(0, 0, self.image.width(), self.image.height())
    }

    pub fn pixel_at(&self, x: i32, y: i32) -> Option<RgbaColor> {
        if x < 0 || y < 0 {
            return None;
        }
        let (ux, uy) = (x as u32, y as u32);
        if ux >= self.image.width() || uy >= self.image.height() {
            return None;
        }
        let p = self.image.get_pixel(ux, uy);
        Some(RgbaColor::rgba(p[0], p[1], p[2], p[3]))
    }

    /// Extract a sub-screen corresponding to one monitor slice (used on multi-monitor Wayland).
    pub fn crop_to_rect(&self, slice: RectI) -> Self {
        let clamped = slice
            .intersect(self.bounds())
            .unwrap_or_else(|| self.bounds());
        let cropped = image::imageops::crop_imm(
            &self.image,
            clamped.x as u32,
            clamped.y as u32,
            clamped.width,
            clamped.height,
        )
        .to_image();
        let windows = self
            .windows
            .iter()
            .filter_map(|win| {
                let inter = win.rect.intersect(clamped)?;
                Some(WindowRect {
                    title: win.title.clone(),
                    rect: inter.translate(-clamped.x, -clamped.y),
                })
            })
            .collect();
        let matched_monitor = self.monitors.iter().find(|m| m.rect == slice);
        let monitors = vec![MonitorInfo {
            name: matched_monitor.map_or_else(String::new, |m| m.name.clone()),
            rect: RectI::new(0, 0, clamped.width, clamped.height),
            scale_factor: matched_monitor.map_or(1.0, |m| m.scale_factor),
            primary: matched_monitor.is_some_and(|m| m.primary),
            logical_size: matched_monitor.and_then(|m| m.logical_size),
        }];
        Self {
            origin_x: self.origin_x + clamped.x,
            origin_y: self.origin_y + clamped.y,
            image: cropped,
            monitors,
            windows,
        }
    }
}

/// Active interactive tool in the screenshot toolbar.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    #[default]
    Select,
    Rect,
    Ellipse,
    Arrow,
    Brush,
    Highlighter,
    Text,
    Mosaic,
    StepNumber,
}

/// Style of redaction for the Mosaic/Blur tool.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MosaicKind {
    #[default]
    Pixelate,
    GaussianBlur,
}

/// A single editable vector annotation item in image pixel coordinates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Annotation {
    pub id: u64,
    pub color: RgbaColor,
    /// Stroke width (pixels) or font/block size parameter.
    pub stroke_width: f32,
    pub kind: AnnotationKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum AnnotationKind {
    Rect {
        start: PointF,
        end: PointF,
    },
    Ellipse {
        start: PointF,
        end: PointF,
    },
    Arrow {
        start: PointF,
        end: PointF,
    },
    Brush {
        points: Vec<PointF>,
    },
    Highlighter {
        points: Vec<PointF>,
    },
    Text {
        position: PointF,
        content: String,
        font_size: f32,
    },
    Mosaic {
        start: PointF,
        end: PointF,
        style: MosaicKind,
        strength: u32,
    },
    StepNumber {
        center: PointF,
        number: u32,
        radius: f32,
    },
}

impl Annotation {
    /// Axis-aligned bounding box in image pixel coordinates.
    pub fn bounding_box(&self) -> RectI {
        let pad = (self.stroke_width * 0.6).ceil().max(4.0) as i32;
        match &self.kind {
            AnnotationKind::Rect { start, end }
            | AnnotationKind::Ellipse { start, end }
            | AnnotationKind::Arrow { start, end } => {
                let extra = if matches!(self.kind, AnnotationKind::Arrow { .. }) {
                    (self.stroke_width * 3.5).ceil() as i32
                } else {
                    pad
                };
                let left = start.x.min(end.x).floor() as i32 - extra;
                let top = start.y.min(end.y).floor() as i32 - extra;
                let right = start.x.max(end.x).ceil() as i32 + extra;
                let bottom = start.y.max(end.y).ceil() as i32 + extra;
                RectI::from_points(left, top, right, bottom)
            }
            AnnotationKind::Mosaic { start, end, .. } => RectI::from_points(
                start.x.min(end.x).floor() as i32,
                start.y.min(end.y).floor() as i32,
                start.x.max(end.x).ceil() as i32,
                start.y.max(end.y).ceil() as i32,
            ),
            AnnotationKind::Brush { points } | AnnotationKind::Highlighter { points } => {
                if points.is_empty() {
                    return RectI::default();
                }
                let mut min_x = f32::INFINITY;
                let mut min_y = f32::INFINITY;
                let mut max_x = f32::NEG_INFINITY;
                let mut max_y = f32::NEG_INFINITY;
                for p in points {
                    min_x = min_x.min(p.x);
                    min_y = min_y.min(p.y);
                    max_x = max_x.max(p.x);
                    max_y = max_y.max(p.y);
                }
                let extra = if matches!(self.kind, AnnotationKind::Highlighter { .. }) {
                    (self.stroke_width * 2.5).ceil() as i32
                } else {
                    pad
                };
                RectI::from_points(
                    min_x.floor() as i32 - extra,
                    min_y.floor() as i32 - extra,
                    max_x.ceil() as i32 + extra,
                    max_y.ceil() as i32 + extra,
                )
            }
            AnnotationKind::Text {
                position,
                content,
                font_size,
            } => {
                let lines: Vec<&str> = if content.is_empty() {
                    vec![" "]
                } else {
                    content.lines().collect()
                };
                let max_units = lines
                    .iter()
                    .map(|line| {
                        line.chars()
                            .map(|c| if c.is_ascii() { 0.62 } else { 1.05 })
                            .sum::<f32>()
                    })
                    .fold(1.0_f32, f32::max);
                let width = (max_units * font_size).ceil().max(24.0) as i32 + 12;
                let line_height = (*font_size * 1.35).ceil() as i32;
                let height = (lines.len().max(1) as i32 * line_height).max(20) + 8;
                RectI::new(
                    position.x.floor() as i32 - 4,
                    position.y.floor() as i32 - 4,
                    width as u32,
                    height as u32,
                )
            }
            AnnotationKind::StepNumber { center, radius, .. } => {
                let r = radius.ceil() as i32 + 2;
                RectI::from_points(
                    center.x.floor() as i32 - r,
                    center.y.floor() as i32 - r,
                    center.x.ceil() as i32 + r,
                    center.y.ceil() as i32 + r,
                )
            }
        }
    }

    /// Hit-test a pointer position against this vector item (in image pixels).
    pub fn hit_test(&self, pt: PointF, tolerance: f32) -> bool {
        let tol = tolerance.max(self.stroke_width * 0.75 + 4.0);
        match &self.kind {
            AnnotationKind::Rect { start, end } => {
                let left = start.x.min(end.x);
                let right = start.x.max(end.x);
                let top = start.y.min(end.y);
                let bottom = start.y.max(end.y);
                let within_outer = pt.x >= left - tol
                    && pt.x <= right + tol
                    && pt.y >= top - tol
                    && pt.y <= bottom + tol;
                let within_inner = pt.x >= left + tol
                    && pt.x <= right - tol
                    && pt.y >= top + tol
                    && pt.y <= bottom - tol;
                within_outer && !within_inner
            }
            AnnotationKind::Ellipse { start, end } => {
                let cx = (start.x + end.x) * 0.5;
                let cy = (start.y + end.y) * 0.5;
                let rx = ((end.x - start.x).abs() * 0.5).max(1.0);
                let ry = ((end.y - start.y).abs() * 0.5).max(1.0);
                let nx = (pt.x - cx) / rx;
                let ny = (pt.y - cy) / ry;
                let d = (nx * nx + ny * ny).sqrt();
                let band = tol / rx.min(ry);
                (d - 1.0).abs() <= band.max(0.18)
            }
            AnnotationKind::Arrow { start, end } => {
                point_to_segment_distance(pt, *start, *end) <= tol + 4.0
            }
            AnnotationKind::Brush { points } | AnnotationKind::Highlighter { points } => {
                let hit_r = if matches!(self.kind, AnnotationKind::Highlighter { .. }) {
                    (self.stroke_width * 2.2).max(tol)
                } else {
                    tol
                };
                if points.len() == 1 {
                    return pt.distance_to(points[0]) <= hit_r;
                }
                points
                    .windows(2)
                    .any(|seg| point_to_segment_distance(pt, seg[0], seg[1]) <= hit_r)
            }
            AnnotationKind::Text { .. } | AnnotationKind::Mosaic { .. } => {
                let bbox = self.bounding_box();
                bbox.contains(pt.x.round() as i32, pt.y.round() as i32)
            }
            AnnotationKind::StepNumber { center, radius, .. } => {
                pt.distance_to(*center) <= *radius + 5.0
            }
        }
    }

    pub fn translate(&mut self, dx: f32, dy: f32) {
        match &mut self.kind {
            AnnotationKind::Rect { start, end }
            | AnnotationKind::Ellipse { start, end }
            | AnnotationKind::Arrow { start, end }
            | AnnotationKind::Mosaic { start, end, .. } => {
                start.x += dx;
                start.y += dy;
                end.x += dx;
                end.y += dy;
            }
            AnnotationKind::Brush { points } | AnnotationKind::Highlighter { points } => {
                for p in points {
                    p.x += dx;
                    p.y += dy;
                }
            }
            AnnotationKind::Text { position, .. } => {
                position.x += dx;
                position.y += dy;
            }
            AnnotationKind::StepNumber { center, .. } => {
                center.x += dx;
                center.y += dy;
            }
        }
    }
}

fn point_to_segment_distance(p: PointF, a: PointF, b: PointF) -> f32 {
    let vx = b.x - a.x;
    let vy = b.y - a.y;
    let len_sq = vx * vx + vy * vy;
    if len_sq <= 1e-6 {
        return p.distance_to(a);
    }
    let t = (((p.x - a.x) * vx + (p.y - a.y) * vy) / len_sq).clamp(0.0, 1.0);
    let proj = PointF::new(a.x + t * vx, a.y + t * vy);
    p.distance_to(proj)
}

/// Editable vector annotation document with selection and undo/redo history.
#[derive(Debug, Clone, Default)]
pub struct AnnotationDoc {
    items: Vec<Annotation>,
    selected_id: Option<u64>,
    undo_stack: Vec<Vec<Annotation>>,
    redo_stack: Vec<Vec<Annotation>>,
    next_id: u64,
    next_step_number: u32,
}

impl AnnotationDoc {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            selected_id: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            next_id: 1,
            next_step_number: 1,
        }
    }

    pub fn items(&self) -> &[Annotation] {
        &self.items
    }

    pub fn selected_id(&self) -> Option<u64> {
        self.selected_id
    }

    pub fn selected(&self) -> Option<&Annotation> {
        let id = self.selected_id?;
        self.items.iter().find(|item| item.id == id)
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn next_step_number(&self) -> u32 {
        self.next_step_number
    }

    fn push_undo_snapshot(&mut self) {
        const MAX_HISTORY: usize = 64;
        if self.undo_stack.len() >= MAX_HISTORY {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(self.items.clone());
        self.redo_stack.clear();
    }

    /// Snapshot current state before starting an interactive move/edit drag.
    pub fn begin_mutation(&mut self) {
        self.push_undo_snapshot();
    }

    pub fn add(&mut self, color: RgbaColor, stroke_width: f32, kind: AnnotationKind) -> u64 {
        self.push_undo_snapshot();
        let id = self.next_id;
        self.next_id += 1;
        if let AnnotationKind::StepNumber { number, .. } = kind {
            self.next_step_number = self.next_step_number.max(number + 1);
        }
        self.items.push(Annotation {
            id,
            color,
            stroke_width,
            kind,
        });
        self.selected_id = Some(id);
        id
    }

    pub fn add_step_number(&mut self, color: RgbaColor, center: PointF, radius: f32) -> u64 {
        let number = self.next_step_number;
        self.next_step_number += 1;
        self.add(
            color,
            2.0,
            AnnotationKind::StepNumber {
                center,
                number,
                radius,
            },
        )
    }

    pub fn select(&mut self, id: Option<u64>) {
        self.selected_id = id.filter(|id| self.items.iter().any(|item| item.id == *id));
    }

    /// Pick the topmost annotation under `pt`.
    pub fn hit_test(&self, pt: PointF, tolerance: f32) -> Option<u64> {
        self.items
            .iter()
            .rev()
            .find(|item| item.hit_test(pt, tolerance))
            .map(|item| item.id)
    }

    pub fn translate_selected(&mut self, dx: f32, dy: f32) -> bool {
        let Some(id) = self.selected_id else {
            return false;
        };
        if let Some(item) = self.items.iter_mut().find(|item| item.id == id) {
            item.translate(dx, dy);
            true
        } else {
            false
        }
    }

    pub fn update_selected_color(&mut self, color: RgbaColor) -> bool {
        let Some(id) = self.selected_id else {
            return false;
        };
        if self
            .items
            .iter()
            .any(|item| item.id == id && item.color != color)
        {
            self.push_undo_snapshot();
            if let Some(item) = self.items.iter_mut().find(|item| item.id == id) {
                item.color = color;
                return true;
            }
        }
        false
    }

    pub fn update_text(&mut self, id: u64, content: String) -> bool {
        if self.items.iter().any(|item| item.id == id) {
            self.push_undo_snapshot();
            if let Some(item) = self.items.iter_mut().find(|item| item.id == id)
                && let AnnotationKind::Text {
                    content: ref mut current,
                    ..
                } = item.kind
            {
                *current = content;
                return true;
            }
        }
        false
    }

    pub fn delete_selected(&mut self) -> bool {
        let Some(id) = self.selected_id else {
            return false;
        };
        if let Some(pos) = self.items.iter().position(|item| item.id == id) {
            self.push_undo_snapshot();
            self.items.remove(pos);
            self.selected_id = None;
            self.recompute_next_step_number();
            true
        } else {
            false
        }
    }

    pub fn undo(&mut self) -> bool {
        let Some(prev) = self.undo_stack.pop() else {
            return false;
        };
        self.redo_stack
            .push(std::mem::replace(&mut self.items, prev));
        self.selected_id = None;
        self.recompute_next_step_number();
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo_stack.pop() else {
            return false;
        };
        self.undo_stack
            .push(std::mem::replace(&mut self.items, next));
        self.selected_id = None;
        self.recompute_next_step_number();
        true
    }

    pub fn clear(&mut self) {
        if !self.items.is_empty() {
            self.push_undo_snapshot();
            self.items.clear();
            self.selected_id = None;
            self.next_step_number = 1;
        }
    }

    fn recompute_next_step_number(&mut self) {
        let max_num = self
            .items
            .iter()
            .filter_map(|item| match item.kind {
                AnnotationKind::StepNumber { number, .. } => Some(number),
                _ => None,
            })
            .max()
            .unwrap_or(0);
        self.next_step_number = max_num + 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn annotation_doc_supports_add_hit_test_move_delete_and_undo_redo() {
        let mut doc = AnnotationDoc::new();
        let rect_id = doc.add(
            RgbaColor::RED,
            3.0,
            AnnotationKind::Rect {
                start: PointF::new(10.0, 10.0),
                end: PointF::new(110.0, 80.0),
            },
        );
        let step1 = doc.add_step_number(RgbaColor::BLUE, PointF::new(200.0, 50.0), 14.0);
        assert_eq!(doc.next_step_number(), 2);

        // Hit-test edge of rectangle vs interior (hollow rect).
        assert_eq!(doc.hit_test(PointF::new(10.0, 45.0), 6.0), Some(rect_id));
        assert_eq!(doc.hit_test(PointF::new(60.0, 45.0), 6.0), None);
        assert_eq!(doc.hit_test(PointF::new(200.0, 50.0), 6.0), Some(step1));

        // Move selected step number and undo/redo.
        doc.select(Some(step1));
        doc.begin_mutation();
        assert!(doc.translate_selected(25.0, -10.0));
        assert_eq!(doc.hit_test(PointF::new(225.0, 40.0), 4.0), Some(step1));
        assert!(doc.undo());
        assert_eq!(doc.hit_test(PointF::new(200.0, 50.0), 4.0), Some(step1));
        assert!(doc.redo());
        assert_eq!(doc.hit_test(PointF::new(225.0, 40.0), 4.0), Some(step1));

        // Delete selected and verify step counter recomputation.
        doc.select(Some(step1));
        assert!(doc.delete_selected());
        assert_eq!(doc.items().len(), 1);
        assert_eq!(doc.next_step_number(), 1);
        assert!(doc.undo());
        assert_eq!(doc.items().len(), 2);
        assert_eq!(doc.next_step_number(), 2);
    }

    #[test]
    fn rect_intersection_and_clamping() {
        let screen = RectI::new(0, 0, 1920, 1080);
        let off = RectI::new(-50, 100, 300, 200);
        assert_eq!(off.intersect(screen), Some(RectI::new(0, 100, 250, 200)));
        assert_eq!(
            RectI::new(1800, 1000, 200, 200).clamp_within(screen),
            RectI::new(1720, 880, 200, 200)
        );
    }
}
