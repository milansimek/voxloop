use fframes::{FFramesContext, Scale, Svgr, Transform};

use crate::{FONT_DISPLAY, FONT_MONO, FONT_SANS};

// ── Multi-World Commercial Palette ───────────────────────────────────────────
// World 1: Warm Porcelain Studio (Ch1 Act A, Ch2 Steps, Ch4 Routing, Ch5 Act B)
pub const LIGHT_BG: &str = "#F6F5F0";
pub const LIGHT_BG_ALT: &str = "#F4F3EE";
pub const LIGHT_SURFACE: &str = "#FFFFFF";
pub const LIGHT_WELL: &str = "#ECEAE3";
pub const LIGHT_BORDER: &str = "#D8D5CC";
pub const LIGHT_BORDER_STRONG: &str = "#C2BEB3";
pub const LIGHT_INK: &str = "#0F172A";
pub const LIGHT_INK_SEC: &str = "#334155";
pub const LIGHT_INK_MUTED: &str = "#64748B";
pub const LIGHT_SHADOW: &str = "#0F172A";

// World 2: Electric Cobalt Slam & Deep Navy Architecture (Ch1 Act B, Ch2 Slam)
pub const ELECTRIC_COBALT: &str = "#1E44D8";
pub const COBALT_DEEP: &str = "#0C1736";
pub const COBALT_CARD: &str = "#13224A";
pub const COBALT_WELL: &str = "#0A132C";

// World 3: Deep Obsidian & Midnight Indigo (Ch3 Flow, Ch5 Act A, Ch6 Finale)
pub const OBSIDIAN_BG: &str = "#090C14";
pub const OBSIDIAN_PURE: &str = "#07090E";
pub const BG_WELL: &str = "#0D1320";

pub const BORDER_SUBTLE: &str = "#232E45";
pub const BORDER_STRONG: &str = "#334366";
pub const BORDER_COBALT: &str = "#3B82F6";
pub const BORDER_EMERALD: &str = "#10B981";
pub const BORDER_AMBER: &str = "#F59E0B";

pub const INK_PRIMARY: &str = "#F8FAFC";
pub const INK_SECONDARY: &str = "#CBD5E1";
pub const INK_MUTED: &str = "#94A3B8";
pub const INK_FAINT: &str = "#64748B";

// Semantic Accents
pub const COBALT: &str = "#2563EB";
pub const COBALT_LIGHT: &str = "#60A5FA";
pub const COBALT_SOFT: &str = "#162547";
pub const COBALT_LIGHT_TINT: &str = "#E6EEFF";
pub const COBALT_LIGHT_BORDER: &str = "#93B4FA";

pub const EMERALD: &str = "#10B981";
pub const EMERALD_DARK: &str = "#047857";
pub const EMERALD_LIGHT: &str = "#34D399";
pub const EMERALD_SOFT: &str = "#0E2D28";
pub const EMERALD_LIGHT_TINT: &str = "#E3F8F0";
pub const EMERALD_LIGHT_BORDER: &str = "#6EE7B7";

pub const AMBER: &str = "#D97706";
pub const AMBER_LIGHT: &str = "#FBBF24";
pub const AMBER_SOFT: &str = "#2C2214";
pub const AMBER_LIGHT_TINT: &str = "#FEF3C7";
pub const AMBER_LIGHT_BORDER: &str = "#FCD34D";

pub const CORAL: &str = "#EF4444";
pub const CORAL_DARK: &str = "#DC2626";
pub const CORAL_LIGHT: &str = "#F87171";
pub const CORAL_SOFT: &str = "#321820";
pub const CORAL_LIGHT_TINT: &str = "#FEE2E2";

pub const VIOLET: &str = "#7C3AED";
pub const VIOLET_LIGHT: &str = "#A78BFA";
pub const VIOLET_SOFT: &str = "#231B3A";
pub const VIOLET_LIGHT_TINT: &str = "#EDE9FE";
pub const VIOLET_LIGHT_BORDER: &str = "#C4B5FD";

