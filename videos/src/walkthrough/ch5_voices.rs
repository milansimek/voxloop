use fframes::{
    AudioMap, AudioTimestamp::*, AudioTrack, Duration, FFramesContext, Frame, Overlap, Scene,
    Shader, ShaderUniforms, Svgr, Transform,
};

use crate::{FONT_DISPLAY, FONT_MONO, FONT_SANS};

use super::theme::*;

const AURORA_SKSL: &str = r#"
uniform float3 iResolution;
uniform float iTime;
uniform float uDemoBoost;

half4 main(float2 coord) {
    float2 uv = coord / iResolution.xy;
    // Base Midnight Indigo (#0B1022)
    float3 base = float3(0.043, 0.063, 0.133);

    // Subtle acoustic aurora ribbon 1 (Electric Cobalt)
    float w1 = sin(uv.x * 5.2 + iTime * 0.75) * 0.09
             + sin(uv.x * 10.5 - iTime * 1.15) * 0.035;
    float d1 = abs(uv.y - (0.34 + w1));
    float band1 = exp(-d1 * 7.2) * (0.28 + 0.14 * uDemoBoost);

    // Subtle acoustic aurora ribbon 2 (Emerald-Teal)
    float w2 = cos(uv.x * 4.4 - iTime * 0.62 + 1.4) * 0.11
             + sin(uv.x * 8.2 + iTime * 0.92) * 0.04;
    float d2 = abs(uv.y - (0.64 + w2));
    float band2 = exp(-d2 * 6.8) * (0.20 + 0.24 * uDemoBoost);

    // Soft top-center studio spotlight vignette
    float2 center = uv - float2(0.45, 0.25);
    float glow = exp(-dot(center, center) * 2.6) * 0.18;

    float3 cobalt = float3(0.16, 0.42, 0.96);
    float3 emerald = float3(0.06, 0.76, 0.56);
    float3 indigo = float3(0.28, 0.22, 0.78);

    float3 col = base + cobalt * band1 + emerald * band2 + indigo * glow;
    return half4(col, 1.0);
}
"#;

pub struct Ch5VoicesScene {
    aurora: Shader,
}

impl Ch5VoicesScene {
    pub fn new() -> Self {
        Self {
            aurora: Shader::sksl(AURORA_SKSL),
        }
    }
}

impl std::fmt::Debug for Ch5VoicesScene {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ch5VoicesScene").finish()
    }
}

