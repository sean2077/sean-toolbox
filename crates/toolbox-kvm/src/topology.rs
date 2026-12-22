//! 2D screen grid topology, outer monitor edge barrier geometry, proportional
//! coordinate mapping, and anti-mistrigger switch guards (delay / double-tap).

use crate::protocol::{DisplayRect, Edge};
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};
use toolbox_core::{GridCell, LinkPeerConfig, LinkTopologyConfig};

/// One barrier segment along an outer monitor edge (in logical desktop pixels).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EdgeSegment {
    pub edge: Edge,
    pub x1: i32,
    pub y1: i32,
    pub x2: i32,
    pub y2: i32,
}

impl EdgeSegment {
    pub fn length(&self) -> i32 {
        (self.x2 - self.x1).abs().max((self.y2 - self.y1).abs())
    }
}

/// 2D grid topology indexing both Hub and Peers by `(x, y)` cell coordinates.
#[derive(Debug, Clone)]
pub struct GridTopology {
    hub_id: String,
    cell_to_device: HashMap<GridCell, String>,
    device_to_cell: HashMap<String, GridCell>,
    peer_configs: HashMap<String, LinkPeerConfig>,
}

impl GridTopology {
    pub fn from_config(hub_id: impl Into<String>, config: &LinkTopologyConfig) -> Self {
        let hub_id = hub_id.into();
        let mut cell_to_device = HashMap::new();
        let mut device_to_cell = HashMap::new();
        let mut peer_configs = HashMap::new();

        cell_to_device.insert(config.hub_cell, hub_id.clone());
        device_to_cell.insert(hub_id.clone(), config.hub_cell);

        for peer in &config.peers {
            cell_to_device.insert(peer.cell, peer.device_id.clone());
            device_to_cell.insert(peer.device_id.clone(), peer.cell);
            peer_configs.insert(peer.device_id.clone(), peer.clone());
        }

        Self {
            hub_id,
            cell_to_device,
            device_to_cell,
            peer_configs,
        }
    }

    pub fn hub_id(&self) -> &str {
        &self.hub_id
    }

    pub fn peer_config(&self, device_id: &str) -> Option<&LinkPeerConfig> {
        self.peer_configs.get(device_id)
    }

    /// Look up the immediate 4-connected neighbor of `device_id` along `edge`.
    pub fn neighbor(&self, device_id: &str, edge: Edge) -> Option<&str> {
        let cell = self.device_to_cell.get(device_id)?;
        let (dx, dy) = edge.grid_delta();
        let next = GridCell::new(cell.x + dx, cell.y + dy);
        self.cell_to_device.get(&next).map(String::as_str)
    }

    /// Return all edges of `device_id` that currently connect to an online,
    /// KVM-enabled neighbor (including Hub itself).
    pub fn active_edges(
        &self,
        device_id: &str,
        online_peers: &HashSet<String>,
    ) -> Vec<(Edge, String)> {
        let mut out = Vec::new();
        for edge in Edge::ALL {
            if let Some(target) = self.neighbor(device_id, edge)
                && self.is_target_reachable(target, online_peers)
            {
                out.push((edge, target.to_owned()));
            }
        }
        out
    }

    /// Check whether `target` is either Hub itself or an online, KVM-enabled peer.
    pub fn is_target_reachable(&self, target: &str, online_peers: &HashSet<String>) -> bool {
        if target == self.hub_id {
            return true;
        }
        online_peers.contains(target)
            && self
                .peer_configs
                .get(target)
                .is_none_or(|cfg| cfg.kvm_enabled)
    }

    /// Return ordered list of online, KVM-enabled devices (Hub first, then peers sorted).
    pub fn cycle_order(&self, online_peers: &HashSet<String>) -> Vec<String> {
        let mut list = vec![self.hub_id.clone()];
        let mut peers: Vec<String> = self
            .peer_configs
            .values()
            .filter(|p| p.kvm_enabled && online_peers.contains(&p.device_id))
            .map(|p| p.device_id.clone())
            .collect();
        peers.sort();
        list.extend(peers);
        list
    }
}

