//! Monitor geometry, spatial ordering, position labeling, and popover anchor math.

use crate::config::PopoverSize;
use serde::{Deserialize, Serialize};

/// Right-edge margin (logical px) when anchoring a window bottom-right on a monitor.
pub const POPOVER_MARGIN_RIGHT_LOGICAL: i32 = 16;
/// Bottom-edge margin (logical px) above the taskbar/panel when anchoring bottom-right.
pub const POPOVER_MARGIN_BOTTOM_LOGICAL: i32 = 64;
/// Horizontal/bottom edge padding (logical px) when clamping a macOS menu-bar popover.
pub const MACOS_POPOVER_EDGE_MARGIN_LOGICAL: i32 = 8;
/// Vertical gap (logical px) between the macOS menu bar / tray icon and the popover top edge.
pub const MACOS_POPOVER_BELOW_TRAY_GAP_LOGICAL: i32 = 8;
/// Minimum macOS menu bar height (logical px) used when no tray rect height is available.
pub const MACOS_MENU_BAR_MIN_HEIGHT_LOGICAL: i32 = 24;

/// Logical monitor geometry used by the in-app popover monitor picker and window placement.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MonitorInfo {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub scale: f64,
    pub is_primary: bool,
}

impl MonitorInfo {
    fn center_x(&self) -> f64 {
        self.x as f64 + (self.width.max(1) as f64) * 0.5
    }

    fn center_y(&self) -> f64 {
        self.y as f64 + (self.height.max(1) as f64) * 0.5
    }
}

/// Extract the representative click point from a tray click event's cursor `position` and icon `rect`.
///
/// - When `rect` has positive dimensions (`rect_w > 0 && rect_h > 0`), uses the center of `rect`.
/// - Otherwise (e.g. Linux `ksni`, where `rect` is `0x0`), uses `(pos_x, pos_y)` while rejecting
///   the Wayland SNI `Activate(0, 0)` sentinel so callers fall back to `preferred_monitor`.
pub fn resolve_tray_click_point(
    pos_x: f64,
    pos_y: f64,
    rect_x: f64,
    rect_y: f64,
    rect_w: f64,
    rect_h: f64,
) -> Option<(f64, f64)> {
    if rect_x.is_finite()
        && rect_y.is_finite()
        && rect_w.is_finite()
        && rect_h.is_finite()
        && rect_w > 0.0
        && rect_h > 0.0
    {
        return Some((rect_x + rect_w * 0.5, rect_y + rect_h * 0.5));
    }

    if !pos_x.is_finite() || !pos_y.is_finite() {
        return None;
    }

    // KDE Plasma / Wayland StatusNotifierItem often sends `Activate(0, 0)` with a `0x0` rect
    // when no pointer coordinates are available; treat it as unknown so we fall back cleanly.
    if pos_x == 0.0 && pos_y == 0.0 {
        return None;
    }

    Some((pos_x, pos_y))
}

/// Resolve which monitor index contains the tray/cursor point `(px_x, px_y)`.
///
/// - Ignores non-finite coordinates and the `(0.0, 0.0)` Wayland SNI sentinel (`None`).
/// - First checks each monitor's direct `[x, x + width) × [y, y + height)` bounds.
/// - If no monitor matches directly, falls back to checking DPI-scaled bounds
///   `[x * scale, (x + width) * scale) × [y * scale, (y + height) * scale)` for mixed-DPI setups
///   where tray events report physical pixels against logical `MonitorInfo` entries.
pub fn monitor_at_point(monitors: &[MonitorInfo], px_x: f64, px_y: f64) -> Option<usize> {
    if !px_x.is_finite() || !px_y.is_finite() || (px_x == 0.0 && px_y == 0.0) {
        return None;
    }

    if let Some(idx) = monitors.iter().position(|m| {
        if m.width <= 0 || m.height <= 0 {
            return false;
        }
        let x0 = m.x as f64;
        let y0 = m.y as f64;
        let x1 = (m.x + m.width) as f64;
        let y1 = (m.y + m.height) as f64;
        px_x >= x0 && px_x < x1 && px_y >= y0 && px_y < y1
    }) {
        return Some(idx);
    }

    monitors.iter().position(|m| {
        if m.width <= 0 || m.height <= 0 {
            return false;
        }
        let scale = if m.scale > 0.0 && m.scale.is_finite() {
            m.scale
        } else {
            1.0
        };
        if (scale - 1.0).abs() < f64::EPSILON {
            return false;
        }
        let x0 = m.x as f64 * scale;
        let y0 = m.y as f64 * scale;
        let x1 = (m.x + m.width) as f64 * scale;
        let y1 = (m.y + m.height) as f64 * scale;
        px_x >= x0 && px_x < x1 && px_y >= y0 && px_y < y1
    })
}

