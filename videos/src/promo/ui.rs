//! Commercial Launch Design System for VoxLoop.
//!
//! High-contrast studio palette alternating Warm Porcelain, Electric Cobalt, Deep Highland Emerald,
//! Pure Obsidian, Deep Midnight, and kinetic accent stages so no two consecutive scenes share a look.
//!
//! HARD UI RULE: ZERO decorative colored side/top/bottom accent bars (`border-left`, `border-top`,
//! etc.) on any card, panel, callout, or banner. Clean uniform borders, subtle surface tints,
//! layered depth shadows, and tactile status pills only.

use fframes::{Rotate, Scale, Svgr, Transform};

use crate::{FONT_MONO, FONT_SANS};

// ---- Warm Studio Porcelain (Light Commercial Surfaces) ----
pub const PORCELAIN_1: &str = "#F6F5F0";
pub const PORCELAIN_2: &str = "#F4F3EE";
pub const PORCELAIN_WELL: &str = "#ECEAE2";
pub const WHITE: &str = "#FFFFFF";
pub const LIGHT_BORDER: &str = "#DDDAD0";
pub const LIGHT_BORDER_STRONG: &str = "#C9C5B8";

// ---- Electric Cobalt (Signature Brand Flip) ----
pub const COBALT_ELECTRIC: &str = "#2451E8";
pub const COBALT_LIGHT: &str = "#60A5FA";
pub const COBALT_CYAN: &str = "#38BDF8";
pub const COBALT_PALE: &str = "#DBEAFE";
pub const COBALT_TINT_LIGHT: &str = "#EEF3FF";
pub const COBALT_BORDER_LIGHT: &str = "#B8CBFF";
pub const COBALT_SOFT_DARK: &str = "#17254B";

// ---- Deep Highland Emerald (Scotty Hard Cut) ----
pub const EMERALD_DEEP: &str = "#062E28";
pub const EMERALD_CARD: &str = "#0B3D34";
pub const EMERALD_BORDER: &str = "#1E6B5B";
pub const EMERALD_MINT: &str = "#34D399";
pub const EMERALD_PALE: &str = "#A7F3D0";
pub const EMERALD_DARK_TEXT: &str = "#047857";
pub const EMERALD_TINT_LIGHT: &str = "#ECFDF5";
pub const EMERALD_BORDER_LIGHT: &str = "#6EE7B7";
pub const EMERALD_SOFT_DARK: &str = "#0E352B";

// ---- Pure Obsidian & Deep Midnight (Hardware / Acoustic / Finale) ----
pub const OBSIDIAN_PURE: &str = "#080A0F";
pub const DARK_SURFACE: &str = "#121826";
pub const DARK_BORDER: &str = "#26334D";
pub const DARK_BORDER_STRONG: &str = "#36486B";

// ---- Inks & Semantic Accents ----
pub const INK_DARK: &str = "#0B101B";
pub const INK_DARK_MUTED: &str = "#526075";
pub const INK_LIGHT: &str = "#F8FAFC";
pub const INK_LIGHT_MUTED: &str = "#94A3B8";

pub const CORAL_POP: &str = "#F43F5E";
pub const CORAL_SOFT_DARK: &str = "#3D1521";
pub const AMBER_POP: &str = "#F59E0B";
pub const AMBER_SOFT_DARK: &str = "#382811";
pub const VIOLET_POP: &str = "#A78BFA";
pub const VIOLET_SOFT_DARK: &str = "#271E47";

