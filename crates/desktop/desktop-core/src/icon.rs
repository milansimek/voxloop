//! Dynamic 32x32 / 64x64 RGBA tray icon and unread/recording/DND state renderer.
//!
//! Renders the VoxLoop **Orange V-Pulse Loop** brand mark:
//! - Matte carbon machined squircle (`#141417`) with subtle carbon bevel rim and top sheen
//! - Interlocking ±38° V-ribbon loops in Warm Amber (`#F59E0B`) → Signal Coral-Orange (`#FF5A1F`)
//!   → Deep Ember (`#EA580C`) with crisp over/under weave shadow, or muted slate-gray (`#71717A`)
//!   when Do Not Disturb is active
//! - Glowing 3-bar cradle voice pulse (Cream-Gold → Warm Amber → Signal Orange)
//! - Unread count badge (`1..=9`, `9+` for `10+`) in crimson (`#DC2626`) at top-right
//! - Active recording state with a vivid crimson pulse bezel ring and top-right recording dot

/// Default high-DPI tray icon size (64x64 RGBA).
pub const DEFAULT_TRAY_SIZE: u32 = 64;
/// Compact standard tray icon size (32x32 RGBA).
pub const COMPACT_TRAY_SIZE: u32 = 32;

/// Matte carbon chassis fill (`#141417`).
pub const COLOR_CARBON: [u8; 4] = [20, 20, 23, 255];
/// Top chassis gradient highlight (`#202026`).
const COLOR_CARBON_TOP: [u8; 4] = [32, 32, 38, 255];
/// Bottom chassis gradient shadow (`#0B0B0E`).
const COLOR_CARBON_BOTTOM: [u8; 4] = [11, 11, 14, 255];
/// Subtle machined bezel border (`#27272A`).
pub const COLOR_BEZEL: [u8; 4] = [39, 39, 42, 255];
/// Upper-left machined carbon bezel catchlight (`#52525B`).
const COLOR_BEZEL_LIGHT: [u8; 4] = [82, 82, 91, 255];
/// Bottom-right subtle bezel return catchlight (`#3F3F46`).
const COLOR_BEZEL_TAIL: [u8; 4] = [63, 63, 70, 255];

/// Signal Coral-Orange primary ribbon color (`#FF5A1F`).
pub const COLOR_SIGNAL_ORANGE: [u8; 4] = [255, 90, 31, 255];
/// Warm Amber primary ribbon color (`#F59E0B`).
pub const COLOR_WARM_AMBER: [u8; 4] = [245, 158, 11, 255];
/// Luminous Light Gold left-ribbon top (`#FCD34D`).
const COLOR_LIGHT_GOLD: [u8; 4] = [252, 211, 77, 255];
/// Luminous Amber mid-top (`#FBBF24`).
const COLOR_BRIGHT_AMBER: [u8; 4] = [251, 191, 36, 255];
/// Coral-Orange transition stop (`#FF6B35`).
const COLOR_CORAL_ORANGE: [u8; 4] = [255, 107, 53, 255];
/// Bright Coral right-ribbon top (`#FF7A45`).
const COLOR_BRIGHT_CORAL: [u8; 4] = [255, 122, 69, 255];
/// Deep Ember ribbon shadow stop (`#EA580C`).
const COLOR_DEEP_EMBER: [u8; 4] = [234, 88, 12, 255];
/// Luminous pale amber waveform peak (`#FEF3C7`).
const COLOR_PULSE_PEAK: [u8; 4] = [254, 243, 199, 255];
/// Luminous warm core center bar top (`#FFFBEB`).
const COLOR_PULSE_CORE_TOP: [u8; 4] = [255, 251, 235, 255];
/// Deep weave cast shadow (`#050507`).
const COLOR_WEAVE_SHADOW: [u8; 4] = [5, 5, 7, 255];

/// Muted slate-gray ribbon/waveform color used when Do Not Disturb is active (`#71717A`).
pub const COLOR_MUTED_SLATE: [u8; 4] = [113, 113, 122, 255];
/// Lighter slate highlight for DND ribbon & waveform bars (`#A1A1AA`).
const COLOR_MUTED_SLATE_LIGHT: [u8; 4] = [161, 161, 170, 255];
/// Mid-light slate for DND right ribbon top (`#8E8E98`).
const COLOR_MUTED_SLATE_MID: [u8; 4] = [142, 142, 152, 255];
/// Deeper slate for DND ribbon endpoints (`#52525B`).
const COLOR_MUTED_SLATE_DARK: [u8; 4] = [82, 82, 91, 255];

/// Vivid crimson (`#DC2626`) used for unread badges and active recording indicator.
pub const COLOR_CRIMSON: [u8; 4] = [220, 38, 38, 255];
/// Bright recording crimson ring (`#EF4444`) for unmistakable active transmission state.
const COLOR_RECORDING_RING: [u8; 4] = [239, 68, 68, 255];
/// Pure white (`#FFFFFF`) for badge numerals and recording dot halo.
pub const COLOR_WHITE: [u8; 4] = [255, 255, 255, 255];
/// Dark matte rim (`#0B0B0E`) separating the badge from the squircle chassis.
const COLOR_BADGE_RIM: [u8; 4] = [11, 11, 14, 235];