// ── Measured Audio & Scene Timing Constants (synced to studio-paced 6-voice WAVs) ─
// Exact WAV durations measured with ffprobe on Qwen3-TTS 1.7B-Base 6-accent cast:
//   ch1_arch.wav        (uk_london_male)     = 18.186s
//   ch2_install.wav     (studio_ca_female)   = 23.450s
//   ch3a_vask.wav       (studio_au_male)     =  9.697s
//   ch3_demo_intro.wav  (us_podcast_male)    =  1.685s
//   ch3_demo_body.wav   (us_calm_male)       =  3.403s
//   ch3b_vask.wav       (studio_au_male)     = 15.659s
//   ch4_routing.wav     (studio_ie_female)   = 26.831s
//   ch5a_voices.wav     (studio_sct_scotty)  = 17.742s
//   ch5_demo_uk.wav     (studio_uk_male)     =  5.518s
//   ch5b_voices.wav     (studio_sct_scotty)  =  8.114s
//   ch6_outro.wav       (us_deep_male)       = 12.043s
pub const OVERLAP_SEC: f32 = 0.4;

pub const CH1_DUR: f32 = 19.5;
pub const CH2_DUR: f32 = 24.5;
pub const CH3_DUR: f32 = 32.3;
pub const CH4_DUR: f32 = 27.9;
pub const CH5_DUR: f32 = 33.0;
pub const CH6_DUR: f32 = 13.6;

pub const TOTAL_DUR: f32 = CH1_DUR + CH2_DUR + CH3_DUR + CH4_DUR + CH5_DUR + CH6_DUR; // 150.8s

pub const CH1_START: f32 = 0.0;
pub const CH2_START: f32 = CH1_DUR; // 19.5
pub const CH3_START: f32 = CH2_START + CH2_DUR; // 44.0
pub const CH4_START: f32 = CH3_START + CH3_DUR; // 76.3
pub const CH5_START: f32 = CH4_START + CH4_DUR; // 104.2
pub const CH6_START: f32 = CH5_START + CH5_DUR; // 137.2

pub struct ChapterMeta {
    pub num: &'static str,
    pub short_title: &'static str,
    pub start: f32,
}

pub const CHAPTERS: [ChapterMeta; 6] = [
    ChapterMeta { num: "01", short_title: "How It Helps", start: CH1_START },
    ChapterMeta { num: "02", short_title: "30s Setup", start: CH2_START },
    ChapterMeta { num: "03", short_title: "Everyday Flow", start: CH3_START },
    ChapterMeta { num: "04", short_title: "Smart Routing", start: CH4_START },
    ChapterMeta { num: "05", short_title: "Voices & Tabs", start: CH5_START },
    ChapterMeta { num: "06", short_title: "Start Using It", start: CH6_START },
];

// ── Math, Easing & Camera Helpers ────────────────────────────────────────────
pub fn clamp01(x: f32) -> f32 {
    x.clamp(0.0, 1.0)
}

pub fn ease_out(t: f32, start: f32, dur: f32) -> f32 {
    if dur <= 0.0 {
        return if t >= start { 1.0 } else { 0.0 };
    }
    let u = clamp01((t - start) / dur);
    1.0 - (1.0 - u).powi(3)
}

pub fn ease_in(t: f32, start: f32, dur: f32) -> f32 {
    if dur <= 0.0 {
        return if t >= start { 1.0 } else { 0.0 };
    }
    let u = clamp01((t - start) / dur);
    u * u * u
}

pub fn ease_in_out(t: f32, start: f32, dur: f32) -> f32 {
    if dur <= 0.0 {
        return if t >= start { 1.0 } else { 0.0 };
    }
    let u = clamp01((t - start) / dur);
    if u < 0.5 {
        4.0 * u * u * u
    } else {
        1.0 - (-2.0 * u + 2.0).powi(3) / 2.0
    }
}