/// Filter displays by an optional monitor name; falls back to all displays when
/// `filter_monitor` is `None` or doesn't match any connected display.
fn select_displays<'a>(
    displays: &'a [DisplayRect],
    filter_monitor: Option<&str>,
) -> Vec<&'a DisplayRect> {
    if let Some(name) = filter_monitor.filter(|n| !n.trim().is_empty()) {
        let matched: Vec<&DisplayRect> = displays.iter().filter(|d| d.name == name).collect();
        if !matched.is_empty() {
            return matched;
        }
    }
    displays.iter().collect()
}

/// Compute outer edge barrier segments for `displays` along `edge`, applying
/// optional single-monitor filtering and corner dead-zone trimming.
pub fn outer_edge_segments(
    displays: &[DisplayRect],
    edge: Edge,
    filter_monitor: Option<&str>,
    dead_zone_px: u16,
) -> Vec<EdgeSegment> {
    let selected = select_displays(displays, filter_monitor);
    if selected.is_empty() {
        return Vec::new();
    }
    let dz = i32::from(dead_zone_px);
    let mut segments = Vec::new();
    for d in &selected {
        // Keep only monitors that lie on the outer boundary for `edge` (not blocked by another monitor).
        let blocked = displays.iter().any(|other| {
            if std::ptr::eq(*d, other) {
                return false;
            }
            match edge {
                Edge::Left => {
                    other.right() <= d.x && ranges_overlap(other.y, other.bottom(), d.y, d.bottom())
                }
                Edge::Right => {
                    other.x >= d.right() && ranges_overlap(other.y, other.bottom(), d.y, d.bottom())
                }
                Edge::Top => {
                    other.bottom() <= d.y && ranges_overlap(other.x, other.right(), d.x, d.right())
                }
                Edge::Bottom => {
                    other.y >= d.bottom() && ranges_overlap(other.x, other.right(), d.x, d.right())
                }
            }
        });
        if blocked && filter_monitor.is_none() {
            continue;
        }
        let seg = match edge {
            Edge::Left => {
                let y1 = d.y + dz;
                let y2 = d.bottom() - dz;
                (y2 > y1).then_some(EdgeSegment {
                    edge,
                    x1: d.x,
                    y1,
                    x2: d.x,
                    y2,
                })
            }
            Edge::Right => {
                let y1 = d.y + dz;
                let y2 = d.bottom() - dz;
                (y2 > y1).then_some(EdgeSegment {
                    edge,
                    x1: d.right(),
                    y1,
                    x2: d.right(),
                    y2,
                })
            }
            Edge::Top => {
                let x1 = d.x + dz;
                let x2 = d.right() - dz;
                (x2 > x1).then_some(EdgeSegment {
                    edge,
                    x1,
                    y1: d.y,
                    x2,
                    y2: d.y,
                })
            }
            Edge::Bottom => {
                let x1 = d.x + dz;
                let x2 = d.right() - dz;
                (x2 > x1).then_some(EdgeSegment {
                    edge,
                    x1,
                    y1: d.bottom(),
                    x2,
                    y2: d.bottom(),
                })
            }
        };
        if let Some(s) = seg {
            segments.push(s);
        }
    }
    segments
}

fn ranges_overlap(a1: i32, a2: i32, b1: i32, b2: i32) -> bool {
    a1 < b2 && b1 < a2
}

/// Map a desktop cursor coordinate `(x, y)` on `edge` to normalized `[0, 65535]`.
pub fn position_to_norm_q16(
    displays: &[DisplayRect],
    edge: Edge,
    filter_monitor: Option<&str>,
    x: i32,
    y: i32,
) -> u16 {
    let selected = select_displays(displays, filter_monitor);
    if selected.is_empty() {
        return 32768;
    }
    let (min, max, val) = if edge.is_vertical_edge() {
        let min = selected.iter().map(|d| d.y).min().unwrap_or(0);
        let max = selected.iter().map(|d| d.bottom()).max().unwrap_or(1);
        (min, max, y)
    } else {
        let min = selected.iter().map(|d| d.x).min().unwrap_or(0);
        let max = selected.iter().map(|d| d.right()).max().unwrap_or(1);
        (min, max, x)
    };
    let span = (max - min).max(1) as f64;
    let ratio = ((val - min) as f64 / span).clamp(0.0, 1.0);
    (ratio * 65535.0).round() as u16
}