/// V-ribbon pivot point `(256, 348)` and ±38° rotation constants matching `web/public/icon.svg`.
const PIVOT_X: f32 = 256.0;
const PIVOT_Y: f32 = 348.0;
const ANGLE_RAD: f32 = 38.0 * std::f32::consts::PI / 180.0;
/// Capsule center `(256, 263)` with half-extents `(46, 131)` and corner radius `46`.
const LOOP_CENTER_X: f32 = 256.0;
const LOOP_CENTER_Y: f32 = 263.0;
const LOOP_HALF_W: f32 = 46.0;
const LOOP_HALF_H: f32 = 131.0;
const LOOP_RADIUS: f32 = 46.0;
/// Half-width of the ribbon stroke (`39.0` full width in 512px space for razor clarity at 32px/64px).
const LOOP_HALF_STROKE: f32 = 19.5;

/// Input specification for rendering a tray icon frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrayIconSpec {
    pub unread_count: usize,
    pub recording: bool,
    pub dnd: bool,
    pub size: u32,
}

impl TrayIconSpec {
    pub const fn new(unread_count: usize, recording: bool, dnd: bool, size: u32) -> Self {
        Self {
            unread_count,
            recording,
            dnd,
            size,
        }
    }
}

/// Raw tightly-packed RGBA8888 pixel buffer suitable for `tauri::image::Image::new_owned`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RgbaIcon {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl RgbaIcon {
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let idx = ((y * self.width + x) * 4) as usize;
        [
            self.rgba[idx],
            self.rgba[idx + 1],
            self.rgba[idx + 2],
            self.rgba[idx + 3],
        ]
    }
}