/// Slight-overshoot spring approximation (deterministic, smooth settle, zero jitter).
pub fn spring_out(t: f32, start: f32, dur: f32) -> f32 {
    if dur <= 0.0 {
        return if t >= start { 1.0 } else { 0.0 };
    }
    let u = clamp01((t - start) / dur);
    if u <= 0.0 {
        return 0.0;
    }
    if u >= 1.0 {
        return 1.0;
    }
    let decay = (-6.2 * u).exp();
    let osc = (u * std::f32::consts::PI * 2.1).cos();
    (1.0 - decay * osc).clamp(0.0, 1.08)
}

pub fn lerp(a: f32, b: f32, p: f32) -> f32 {
    a + (b - a) * p
}

/// Scale around pivot `(cx, cy)` with optional pan offset `(dx, dy)`.
pub fn camera_transform(cx: f32, cy: f32, scale: f32, dx: f32, dy: f32) -> Transform {
    let s = f64::from(scale);
    Transform {
        translate_x: f64::from(cx) * (1.0 - s) + f64::from(dx),
        translate_y: f64::from(cy) * (1.0 - s) + f64::from(dy),
        scale: Scale { x: s, y: s },
        ..Default::default()
    }
}

/// Fade-in at scene start (during overlap) and fade-out at scene end.
pub fn scene_fade(t: f32, total_local_dur: f32, is_first: bool, is_last: bool) -> f32 {
    let fade_in = if is_first {
        1.0
    } else {
        ease_out(t, 0.0, OVERLAP_SEC)
    };
    let fade_out = if is_last {
        1.0
    } else {
        1.0 - ease_in_out(t, total_local_dur - OVERLAP_SEC, OVERLAP_SEC)
    };
    (fade_in * fade_out).clamp(0.0, 1.0)
}

/// Returns `0.0` (dark chrome) to `1.0` (light studio chrome) based on global timeline mood.
/// Smoothly tracks every light/dark/cobalt scene flip so the top progress bar always has crisp contrast.
pub fn light_chrome_mix(global_sec: f32) -> f32 {
    // Ch 1 Act A (0.0..9.60): Warm Porcelain light (1.0)
    // Ch 1 Act B (9.60..19.10): Cobalt Aperture -> Deep Navy dark (0.0)
    // Ch 2 Slam (CH2_START..+1.85): Electric Cobalt dark (0.0)
    // Ch 2 Steps (CH2_START+1.85..CH3_START-0.40): Bright Studio light (1.0)
    // Ch 3 Flow (CH3_START-0.40..CH4_START-0.40): Deep Obsidian dark (0.0)
    // Ch 4 Routing (CH4_START-0.40..CH5_START-0.40): Warm Porcelain light (1.0)
    // Ch 5 Act A (CH5_START-0.40..CH5_START+23.65): Midnight Indigo SkSL Aurora dark (0.0)
    // Ch 5 Act B (CH5_START+23.65..CH6_START-0.40): Curtain Wipe -> Light Sessions Studio (1.0)
    // Ch 6 Finale (CH6_START-0.40..TOTAL_DUR): Pure Obsidian SkSL Spotlight dark (0.0)
    if global_sec < 9.50 {
        1.0
    } else if global_sec < 10.20 {
        1.0 - ease_in_out(global_sec, 9.50, 0.70)
    } else if global_sec < CH2_START + 1.75 {
        0.0
    } else if global_sec < CH2_START + 2.35 {
        ease_in_out(global_sec, CH2_START + 1.75, 0.60)
    } else if global_sec < CH3_START - 0.40 {
        1.0
    } else if global_sec < CH3_START + 0.05 {
        1.0 - ease_in_out(global_sec, CH3_START - 0.40, 0.45)
    } else if global_sec < CH4_START - 0.40 {
        0.0
    } else if global_sec < CH4_START + 0.10 {
        ease_in_out(global_sec, CH4_START - 0.40, 0.50)
    } else if global_sec < CH5_START - 0.40 {
        1.0
    } else if global_sec < CH5_START + 0.05 {
        1.0 - ease_in_out(global_sec, CH5_START - 0.40, 0.45)
    } else if global_sec < CH5_START + 23.65 {
        0.0
    } else if global_sec < CH5_START + 24.30 {
        ease_in_out(global_sec, CH5_START + 23.65, 0.65)
    } else if global_sec < CH6_START - 0.40 {
        1.0
    } else if global_sec < CH6_START + 0.05 {
        1.0 - ease_in_out(global_sec, CH6_START - 0.40, 0.45)
    } else {
        0.0
    }
}