/// Compute the macOS menu-bar popover logical `(x, y)` position centered directly below
/// the clicked tray icon and clamped cleanly within `monitor` with an 8px margin.
pub fn compute_macos_popover_below_tray(
    monitor: &MonitorInfo,
    tray_center_x_logical: f64,
    tray_bottom_y_logical: f64,
    win_w: u32,
    win_h: u32,
) -> (i32, i32) {
    let desired_x = if tray_center_x_logical.is_finite() {
        (tray_center_x_logical - (win_w as f64) * 0.5).round() as i32
    } else {
        monitor.x + monitor.width - win_w as i32 - MACOS_POPOVER_EDGE_MARGIN_LOGICAL
    };

    let min_x = monitor.x + MACOS_POPOVER_EDGE_MARGIN_LOGICAL;
    let max_x = (monitor.x + monitor.width - win_w as i32 - MACOS_POPOVER_EDGE_MARGIN_LOGICAL)
        .max(monitor.x);
    let pos_x = if min_x <= max_x {
        desired_x.clamp(min_x, max_x)
    } else {
        monitor.x
    };

    let min_menu_bottom = monitor.y + MACOS_MENU_BAR_MIN_HEIGHT_LOGICAL;
    let menu_bottom = if tray_bottom_y_logical.is_finite() {
        (tray_bottom_y_logical.round() as i32).max(min_menu_bottom)
    } else {
        min_menu_bottom
    };
    let desired_y = menu_bottom + MACOS_POPOVER_BELOW_TRAY_GAP_LOGICAL;
    let max_y = (monitor.y + monitor.height - win_h as i32 - MACOS_POPOVER_EDGE_MARGIN_LOGICAL)
        .max(monitor.y);
    let pos_y = desired_y.min(max_y).max(monitor.y);

    (pos_x, pos_y)
}

/// Fallback macOS popover logical `(x, y)` anchor at top-right directly below the menu bar
/// when opened without a tray click rect (e.g. CLI `--toggle` or menu item).
pub fn compute_macos_popover_top_right(
    monitor: &MonitorInfo,
    win_w: u32,
    win_h: u32,
) -> (i32, i32) {
    let tray_x = (monitor.x + monitor.width - MACOS_POPOVER_EDGE_MARGIN_LOGICAL) as f64;
    let tray_y = (monitor.y + MACOS_MENU_BAR_MIN_HEIGHT_LOGICAL) as f64;
    compute_macos_popover_below_tray(monitor, tray_x, tray_y, win_w, win_h)
}

/// Select the preferred monitor by name (exact, then case-insensitive), falling back
/// to the primary monitor, then the first monitor.
pub fn select_monitor<'a>(
    monitors: &'a [MonitorInfo],
    preferred: Option<&str>,
) -> Option<&'a MonitorInfo> {
    preferred
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .and_then(|pref| {
            monitors
                .iter()
                .find(|m| m.name == pref)
                .or_else(|| monitors.iter().find(|m| m.name.eq_ignore_ascii_case(pref)))
        })
        .or_else(|| monitors.iter().find(|m| m.is_primary))
        .or_else(|| monitors.first())
}

/// Compute bottom-right logical `(x, y)` anchor for a window of logical size `(win_w, win_h)`
/// on `monitor`, clamped so the top-left corner never leaves the monitor's origin.
pub fn compute_monitor_bottom_right(monitor: &MonitorInfo, win_w: u32, win_h: u32) -> (i32, i32) {
    let pos_x = (monitor.x + monitor.width - win_w as i32 - POPOVER_MARGIN_RIGHT_LOGICAL)
        .max(monitor.x);
    let pos_y = (monitor.y + monitor.height - win_h as i32 - POPOVER_MARGIN_BOTTOM_LOGICAL)
        .max(monitor.y);
    (pos_x, pos_y)
}