/// Render a dynamic Orange V-Pulse Loop tray icon with unread badge, recording, and DND states.
///
/// - `recording == true`: vivid crimson bezel pulse ring + top-right recording dot with white halo.
/// - `dnd == true && !recording`: muted slate-gray V-ribbon and 3-bar pulse on matte carbon.
/// - `unread_count in 1..=9 && !recording`: crimson circular badge with pixel numeral `1`–`9`.
/// - `unread_count >= 10 && !recording`: crimson pill badge with pixel `9+`.
pub fn render_tray_icon(unread_count: usize, recording: bool, dnd: bool, size: u32) -> RgbaIcon {
    let size = size.clamp(16, 512);
    let mut rgba = vec![0u8; (size * size * 4) as usize];

    // Normalize into 512x512 design space matching web/public/icon.svg (Orange V-Pulse Loop)
    let scale = 512.0 / size as f32;
    let is_muted = dnd && !recording;
    let cos_a = ANGLE_RAD.cos();
    let sin_a = ANGLE_RAD.sin();

    for py in 0..size {
        for px in 0..size {
            let x = (px as f32 + 0.5) * scale;
            let y = (py as f32 + 0.5) * scale;

            // 1. Matte carbon squircle chassis [16..496] with corner radius 116
            let bg_sdf = sd_rounded_box(x - 256.0, y - 256.0, 240.0, 240.0, 116.0);
            let bg_alpha = coverage(bg_sdf, scale);
            if bg_alpha > 0.0 {
                // Diagonal chassis gradient (56, 20) -> (456, 492)
                let bg_t = linear_gradient_t(x, y, 56.0, 20.0, 456.0, 492.0);
                let chassis_color = if bg_t < 0.46 {
                    lerp_rgba(COLOR_CARBON_TOP, COLOR_CARBON, bg_t / 0.46)
                } else {
                    lerp_rgba(COLOR_CARBON, COLOR_CARBON_BOTTOM, (bg_t - 0.46) / 0.54)
                };
                blend_pixel(&mut rgba, size, px, py, chassis_color, bg_alpha);

                // Warm amber-orange center bloom behind interlocking V-ribbon (cx=256, cy=250, r=226)
                if !is_muted {
                    let dist_bloom = ((x - 256.0).powi(2) + (y - 250.0).powi(2)).sqrt();
                    if dist_bloom < 226.0 {
                        let r = dist_bloom / 226.0;
                        let (glow_color, glow_a) = if recording {
                            (COLOR_RECORDING_RING, (1.0 - r).powi(2) * 0.30)
                        } else if r < 0.52 {
                            let k = r / 0.52;
                            (
                                lerp_rgba(COLOR_SIGNAL_ORANGE, COLOR_WARM_AMBER, k),
                                0.32 * (1.0 - k) + 0.12 * k,
                            )
                        } else {
                            let k = (r - 0.52) / 0.48;
                            (COLOR_WARM_AMBER, 0.12 * (1.0 - k) * (1.0 - k))
                        };
                        blend_pixel(&mut rgba, size, px, py, glow_color, glow_a * bg_alpha);
                    }
                }

                // Restrained top machined carbon sheen (ellipse cx=256, cy=62, rx=224, ry=116)
                let sx = (x - 256.0) / 224.0;
                let sy = (y - 62.0) / 116.0;
                let r2 = sx * sx + sy * sy;
                if r2 < 1.0 && y < 210.0 {
                    let sheen_t = ((y - 16.0) / 194.0).clamp(0.0, 1.0);
                    let edge_fade = (1.0 - r2).clamp(0.0, 1.0);
                    let sheen_color = if is_muted {
                        COLOR_MUTED_SLATE_LIGHT
                    } else {
                        COLOR_PULSE_PEAK
                    };
                    let sheen_a = (1.0 - sheen_t).powi(2) * edge_fade * 0.08 * bg_alpha;
                    blend_pixel(&mut rgba, size, px, py, sheen_color, sheen_a);
                }

                // Machined dark carbon bevel rim (or vivid crimson pulse ring while recording)
                let bezel_thickness = if recording { 22.0 } else { 10.0 };
                let inner_bezel_sdf = sd_rounded_box(
                    x - 256.0,
                    y - 256.0,
                    240.0 - bezel_thickness,
                    240.0 - bezel_thickness,
                    (116.0 - bezel_thickness).max(8.0),
                );
                let ring_sdf = bg_sdf.max(-inner_bezel_sdf);
                let ring_alpha = coverage(ring_sdf, scale);
                if ring_alpha > 0.0 {
                    let (bezel_color, bezel_opacity) = if recording {
                        (COLOR_RECORDING_RING, 1.0)
                    } else {
                        let diag = linear_gradient_t(x, y, 40.0, 16.0, 472.0, 496.0);
                        if diag < 0.30 {
                            (
                                lerp_rgba(COLOR_BEZEL_LIGHT, COLOR_BEZEL, diag / 0.30),
                                0.85,
                            )
                        } else if diag < 0.70 {
                            (
                                lerp_rgba(COLOR_BEZEL, COLOR_CARBON, (diag - 0.30) / 0.40),
                                0.80,
                            )
                        } else {
                            (
                                lerp_rgba(COLOR_CARBON, COLOR_BEZEL_TAIL, (diag - 0.70) / 0.30),
                                0.65,
                            )
                        }
                    };
                    blend_pixel(
                        &mut rgba,
                        size,
                        px,
                        py,
                        bezel_color,
                        ring_alpha * bezel_opacity * bg_alpha,
                    );
                }
            }

            // 2. Interlocking ±38° Voice-Loop V-Ribbon around pivot (256, 348)
            // Left loop: rotated -38deg; inverse rotation uses (cos_a, -sin_a)
            let (left_lx, left_ly) = to_loop_local(x, y, cos_a, -sin_a);
            let left_center_sdf = sd_loop_centerline(left_lx, left_ly);
            let left_sdf = left_center_sdf.abs() - LOOP_HALF_STROKE;
            let left_alpha = coverage(left_sdf, scale);

            // Right loop: rotated +38deg; inverse rotation uses (cos_a, sin_a)
            let (right_lx, right_ly) = to_loop_local(x, y, cos_a, sin_a);
            let right_center_sdf = sd_loop_centerline(right_lx, right_ly);
            let right_sdf = right_center_sdf.abs() - LOOP_HALF_STROKE;
            let right_alpha = coverage(right_sdf, scale);

            // 2a. Draw Left capsule loop (base pass)
            if left_alpha > 0.0 {
                let col = sample_left_loop_color(left_lx, left_ly, is_muted);
                blend_pixel(&mut rgba, size, px, py, col, left_alpha);
                blend_ribbon_highlight(
                    &mut rgba,
                    size,
                    px,
                    py,
                    left_center_sdf,
                    left_lx,
                    left_ly,
                    scale,
                    left_alpha,
                    0.46,
                    is_muted,
                );
            }

            // 2b. Cast weave drop shadow from Right loop (offset dx=-4, dy=+6) onto chassis & Left loop
            let (r_shad_lx, r_shad_ly) = to_loop_local(x + 4.0, y - 6.0, cos_a, sin_a);
            let r_shad_sdf = sd_loop_centerline(r_shad_lx, r_shad_ly).abs() - LOOP_HALF_STROKE;
            if r_shad_sdf < 22.0 && bg_alpha > 0.0 {
                let shad_a = weave_shadow_alpha(r_shad_sdf, 22.0, 0.80) * bg_alpha;
                if shad_a > 0.0 {
                    blend_pixel(&mut rgba, size, px, py, COLOR_WEAVE_SHADOW, shad_a);
                }
            }

            // 2c. Draw Right capsule loop passing OVER at bottom apex
            if right_alpha > 0.0 {
                let col = sample_right_loop_color(right_lx, right_ly, is_muted);
                blend_pixel(&mut rgba, size, px, py, col, right_alpha);
                blend_ribbon_highlight(
                    &mut rgba,
                    size,
                    px,
                    py,
                    right_center_sdf,
                    right_lx,
                    right_ly,
                    scale,
                    right_alpha,
                    0.42,
                    is_muted,
                );
            }

            // 2d. Seamless over/under weave at upper inner crossing: circle(256, 264, r=46)
            // Left loop passes cleanly OVER Right loop here with crisp cast shadow onto Right loop.
            let upper_dist = ((x - 256.0).powi(2) + (y - 264.0).powi(2)).sqrt();
            let upper_clip = coverage(upper_dist - 46.0, scale);
            if upper_clip > 0.0 {
                if right_alpha > 0.0 {
                    let (l_shad_lx, l_shad_ly) = to_loop_local(x + 4.0, y - 6.0, cos_a, -sin_a);
                    let l_shad_sdf =
                        sd_loop_centerline(l_shad_lx, l_shad_ly).abs() - LOOP_HALF_STROKE;
                    if l_shad_sdf < 22.0 {
                        let shad_a =
                            weave_shadow_alpha(l_shad_sdf, 22.0, 0.82) * upper_clip * right_alpha;
                        if shad_a > 0.0 {
                            blend_pixel(&mut rgba, size, px, py, COLOR_WEAVE_SHADOW, shad_a);
                        }
                    }
                }
                if left_alpha > 0.0 {
                    let col = sample_left_loop_color(left_lx, left_ly, is_muted);
                    let a = left_alpha * upper_clip;
                    blend_pixel(&mut rgba, size, px, py, col, a);
                    blend_ribbon_highlight(
                        &mut rgba,
                        size,
                        px,
                        py,
                        left_center_sdf,
                        left_lx,
                        left_ly,
                        scale,
                        a,
                        0.50,
                        is_muted,
                    );
                }
            }

            // 3. Glowing 3-bar voice pulse in the upper V-cradle
            // Side bars: x=222 & 290, y=130..178, r=10.5; center bar: x=256, y=108..198, r=10.5
            let side_bars_sdf = sd_segment(x, y, 222.0, 140.5, 222.0, 167.5)
                .min(sd_segment(x, y, 290.0, 140.5, 290.0, 167.5))
                - 10.5;
            let mid_bar_sdf = sd_segment(x, y, 256.0, 118.5, 256.0, 187.5) - 10.5;
            let pulse_sdf = side_bars_sdf.min(mid_bar_sdf);

            // Soft luminous halo behind the 3-bar voice pulse
            if !is_muted && pulse_sdf > -2.0 && pulse_sdf < 28.0 && bg_alpha > 0.0 {
                let d = pulse_sdf.max(0.0);
                let glow_a = (-(d / 14.0).powi(2)).exp() * 0.42 * bg_alpha;
                let glow_t = ((y - 108.0) / 90.0).clamp(0.0, 1.0);
                let glow_col = lerp_rgba(COLOR_BRIGHT_AMBER, COLOR_SIGNAL_ORANGE, glow_t);
                blend_pixel(&mut rgba, size, px, py, glow_col, glow_a);
            }

            let side_alpha = coverage(side_bars_sdf, scale);
            if side_alpha > 0.0 {
                let t = ((y - 130.0) / 48.0).clamp(0.0, 1.0);
                let bar_color = if is_muted {
                    lerp_rgba(COLOR_MUTED_SLATE_LIGHT, COLOR_MUTED_SLATE, t)
                } else if t < 0.42 {
                    lerp_rgba(COLOR_PULSE_PEAK, COLOR_BRIGHT_AMBER, t / 0.42)
                } else {
                    lerp_rgba(COLOR_BRIGHT_AMBER, COLOR_SIGNAL_ORANGE, (t - 0.42) / 0.58)
                };
                blend_pixel(&mut rgba, size, px, py, bar_color, side_alpha * 0.94);
            }

            let mid_alpha = coverage(mid_bar_sdf, scale);
            if mid_alpha > 0.0 {
                let t = ((y - 108.0) / 90.0).clamp(0.0, 1.0);
                let bar_color = if is_muted {
                    lerp_rgba(COLOR_MUTED_SLATE_LIGHT, COLOR_MUTED_SLATE, t)
                } else if t < 0.26 {
                    lerp_rgba(COLOR_PULSE_CORE_TOP, COLOR_PULSE_PEAK, t / 0.26)
                } else if t < 0.56 {
                    lerp_rgba(COLOR_PULSE_PEAK, COLOR_BRIGHT_AMBER, (t - 0.26) / 0.30)
                } else if t < 0.86 {
                    lerp_rgba(COLOR_BRIGHT_AMBER, COLOR_CORAL_ORANGE, (t - 0.56) / 0.30)
                } else {
                    lerp_rgba(COLOR_CORAL_ORANGE, COLOR_SIGNAL_ORANGE, (t - 0.86) / 0.14)
                };
                blend_pixel(&mut rgba, size, px, py, bar_color, mid_alpha);
            }
        }
    }

    // 4. Overlay: recording dot takes priority while actively transmitting; otherwise unread badge.
    if recording {
        draw_recording_dot(&mut rgba, size);
    } else if unread_count > 0 {
        draw_unread_badge(&mut rgba, size, unread_count);
    }

    RgbaIcon {
        width: size,
        height: size,
        rgba,
    }
}