impl Scene for Ch5VoicesScene {
    fn name(&self) -> &'static str {
        "Ch5Personalize"
    }

    fn overlap(&self) -> Overlap {
        Overlap::Previous(OVERLAP_SEC)
    }

    fn duration(&self) -> Duration<'_> {
        Duration::Seconds(CH5_DUR)
    }

    fn audio(&self) -> AudioMap<'_> {
        // Measured durations:
        //   ch5a_voices.wav (studio_sct_scotty) = 17.742s (0.65..18.392)
        //   ch5_demo_uk.wav (studio_uk_male)    =  5.518s (18.65..24.168)
        //   ch5b_voices.wav (studio_sct_scotty) =  8.114s (24.45..32.564)
        AudioMap::from([
            AudioTrack::new("chime.wav", Second(0.35)..Eof).gain_db(-12.5),
            AudioTrack::new("ch5a_voices.wav", Second(0.65)..Eof)
                .gain_db(-1.6)
                .voice(),
            AudioTrack::new("pop.wav", Second(9.65)..Eof).gain_db(-15.0),
            AudioTrack::new("pop.wav", Second(18.45)..Eof).gain_db(-14.0),
            AudioTrack::new("ch5_demo_uk.wav", Second(18.65)..Eof)
                .gain_db(-2.2)
                .voice(),
            AudioTrack::new("pop.wav", Second(24.25)..Eof).gain_db(-14.5),
            AudioTrack::new("ch5b_voices.wav", Second(24.45)..Eof)
                .gain_db(-1.6)
                .voice(),
        ])
    }

    fn render_frame<'a>(&'a self, frame: Frame, _ctx: &FFramesContext<'a, '_>) -> Svgr<'a> {
        let t = frame.seconds();
        let total_local = CH5_DUR + OVERLAP_SEC;
        let fade = scene_fade(t, total_local, false, false);

        // Act A (0.0..24.8s): Midnight Indigo + SkSL Acoustic Aurora + Voice Control Panel
        // Curtain Wipe (24.10..24.82s): Horizontal curtain wipe left-to-right into Warm Porcelain!
        // Act B (24.10..33.4s): Crisp Light-Card Sessions Reveal — 4 circular voice-identity rings!
        let curtain_p = ease_in_out(t, 24.10, 0.72);
        let curtain_w = lerp(0.5, 1920.0, curtain_p).max(0.5);
        let show_act_a = curtain_p < 0.995;
        let show_act_b = curtain_p > 0.005;

        let demo_uk_playing = t >= 18.60 && t < 24.20;
        let demo_boost = if demo_uk_playing {
            ease_out(t, 18.60, 0.40) * (1.0 - ease_in(t, 23.80, 0.40))
        } else {
            0.0
        };

        // ── Act A: SkSL Acoustic Aurora + Interactive Voice Control Panel ─────
        let act_a = if show_act_a {
            let enter = ease_out(t, 0.25, 0.48);
            // Smooth sliding toggle pill: 0.6B-Base (Fast) -> 1.7B-Base (Rich) snapping at t = 9.65s!
            let switch_p = ease_in_out(t, 9.50, 0.44);
            let switch_thumb_x = lerp(138.0, 626.0, switch_p);
            let model_17_active = switch_p > 0.5;

            let tuning_lit = t >= 12.6 && t < 15.8;
            let window_lit = t >= 15.5 && t < 18.5;

            // Miniature Floating Window glides from DP-1 tray to DP-2 4K!
            let win_glide = ease_in_out(t, 15.75, 1.35);
            let float_win_x = lerp(1388.0, 1598.0, win_glide);
            let float_win_y = lerp(708.0, 654.0, win_glide);
            let float_win_w = lerp(84.0, 148.0, win_glide);
            let float_win_h = lerp(60.0, 108.0, win_glide);

            let aurora_img = self.aurora.draw(
                &frame,
                ShaderUniforms::new().float("uDemoBoost", demo_boost),
            );

            let accents = ["All (33)", "UK", "SCT", "IE", "AU", "CA", "US"];
            let accent_pills: Vec<Svgr<'a>> = accents
                .iter()
                .enumerate()
                .map(|(i, code)| {
                    let x = if i == 0 {
                        114.0
                    } else {
                        246.0 + ((i - 1) as f32) * 96.0
                    };
                    let w = if i == 0 { 116.0 } else { 84.0 };
                    let active = (i == 0 && !demo_uk_playing) || (*code == "UK" && demo_uk_playing);
                    pill(
                        x,
                        412.0,
                        w,
                        36.0,
                        code,
                        if active {
                            if demo_uk_playing { EMERALD_SOFT } else { COBALT_SOFT }
                        } else {
                            "#131A2D"
                        },
                        if active {
                            if demo_uk_playing { BORDER_EMERALD } else { BORDER_COBALT }
                        } else {
                            "#283552"
                        },
                        if active {
                            if demo_uk_playing { EMERALD_LIGHT } else { COBALT_LIGHT }
                        } else {
                            INK_MUTED
                        },
                        15.0,
                    )
                })
                .collect();

            let voice_rows: [(&str, &str, &str, bool); 4] = [
                ("British Studio Male", "Crisp Surrey RP narrator · live 1.7B sample", "UK", true),
                ("Scottish Chief Engineer", "Upbeat, lively studio energy", "SCT", false),
                ("Irish Studio Female", "Warm, natural Dublin cadence", "IE", false),
                ("Calm Silicon Valley", "Close-mic podcast clarity", "US", false),
            ];

            let rendered_voices: Vec<Svgr<'a>> = voice_rows
                .iter()
                .enumerate()
                .map(|(i, (label, desc, accent, is_demo))| {
                    let y = 472.0 + (i as f32) * 104.0;
                    let playing_this = *is_demo && demo_uk_playing;
                    let row_scale = if playing_this {
                        lerp(1.0, 1.022, ease_out(t, 18.60, 0.35))
                    } else {
                        1.0
                    };
                    let bg = if playing_this { "#0E2924" } else { "#0F1526" };
                    let border = if playing_this { EMERALD_LIGHT } else { "#273452" };

                    fframes::svgr!(
                        <g transform={camera_transform(618.0, y + 44.0, row_scale, 0.0, 0.0)}>
                            <rect
                                x="114" y={y} width="1008" height="88" rx="16"
                                fill={bg} stroke={border} stroke-width={if playing_this { "2.2" } else { "1.1" }}
                            />
                            {pill(
                                134.0,
                                y + 28.0,
                                64.0,
                                32.0,
                                accent,
                                if playing_this { EMERALD_SOFT } else { COBALT_SOFT },
                                if playing_this { BORDER_EMERALD } else { BORDER_COBALT },
                                if playing_this { EMERALD_LIGHT } else { COBALT_LIGHT },
                                14.0,
                            )}
                            <text x="216" y={y + 40.0} font-family={FONT_DISPLAY} font-size="23" font-weight="700" fill={INK_PRIMARY}>
                                {*label}
                            </text>
                            <text x="216" y={y + 69.0} font-family={FONT_SANS} font-size="16" font-weight="400" fill={if playing_this { EMERALD_LIGHT } else { INK_MUTED }}>
                                {*desc}
                            </text>

                            {if playing_this {
                                waveform_bars(584.0, y + 44.0, 16, 5.5, 4.5, 40.0, EMERALD_LIGHT, t, true, 0.8)
                            } else {
                                Svgr::empty()
                            }}

                            // Instant side-by-side A/B Play buttons
                            <rect
                                x="768" y={y + 20.0} width="142" height="48" rx="12"
                                fill="#192338" stroke={BORDER_STRONG} stroke-width="1"
                            />
                            <text x="839" y={y + 51.0} text-anchor="middle" font-family={FONT_MONO} font-size="17" font-weight="700" fill={INK_SECONDARY}>
                                "▶ 0.6B"
                            </text>

                            <rect
                                x="924" y={y + 20.0} width="178" height="48" rx="12"
                                fill={if playing_this { EMERALD } else { COBALT_SOFT }}
                                stroke={if playing_this { EMERALD_LIGHT } else { BORDER_COBALT }}
                                stroke-width="1.3"
                            />
                            <text
                                x="1013" y={y + 51.0} text-anchor="middle"
                                font-family={FONT_MONO} font-size="17" font-weight="700"
                                fill={if playing_this { "#FFFFFF" } else { COBALT_LIGHT }}
                            >
                                {if playing_this { "■ Playing 1.7B" } else { "▶ 1.7B" }}
                            </text>
                        </g>
                    )
                })
                .collect();

            fframes::svgr!(
                <g>
                    // Real SkSL GPU Acoustic Aurora Backdrop!
                    <image href={aurora_img.href()} x="0" y="0" width="1920" height="1080" />

                    // Header & Adaptive Narrator Pill
                    <g opacity={enter}>
                        <rect x="80" y="98" width="280" height="34" rx="17" fill="#182447" stroke={BORDER_COBALT} stroke-width="1" />
                        <text x="220" y="121" text-anchor="middle" font-family={FONT_MONO} font-size="14" font-weight="700" letter-spacing="1" fill={COBALT_LIGHT}>
                            "05 · PERSONALIZE VOICES"
                        </text>
                        <text x="380" y="124" font-family={FONT_DISPLAY} font-size="30" font-weight="700" fill={INK_PRIMARY}>
                            "Compare 0.6B Fast vs 1.7B Rich live · 33 local accents"
                        </text>
                        {narrator_voice_pill("Voice: Scottish Chief Engineer · SCT", false, enter)}
                    </g>

                    // ── Left Hero: Voice Control Panel (x = 80..1156, y = 162..908) ──
                    <g opacity={enter} transform={Transform::translate(0.0, lerp(16.0, 0.0, enter))}>
                        <rect
                            x="80" y="162" width="1076" height="746" rx="26"
                            fill="#0D1426" opacity="0.90" stroke="#2D3E63" stroke-width="1.5"
                        />
                        <text x="114" y="216" font-family={FONT_DISPLAY} font-size="30" font-weight="800" fill={INK_PRIMARY}>
                            "Voice Control Panel"
                        </text>
                        {pill(878.0, 186.0, 244.0, 36.0, "1-Click Live Model Swap", EMERALD_SOFT, BORDER_EMERALD, EMERALD_LIGHT, 15.0)}

                        // Interactive Sliding Model Toggle (0.6B-Base Fast <-> 1.7B-Base Rich)
                        <rect x="114" y="246" width="1008" height="142" rx="20" fill="#090F1E" stroke="#253454" stroke-width="1.2" />
                        <text x="140" y="280" font-family={FONT_MONO} font-size="14" font-weight="700" letter-spacing="1" fill={INK_MUTED}>
                            "LIVE LOCAL MODEL ON YOUR SERVER"
                        </text>
                        {pill(936.0, 258.0, 162.0, 28.0, if model_17_active { "Rich Quality" } else { "Fastest Latency" }, if model_17_active { EMERALD_SOFT } else { COBALT_SOFT }, if model_17_active { BORDER_EMERALD } else { BORDER_COBALT }, if model_17_active { EMERALD_LIGHT } else { COBALT_LIGHT }, 13.0)}

                        // Toggle track + animated sliding active pill!
                        <rect x="134" y="298" width="968" height="72" rx="18" fill="#121A2E" stroke="#24314E" stroke-width="1" />
                        <rect
                            x={switch_thumb_x} y="304" width="470" height="60" rx="14"
                            fill={if model_17_active { EMERALD } else { ELECTRIC_COBALT }}
                        />
                        <text
                            x="373" y="342" text-anchor="middle"
                            font-family={FONT_DISPLAY} font-size="22" font-weight="700"
                            fill={if !model_17_active { "#FFFFFF" } else { INK_MUTED }}
                        >
                            "0.6B-Base · Fast"
                        </text>
                        <text
                            x="861" y="342" text-anchor="middle"
                            font-family={FONT_DISPLAY} font-size="22" font-weight="700"
                            fill={if model_17_active { "#FFFFFF" } else { INK_MUTED }}
                        >
                            "1.7B-Base · Rich Studio"
                        </text>

                        {accent_pills}
                        {rendered_voices}
                    </g>

                    // ── Right Rail: Speed + Bluetooth Wake + Dynamic Multi-Monitor Diagram ──
                    <g opacity={enter} transform={Transform::translate(0.0, lerp(20.0, 0.0, enter))}>
                        // Card 1: Speed & Bluetooth Wake
                        <rect
                            x="1188" y="162" width="652" height="334" rx="26"
                            fill={if tuning_lit { "#132240" } else { "#0D1426" }} opacity="0.90"
                            stroke={if tuning_lit { COBALT_LIGHT } else { "#2D3E63" }}
                            stroke-width={if tuning_lit { "2" } else { "1.4" }}
                        />
                        <text x="1220" y="214" font-family={FONT_DISPLAY} font-size="27" font-weight="800" fill={INK_PRIMARY}>
                            "Speed & Bluetooth Wake-Up"
                        </text>
                        <text x="1220" y="256" font-family={FONT_SANS} font-size="18" font-weight="600" fill={INK_SECONDARY}>
                            "Per-Voice Speaking Speed"
                        </text>
                        {pill(1220.0, 274.0, 128.0, 44.0, "0.85x", "#141D32", "#293756", INK_MUTED, 18.0)}
                        {pill(1364.0, 274.0, 128.0, 44.0, "1.00x", "#141D32", "#293756", INK_MUTED, 18.0)}
                        {pill(1508.0, 274.0, 148.0, 44.0, "● 1.15x", ELECTRIC_COBALT, COBALT_LIGHT, "#FFFFFF", 18.0)}
                        {pill(1672.0, 274.0, 134.0, 44.0, "1.35x", "#141D32", "#293756", INK_MUTED, 18.0)}

                        <text x="1220" y="366" font-family={FONT_SANS} font-size="18" font-weight="600" fill={INK_SECONDARY}>
                            "Bluetooth Lead-In Tone (Never Clips First Word)"
                        </text>
                        <rect x="1220" y="386" width="588" height="82" rx="16" fill="#090F1E" stroke="#253454" stroke-width="1" />
                        <rect x="1238" y="404" width="166" height="46" rx="11" fill={AMBER_SOFT} stroke={BORDER_AMBER} stroke-width="1.2" />
                        <text x="1321" y="434" text-anchor="middle" font-family={FONT_MONO} font-size="16" font-weight="700" fill={AMBER_LIGHT}>
                            "500 ms wake"
                        </text>
                        {waveform_bars(1426.0, 427.0, 32, 6.0, 5.2, 42.0, EMERALD_LIGHT, t, true, 4.1)}

                        // Card 2: Dynamic Multi-Monitor Floating Window Diagram!
                        <rect
                            x="1188" y="524" width="652" height="384" rx="26"
                            fill={if window_lit { "#132240" } else { "#0D1426" }} opacity="0.90"
                            stroke={if window_lit { EMERALD_LIGHT } else { "#2D3E63" }}
                            stroke-width={if window_lit { "2" } else { "1.4" }}
                        />
                        <text x="1220" y="576" font-family={FONT_DISPLAY} font-size="27" font-weight="800" fill={INK_PRIMARY}>
                            "Pop Out Floating Window"
                        </text>
                        <text x="1220" y="608" font-family={FONT_SANS} font-size="18" font-weight="400" fill={INK_MUTED}>
                            "Keep docked in your tray or float on any monitor"
                        </text>

                        // Monitor 1: DP-1 (2560x1440)
                        <rect x="1222" y="634" width="268" height="172" rx="14" fill="#0A101E" stroke="#314266" stroke-width="2" />
                        <rect x="1332" y="806" width="48" height="16" fill="#2A3958" />
                        <rect x="1304" y="822" width="104" height="8" rx="4" fill="#37496E" />
                        <text x="1356" y="856" text-anchor="middle" font-family={FONT_MONO} font-size="15" font-weight="500" fill={INK_MUTED}>
                            "DP-1 · 2560×1440"
                        </text>

                        // Monitor 2: DP-2 (Primary 4K — active!)
                        <rect x="1526" y="634" width="282" height="172" rx="14" fill="#0B1926" stroke={if win_glide > 0.5 { EMERALD_LIGHT } else { BORDER_COBALT }} stroke-width="2.2" />
                        <rect x="1643" y="806" width="48" height="16" fill="#2A3958" />
                        <rect x="1615" y="822" width="104" height="8" rx="4" fill={if win_glide > 0.5 { EMERALD } else { "#37496E" }} />
                        <text x="1667" y="856" text-anchor="middle" font-family={FONT_MONO} font-size="15" font-weight="700" fill={if win_glide > 0.5 { EMERALD_LIGHT } else { COBALT_LIGHT }}>
                            "✓ DP-2 · Primary 4K"
                        </text>

                        // Animated Pop-Out Floating VoxLoop Window gliding from DP-1 -> DP-2!
                        <g>
                            <rect
                                x={float_win_x} y={float_win_y}
                                width={float_win_w} height={float_win_h}
                                rx="10"
                                fill="#162952" stroke={COBALT_LIGHT} stroke-width="2"
                            />
                            <rect x={float_win_x + 10.0} y={float_win_y + 12.0} width={(float_win_w - 20.0).max(8.0)} height="12" rx="6" fill={ELECTRIC_COBALT} />
                            <rect x={float_win_x + 10.0} y={float_win_y + 32.0} width={(float_win_w * 0.65).max(8.0)} height="8" rx="4" fill="#93C5FD" />
                            <rect x={float_win_x + 10.0} y={float_win_y + 46.0} width={(float_win_w * 0.48).max(8.0)} height="8" rx="4" fill={EMERALD_LIGHT} />
                        </g>
                    </g>
                </g>
            )
        } else {
            Svgr::empty()
        };

        // ── Act B: Horizontal Curtain Wipe -> Crisp Warm-Light Sessions Reveal ──
        let act_b = if show_act_b {
            // 4 bold circular voice-identity rings lighting up in sequence!
            // Sequence windows inside Act B (24.4..33.4s):
            //   0: Main Claude · Scotty       (24.4..26.8s)
            //   1: billing-api · UK Male      (26.8..29.0s)
            //   2: mobile-app  · US Calm      (29.0..31.2s)
            //   3: ops-runner  · Irish Female (31.2..33.4s)
            let active_ring_idx = if t < 26.8 {
                0
            } else if t < 29.0 {
                1
            } else if t < 31.2 {
                2
            } else {
                3
            };

            let identities: [(&str, &str, &str, &str, &str, &str, &str, bool); 4] = [
                ("Main Claude", "Claude Code", "SCT", "Scotty", "Scottish Chief Engineer", EMERALD_DARK, EMERALD_LIGHT_TINT, true),
                ("billing-api", "Antigravity", "UK", "UK Male", "British Studio Male", ELECTRIC_COBALT, COBALT_LIGHT_TINT, true),
                ("mobile-app", "OpenCode", "US", "US Calm", "Server Default · Calm US", "#475569", LIGHT_WELL, false),
                ("ops-runner", "Hermes", "IE", "Irish Female", "Irish Studio Female", VIOLET, VIOLET_LIGHT_TINT, true),
            ];

            let cards: Vec<Svgr<'a>> = identities
                .iter()
                .enumerate()
                .map(|(i, (agent, tool, code, short_v, full_v, accent, tint, is_custom))| {
                    let x = 80.0 + (i as f32) * 448.0;
                    let cx = x + 208.0;
                    let cy = 486.0;
                    let is_lit = i == active_ring_idx;
                    let card_p = ease_out(t, 24.55 + (i as f32) * 0.14, 0.45);
                    let card_scale = if is_lit { 1.035 } else { 0.985 };

                    let wave_r = 98.0 + ((t * 48.0 + (i as f32) * 18.0) % 52.0);
                    let wave_a = if is_lit {
                        (1.0 - (wave_r - 98.0) / 52.0).clamp(0.0, 1.0) * 0.55
                    } else {
                        0.0
                    };

                    fframes::svgr!(
                        <g opacity={card_p} transform={camera_transform(cx, 588.0, card_scale, 0.0, lerp(22.0, 0.0, card_p))}>
                            <rect x={x + 8.0} y="294" width="416" height="600" rx="28" fill={LIGHT_SHADOW} opacity={if is_lit { "0.14" } else { "0.06" }} />
                            <rect
                                x={x} y="284" width="416" height="600" rx="28"
                                fill={LIGHT_SURFACE}
                                stroke={if is_lit { *accent } else { LIGHT_BORDER }}
                                stroke-width={if is_lit { "2.6" } else { "1.3" }}
                            />

                            // Top live session indicator pill
                            <circle cx={x + 32.0} cy="322" r="6" fill={EMERALD} />
                            <text x={x + 48.0} y="328" font-family={FONT_SANS} font-size="16" font-weight="600" fill={LIGHT_INK_MUTED}>
                                {*tool} " · live"
                            </text>
                            {if *is_custom {
                                pill(x + 258.0, 306.0, 134.0, 30.0, "Custom Voice", tint, accent, accent, 13.0)
                            } else {
                                pill(x + 266.0, 306.0, 126.0, 30.0, "Default Voice", LIGHT_WELL, LIGHT_BORDER_STRONG, LIGHT_INK_MUTED, 13.0)
                            }}

                            // Bold Circular Voice-Identity Ring!
                            {if wave_a > 0.01 {
                                fframes::svgr!(
                                    <circle cx={cx} cy={cy} r={wave_r} fill="none" stroke={*accent} stroke-width="3" opacity={wave_a} />
                                )
                            } else {
                                Svgr::empty()
                            }}
                            <circle cx={cx} cy={cy} r="96" fill={*tint} stroke={*accent} stroke-width={if is_lit { "4" } else { "2" }} />
                            <circle cx={cx} cy={cy} r="76" fill={LIGHT_SURFACE} stroke={if is_lit { *accent } else { LIGHT_BORDER }} stroke-width="1.2" />

                            <text
                                x={cx} y={cy - 10.0} text-anchor="middle"
                                font-family={FONT_DISPLAY} font-size="42" font-weight="800"
                                letter-spacing="-1" fill={*accent}
                            >{*code}</text>
                            {waveform_bars(cx - 48.0, cy + 28.0, 11, 5.0, 4.0, 28.0, *accent, t, is_lit, (i as f32) * 1.3)}

                            // Agent & Voice identity labels below ring
                            <text
                                x={cx} y="652" text-anchor="middle"
                                font-family={FONT_DISPLAY} font-size="31" font-weight="800"
                                letter-spacing="-0.6" fill={LIGHT_INK}
                            >{*agent}</text>

                            <rect x={x + 36.0} y="676" width="344" height="92" rx="16" fill={*tint} stroke={if is_lit { *accent } else { LIGHT_BORDER }} stroke-width="1.2" />
                            <text x={cx} y="714" text-anchor="middle" font-family={FONT_DISPLAY} font-size="22" font-weight="700" fill={*accent}>
                                {*short_v}
                            </text>
                            <text x={cx} y="746" text-anchor="middle" font-family={FONT_SANS} font-size="16" font-weight="500" fill={LIGHT_INK_SEC}>
                                {*full_v}
                            </text>

                            // Bottom 1-click override / speaking status pill
                            {if is_lit {
                                pill(x + 76.0, 796.0, 264.0, 44.0, "● Recognized by Ear", accent, accent, "#FFFFFF", 16.0)
                            } else if *is_custom {
                                pill(x + 76.0, 796.0, 264.0, 44.0, "↺ Reset to Default", LIGHT_WELL, LIGHT_BORDER, LIGHT_INK_SEC, 15.0)
                            } else {
                                pill(x + 76.0, 796.0, 264.0, 44.0, "Pick Custom Accent", LIGHT_WELL, LIGHT_BORDER, LIGHT_INK_MUTED, 15.0)
                            }}
                        </g>
                    )
                })
                .collect();

            fframes::svgr!(
                <g clip-path="url(#ch5-curtain)">
                    // Warm Porcelain Light Studio Reveal (#F6F5F0)
                    <rect width="1920" height="1080" fill={LIGHT_BG} />
                    <circle cx="960" cy="480" r="780" fill="#FFFFFF" opacity="0.65" />

                    // Crisp Light Header & Narrator Pill
                    <rect x="80" y="98" width="234" height="34" rx="17" fill={EMERALD_LIGHT_TINT} stroke={EMERALD_LIGHT_BORDER} stroke-width="1" />
                    <text x="197" y="121" text-anchor="middle" font-family={FONT_MONO} font-size="14" font-weight="700" letter-spacing="1" fill={EMERALD_DARK}>
                        "05 · SESSIONS TAB"
                    </text>
                    <text x="334" y="124" font-family={FONT_DISPLAY} font-size="30" font-weight="800" fill={LIGHT_INK}>
                        "Recognize Every Agent by Ear — Zero Screen Glancing"
                    </text>
                    {narrator_voice_pill("Voice: Scottish Chief Engineer · SCT", true, 1.0)}

                    // Sleek top Sessions summary strip
                    <rect x="80" y="158" width="1760" height="92" rx="22" fill={LIGHT_SURFACE} stroke={LIGHT_BORDER} stroke-width="1.3" />
                    <text x="114" y="213" font-family={FONT_DISPLAY} font-size="32" font-weight="800" letter-spacing="-0.6" fill={LIGHT_INK}>
                        "4 Live Sessions · Assign Any Local Accent Per Agent"
                    </text>
                    {pill(1446.0, 184.0, 362.0, 40.0, "Session override wins · 1-click reset", EMERALD_LIGHT_TINT, EMERALD_LIGHT_BORDER, EMERALD_DARK, 16.0)}

                    // 4 Circular Voice-Identity Ring Cards!
                    {cards}
                </g>
            )
        } else {
            Svgr::empty()
        };

        fframes::svgr!(
            <g opacity={fade}>
                <defs>
                    <clipPath id="ch5-curtain">
                        <rect x="0" y="0" width={curtain_w} height="1080" />
                    </clipPath>
                </defs>
                {act_a}
                {act_b}
            </g>
        )
    }
}
