//! Two-tier smart region detection:
//! 1. Z-ordered visible top-level windows (from OS/KWin).
//! 2. Fast visual edge / content-block snapping on the frozen image so UI cards,
//!    chat bubbles, code panels, and embedded images snap identically on Windows
//!    and KDE Wayland without relying on OS accessibility trees.

use crate::model::{CapturedScreen, RectI};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegionSource {
    ContentBlock,
    Window(String),
    Monitor,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmartRegion {
    pub rect: RectI,
    pub source: RegionSource,
}

/// Detect the best hover region under `(px, py)` in image coordinates.
/// When `prefer_content_block` is true, attempts to snap to a crisp rectangular
/// UI sub-block inside the enclosing window before falling back to the window
/// or monitor bounds.
pub fn detect_region_at(
    screen: &CapturedScreen,
    px: i32,
    py: i32,
    prefer_content_block: bool,
) -> SmartRegion {
    let bounds = screen.bounds();
    if !bounds.contains(px, py) {
        return SmartRegion {
            rect: bounds,
            source: RegionSource::Monitor,
        };
    }

    let monitor_rect = screen
        .monitors
        .iter()
        .find(|m| m.rect.contains(px, py))
        .map_or(bounds, |m| m.rect.intersect(bounds).unwrap_or(bounds));

    let window_hit = screen
        .windows
        .iter()
        .find(|win| win.rect.contains(px, py))
        .and_then(|win| {
            let clipped = win.rect.intersect(bounds)?;
            if clipped.width >= 20 && clipped.height >= 20 {
                Some((clipped, win.title.clone()))
            } else {
                None
            }
        });

    let container = window_hit.as_ref().map_or(monitor_rect, |(rect, _)| *rect);

    if prefer_content_block
        && let Some(block) = detect_visual_block(&screen.image, container, px, py)
    {
        // Only prefer an inner visual block if it is meaningfully distinct
        // from the enclosing window/monitor and large enough to be a real element.
        let container_area = container.area().max(1);
        let block_area = block.area();
        if block.width >= 28 && block.height >= 24 && block_area * 100 < container_area * 92 {
            return SmartRegion {
                rect: block,
                source: RegionSource::ContentBlock,
            };
        }
    }

    if let Some((rect, title)) = window_hit {
        return SmartRegion {
            rect,
            source: RegionSource::Window(title),
        };
    }

    SmartRegion {
        rect: monitor_rect,
        source: RegionSource::Monitor,
    }
}

/// Fast local visual boundary detector around `(px, py)` inside `roi`.
///
/// Works by searching outward from `(px, py)` along horizontal and vertical
/// scan bands for crisp color-transition edges (card borders, splitters, panels,
/// embedded images, code blocks) and verifying that the resulting box has
/// coherent edge support along at least 3 sides.
fn detect_visual_block(image: &image::RgbaImage, roi: RectI, px: i32, py: i32) -> Option<RectI> {
    if !roi.contains(px, py) || roi.width < 40 || roi.height < 40 {
        return None;
    }

    let max_reach_x = (roi.width as i32).min(1400);
    let max_reach_y = (roi.height as i32).min(1000);

    // Sample the local background color near the cursor (small 5-point median-ish average)
    // to find crisp container borders without being fooled by individual text glyphs.
    let left_x = find_vertical_border(image, roi, px, py, -1, max_reach_x)?;
    let right_x = find_vertical_border(image, roi, px, py, 1, max_reach_x)?;
    if right_x - left_x < 28 {
        return None;
    }

    let top_y = find_horizontal_border(image, roi, left_x, right_x, py, -1, max_reach_y)?;
    let bottom_y = find_horizontal_border(image, roi, left_x, right_x, py, 1, max_reach_y)?;
    if bottom_y - top_y < 24 {
        return None;
    }

    // Refine left and right borders using the discovered vertical span so the
    // snapped rectangle aligns tightly with the full card/panel height.
    let refined_left =
        refine_vertical_border(image, roi, left_x, top_y, bottom_y, -1).unwrap_or(left_x);
    let refined_right =
        refine_vertical_border(image, roi, right_x, top_y, bottom_y, 1).unwrap_or(right_x);

    if refined_right - refined_left < 28 || bottom_y - top_y < 24 {
        return None;
    }

    let candidate = RectI::from_points(refined_left, top_y, refined_right + 1, bottom_y + 1);
    if !candidate.contains(px, py) {
        return None;
    }

    // Verify edge coherence along the four sides to reject random text/noise hits.
    let supported_sides = count_supported_sides(image, candidate);
    if supported_sides >= 3 {
        Some(candidate)
    } else {
        None
    }
}

#[inline]
fn luma(image: &image::RgbaImage, x: i32, y: i32) -> i32 {
    let p = image.get_pixel(x as u32, y as u32);
    // Approximate Rec.601 luminance (0..255)
    (77 * i32::from(p[0]) + 150 * i32::from(p[1]) + 29 * i32::from(p[2])) >> 8
}

#[inline]
fn color_diff(image: &image::RgbaImage, x1: i32, y1: i32, x2: i32, y2: i32) -> i32 {
    let a = image.get_pixel(x1 as u32, y1 as u32);
    let b = image.get_pixel(x2 as u32, y2 as u32);
    (i32::from(a[0]) - i32::from(b[0])).abs()
        + (i32::from(a[1]) - i32::from(b[1])).abs()
        + (i32::from(a[2]) - i32::from(b[2])).abs()
}

/// Scan horizontally from `px` in direction `dir` (-1 or +1) looking for a
/// sustained vertical edge (consistent transition across a vertical strip around `py`).
fn find_vertical_border(
    image: &image::RgbaImage,
    roi: RectI,
    px: i32,
    py: i32,
    dir: i32,
    max_dist: i32,
) -> Option<i32> {
    let strip_half = 18;
    let y0 = (py - strip_half).max(roi.y + 1);
    let y1 = (py + strip_half).min(roi.bottom() - 2);
    let samples = ((y1 - y0) / 2).max(1);
    let min_x = roi.x + 1;
    let max_x = roi.right() - 2;

    let mut step = 4;
    while step <= max_dist {
        let x = px + dir * step;
        if x < min_x || x > max_x {
            return Some(if dir < 0 { roi.x } else { roi.right() - 1 });
        }
        let mut strong = 0;
        let mut y = y0;
        while y <= y1 {
            if color_diff(image, x, y, x + dir, y) >= 22 {
                strong += 1;
            }
            y += 2;
        }
        if strong * 100 >= samples * 68 {
            return Some(x);
        }
        step += 1;
    }
    None
}

/// Scan vertically from `py` in direction `dir` (-1 or +1) across `[left_x, right_x]`
/// looking for a sustained horizontal border.
fn find_horizontal_border(
    image: &image::RgbaImage,
    roi: RectI,
    left_x: i32,
    right_x: i32,
    py: i32,
    dir: i32,
    max_dist: i32,
) -> Option<i32> {
    let span = (right_x - left_x).max(1);
    let inset = (span / 8).min(12);
    let x0 = (left_x + inset).max(roi.x + 1);
    let x1 = (right_x - inset).min(roi.right() - 2);
    if x1 <= x0 {
        return None;
    }
    let stride = ((x1 - x0) / 24).max(2);
    let samples = ((x1 - x0) / stride).max(1);
    let min_y = roi.y + 1;
    let max_y = roi.bottom() - 2;

    let mut step = 4;
    while step <= max_dist {
        let y = py + dir * step;
        if y < min_y || y > max_y {
            return Some(if dir < 0 { roi.y } else { roi.bottom() - 1 });
        }
        let mut strong = 0;
        let mut x = x0;
        while x <= x1 {
            if color_diff(image, x, y, x, y + dir) >= 22 {
                strong += 1;
            }
            x += stride;
        }
        if strong * 100 >= samples * 62 {
            return Some(y);
        }
        step += 1;
    }
    None
}

fn refine_vertical_border(
    image: &image::RgbaImage,
    roi: RectI,
    seed_x: i32,
    top_y: i32,
    bottom_y: i32,
    dir: i32,
) -> Option<i32> {
    let inset = ((bottom_y - top_y) / 8).min(10);
    let y0 = (top_y + inset).max(roi.y + 1);
    let y1 = (bottom_y - inset).min(roi.bottom() - 2);
    if y1 <= y0 {
        return Some(seed_x);
    }
    let stride = ((y1 - y0) / 20).max(2);
    let mut best_x = seed_x;
    let mut best_score = 0i32;
    let lo = (seed_x - 3).max(roi.x + 1);
    let hi = (seed_x + 3).min(roi.right() - 2);
    for x in lo..=hi {
        let mut score = 0i32;
        let mut y = y0;
        while y <= y1 {
            let d = (luma(image, x, y) - luma(image, x + dir, y)).abs();
            if d >= 8 {
                score += d;
            }
            y += stride;
        }
        if score > best_score {
            best_score = score;
            best_x = x;
        }
    }
    Some(best_x)
}

fn count_supported_sides(image: &image::RgbaImage, rect: RectI) -> usize {
    let w = image.width() as i32;
    let h = image.height() as i32;
    let left = rect.x;
    let right = rect.right() - 1;
    let top = rect.y;
    let bottom = rect.bottom() - 1;
    let mut sides = 0;

    // Top side
    if top > 0 && top < h - 1 {
        let stride = ((right - left) / 20).max(2);
        let mut hit = 0;
        let mut total = 0;
        let mut x = left + 4;
        while x <= right - 4 {
            total += 1;
            if color_diff(image, x, top, x, top - 1) >= 20 {
                hit += 1;
            }
            x += stride;
        }
        if total > 0 && hit * 100 >= total * 55 {
            sides += 1;
        }
    }

    // Bottom side
    if bottom > 0 && bottom < h - 1 {
        let stride = ((right - left) / 20).max(2);
        let mut hit = 0;
        let mut total = 0;
        let mut x = left + 4;
        while x <= right - 4 {
            total += 1;
            if color_diff(image, x, bottom, x, bottom + 1) >= 20 {
                hit += 1;
            }
            x += stride;
        }
        if total > 0 && hit * 100 >= total * 55 {
            sides += 1;
        }
    }

    // Left side
    if left > 0 && left < w - 1 {
        let stride = ((bottom - top) / 20).max(2);
        let mut hit = 0;
        let mut total = 0;
        let mut y = top + 4;
        while y <= bottom - 4 {
            total += 1;
            if color_diff(image, left, y, left - 1, y) >= 20 {
                hit += 1;
            }
            y += stride;
        }
        if total > 0 && hit * 100 >= total * 55 {
            sides += 1;
        }
    }

    // Right side
    if right > 0 && right < w - 1 {
        let stride = ((bottom - top) / 20).max(2);
        let mut hit = 0;
        let mut total = 0;
        let mut y = top + 4;
        while y <= bottom - 4 {
            total += 1;
            if color_diff(image, right, y, right + 1, y) >= 20 {
                hit += 1;
            }
            y += stride;
        }
        if total > 0 && hit * 100 >= total * 55 {
            sides += 1;
        }
    }

    sides
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{MonitorInfo, WindowRect};

    #[test]
    fn detects_inner_visual_card_and_falls_back_to_window() {
        let mut img = image::RgbaImage::from_pixel(640, 480, image::Rgba([240, 240, 245, 255]));
        // Draw a distinct dark card at (100, 80, 200x120)
        for y in 80..200 {
            for x in 100..300 {
                img.put_pixel(x, y, image::Rgba([30, 41, 59, 255]));
            }
        }
        let screen = CapturedScreen {
            origin_x: 0,
            origin_y: 0,
            image: img,
            monitors: vec![MonitorInfo {
                name: "Primary".into(),
                rect: RectI::new(0, 0, 640, 480),
                scale_factor: 1.0,
                primary: true,
                logical_size: None,
            }],
            windows: vec![WindowRect {
                title: "Browser".into(),
                rect: RectI::new(20, 20, 600, 440),
            }],
        };

        // Cursor inside card snaps tightly to card bounds.
        let hit = detect_region_at(&screen, 180, 140, true);
        assert_eq!(hit.source, RegionSource::ContentBlock);
        assert!((hit.rect.x - 100).abs() <= 2);
        assert!((hit.rect.y - 80).abs() <= 2);
        assert!((hit.rect.width as i32 - 200).abs() <= 4);
        assert!((hit.rect.height as i32 - 120).abs() <= 4);

        // With content-block disabled, snaps to enclosing window.
        let win_hit = detect_region_at(&screen, 180, 140, false);
        assert_eq!(win_hit.source, RegionSource::Window("Browser".into()));
        assert_eq!(win_hit.rect, RectI::new(20, 20, 600, 440));
    }
}