/// Convenience helper rendering from a `TrayIconSpec`.
pub fn render_tray_spec(spec: TrayIconSpec) -> RgbaIcon {
    render_tray_icon(spec.unread_count, spec.recording, spec.dnd, spec.size)
}

/// Inverse-rotate a 512x512 canvas point `(x, y)` into a V-ribbon loop's local coordinates.
#[inline]
fn to_loop_local(x: f32, y: f32, cos_theta: f32, sin_theta: f32) -> (f32, f32) {
    let dx = x - PIVOT_X;
    let dy = y - PIVOT_Y;
    let lx = PIVOT_X + dx * cos_theta + dy * sin_theta;
    let ly = PIVOT_Y - dx * sin_theta + dy * cos_theta;
    (lx, ly)
}

/// Signed distance to the centerline of a capsule loop in its local coordinates.
#[inline]
fn sd_loop_centerline(lx: f32, ly: f32) -> f32 {
    sd_rounded_box(
        lx - LOOP_CENTER_X,
        ly - LOOP_CENTER_Y,
        LOOP_HALF_W,
        LOOP_HALF_H,
        LOOP_RADIUS,
    )
}

/// Project `(x, y)` onto a linear gradient segment `(x1, y1) -> (x2, y2)` clamped to `0..=1`.
#[inline]
fn linear_gradient_t(x: f32, y: f32, x1: f32, y1: f32, x2: f32, y2: f32) -> f32 {
    let vx = x2 - x1;
    let vy = y2 - y1;
    let len_sq = vx * vx + vy * vy;
    (((x - x1) * vx + (y - y1) * vy) / len_sq).clamp(0.0, 1.0)
}