/// Authentic VoxLoop brand emblem (exact vector geometry from `web/public/icon.svg`).
/// `inverted = false`: Electric Cobalt badge with white mic.
/// `inverted = true`: Pure White badge with Electric Cobalt mic (for Cobalt aperture / dark surfaces).
pub fn brand_logo<'a>(x: f32, y: f32, size: f32, inverted: bool) -> Svgr<'a> {
    let s = (size / 128.0) as f64;
    let badge_fill = if inverted { WHITE } else { "url(#vi_logo_grad)" };
    let badge_stroke = if inverted { "#DBEAFE" } else { "#8FA7FF" };
    let mic_color = if inverted { COBALT_ELECTRIC } else { WHITE };

    fframes::svgr!(
        <g transform={Transform {
            translate_x: x as f64,
            translate_y: y as f64,
            scale: Scale { x: s, y: s },
            ..Default::default()
        }}>
            <rect width="128" height="128" rx="30" fill={badge_fill} />
            <rect x="1" y="1" width="126" height="126" rx="29" fill="none" stroke={badge_stroke} stroke-opacity="0.45" stroke-width="2" />
            <rect x="49" y="26" width="30" height="48" rx="15" fill={mic_color} />
            <path
                d="M35 61C35 77.0163 47.9837 90 64 90C80.0163 90 93 77.0163 93 61"
                fill="none"
                stroke={mic_color}
                stroke-width="8"
                stroke-linecap="round"
            />
            <path d="M64 90V104" stroke={mic_color} stroke-width="8" stroke-linecap="round" />
            <path d="M48 104H80" stroke={mic_color} stroke-width="8" stroke-linecap="round" />
        </g>
    )
}

/// Shared global `<defs>` with uniquely prefixed gradients, patterns, and optical SVG filters.
pub fn global_defs<'a>() -> Svgr<'a> {
    fframes::svgr!(
        <defs>
            <linearGradient id="vi_logo_grad" x1="0%" y1="0%" x2="100%" y2="100%">
                <stop offset="0%" stop-color="#3B68FA" />
                <stop offset="100%" stop-color="#1E44D8" />
            </linearGradient>

            <radialGradient id="vi_porcelain_lit" cx="50%" cy="32%" r="72%">
                <stop offset="0%" stop-color="#FCFBF7" />
                <stop offset="70%" stop-color="#F5F4EF" />
                <stop offset="100%" stop-color="#E9E7DE" />
            </radialGradient>

            <radialGradient id="vi_cobalt_stage" cx="50%" cy="36%" r="72%">
                <stop offset="0%" stop-color="#3564FA" />
                <stop offset="55%" stop-color="#2451E8" />
                <stop offset="100%" stop-color="#1738B8" />
            </radialGradient>

            <radialGradient id="vi_emerald_stage" cx="50%" cy="44%" r="68%">
                <stop offset="0%" stop-color="#0C4A3E" />
                <stop offset="55%" stop-color="#062E28" />
                <stop offset="100%" stop-color="#031D19" />
            </radialGradient>

            <radialGradient id="vi_amber_stage" cx="50%" cy="42%" r="72%">
                <stop offset="0%" stop-color="#4B2B08" />
                <stop offset="55%" stop-color="#231405" />
                <stop offset="100%" stop-color="#0F0903" />
            </radialGradient>

            <radialGradient id="vi_coral_stage" cx="50%" cy="42%" r="72%">
                <stop offset="0%" stop-color="#581226" />
                <stop offset="55%" stop-color="#2B0913" />
                <stop offset="100%" stop-color="#120408" />
            </radialGradient>

            <radialGradient id="vi_violet_stage" cx="50%" cy="42%" r="72%">
                <stop offset="0%" stop-color="#331E6B" />
                <stop offset="55%" stop-color="#190E38" />
                <stop offset="100%" stop-color="#0B061A" />
            </radialGradient>

            <radialGradient id="vi_kde_desktop" cx="68%" cy="36%" r="76%">
                <stop offset="0%" stop-color="#162952" />
                <stop offset="55%" stop-color="#0C1426" />
                <stop offset="100%" stop-color="#070B14" />
            </radialGradient>

            <radialGradient id="vi_mobile_stage" cx="65%" cy="42%" r="72%">
                <stop offset="0%" stop-color="#143269" />
                <stop offset="55%" stop-color="#0B1328" />
                <stop offset="100%" stop-color="#060913" />
            </radialGradient>

            <linearGradient id="vi_keycap_idle" x1="0%" y1="0%" x2="0%" y2="100%">
                <stop offset="0%" stop-color="#252D3F" />
                <stop offset="100%" stop-color="#151B28" />
            </linearGradient>

            <linearGradient id="vi_keycap_top_idle" x1="0%" y1="0%" x2="0%" y2="100%">
                <stop offset="0%" stop-color="#2D374D" />
                <stop offset="52%" stop-color="#20283A" />
                <stop offset="100%" stop-color="#1A2130" />
            </linearGradient>

            <linearGradient id="vi_keycap_tx" x1="0%" y1="0%" x2="0%" y2="100%">
                <stop offset="0%" stop-color="#FB7185" />
                <stop offset="100%" stop-color="#BE123C" />
            </linearGradient>

            <linearGradient id="vi_keycap_top_tx" x1="0%" y1="0%" x2="0%" y2="100%">
                <stop offset="0%" stop-color="#FF5A75" />
                <stop offset="55%" stop-color="#F43F5E" />
                <stop offset="100%" stop-color="#E11D48" />
            </linearGradient>

            <linearGradient id="vi_route_beam" x1="0%" y1="0%" x2="100%" y2="0%">
                <stop offset="0%" stop-color="#60A5FA" />
                <stop offset="55%" stop-color="#3B82F6" />
                <stop offset="100%" stop-color="#34D399" />
            </linearGradient>

            <linearGradient id="vi_cyan_trail" x1="0%" y1="0%" x2="100%" y2="0%">
                <stop offset="0%" stop-color="#38BDF8" stop-opacity="0.20" />
                <stop offset="65%" stop-color="#60A5FA" stop-opacity="0.92" />
                <stop offset="100%" stop-color="#FFFFFF" stop-opacity="1.0" />
            </linearGradient>

            <linearGradient id="vi_emerald_trail" x1="0%" y1="0%" x2="100%" y2="0%">
                <stop offset="0%" stop-color="#2451E8" stop-opacity="0.35" />
                <stop offset="55%" stop-color="#34D399" stop-opacity="0.95" />
                <stop offset="100%" stop-color="#A7F3D0" stop-opacity="1.0" />
            </linearGradient>

            <pattern id="vi_porcelain_grid" width="60" height="60" patternUnits="userSpaceOnUse">
                <path d="M 60 0 L 0 0 0 60" fill="none" stroke="#C8C4B6" stroke-width="0.9" stroke-opacity="0.34" />
            </pattern>

            <pattern id="vi_dark_grid" width="64" height="64" patternUnits="userSpaceOnUse">
                <path d="M 64 0 L 0 0 0 64" fill="none" stroke="#60A5FA" stroke-width="0.8" stroke-opacity="0.11" />
            </pattern>

            // True Gaussian Depth-of-Field optical blur filters for Scene 5 focus-rack
            <filter id="vi_dof_mid" x="-45%" y="-45%" width="190%" height="190%">
                <feGaussianBlur stdDeviation="4.2" />
            </filter>
            <filter id="vi_dof_far" x="-55%" y="-55%" width="210%" height="210%">
                <feGaussianBlur stdDeviation="9.5" />
            </filter>

            // Directional horizontal motion blur for Scene 6 whip-pan transitions
            <filter id="vi_whip_blur" x="-25%" y="-10%" width="150%" height="120%">
                <feGaussianBlur stdDeviation="24 0" />
            </filter>
        </defs>
    )
}