/// Map normalized `[0, 65535]` along `entry_edge` back to an interior landing
/// point `(x, y)` inside `displays` using a DPI-scaled inset so high-DPI
/// monitors do not immediately re-trigger the same boundary on micro-jitter.
pub fn norm_q16_to_position(
    displays: &[DisplayRect],
    entry_edge: Edge,
    filter_monitor: Option<&str>,
    norm_pos_q16: u16,
) -> (i32, i32) {
    let selected = select_displays(displays, filter_monitor);
    if selected.is_empty() {
        return (100, 100);
    }
    let ratio = f64::from(norm_pos_q16) / 65535.0;
    let scaled_inset = |d: &DisplayRect, span: u32| -> i32 {
        let base = ((12.0 * f64::from(d.scale_pct.max(100)) / 100.0).round() as i32).clamp(12, 24);
        base.min(((span as i32) / 4).max(1))
    };
    if entry_edge.is_vertical_edge() {
        let min_y = selected.iter().map(|d| d.y).min().unwrap_or(0);
        let max_y = selected.iter().map(|d| d.bottom()).max().unwrap_or(1);
        let y = (min_y + ((max_y - min_y) as f64 * ratio).round() as i32)
            .clamp(min_y + 1, (max_y - 1).max(min_y + 1));
        let target = selected
            .iter()
            .min_by_key(|d| {
                let dy = if y < d.y {
                    d.y - y
                } else if y > d.bottom() {
                    y - d.bottom()
                } else {
                    0
                };
                let edge_rank = match entry_edge {
                    Edge::Left => d.x,
                    Edge::Right => -d.right(),
                    _ => 0,
                };
                (dy, edge_rank)
            })
            .unwrap();
        let inset = scaled_inset(target, target.width);
        let x = match entry_edge {
            Edge::Left => target.x + inset,
            Edge::Right => target.right() - inset,
            _ => target.x + inset,
        };
        (
            x,
            y.clamp(target.y + 1, (target.bottom() - 1).max(target.y + 1)),
        )
    } else {
        let min_x = selected.iter().map(|d| d.x).min().unwrap_or(0);
        let max_x = selected.iter().map(|d| d.right()).max().unwrap_or(1);
        let x = (min_x + ((max_x - min_x) as f64 * ratio).round() as i32)
            .clamp(min_x + 1, (max_x - 1).max(min_x + 1));
        let target = selected
            .iter()
            .min_by_key(|d| {
                let dx = if x < d.x {
                    d.x - x
                } else if x > d.right() {
                    x - d.right()
                } else {
                    0
                };
                let edge_rank = match entry_edge {
                    Edge::Top => d.y,
                    Edge::Bottom => -d.bottom(),
                    _ => 0,
                };
                (dx, edge_rank)
            })
            .unwrap();
        let inset = scaled_inset(target, target.height);
        let y = match entry_edge {
            Edge::Top => target.y + inset,
            Edge::Bottom => target.bottom() - inset,
            _ => target.y + inset,
        };
        (
            x.clamp(target.x + 1, (target.right() - 1).max(target.x + 1)),
            y,
        )
    }
}

/// Detect up to two crossed outer screen edges at `(nx, ny)` relative to
/// desktop bounds `(min_x, min_y, max_x, max_y)`, ordered by overshoot
/// magnitude descending so diagonal corner swipes never trap the pointer on an
/// unconnected perpendicular edge. Optionally suppresses bounce-back across
/// `suppress_edge` during the post-entry grace window.
pub fn detect_exit_edges(
    nx: f64,
    ny: f64,
    bounds: (i32, i32, i32, i32),
    suppress_edge: Option<Edge>,
) -> ([Option<Edge>; 2], usize) {
    let (min_x, min_y, max_x, max_y) = bounds;
    let horiz = if nx < f64::from(min_x) {
        Some((Edge::Left, f64::from(min_x) - nx))
    } else if nx > f64::from(max_x) {
        Some((Edge::Right, nx - f64::from(max_x)))
    } else {
        None
    }
    .filter(|(e, _)| suppress_edge != Some(*e));

    let vert = if ny < f64::from(min_y) {
        Some((Edge::Top, f64::from(min_y) - ny))
    } else if ny > f64::from(max_y) {
        Some((Edge::Bottom, ny - f64::from(max_y)))
    } else {
        None
    }
    .filter(|(e, _)| suppress_edge != Some(*e));

    match (horiz, vert) {
        (Some((he, hd)), Some((ve, vd))) => {
            if vd >= hd {
                ([Some(ve), Some(he)], 2)
            } else {
                ([Some(he), Some(ve)], 2)
            }
        }
        (Some((he, _)), None) => ([Some(he), None], 1),
        (None, Some((ve, _))) => ([Some(ve), None], 1),
        (None, None) => ([None, None], 0),
    }
}

