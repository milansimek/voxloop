use fframes::{
    AudioMap, AudioTimestamp::*, AudioTrack, Duration, FFramesContext, Frame, Overlap, Scene,
    Shader, ShaderUniforms, Svgr, Transform,
};

use crate::{FONT_DISPLAY, FONT_MONO, FONT_SANS};

use super::theme::*;

const SPOTLIGHT_SKSL: &str = r#"
uniform float3 iResolution;
uniform float iTime;
uniform float uReveal;

half4 main(float2 coord) {
    float2 uv = coord / iResolution.xy;
    float aspect = iResolution.x / iResolution.y;

    // Pure Obsidian base (#07090E)
    float3 base = float3(0.027, 0.035, 0.055);

    // Top-center volumetric Cobalt spotlight cone
    float2 p = float2((uv.x - 0.5) * aspect, uv.y - 0.18);
    float dist = length(p);
    float cone = exp(-dist * 1.85) * (0.34 + 0.10 * sin(iTime * 0.9));

    // Subtle concentric acoustic ripple rings emanating from center
    float2 c = float2((uv.x - 0.5) * aspect, uv.y - 0.38);
    float r = length(c);
    float ripple = sin(r * 22.0 - iTime * 2.2) * 0.5 + 0.5;
    float ring_mask = exp(-r * 2.8) * smoothstep(0.05, 0.20, r);
    float rings = ripple * ring_mask * 0.14 * (0.55 + 0.45 * uReveal);

    // Subtle emerald bottom rim warmth
    float2 b = float2((uv.x - 0.5) * aspect, uv.y - 0.92);
    float rim = exp(-dot(b, b) * 3.0) * 0.10 * uReveal;

    float3 cobalt = float3(0.14, 0.36, 0.96);
    float3 sky = float3(0.32, 0.62, 1.0);
    float3 emerald = float3(0.06, 0.72, 0.52);

    float3 col = base + cobalt * cone + sky * rings + emerald * rim;
    return half4(col, 1.0);
}
"#;

pub struct Ch6OutroScene {
    spotlight: Shader,
}

impl Ch6OutroScene {
    pub fn new() -> Self {
        Self {
            spotlight: Shader::sksl(SPOTLIGHT_SKSL),
        }
    }
}

impl std::fmt::Debug for Ch6OutroScene {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ch6OutroScene").finish()
    }
}