/// Compute the bottom-right logical `(x, y)` anchor for a popover on the preferred (or primary) monitor.
pub fn compute_popover_position(
    monitors: &[MonitorInfo],
    preferred: Option<&str>,
    size: PopoverSize,
) -> Option<(i32, i32, String)> {
    let chosen = select_monitor(monitors, preferred)?;
    let (w, h) = size.dimensions();
    let (pos_x, pos_y) = compute_monitor_bottom_right(chosen, w, h);
    Some((pos_x, pos_y, chosen.name.clone()))
}

/// Compute the bottom-right **physical** `(x, y)` anchor on a monitor with physical bounds
/// `(mon_x, mon_y, mon_w, mon_h)` and DPI `scale`, for a window of logical size `(win_w, win_h)`.
///
/// Using physical coordinates avoids mixed-DPI scaling errors on Windows 10 when moving a window
/// between monitors that have different scale factors (e.g. 150% laptop + 100% external).
pub fn compute_physical_monitor_bottom_right(
    mon_x: i32,
    mon_y: i32,
    mon_w: u32,
    mon_h: u32,
    scale: f64,
    win_logical_w: u32,
    win_logical_h: u32,
) -> (i32, i32) {
    let eff_scale = if scale > 0.0 && scale.is_finite() {
        scale
    } else {
        1.0
    };
    let phys_w = (win_logical_w as f64 * eff_scale).round() as i32;
    let phys_h = (win_logical_h as f64 * eff_scale).round() as i32;
    let margin_x = (POPOVER_MARGIN_RIGHT_LOGICAL as f64 * eff_scale).round() as i32;
    let margin_y = (POPOVER_MARGIN_BOTTOM_LOGICAL as f64 * eff_scale).round() as i32;

    let pos_x = (mon_x + mon_w as i32 - phys_w - margin_x).max(mon_x);
    let pos_y = (mon_y + mon_h as i32 - phys_h - margin_y).max(mon_y);
    (pos_x, pos_y)
}

fn build_spatial_rows(monitors: &[MonitorInfo]) -> Vec<Vec<usize>> {
    if monitors.is_empty() {
        return Vec::new();
    }

    let mut order: Vec<usize> = (0..monitors.len()).collect();
    order.sort_by(|&a, &b| {
        monitors[a]
            .center_y()
            .total_cmp(&monitors[b].center_y())
            .then_with(|| monitors[a].center_x().total_cmp(&monitors[b].center_x()))
            .then_with(|| monitors[a].name.cmp(&monitors[b].name))
    });

    struct Row {
        min_y: i32,
        max_y: i32,
        indices: Vec<usize>,
    }

    let mut rows: Vec<Row> = Vec::new();
    for idx in order {
        let m = &monitors[idx];
        let m_top = m.y;
        let m_bot = m.y + m.height.max(1);

        let mut matched_row: Option<usize> = None;
        for (row_idx, row) in rows.iter().enumerate() {
            let overlap = (m_bot.min(row.max_y) - m_top.max(row.min_y)).max(0);
            let min_h = (m_bot - m_top).min(row.max_y - row.min_y).max(1);
            if (overlap as f64) / (min_h as f64) >= 0.35 {
                matched_row = Some(row_idx);
                break;
            }
        }

        if let Some(row_idx) = matched_row {
            let row = &mut rows[row_idx];
            row.min_y = row.min_y.min(m_top);
            row.max_y = row.max_y.max(m_bot);
            row.indices.push(idx);
        } else {
            rows.push(Row {
                min_y: m_top,
                max_y: m_bot,
                indices: vec![idx],
            });
        }
    }

    rows.sort_by(|a, b| {
        let ay = a.indices.iter().map(|&i| monitors[i].center_y()).sum::<f64>()
            / (a.indices.len() as f64);
        let by = b.indices.iter().map(|&i| monitors[i].center_y()).sum::<f64>()
            / (b.indices.len() as f64);
        ay.total_cmp(&by)
    });

    for row in &mut rows {
        row.indices.sort_by(|&a, &b| {
            monitors[a]
                .center_x()
                .total_cmp(&monitors[b].center_x())
                .then_with(|| monitors[a].y.cmp(&monitors[b].y))
                .then_with(|| monitors[a].name.cmp(&monitors[b].name))
        });
    }

    rows.into_iter().map(|r| r.indices).collect()
}