/// Convert physical virtual-desktop coordinates `(ix, iy)` into normalized
/// `SendInput(MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK)` `[0, 65535]`
/// coordinates targeting the center of pixel `(ix, iy)`.
///
/// Using pixel-center mapping `((2 * u + 1) * 65536) / (2 * span)` ensures
/// exact 1:1 round-trip under both `((dx * span) >> 16)` and
/// `round(dx * (span - 1) / 65535)` across single- and multi-monitor layouts,
/// including negative virtual-screen origins.
pub fn pixel_to_virtual_desktop_abs(
    ix: i32,
    iy: i32,
    virtual_metrics: (i32, i32, i32, i32),
) -> (i32, i32) {
    let (vx, vy, vw, vh) = virtual_metrics;
    let map_axis = |pos: i32, origin: i32, span: i32| -> i32 {
        let span = i64::from(span.max(1));
        let rel = (i64::from(pos) - i64::from(origin)).clamp(0, span - 1);
        (((rel * 2 + 1) * 65536) / (2 * span)).clamp(0, 65535) as i32
    };
    (map_axis(ix, vx, vw), map_axis(iy, vy, vh))
}

/// Clamp `(x, y)` onto the nearest actual display rectangle in `displays`.
///
/// Prevents the emulated pointer from wandering into invisible dead corners of
/// the virtual bounding box on mismatched / L-shaped multi-monitor layouts.
pub fn clamp_to_displays(displays: &[DisplayRect], x: f64, y: f64) -> (f64, f64) {
    if displays.is_empty() {
        return (x, y);
    }
    let mut best = (x, y);
    let mut best_dist_sq = f64::INFINITY;
    for d in displays {
        let min_x = f64::from(d.x);
        let max_x = f64::from((d.right() - 1).max(d.x));
        let min_y = f64::from(d.y);
        let max_y = f64::from((d.bottom() - 1).max(d.y));
        if x >= min_x && x <= max_x && y >= min_y && y <= max_y {
            return (x, y);
        }
        let cx = x.clamp(min_x, max_x);
        let cy = y.clamp(min_y, max_y);
        let dx = x - cx;
        let dy = y - cy;
        let dist_sq = dx * dx + dy * dy;
        if dist_sq < best_dist_sq {
            best_dist_sq = dist_sq;
            best = (cx, cy);
        }
    }
    best
}

/// Center of the primary display (used as fallback when releasing capture or
/// switching by hotkey).
pub fn primary_display_center(displays: &[DisplayRect]) -> (i32, i32) {
    let target = displays
        .iter()
        .find(|d| d.primary)
        .or_else(|| displays.first());
    match target {
        Some(d) => (d.x + (d.width as i32) / 2, d.y + (d.height as i32) / 2),
        None => (400, 300),
    }
}

/// Optional anti-mistrigger guard for edge crossings (`switch_delay_ms` / `double_tap_ms`).
#[derive(Debug, Default)]
pub struct SwitchGuard {
    delay: Duration,
    double_tap: Duration,
    pending_edge: Option<(Edge, Instant)>,
    last_tap: Option<(Edge, Instant)>,
}

impl SwitchGuard {
    pub fn new(switch_delay_ms: u32, double_tap_ms: u32) -> Self {
        Self {
            delay: Duration::from_millis(u64::from(switch_delay_ms)),
            double_tap: Duration::from_millis(u64::from(double_tap_ms)),
            pending_edge: None,
            last_tap: None,
        }
    }

    /// Evaluate an edge contact at `now`. Returns `true` when switching is allowed.
    pub fn on_edge_hit(&mut self, edge: Edge, now: Instant) -> bool {
        if !self.double_tap.is_zero() {
            if let Some((prev_edge, prev_time)) = self.last_tap
                && prev_edge == edge
                && now.duration_since(prev_time) <= self.double_tap
            {
                self.last_tap = None;
                return true;
            }
            self.last_tap = Some((edge, now));
            return false;
        }
        if !self.delay.is_zero() {
            match self.pending_edge {
                Some((prev_edge, started)) if prev_edge == edge => {
                    if now.duration_since(started) >= self.delay {
                        self.pending_edge = None;
                        return true;
                    }
                    return false;
                }
                _ => {
                    self.pending_edge = Some((edge, now));
                    return false;
                }
            }
        }
        true
    }