// ── Shared UI Primitives (Uniform Borders Only — Zero Colored Accent Bars!) ──

/// Sleek narrator voice accent pill (`● Voice: ...`) that adapts cleanly to light or dark worlds.
pub fn narrator_voice_pill<'a>(
    narrator_voice: &'a str,
    light_mode: bool,
    opacity: f32,
) -> Svgr<'a> {
    let pill_w = (narrator_voice.len() as f32 * 8.1 + 54.0).clamp(240.0, 410.0);
    let pill_x = 1840.0 - pill_w;

    let (bg, stroke, dot, txt) = if light_mode {
        ("#FFFFFF", "#CBD5E1", EMERALD_DARK, "#334155")
    } else {
        ("#10192B", "#1F3B36", EMERALD_LIGHT, "#CBD5E1")
    };

    fframes::svgr!(
        <g opacity={opacity.clamp(0.0, 1.0)}>
            <rect
                x={pill_x} y="98" width={pill_w} height="34" rx="17"
                fill={bg} stroke={stroke} stroke-width="1.1"
            />
            <circle cx={pill_x + 19.0} cy="115" r="4.8" fill={dot} />
            <text
                x={pill_x + 34.0} y="121"
                font-family={FONT_SANS} font-size="15" font-weight="600"
                fill={txt}
            >{narrator_voice}</text>
        </g>
    )
}

/// Adaptive Persistent Top Chapter Progress Bar (y = 18..80, x = 80..1840).
/// Smoothly crossfades between crisp porcelain glass (on light worlds) and obsidian glass (on dark/cobalt worlds).
pub fn render_top_chapter_bar<'a>(global_sec: f32) -> Svgr<'a> {
    let light_mix = light_chrome_mix(global_sec);
    let dark_a = (1.0 - light_mix).clamp(0.0, 1.0);
    let light_a = light_mix.clamp(0.0, 1.0);

    fframes::svgr!(
        <g>
            {if dark_a > 0.01 {
                render_chapter_bar_variant(global_sec, false, dark_a)
            } else {
                Svgr::empty()
            }}
            {if light_a > 0.01 {
                render_chapter_bar_variant(global_sec, true, light_a)
            } else {
                Svgr::empty()
            }}
        </g>
    )
}