/// Smooth soft falloff for the 3D over/under ribbon weave drop shadow.
#[inline]
fn weave_shadow_alpha(sdf: f32, blur_radius: f32, max_opacity: f32) -> f32 {
    if sdf <= 0.0 {
        max_opacity
    } else if sdf >= blur_radius {
        0.0
    } else {
        let u = 1.0 - sdf / blur_radius;
        u * u * max_opacity
    }
}

/// Sample the left V-ribbon gradient (`c5-loop-left`: Light Gold → Warm Amber → Coral → Deep Ember).
fn sample_left_loop_color(lx: f32, ly: f32, is_muted: bool) -> [u8; 4] {
    let t = linear_gradient_t(lx, ly, 210.0, 126.0, 302.0, 400.0);
    if is_muted {
        if t < 0.50 {
            lerp_rgba(COLOR_MUTED_SLATE_LIGHT, COLOR_MUTED_SLATE, t / 0.50)
        } else {
            lerp_rgba(COLOR_MUTED_SLATE, COLOR_MUTED_SLATE_DARK, (t - 0.50) / 0.50)
        }
    } else if t < 0.24 {
        lerp_rgba(COLOR_LIGHT_GOLD, COLOR_BRIGHT_AMBER, t / 0.24)
    } else if t < 0.54 {
        lerp_rgba(COLOR_BRIGHT_AMBER, COLOR_WARM_AMBER, (t - 0.24) / 0.30)
    } else if t < 0.82 {
        lerp_rgba(COLOR_WARM_AMBER, COLOR_CORAL_ORANGE, (t - 0.54) / 0.28)
    } else {
        lerp_rgba(COLOR_CORAL_ORANGE, COLOR_DEEP_EMBER, (t - 0.82) / 0.18)
    }
}

/// Sample the right V-ribbon gradient (`c5-loop-right`: Bright Coral → Signal Orange → Deep Ember → Warm Amber).
fn sample_right_loop_color(lx: f32, ly: f32, is_muted: bool) -> [u8; 4] {
    let t = linear_gradient_t(lx, ly, 302.0, 126.0, 210.0, 400.0);
    if is_muted {
        if t < 0.55 {
            lerp_rgba(COLOR_MUTED_SLATE_MID, COLOR_MUTED_SLATE_DARK, t / 0.55)
        } else {
            lerp_rgba(COLOR_MUTED_SLATE_DARK, COLOR_MUTED_SLATE, (t - 0.55) / 0.45)
        }
    } else if t < 0.34 {
        lerp_rgba(COLOR_BRIGHT_CORAL, COLOR_SIGNAL_ORANGE, t / 0.34)
    } else if t < 0.68 {
        lerp_rgba(COLOR_SIGNAL_ORANGE, COLOR_DEEP_EMBER, (t - 0.34) / 0.34)
    } else {
        lerp_rgba(COLOR_DEEP_EMBER, COLOR_WARM_AMBER, (t - 0.68) / 0.32)
    }
}