    pub fn reset(&mut self) {
        self.pending_edge = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dual_monitors() -> Vec<DisplayRect> {
        vec![
            DisplayRect {
                name: "HDMI-A-1".into(),
                x: 0,
                y: 0,
                width: 2048,
                height: 1152,
                scale_pct: 125,
                primary: true,
            },
            DisplayRect {
                name: "HDMI-A-2".into(),
                x: 2048,
                y: 0,
                width: 2560,
                height: 1440,
                scale_pct: 100,
                primary: false,
            },
        ]
    }

    #[test]
    fn grid_topology_resolves_hub_and_peer_to_peer_neighbors() {
        let cfg = LinkTopologyConfig {
            hub_cell: GridCell::new(2, 2),
            peers: vec![
                LinkPeerConfig {
                    device_id: "w11".into(),
                    cell: GridCell::new(2, 3),
                    ..Default::default()
                },
                LinkPeerConfig {
                    device_id: "mbp".into(),
                    cell: GridCell::new(3, 3),
                    ..Default::default()
                },
            ],
        };
        let topo = GridTopology::from_config("u26", &cfg);
        assert_eq!(topo.neighbor("u26", Edge::Bottom), Some("w11"));
        assert_eq!(topo.neighbor("w11", Edge::Top), Some("u26"));
        assert_eq!(topo.neighbor("w11", Edge::Right), Some("mbp"));
        assert_eq!(topo.neighbor("mbp", Edge::Left), Some("w11"));
        assert_eq!(topo.neighbor("u26", Edge::Left), None);
    }

    #[test]
    fn dual_monitor_bottom_edge_maps_proportionally_and_supports_filter() {
        let displays = dual_monitors();
        let all_bottom = outer_edge_segments(&displays, Edge::Bottom, None, 16);
        assert_eq!(all_bottom.len(), 2);
        assert_eq!(all_bottom[0].x1, 16);
        assert_eq!(all_bottom[0].x2, 2032);
        assert_eq!(all_bottom[1].x1, 2064);
        assert_eq!(all_bottom[1].x2, 4592);

        let only_second = outer_edge_segments(&displays, Edge::Bottom, Some("HDMI-A-2"), 16);
        assert_eq!(only_second.len(), 1);
        assert_eq!(only_second[0].x1, 2064);

        let mid = position_to_norm_q16(&displays, Edge::Bottom, None, 2304, 1440);
        assert!((32000..=33500).contains(&mid), "mid={mid}");

        let w11_screen = vec![DisplayRect {
            name: "DISPLAY1".into(),
            x: 0,
            y: 0,
            width: 2560,
            height: 1440,
            scale_pct: 150,
            primary: true,
        }];
        let (lx, ly) = norm_q16_to_position(&w11_screen, Edge::Top, None, mid);
        assert!((1250..=1310).contains(&lx), "lx={lx}");
        assert_eq!(ly, 18);
    }

    #[test]
    fn detect_exit_edges_handles_corners_and_entry_bounce_suppression() {
        let bounds = (0, 0, 2879, 1799);
        // Diagonal up-left with larger vertical overshoot prefers Top, still reports Left.
        let (edges, count) = detect_exit_edges(-3.0, -14.0, bounds, None);
        assert_eq!(count, 2);
        assert_eq!(edges, [Some(Edge::Top), Some(Edge::Left)]);

        // Post-entry grace suppresses accidental Top bounce while keeping Left.
        let (edges, count) = detect_exit_edges(-3.0, -14.0, bounds, Some(Edge::Top));
        assert_eq!(count, 1);
        assert_eq!(edges, [Some(Edge::Left), None]);

        // Pure Top bounce inside grace window produces no exit.
        let (edges, count) = detect_exit_edges(1000.0, -4.0, bounds, Some(Edge::Top));
        assert_eq!(count, 0);
        assert_eq!(edges, [None, None]);
    }

    #[test]
    fn pixel_to_virtual_desktop_abs_round_trips_exact_pixels_across_layouts() {
        for &(vx, vy, vw, vh) in &[
            (0, 0, 1920, 1080),
            (0, 0, 2560, 1440),
            (0, 0, 2880, 1800),
            (0, 0, 3840, 2160),
            (-1920, -360, 4480, 1800),
        ] {
            for x in [vx, vx + 1, vx + vw / 2, vx + vw - 2, vx + vw - 1] {
                let (dx, _) = pixel_to_virtual_desktop_abs(x, vy, (vx, vy, vw, vh));
                assert!((0..=65535).contains(&dx));
                // Verify exact round-trip under both kernel floor-shift (`>> 16`)
                // and inclusive 65535 rounding.
                let px_shift = vx + ((i64::from(dx) * i64::from(vw)) >> 16) as i32;
                let px_round = vx + ((i64::from(dx) * i64::from(vw - 1) + 32767) / 65535) as i32;
                assert_eq!(px_shift, x, "vx={vx} vw={vw} x={x} dx={dx}");
                assert_eq!(px_round, x, "vx={vx} vw={vw} x={x} dx={dx}");
            }
            for y in [vy, vy + 1, vy + vh / 2, vy + vh - 2, vy + vh - 1] {
                let (_, dy) = pixel_to_virtual_desktop_abs(vx, y, (vx, vy, vw, vh));
                assert!((0..=65535).contains(&dy));
                let py_shift = vy + ((i64::from(dy) * i64::from(vh)) >> 16) as i32;
                let py_round = vy + ((i64::from(dy) * i64::from(vh - 1) + 32767) / 65535) as i32;
                assert_eq!(py_shift, y, "vy={vy} vh={vh} y={y} dy={dy}");
                assert_eq!(py_round, y, "vy={vy} vh={vh} y={y} dy={dy}");
            }
        }
        // Out-of-bounds inputs clamp safely inside [0, 65535].
        let (dx_lo, dy_lo) = pixel_to_virtual_desktop_abs(-500, -500, (0, 0, 2560, 1440));
        let (dx_hi, dy_hi) = pixel_to_virtual_desktop_abs(9999, 9999, (0, 0, 2560, 1440));
        assert_eq!(
            dx_lo,
            pixel_to_virtual_desktop_abs(0, 0, (0, 0, 2560, 1440)).0
        );
        assert_eq!(
            dy_lo,
            pixel_to_virtual_desktop_abs(0, 0, (0, 0, 2560, 1440)).1
        );
        assert_eq!(
            dx_hi,
            pixel_to_virtual_desktop_abs(2559, 1439, (0, 0, 2560, 1440)).0
        );
        assert_eq!(
            dy_hi,
            pixel_to_virtual_desktop_abs(2559, 1439, (0, 0, 2560, 1440)).1
        );
    }

    #[test]
    fn clamp_to_displays_keeps_pointer_out_of_l_shaped_dead_zones() {
        let displays = dual_monitors(); // 2048x1152 at (0,0) + 2560x1440 at (2048,0)
        // Inside monitor 1: unchanged.
        assert_eq!(clamp_to_displays(&displays, 500.5, 600.25), (500.5, 600.25));
        // Inside dead corner below monitor 1 (x=1900, y=1300): closest is monitor 1 bottom (1900, 1151)
        // vs monitor 2 left (2048, 1300); dy=149 vs dx=148 -> monitor 2 left (2048, 1300).
        assert_eq!(
            clamp_to_displays(&displays, 1900.0, 1300.0),
            (2048.0, 1300.0)
        );
        // Deeper left in dead corner (x=1000, y=1300): clamps up to monitor 1 bottom (1000, 1151).
        assert_eq!(
            clamp_to_displays(&displays, 1000.0, 1300.0),
            (1000.0, 1151.0)
        );
    }

    #[test]
    fn switch_guard_enforces_double_tap_and_delay() {
        let t0 = Instant::now();
        let mut dt = SwitchGuard::new(0, 250);
        assert!(!dt.on_edge_hit(Edge::Bottom, t0));
        assert!(dt.on_edge_hit(Edge::Bottom, t0 + Duration::from_millis(120)));
        assert!(!dt.on_edge_hit(Edge::Bottom, t0 + Duration::from_millis(500)));

        let mut dl = SwitchGuard::new(200, 0);
        assert!(!dl.on_edge_hit(Edge::Right, t0));
        assert!(!dl.on_edge_hit(Edge::Right, t0 + Duration::from_millis(100)));
        assert!(dl.on_edge_hit(Edge::Right, t0 + Duration::from_millis(210)));
    }
}