fn render_chapter_bar_variant<'a>(global_sec: f32, light: bool, alpha: f32) -> Svgr<'a> {
    let overall_p = clamp01(global_sec / TOTAL_DUR);
    let bar_w = (1728.0 * overall_p).max(0.5);

    let mut active_idx = 0usize;
    for (i, ch) in CHAPTERS.iter().enumerate() {
        if global_sec >= ch.start - 0.15 {
            active_idx = i;
        }
    }

    let (shell_bg, shell_stroke, brand_txt, rail_bg, rail_fill, time_txt, icon_bg) = if light {
        ("#FFFFFF", "#D8D5CC", LIGHT_INK, "#E5E2D9", ELECTRIC_COBALT, "#475569", ELECTRIC_COBALT)
    } else {
        ("#0D1322", "#24314A", INK_PRIMARY, "#1B253A", COBALT, INK_MUTED, COBALT)
    };

    let pills: Vec<Svgr<'a>> = CHAPTERS
        .iter()
        .enumerate()
        .map(|(i, ch)| {
            let pill_x = 304.0 + (i as f32) * 228.0;
            let pill_w = 218.0;
            let is_active = i == active_idx;
            let is_done = i < active_idx;

            let (bg, stroke, num_fill, txt_fill) = if light {
                if is_active {
                    (ELECTRIC_COBALT, ELECTRIC_COBALT, "#BFDBFE", "#FFFFFF")
                } else if is_done {
                    ("#F1EFE9", "#D6D3CB", EMERALD_DARK, "#334155")
                } else {
                    ("#F8F7F4", "#E2DFD7", "#94A3B8", "#64748B")
                }
            } else if is_active {
                (COBALT_SOFT, BORDER_COBALT, COBALT_LIGHT, INK_PRIMARY)
            } else if is_done {
                ("#111C2F", "#233754", EMERALD_LIGHT, INK_SECONDARY)
            } else {
                ("#0F1523", BORDER_SUBTLE, INK_FAINT, INK_FAINT)
            };
            let weight = if is_active { "600" } else { "500" };

            fframes::svgr!(
                <g>
                    <rect
                        x={pill_x} y="28" width={pill_w} height="36" rx="18"
                        fill={bg} stroke={stroke} stroke-width="1"
                    />
                    <text
                        x={pill_x + 16.0} y="52"
                        font-family={FONT_MONO} font-size="14" font-weight="700"
                        fill={num_fill}
                    >{ch.num}</text>
                    <text
                        x={pill_x + 42.0} y="52"
                        font-family={FONT_SANS} font-size="15" font-weight={weight}
                        fill={txt_fill}
                    >{ch.short_title}</text>
                </g>
            )
        })
        .collect();

    let mins = (global_sec as u32) / 60;
    let secs = (global_sec as u32) % 60;
    let total_mins = (TOTAL_DUR as u32) / 60;
    let total_secs = (TOTAL_DUR as u32) % 60;
    let time_label = format!("{mins}:{secs:02} / {total_mins}:{total_secs:02}");

    fframes::svgr!(
        <g opacity={alpha}>
            <rect
                x="80" y="18" width="1760" height="60" rx="14"
                fill={shell_bg} opacity={if light { "0.94" } else { "0.90" }}
                stroke={shell_stroke} stroke-width="1"
            />
            <rect x="98" y="30" width="32" height="32" rx="9" fill={icon_bg} />
            <g transform="translate(104, 36)" stroke="#FFFFFF" stroke-width="2.1" fill="none" stroke-linecap="round" stroke-linejoin="round">
                <rect x="7" y="1" width="6" height="10" rx="3" />
                <path d="M4 9a6 6 0 0 0 12 0" />
                <line x1="10" y1="15" x2="10" y2="19" />
            </g>
            <text
                x="142" y="53"
                font-family={FONT_DISPLAY} font-size="21" font-weight="700"
                letter-spacing="-0.3" fill={brand_txt}
            >"VoxLoop"</text>

            {pills}

            <text
                x="1822" y="52" text-anchor="end"
                font-family={FONT_MONO} font-size="14" font-weight="500"
                fill={time_txt}
            >{time_label}</text>

            <rect x="96" y="71" width="1728" height="3" rx="1.5" fill={rail_bg} />
            <rect x="96" y="71" width={bar_w} height="3" rx="1.5" fill={rail_fill} />
        </g>
    )
}

/// Uniform status pill badge (clean all-around border, zero accent bars).
pub fn pill<'a>(
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    text: &'a str,
    bg: &'a str,
    stroke: &'a str,
    text_fill: &'a str,
    font_size: f32,
) -> Svgr<'a> {
    fframes::svgr!(
        <g>
            <rect
                x={x} y={y} width={w.max(1.0)} height={h.max(1.0)} rx={h / 2.0}
                fill={bg} stroke={stroke} stroke-width="1.1"
            />
            <text
                x={x + w / 2.0} y={y + h * 0.67} text-anchor="middle"
                font-family={FONT_SANS} font-size={font_size} font-weight="600"
                fill={text_fill}
            >{text}</text>
        </g>
    )
}