impl Scene for Ch6OutroScene {
    fn name(&self) -> &'static str {
        "Ch6StartUsingIt"
    }

    fn overlap(&self) -> Overlap {
        Overlap::Previous(OVERLAP_SEC)
    }

    fn duration(&self) -> Duration<'_> {
        Duration::Seconds(CH6_DUR)
    }

    fn audio(&self) -> AudioMap<'_> {
        // Measured duration: ch6_outro.wav (us_deep_male) = 12.043s (0.65..12.693)
        AudioMap::from([
            AudioTrack::new("chime.wav", Second(0.35)..Eof).gain_db(-12.0),
            AudioTrack::new("ch6_outro.wav", Second(0.65)..Eof)
                .gain_db(-2.2)
                .voice(),
        ])
    }

    fn render_frame<'a>(&'a self, frame: Frame, _ctx: &FFramesContext<'a, '_>) -> Svgr<'a> {
        let t = frame.seconds();
        let total_local = CH6_DUR + OVERLAP_SEC;
        let fade = scene_fade(t, total_local, false, true);

        // Two-beat finale:
        // 0.00..3.10s: Bold Kinetic Slam — "SPEAK ONCE." / "EVERY AGENT LISTENS."
        // 2.60..3.35s: Smooth handoff into centered VoxLoop emblem, 1-cmd install & GitHub CTA!
        let slam1_in = spring_out(t, 0.25, 0.55);
        let slam2_in = spring_out(t, 0.75, 0.55);
        let slam_out = ease_in_out(t, 2.55, 0.65);
        let slam_alpha = (1.0 - slam_out).clamp(0.0, 1.0);

        let reveal_p = ease_out(t, 2.95, 0.65);
        let p_pills = ease_out(t, 3.45, 0.50);
        let p_cmd = ease_out(t, 3.85, 0.50);
        let p_url = ease_out(t, 4.25, 0.55);

        let spotlight_img = self.spotlight.draw(
            &frame,
            ShaderUniforms::new().float("uReveal", reveal_p),
        );

        let pulse = (t * 2.6).sin() * 0.5 + 0.5;

        fframes::svgr!(
            <g opacity={fade}>
                // Pure Obsidian + Real SkSL Cobalt Spotlight Backdrop
                <image href={spotlight_img.href()} x="0" y="0" width="1920" height="1080" />

                {narrator_voice_pill("Voice: Late-Night Baritone · US", false, ease_out(t, 0.30, 0.45))}

                // ── Beat 1: Kinetic Slam ("SPEAK ONCE. / EVERY AGENT LISTENS.") ──
                {if slam_alpha > 0.01 {
                    let s = lerp(1.0, 0.93, slam_out);
                    fframes::svgr!(
                        <g opacity={slam_alpha} transform={camera_transform(960.0, 500.0, s, 0.0, lerp(0.0, -42.0, slam_out))}>
                            <g transform={Transform::translate(0.0, lerp(44.0, 0.0, slam1_in))} opacity={ease_out(t, 0.25, 0.35)}>
                                <text
                                    x="960" y="458" text-anchor="middle"
                                    font-family={FONT_DISPLAY} font-size="132" font-weight="800"
                                    letter-spacing="-4" fill="#FFFFFF"
                                >"SPEAK ONCE."</text>
                            </g>
                            <g transform={Transform::translate(0.0, lerp(48.0, 0.0, slam2_in))} opacity={ease_out(t, 0.75, 0.35)}>
                                <text
                                    x="960" y="606" text-anchor="middle"
                                    font-family={FONT_DISPLAY} font-size="118" font-weight="800"
                                    letter-spacing="-3.5" fill={COBALT_LIGHT}
                                >"EVERY AGENT LISTENS."</text>
                            </g>
                        </g>
                    )
                } else {
                    Svgr::empty()
                }}

                // ── Beat 2: Centered Emblem + 1-Command Install + GitHub CTA ──
                {if reveal_p > 0.01 {
                    fframes::svgr!(
                        <g>
                            // Hero Emblem + Title + Flanking Live Equalizers
                            <g transform={Transform::translate(0.0, lerp(30.0, 0.0, reveal_p))} opacity={reveal_p}>
                                <circle cx="960" cy="242" r={82.0 + 8.0 * pulse} fill={ELECTRIC_COBALT} opacity={0.22 + 0.10 * pulse} />
                                <rect x="910" y="192" width="100" height="100" rx="28" fill={ELECTRIC_COBALT} stroke={COBALT_LIGHT} stroke-width="1.5" />
                                <g transform="translate(928, 210) scale(2.65)" stroke="#FFFFFF" stroke-width="2.1" fill="none" stroke-linecap="round" stroke-linejoin="round">
                                    <rect x="9" y="2" width="6" height="12" rx="3" />
                                    <path d="M5 10a7 7 0 0 0 14 0" />
                                    <line x1="12" y1="17" x2="12" y2="21" />
                                </g>

                                // Subtle flanking acoustic wavebars
                                {waveform_bars(616.0, 242.0, 18, 6.0, 6.5, 44.0, COBALT_LIGHT, t, true, 0.4)}
                                {waveform_bars(1086.0, 242.0, 18, 6.0, 6.5, 44.0, EMERALD_LIGHT, t, true, 2.2)}

                                <text
                                    x="960" y="380" text-anchor="middle"
                                    font-family={FONT_DISPLAY} font-size="80" font-weight="800"
                                    letter-spacing="-2.5" fill={INK_PRIMARY}
                                >"VoxLoop"</text>
                                <text
                                    x="960" y="432" text-anchor="middle"
                                    font-family={FONT_SANS} font-size="28" font-weight="500"
                                    fill={INK_SECONDARY}
                                >"Speak once. Every coding agent listens — hands-free, 100% local."</text>
                            </g>

                            // 4 Clean Feature Pills
                            <g transform={Transform::translate(0.0, lerp(20.0, 0.0, p_pills))} opacity={p_pills}>
                                {pill(310.0, 474.0, 296.0, 48.0, "30-Second Install", EMERALD_SOFT, BORDER_EMERALD, EMERALD_LIGHT, 20.0)}
                                {pill(630.0, 474.0, 304.0, 48.0, "100% Local & Private", COBALT_SOFT, BORDER_COBALT, COBALT_LIGHT, 20.0)}
                                {pill(958.0, 474.0, 326.0, 48.0, "Linux · Windows · Android", "#141D30", BORDER_STRONG, INK_PRIMARY, 20.0)}
                                {pill(1308.0, 474.0, 302.0, 48.0, "MIT Open Source", VIOLET_SOFT, "#7C3AED", VIOLET_LIGHT, 20.0)}
                            </g>

                            // Sleek 1-Command Install Bar
                            <g transform={Transform::translate(0.0, lerp(20.0, 0.0, p_cmd))} opacity={p_cmd}>
                                <rect
                                    x="252" y="556" width="1416" height="122" rx="22"
                                    fill="#0B111E" opacity="0.92" stroke="#2D4475" stroke-width="1.5"
                                />
                                <text x="290" y="594" font-family={FONT_MONO} font-size="14" font-weight="700" letter-spacing="1" fill={INK_MUTED}>
                                    "1-COMMAND INSTALL — LINUX · KDE PLASMA · MACOS  (WINDOWS & DOCKER ON GITHUB)"
                                </text>
                                <text x="290" y="636" font-family={FONT_MONO} font-size="23" font-weight="500" fill={EMERALD_LIGHT}>
                                    "$ curl -fsSL https://raw.githubusercontent.com/milansimek/voxloop/main/ \\"
                                </text>
                                <text x="316" y="666" font-family={FONT_MONO} font-size="23" font-weight="700" fill={AMBER_LIGHT}>
                                    "scripts/install.sh | bash -s -- --all"
                                </text>
                            </g>

                            // Glowing GitHub CTA Card + MIT Open Source · 100% Local Footer
                            <g transform={Transform::translate(0.0, lerp(18.0, 0.0, p_url))} opacity={p_url}>
                                <rect x="498" y="712" width="924" height="94" rx="24" fill={ELECTRIC_COBALT} opacity={0.18 + 0.10 * pulse} />
                                <rect
                                    x="506" y="718" width="908" height="82" rx="20"
                                    fill="#12244D" stroke={COBALT_LIGHT} stroke-width="2"
                                />
                                <text
                                    x="960" y="772" text-anchor="middle"
                                    font-family={FONT_MONO} font-size="36" font-weight="700"
                                    fill="#FFFFFF"
                                >"github.com/milansimek/voxloop"</text>

                                <text
                                    x="960" y="852" text-anchor="middle"
                                    font-family={FONT_SANS} font-size="22" font-weight="600"
                                    fill={INK_SECONDARY}
                                >"MIT Open Source · 100% Local · Claude Code · Antigravity · OpenCode · Hermes"</text>
                            </g>
                        </g>
                    )
                } else {
                    Svgr::empty()
                }}
            </g>
        )
    }
}