/// Transform wrapping a subtree with camera pan, zoom, and rotation cleanly around `(pivot_x, pivot_y)`.
pub fn camera_rig<'a>(
    pivot_x: f32,
    pivot_y: f32,
    scale: f32,
    rot_deg: f32,
    pan_x: f32,
    pan_y: f32,
    children: Svgr<'a>,
) -> Svgr<'a> {
    fframes::svgr!(
        <g transform={Transform {
            translate_x: (pivot_x + pan_x) as f64,
            translate_y: (pivot_y + pan_y) as f64,
            rotate: Rotate { angle: rot_deg as f64, origin: None },
            scale: Scale { x: scale as f64, y: scale as f64 },
            ..Default::default()
        }}>
            <g transform={Transform::translate(-pivot_x, -pivot_y)}>
                {children}
            </g>
        </g>
    )
}

/// Clean Porcelain studio card with layered soft elevation shadow and uniform border (ZERO colored side bars!).
pub fn light_card<'a>(x: f32, y: f32, w: f32, h: f32, rx: f32) -> Svgr<'a> {
    fframes::svgr!(
        <g>
            <rect x={x} y={y + 22.0} width={w} height={h} rx={rx} fill="#0B101B" opacity="0.06" />
            <rect x={x} y={y + 10.0} width={w} height={h} rx={rx} fill="#0B101B" opacity="0.08" />
            <rect x={x} y={y} width={w} height={h} rx={rx} fill={WHITE} stroke={LIGHT_BORDER} stroke-width="1.6" />
        </g>
    )
}