/// Subtle specular centerline luster along the V-ribbon (`c5-highlight`).
#[allow(clippy::too_many_arguments)]
fn blend_ribbon_highlight(
    rgba: &mut [u8],
    size: u32,
    px: u32,
    py: u32,
    center_sdf: f32,
    lx: f32,
    ly: f32,
    scale: f32,
    mask_alpha: f32,
    strength: f32,
    is_muted: bool,
) {
    let hl_sdf = center_sdf.abs() - 2.2;
    let hl_cov = coverage(hl_sdf, scale);
    if hl_cov <= 0.0 {
        return;
    }
    let t = linear_gradient_t(lx, ly, 210.0, 128.0, 302.0, 394.0);
    let fade = (1.0 - t).powi(2);
    let hl_alpha = hl_cov * mask_alpha * strength * fade * 0.55;
    if hl_alpha > 0.0 {
        let col = if is_muted {
            COLOR_MUTED_SLATE_LIGHT
        } else {
            COLOR_PULSE_CORE_TOP
        };
        blend_pixel(rgba, size, px, py, col, hl_alpha);
    }
}

fn draw_recording_dot(rgba: &mut [u8], size: u32) {
    let s = size as f32;
    let cx = s * 0.76;
    let cy = s * 0.24;
    let outer_r = s * 0.22;
    let ring_r = s * 0.175;
    let inner_r = s * 0.135;

    for py in 0..size {
        for px in 0..size {
            let dx = px as f32 + 0.5 - cx;
            let dy = py as f32 + 0.5 - cy;
            let dist = (dx * dx + dy * dy).sqrt();

            let halo_alpha = coverage(dist - outer_r, 1.0);
            if halo_alpha > 0.0 {
                blend_pixel(rgba, size, px, py, COLOR_BADGE_RIM, halo_alpha);
            }

            let white_alpha = coverage(dist - ring_r, 1.0);
            if white_alpha > 0.0 {
                blend_pixel(rgba, size, px, py, COLOR_WHITE, white_alpha);
            }

            let dot_alpha = coverage(dist - inner_r, 1.0);
            if dot_alpha > 0.0 {
                blend_pixel(rgba, size, px, py, COLOR_CRIMSON, dot_alpha);
            }
        }
    }
}

fn draw_unread_badge(rgba: &mut [u8], size: u32, unread_count: usize) {
    let is_overflow = unread_count >= 10;
    let s = size as f32;

    // Badge geometry in pixel coordinates (top-right corner).
    let (cx, cy, hx, hy, radius) = if is_overflow {
        // Wider pill for "9+"
        (s * 0.69, s * 0.25, s * 0.29, s * 0.21, s * 0.21)
    } else {
        // Circular badge for 1..=9
        (s * 0.75, s * 0.25, s * 0.22, s * 0.22, s * 0.22)
    };
    let rim_pad = (s * 0.035).max(1.0);

    for py in 0..size {
        for px in 0..size {
            let x = px as f32 + 0.5;
            let y = py as f32 + 0.5;

            let rim_sdf = sd_rounded_box(
                x - cx,
                y - cy,
                hx + rim_pad,
                hy + rim_pad,
                radius + rim_pad,
            );
            let rim_alpha = coverage(rim_sdf, 1.0);
            if rim_alpha > 0.0 {
                blend_pixel(rgba, size, px, py, COLOR_BADGE_RIM, rim_alpha);
            }

            let fill_sdf = sd_rounded_box(x - cx, y - cy, hx, hy, radius);
            let fill_alpha = coverage(fill_sdf, 1.0);
            if fill_alpha > 0.0 {
                blend_pixel(rgba, size, px, py, COLOR_CRIMSON, fill_alpha);
            }
        }
    }

    // Crisp integer-scaled pixel bitmap glyph centered inside the badge.
    // 5x7 font for digits; 1x scale at 32px, 2x scale at 64px, etc.
    let pixel_scale = (size / 28).max(1);
    if is_overflow {
        let g9 = glyph_5x7('9');
        let gplus = glyph_5x7('+');
        let glyph_w = 5 * pixel_scale;
        let glyph_h = 7 * pixel_scale;
        let gap = pixel_scale;
        let total_w = glyph_w * 2 + gap;
        let start_x = (cx - total_w as f32 / 2.0).round().max(0.0) as u32;
        let start_y = (cy - glyph_h as f32 / 2.0).round().max(0.0) as u32;
        blit_glyph(rgba, size, g9, start_x, start_y, pixel_scale);
        blit_glyph(rgba, size, gplus, start_x + glyph_w + gap, start_y, pixel_scale);
    } else {
        let ch = char::from_digit(unread_count as u32, 10).unwrap_or('9');
        let g = glyph_5x7(ch);
        let glyph_w = 5 * pixel_scale;
        let glyph_h = 7 * pixel_scale;
        let start_x = (cx - glyph_w as f32 / 2.0).round().max(0.0) as u32;
        let start_y = (cy - glyph_h as f32 / 2.0).round().max(0.0) as u32;
        blit_glyph(rgba, size, g, start_x, start_y, pixel_scale);
    }
}