/// Animated equalizer / voice waveform bars (never zero height!).
pub fn waveform_bars<'a>(
    x: f32,
    cy: f32,
    count: usize,
    bar_w: f32,
    gap: f32,
    max_h: f32,
    color: &'a str,
    t: f32,
    active: bool,
    seed: f32,
) -> Svgr<'a> {
    let bars: Vec<Svgr<'a>> = (0..count)
        .map(|i| {
            let fi = i as f32;
            let amp = if active {
                let w1 = (t * 8.5 + fi * 0.85 + seed).sin() * 0.5 + 0.5;
                let w2 = (t * 13.0 - fi * 1.2 + seed * 1.7).cos() * 0.5 + 0.5;
                let center_env = 1.0 - ((fi / (count as f32 - 1.0).max(1.0)) - 0.5).abs() * 1.1;
                (0.22 + 0.78 * (w1 * 0.6 + w2 * 0.4) * center_env.clamp(0.35, 1.0)).clamp(0.18, 1.0)
            } else {
                0.16
            };
            let h = (max_h * amp).max(3.0);
            let bx = x + fi * (bar_w + gap);
            let by = cy - h / 2.0;
            fframes::svgr!(
                <rect
                    x={bx} y={by} width={bar_w} height={h} rx={bar_w / 2.0}
                    fill={color}
                />
            )
        })
        .collect();
    fframes::svgr!(<g>{bars}</g>)
}

/// Crisp, frosted-dark bottom burned-in caption pill sourced from walkthrough_captions.vtt.
/// 100% legible over Warm Porcelain light scenes, Electric Cobalt slams, and Obsidian scenes alike!
pub fn render_bottom_captions<'a>(
    global_sec: f32,
    ctx: &FFramesContext<'a, '_>,
) -> Svgr<'a> {
    let phrase: String = match ctx
        .get_subtitles("walkthrough_captions.vtt")
        .and_then(|track| track.active_cues(global_sec as f64).next())
    {
        Some((_, cue)) => cue.phrase().trim().to_owned(),
        None => return Svgr::empty(),
    };
    if phrase.is_empty() {
        return Svgr::empty();
    }

    let (line1, line2) = if phrase.len() > 82 {
        let mid = phrase.len() / 2;
        let split_at = phrase
            .match_indices(' ')
            .min_by_key(|(idx, _)| (*idx as isize - mid as isize).abs())
            .map(|(idx, _)| idx);
        if let Some(idx) = split_at {
            (phrase[..idx].to_owned(), Some(phrase[idx + 1..].to_owned()))
        } else {
            (phrase, None)
        }
    } else {
        (phrase, None)
    };

    if let Some(l2) = line2 {
        fframes::svgr!(
            <g>
                <rect
                    x="184" y="956" width="1552" height="92" rx="18"
                    fill="#04070E" opacity="0.30"
                />
                <rect
                    x="180" y="950" width="1560" height="94" rx="18"
                    fill="#080D18" opacity="0.92"
                    stroke="#2A3752" stroke-width="1.1"
                />
                <text
                    x="960" y="990" text-anchor="middle"
                    font-family={FONT_SANS} font-size="27" font-weight="500"
                    fill="#F8FAFC"
                >{line1}</text>
                <text
                    x="960" y="1026" text-anchor="middle"
                    font-family={FONT_SANS} font-size="27" font-weight="500"
                    fill="#F8FAFC"
                >{l2}</text>
            </g>
        )
    } else {
        fframes::svgr!(
            <g>
                <rect
                    x="184" y="966" width="1552" height="74" rx="18"
                    fill="#04070E" opacity="0.30"
                />
                <rect
                    x="180" y="960" width="1560" height="76" rx="18"
                    fill="#080D18" opacity="0.92"
                    stroke="#2A3752" stroke-width="1.1"
                />
                <text
                    x="960" y="1007" text-anchor="middle"
                    font-family={FONT_SANS} font-size="28" font-weight="500"
                    fill="#F8FAFC"
                >{line1}</text>
            </g>
        )
    }
}