/// Clean dark studio card with uniform border and soft depth shadow (ZERO colored side bars!).
pub fn dark_card<'a>(
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    rx: f32,
    fill: &'a str,
    stroke: &'a str,
) -> Svgr<'a> {
    fframes::svgr!(
        <g>
            <rect x={x} y={y + 16.0} width={w} height={h} rx={rx} fill="#020409" opacity="0.52" />
            <rect x={x} y={y} width={w} height={h} rx={rx} fill={fill} stroke={stroke} stroke-width="1.6" />
        </g>
    )
}

/// Clean rounded status pill with uniform 1.3px border and optional leading status dot.
#[allow(clippy::too_many_arguments)]
pub fn status_pill<'a>(
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    bg: &'a str,
    border: &'a str,
    text_color: &'a str,
    label: &'a str,
    dot_color: Option<&'a str>,
    font_size: f32,
    mono: bool,
) -> Svgr<'a> {
    let r = h * 0.5;
    let text_x = if dot_color.is_some() {
        x + 32.0
    } else {
        x + w * 0.5
    };
    let anchor = if dot_color.is_some() { "start" } else { "middle" };
    let baseline_y = y + h * 0.5 + font_size * 0.35;
    let family = if mono { FONT_MONO } else { FONT_SANS };
    let weight = if mono { "700" } else { "600" };
    let dot_el = dot_color.map(|dc| {
        fframes::svgr!(<circle cx={x + 18.0} cy={y + h * 0.5} r="5" fill={dc} />)
    });

    fframes::svgr!(
        <g>
            <rect x={x} y={y} width={w} height={h} rx={r} fill={bg} stroke={border} stroke-width="1.3" />
            {dot_el}
            <text
                x={text_x}
                y={baseline_y}
                text-anchor={anchor}
                font-family={family}
                font-weight={weight}
                font-size={font_size}
                fill={text_color}
            >{label}</text>
        </g>
    )
}

/// Live reactive audio waveform bars centered vertically around `center_y`.
/// Never produces zero-height rects (`>= 5.0` px minimum).
#[allow(clippy::too_many_arguments)]
pub fn waveform_bars<'a>(
    x: f32,
    center_y: f32,
    count: usize,
    bar_w: f32,
    gap: f32,
    max_h: f32,
    energy: f32,
    t: f32,
    color: &'a str,
    phase_seed: f32,
) -> Svgr<'a> {
    let mut bars = Vec::with_capacity(count);
    let mid = (count.saturating_sub(1)) as f32 * 0.5;
    for i in 0..count {
        let idx = i as f32;
        let dist = if mid > 0.0 {
            ((idx - mid) / mid).abs()
        } else {
            0.0
        };
        let bell = 1.0 - 0.56 * dist * dist;
        let w1 = (t * 10.8 + idx * 0.68 + phase_seed).sin() * 0.5 + 0.5;
        let w2 = (t * 16.5 - idx * 0.44 + phase_seed * 1.7).cos() * 0.5 + 0.5;
        let amp = (0.14 + 0.86 * (0.60 * w1 + 0.40 * w2)) * bell * energy.clamp(0.08, 1.0);
        let h = (max_h * amp).max(5.0);
        let bx = x + idx * (bar_w + gap);
        let by = center_y - h * 0.5;
        let opacity = 0.42 + 0.58 * (amp / bell.max(0.2)).clamp(0.0, 1.0);
        bars.push(fframes::svgr!(
            <rect
                x={bx}
                y={by}
                width={bar_w}
                height={h}
                rx={bar_w * 0.5}
                fill={color}
                opacity={opacity}
            />
        ));
    }
    fframes::svgr!(<g>{bars}</g>)
}