fn blit_glyph(
    rgba: &mut [u8],
    size: u32,
    bitmap: [u8; 7],
    origin_x: u32,
    origin_y: u32,
    scale: u32,
) {
    for (row, &bits) in bitmap.iter().enumerate() {
        for col in 0..5u32 {
            if (bits >> (4 - col)) & 1 == 1 {
                for dy in 0..scale {
                    for dx in 0..scale {
                        let px = origin_x + col * scale + dx;
                        let py = origin_y + (row as u32) * scale + dy;
                        if px < size && py < size {
                            blend_pixel(rgba, size, px, py, COLOR_WHITE, 1.0);
                        }
                    }
                }
            }
        }
    }
}

/// 5x7 crisp bitmap glyphs for numerals `1`..`9` and `+`.
fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch {
        '1' => [
            0b00100,
            0b01100,
            0b00100,
            0b00100,
            0b00100,
            0b00100,
            0b01110,
        ],
        '2' => [
            0b01110,
            0b10001,
            0b00001,
            0b00110,
            0b01000,
            0b10000,
            0b11111,
        ],
        '3' => [
            0b11110,
            0b00001,
            0b00001,
            0b01110,
            0b00001,
            0b00001,
            0b11110,
        ],
        '4' => [
            0b00010,
            0b00110,
            0b01010,
            0b10010,
            0b11111,
            0b00010,
            0b00010,
        ],
        '5' => [
            0b11111,
            0b10000,
            0b11110,
            0b00001,
            0b00001,
            0b10001,
            0b01110,
        ],
        '6' => [
            0b01110,
            0b10000,
            0b11110,
            0b10001,
            0b10001,
            0b10001,
            0b01110,
        ],
        '7' => [
            0b11111,
            0b00001,
            0b00010,
            0b00100,
            0b01000,
            0b01000,
            0b01000,
        ],
        '8' => [
            0b01110,
            0b10001,
            0b10001,
            0b01110,
            0b10001,
            0b10001,
            0b01110,
        ],
        '9' => [
            0b01110,
            0b10001,
            0b10001,
            0b01111,
            0b00001,
            0b00001,
            0b01110,
        ],
        '+' => [
            0b00000,
            0b00100,
            0b00100,
            0b11111,
            0b00100,
            0b00100,
            0b00000,
        ],
        _ => [0; 7],
    }
}

fn sd_rounded_box(px: f32, py: f32, bx: f32, by: f32, r: f32) -> f32 {
    let qx = px.abs() - (bx - r);
    let qy = py.abs() - (by - r);
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    let inside = qx.max(qy).min(0.0);
    outside + inside - r
}

fn sd_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let pax = px - ax;
    let pay = py - ay;
    let bax = bx - ax;
    let bay = by - ay;
    let len_sq = bax * bax + bay * bay;
    let h = if len_sq > 0.0 {
        ((pax * bax + pay * bay) / len_sq).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let dx = pax - bax * h;
    let dy = pay - bay * h;
    (dx * dx + dy * dy).sqrt()
}

fn lerp_rgba(a: [u8; 4], b: [u8; 4], t: f32) -> [u8; 4] {
    let t = t.clamp(0.0, 1.0);
    let inv = 1.0 - t;
    [
        (a[0] as f32 * inv + b[0] as f32 * t).round().clamp(0.0, 255.0) as u8,
        (a[1] as f32 * inv + b[1] as f32 * t).round().clamp(0.0, 255.0) as u8,
        (a[2] as f32 * inv + b[2] as f32 * t).round().clamp(0.0, 255.0) as u8,
        (a[3] as f32 * inv + b[3] as f32 * t).round().clamp(0.0, 255.0) as u8,
    ]
}

fn coverage(sdf: f32, pixel_width: f32) -> f32 {
    let aa = (pixel_width * 0.75).max(0.5);
    ((aa - sdf) / (2.0 * aa)).clamp(0.0, 1.0)
}