/// Sort monitors into physical desk order (rows top-to-bottom, left-to-right within each row).
pub fn sort_monitors_spatially(monitors: &mut Vec<MonitorInfo>) {
    let rows = build_spatial_rows(monitors);
    let sorted: Vec<MonitorInfo> = rows
        .into_iter()
        .flatten()
        .map(|idx| monitors[idx].clone())
        .collect();
    *monitors = sorted;
}

/// Compute concise spatial position labels (e.g. `"Left"`, `"Mid-L"`, `"Mid-R"`, `"Right"`,
/// `"Top"`, `"Bottom-R"`) aligned with `monitors`. Returns `None` for a single monitor.
pub fn describe_monitor_positions(monitors: &[MonitorInfo]) -> Vec<Option<String>> {
    if monitors.len() <= 1 {
        return vec![None; monitors.len()];
    }

    let rows = build_spatial_rows(monitors);
    let num_rows = rows.len();
    let mut labels = vec![None; monitors.len()];

    for (row_idx, row) in rows.iter().enumerate() {
        let num_cols = row.len();
        let row_prefix: Option<String> = if num_rows == 1 {
            None
        } else if num_rows == 2 {
            Some(if row_idx == 0 { "Top" } else { "Bottom" }.to_string())
        } else if num_rows == 3 {
            Some(
                match row_idx {
                    0 => "Top",
                    1 => "Mid",
                    _ => "Bottom",
                }
                .to_string(),
            )
        } else {
            Some(format!("Row {}", row_idx + 1))
        };

        for (col_idx, &mon_idx) in row.iter().enumerate() {
            let label = match (&row_prefix, num_cols) {
                (None, 2) => if col_idx == 0 { "Left" } else { "Right" }.to_string(),
                (None, 3) => match col_idx {
                    0 => "Left",
                    1 => "Center",
                    _ => "Right",
                }
                .to_string(),
                (None, 4) => match col_idx {
                    0 => "Left",
                    1 => "Mid-L",
                    2 => "Mid-R",
                    _ => "Right",
                }
                .to_string(),
                (None, _) => format!("#{}", col_idx + 1),
                (Some(prefix), 1) => prefix.clone(),
                (Some(prefix), 2) => {
                    format!("{prefix}-{}", if col_idx == 0 { "L" } else { "R" })
                }
                (Some(prefix), 3) => match col_idx {
                    0 => format!("{prefix}-L"),
                    1 => prefix.clone(),
                    _ => format!("{prefix}-R"),
                },
                (Some(prefix), 4) => match col_idx {
                    0 => format!("{prefix} L"),
                    1 => format!("{prefix} ML"),
                    2 => format!("{prefix} MR"),
                    _ => format!("{prefix} R"),
                },
                (Some(prefix), _) => format!("{prefix} #{}", col_idx + 1),
            };
            labels[mon_idx] = Some(label);
        }
    }

    labels
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mon(name: &str, x: i32, y: i32, width: i32, height: i32, is_primary: bool) -> MonitorInfo {
        MonitorInfo {
            name: name.to_string(),
            x,
            y,
            width,
            height,
            scale: 1.0,
            is_primary,
        }
    }

    #[test]
    fn sorts_and_labels_four_horizontal_monitors_left_to_right() {
        let mut monitors = vec![
            mon("HDMI-A-1", 7680, 0, 1920, 1080, false),
            mon("DP-2", 2560, 0, 2560, 1440, true),
            mon("DP-1", 0, 0, 2560, 1440, false),
            mon("DP-3", 5120, 0, 2560, 1440, false),
        ];

        sort_monitors_spatially(&mut monitors);
        let names: Vec<&str> = monitors.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, vec!["DP-1", "DP-2", "DP-3", "HDMI-A-1"]);

        let labels = describe_monitor_positions(&monitors);
        assert_eq!(
            labels,
            vec![
                Some("Left".to_string()),
                Some("Mid-L".to_string()),
                Some("Mid-R".to_string()),
                Some("Right".to_string()),
            ]
        );
    }

    #[test]
    fn labels_stacked_top_and_three_bottom_monitors() {
        let mut monitors = vec![
            mon("DP-1", 0, 1440, 2560, 1440, false),
            mon("DP-2", 2560, 1440, 2560, 1440, true),
            mon("DP-3", 5120, 1440, 2560, 1440, false),
            mon("HDMI-A-1", 2560, 0, 2560, 1440, false),
        ];

        sort_monitors_spatially(&mut monitors);
        let names: Vec<&str> = monitors.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, vec!["HDMI-A-1", "DP-1", "DP-2", "DP-3"]);

        let labels = describe_monitor_positions(&monitors);
        assert_eq!(
            labels,
            vec![
                Some("Top".to_string()),
                Some("Bottom-L".to_string()),
                Some("Bottom".to_string()),
                Some("Bottom-R".to_string()),
            ]
        );
    }

    #[test]
    fn labels_single_monitor_as_none_and_two_by_two_grid() {
        let single = vec![mon("DP-1", 0, 0, 2560, 1440, true)];
        assert_eq!(describe_monitor_positions(&single), vec![None]);

        let mut grid = vec![
            mon("BR", 1920, 1080, 1920, 1080, false),
            mon("TL", 0, 0, 1920, 1080, false),
            mon("BL", 0, 1080, 1920, 1080, true),
            mon("TR", 1920, 0, 1920, 1080, false),
        ];
        sort_monitors_spatially(&mut grid);
        assert_eq!(
            describe_monitor_positions(&grid),
            vec![
                Some("Top-L".to_string()),
                Some("Top-R".to_string()),
                Some("Bottom-L".to_string()),
                Some("Bottom-R".to_string()),
            ]
        );
    }

    #[test]
    fn computes_mixed_dpi_physical_anchor_accurately() {
        // External 100% monitor at physical x=3840, y=0, 2560x1440
        let (px, py) = compute_physical_monitor_bottom_right(3840, 0, 2560, 1440, 1.0, 430, 660);
        assert_eq!((px, py), (3840 + 2560 - 430 - 16, 1440 - 660 - 64));

        // 150% HiDPI laptop monitor at physical (0, 0), 3840x2160
        let (hx, hy) = compute_physical_monitor_bottom_right(0, 0, 3840, 2160, 1.5, 430, 660);
        assert_eq!((hx, hy), (3840 - 645 - 24, 2160 - 990 - 96));
    }

    #[test]
    fn monitor_at_point_detects_four_monitors_and_rejects_sentinel() {
        let monitors = vec![
            mon("DP-1", 0, 0, 2560, 1440, false),
            mon("DP-2", 2560, 0, 2560, 1440, true),
            mon("DP-3", 5120, 0, 2560, 1440, false),
            mon("HDMI-A-1", 7680, 0, 1920, 1080, false),
        ];

        assert_eq!(monitor_at_point(&monitors, 2400.0, 1420.0), Some(0));
        assert_eq!(monitor_at_point(&monitors, 5000.0, 1420.0), Some(1));
        assert_eq!(monitor_at_point(&monitors, 7500.0, 1420.0), Some(2));
        assert_eq!(monitor_at_point(&monitors, 9500.0, 1060.0), Some(3));

        // Exact left/top edge inclusive, right/bottom edge exclusive
        assert_eq!(monitor_at_point(&monitors, 2560.0, 0.0), Some(1));
        assert_eq!(monitor_at_point(&monitors, 9600.0, 500.0), None);

        // KDE Wayland SNI `Activate(0, 0)` sentinel returns None -> fallback to preferred_monitor
        assert_eq!(monitor_at_point(&monitors, 0.0, 0.0), None);
        assert_eq!(monitor_at_point(&monitors, f64::NAN, 100.0), None);
        assert_eq!(resolve_tray_click_point(0.0, 0.0, 0.0, 0.0, 0.0, 0.0), None);
        // Valid non-zero rect overrides (0, 0) cursor position using rect center
        assert_eq!(
            resolve_tray_click_point(0.0, 0.0, 2400.0, 0.0, 32.0, 24.0),
            Some((2416.0, 12.0))
        );
    }

    #[test]
    fn monitor_at_point_handles_negative_coordinates_and_mixed_dpi() {
        // Negative-origin monitor left of primary
        let left_primary = vec![
            mon("Left", -1920, 0, 1920, 1080, false),
            mon("Primary", 0, 0, 2560, 1440, true),
        ];
        assert_eq!(monitor_at_point(&left_primary, -100.0, 1060.0), Some(0));
        assert_eq!(monitor_at_point(&left_primary, -1920.0, 0.0), Some(0));
        assert_eq!(monitor_at_point(&left_primary, -1921.0, 500.0), None);
        assert_eq!(monitor_at_point(&left_primary, 1200.0, 1420.0), Some(1));

        // Mixed DPI (Windows-style): 150% HiDPI laptop (physical 0..3840 x 0..2160) + 100% external (3840..6400)
        let mixed = vec![
            MonitorInfo {
                name: "Laptop".to_string(),
                x: 0,
                y: 0,
                width: 2560,
                height: 1440,
                scale: 1.5,
                is_primary: true,
            },
            MonitorInfo {
                name: "External".to_string(),
                x: 3840,
                y: 0,
                width: 2560,
                height: 1440,
                scale: 1.0,
                is_primary: false,
            },
        ];
        // Physical click near bottom-right of 150% HiDPI laptop
        assert_eq!(monitor_at_point(&mixed, 3700.0, 2120.0), Some(0));
        // Physical click near bottom-right of 100% external monitor
        assert_eq!(monitor_at_point(&mixed, 6200.0, 1420.0), Some(1));

        // Mixed DPI (KDE logical coords): DP-1 at (0,0) 2560x1440 @ 1.5x, DP-2 at (2560,0) 2560x1440 @ 1.0x
        let kde_logical = vec![
            MonitorInfo {
                name: "DP-1".to_string(),
                x: 0,
                y: 0,
                width: 2560,
                height: 1440,
                scale: 1.5,
                is_primary: false,
            },
            MonitorInfo {
                name: "DP-2".to_string(),
                x: 2560,
                y: 0,
                width: 2560,
                height: 1440,
                scale: 1.0,
                is_primary: true,
            },
        ];
        assert_eq!(monitor_at_point(&kde_logical, 2400.0, 1420.0), Some(0));
        assert_eq!(monitor_at_point(&kde_logical, 3000.0, 1420.0), Some(1));
    }

    #[test]
    fn computes_macos_popover_below_tray_with_clamping() {
        let macbook = MonitorInfo {
            name: "Built-in Retina Display".to_string(),
            x: 0,
            y: 0,
            width: 1440,
            height: 900,
            scale: 2.0,
            is_primary: true,
        };

        // Centered cleanly under a middle-right tray icon
        assert_eq!(
            compute_macos_popover_below_tray(&macbook, 1100.0, 24.0, 430, 660),
            (885, 32)
        );

        // Near right edge of menu bar -> clamped to 8px right margin
        assert_eq!(
            compute_macos_popover_below_tray(&macbook, 1400.0, 24.0, 430, 660),
            (1440 - 430 - 8, 32)
        );

        // Near left edge -> clamped to 8px left margin
        assert_eq!(
            compute_macos_popover_below_tray(&macbook, 40.0, 37.0, 430, 660),
            (8, 45)
        );

        // Negative-origin external monitor to the left of primary
        let left_ext = MonitorInfo {
            name: "Studio Display".to_string(),
            x: -2560,
            y: 0,
            width: 2560,
            height: 1440,
            scale: 2.0,
            is_primary: false,
        };
        assert_eq!(
            compute_macos_popover_below_tray(&left_ext, -120.0, 24.0, 430, 660),
            (-430 - 8, 32)
        );

        // Short display clamps Y so popover bottom stays on-screen
        let short = mon("Short", 0, 0, 1280, 600, true);
        assert_eq!(
            compute_macos_popover_below_tray(&short, 640.0, 24.0, 430, 660),
            (425, 0)
        );
    }

    #[test]
    fn computes_recording_hud_bottom_right_anchors_matching_popover() {
        let primary = mon("DP-2", 2560, 0, 2560, 1440, true);
        // Pill (244x44) shares exact bottom-right margins with the tray popover
        assert_eq!(
            compute_monitor_bottom_right(&primary, 244, 44),
            (
                2560 + 2560 - 244 - POPOVER_MARGIN_RIGHT_LOGICAL,
                1440 - 44 - POPOVER_MARGIN_BOTTOM_LOGICAL,
            )
        );
        // Compact (372x154) shares exact bottom-right margins with the tray popover
        assert_eq!(
            compute_monitor_bottom_right(&primary, 372, 154),
            (
                2560 + 2560 - 372 - POPOVER_MARGIN_RIGHT_LOGICAL,
                1440 - 154 - POPOVER_MARGIN_BOTTOM_LOGICAL,
            )
        );
        // Mixed-DPI physical bottom-right (150% laptop 3840x2160)
        assert_eq!(
            compute_physical_monitor_bottom_right(0, 0, 3840, 2160, 1.5, 244, 44),
            (3840 - 366 - 24, 2160 - 66 - 96)
        );
    }
}