fn blend_pixel(rgba: &mut [u8], size: u32, x: u32, y: u32, src: [u8; 4], alpha_scale: f32) {
    let idx = ((y * size + x) * 4) as usize;
    let sa = (src[3] as f32 / 255.0) * alpha_scale;
    if sa <= 0.0 {
        return;
    }
    let da = rgba[idx + 3] as f32 / 255.0;
    let out_a = sa + da * (1.0 - sa);
    if out_a <= 0.0 {
        return;
    }
    for c in 0..3 {
        let sc = src[c] as f32 / 255.0;
        let dc = rgba[idx + c] as f32 / 255.0;
        let out_c = (sc * sa + dc * da * (1.0 - sa)) / out_a;
        rgba[idx + c] = (out_c * 255.0).round().clamp(0.0, 255.0) as u8;
    }
    rgba[idx + 3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Count vivid crimson pixels (distinct from Signal Orange `#FF5A1F` and Warm Amber `#F59E0B`).
    fn count_crimson_pixels(icon: &RgbaIcon) -> usize {
        icon.rgba
            .chunks_exact(4)
            .filter(|p| p[3] > 200 && p[0] > 190 && p[1] < 80 && p[2] < 80 && p[0].saturating_sub(p[1]) > 140)
            .count()
    }

    /// Count active Signal Orange / Warm Amber pixels.
    fn count_signal_orange_pixels(icon: &RgbaIcon) -> usize {
        icon.rgba
            .chunks_exact(4)
            .filter(|p| p[3] > 200 && p[0] > 200 && p[1] >= 80 && p[2] < 100)
            .count()
    }

    /// Count dark matte carbon chassis pixels.
    fn count_carbon_pixels(icon: &RgbaIcon) -> usize {
        icon.rgba
            .chunks_exact(4)
            .filter(|p| p[3] > 200 && p[0] < 60 && p[1] < 60 && p[2] < 68)
            .count()
    }

    /// Count neutral muted slate-gray pixels (DND rails / waveform).
    fn count_slate_pixels(icon: &RgbaIcon) -> usize {
        icon.rgba
            .chunks_exact(4)
            .filter(|p| {
                let max_c = p[0].max(p[1]).max(p[2]);
                let min_c = p[0].min(p[1]).min(p[2]);
                p[3] > 200 && min_c >= 70 && max_c <= 185 && (max_c - min_c) <= 18
            })
            .count()
    }

    #[test]
    fn renders_exact_rgba_dimensions_for_32_and_64() {
        for size in [COMPACT_TRAY_SIZE, DEFAULT_TRAY_SIZE] {
            let icon = render_tray_icon(0, false, false, size);
            assert_eq!(icon.width, size);
            assert_eq!(icon.height, size);
            assert_eq!(icon.rgba.len(), (size * size * 4) as usize);
            // Corners are rounded and therefore transparent.
            assert_eq!(icon.pixel(0, 0)[3], 0);
            assert!(count_carbon_pixels(&icon) > 100);
            assert!(
                count_signal_orange_pixels(&icon) > 60,
                "active tray icon at {size}px should render Orange V-Pulse Loop ribbon and pulse"
            );
            // Clean icon must contain zero crimson badge/recording pixels.
            assert_eq!(count_crimson_pixels(&icon), 0);
        }
    }

    #[test]
    fn unread_badges_1_through_9_are_distinct_and_crimson() {
        let clean = render_tray_icon(0, false, false, DEFAULT_TRAY_SIZE);
        let mut rendered = Vec::new();
        for count in 1..=9 {
            let icon = render_tray_icon(count, false, false, DEFAULT_TRAY_SIZE);
            assert_ne!(icon.rgba, clean.rgba);
            assert!(
                count_crimson_pixels(&icon) > 100,
                "badge for count={count} should render crimson pixels"
            );
            for (prev_count, prev_rgba) in &rendered {
                assert_ne!(
                    &icon.rgba, prev_rgba,
                    "badge numeral {count} must differ visually from {prev_count}"
                );
            }
            rendered.push((count, icon.rgba));
        }
    }

    #[test]
    fn unread_10_plus_clamps_to_9_plus_pill_badge() {
        let nine = render_tray_icon(9, false, false, DEFAULT_TRAY_SIZE);
        let ten = render_tray_icon(10, false, false, DEFAULT_TRAY_SIZE);
        let ninety_nine = render_tray_icon(99, false, false, DEFAULT_TRAY_SIZE);

        assert_ne!(ten.rgba, nine.rgba);
        assert_eq!(ten.rgba, ninety_nine.rgba);
        assert!(count_crimson_pixels(&ten) > count_crimson_pixels(&nine));
    }

    #[test]
    fn recording_variant_draws_crimson_ring_and_dot() {
        let clean = render_tray_icon(0, false, false, COMPACT_TRAY_SIZE);
        let rec = render_tray_icon(0, true, false, COMPACT_TRAY_SIZE);
        let unread_one = render_tray_icon(1, false, false, COMPACT_TRAY_SIZE);

        assert_ne!(rec.rgba, clean.rgba);
        assert_ne!(rec.rgba, unread_one.rgba);
        assert!(count_crimson_pixels(&rec) > 40);
    }

    #[test]
    fn dnd_variant_mutes_rails_to_slate_gray() {
        let active = render_tray_icon(0, false, false, DEFAULT_TRAY_SIZE);
        let dnd = render_tray_icon(0, false, true, DEFAULT_TRAY_SIZE);
        let dnd_spec = render_tray_spec(TrayIconSpec::new(0, false, true, DEFAULT_TRAY_SIZE));

        assert_eq!(dnd, dnd_spec);
        assert_ne!(dnd.rgba, active.rgba);
        assert_eq!(
            count_signal_orange_pixels(&dnd),
            0,
            "DND tray icon must replace Signal Orange V-ribbon with muted slate"
        );
        assert!(
            count_slate_pixels(&dnd) > 200,
            "DND tray icon should visibly draw muted slate V-ribbon and waveform"
        );
        // Recording still overrides muted palette when user manually transmits during DND.
        let dnd_recording = render_tray_icon(0, true, true, DEFAULT_TRAY_SIZE);
        assert!(count_crimson_pixels(&dnd_recording) > 100);
        assert!(count_signal_orange_pixels(&dnd_recording) > 100);
    }
}
