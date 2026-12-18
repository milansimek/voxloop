//! Scenes 4-7 of the VoxLoop Director's Cut commercial launch promo (Acts 4 & 5):
//! 4. VoicesScene    — Diagonal shutter wipe onto 150ms racing light-trail stage -> 6 rapid beat-locked Accent Flash-Cuts -> Anamorphic SkSL flash 0.6B FAST -> 1.7B STUDIO HD upgrade.
//! 5. SessionsScene  — Cinema 3D Depth-of-Field Focus-Rack & Plasma Orbs over fluid SkSL aurora (true Gaussian bokeh blur + parallax camera pan).
//! 6. PlatformsScene — High-energy 3-shot whip-pan montage (KDE Wayland macro -> Win/macOS + Android & Earbuds -> 100% RUST / ZERO NODE / 100% LOCAL kinetic slams -> accelerating SkSL light-tunnel -> 125ms vacuum breath).
//! 7. CtaScene       — Massive +26.7 dB climax sub-drop explosion out of vacuum breath -> SPEAK ONCE. / EVERY AGENT LISTENS. -> volumetric SkSL spotlight lockup + typed curl pill + GitHub URL.

use fframes::{
    AudioMap, AudioTimestamp::*, AudioTrack, Duration, FFramesContext, Frame, Overlap, Rotate,
    Scene, Shader, ShaderUniforms, Svgr, Transform,
};

use crate::{FONT_DISPLAY, FONT_MONO, FONT_SANS};

use super::shaders::{
    SHADER_ACOUSTIC_AURORA, SHADER_ANAMORPHIC_SWEEP, SHADER_FINALE_SPOTLIGHT, SHADER_TENSION_TUNNEL,
};
use super::timing::*;
use super::ui::*;

// ============================================================================
// SCENE 4: KINETIC SPEED, ACCENT FLASH-CUTS & NEURAL-CORE UPGRADE (31.77 .. 42.43s)
// ============================================================================

pub struct VoicesScene {
    anamorphic: Shader,
}

impl std::fmt::Debug for VoicesScene {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VoicesScene").finish()
    }
}

impl VoicesScene {
    pub fn new() -> Self {
        Self {
            anamorphic: Shader::sksl(SHADER_ANAMORPHIC_SWEEP),
        }
    }
}

impl Scene for VoicesScene {
    fn duration(&self) -> Duration<'_> {
        Duration::Seconds(S4_DUR)
    }

    fn overlap(&self) -> Overlap {
        Overlap::Previous(OVERLAP)
    }

    fn audio(&self) -> AudioMap<'_> {
        AudioMap::from([
            AudioTrack::new("s4_narr.wav", Second(S4_NARR_AT)..Eof).voice(),
            AudioTrack::new("accent_snap.wav", Second(S4_COUNTER_HIT_AT)..Eof).gain_db(-7.5),
            AudioTrack::new("whip_pan.wav", Second(S4_VOICE_SNAP_AT)..Eof).gain_db(-8.0),
        ])
    }

    fn render_frame<'a>(&'a self, frame: Frame, _ctx: &FFramesContext<'a, '_>) -> Svgr<'a> {
        let t = frame.seconds();
        let global_t = S4_GLOBAL_START + t;
        let pulse = beat_pulse(global_t);
        let eq_energy = (speech_energy(t, 0.42, S4_NARR_AT + DUR_S4_NARR + 1.8) + 0.14 * pulse)
            .clamp(0.10, 1.0);

        // ACT 4B (4.25 .. 5.65s): 6 RAPID BEAT-LOCKED FULL-BLEED ACCENT FLASH-CUTS!
        if t >= S4_ACCENTS_START_AT && t < S4_VOICE_SNAP_AT {
            let ft = t - S4_ACCENTS_START_AT;
            let seg_dur = (S4_VOICE_SNAP_AT - S4_ACCENTS_START_AT) / 6.0; // ~0.233s (7 frames) each
            let idx = ((ft / seg_dur) as usize).min(5);
            let local_p = ((ft - (idx as f32) * seg_dur) / seg_dur).clamp(0.0, 1.0);

            struct FlashAccent<'s> {
                name: &'s str,
                code: &'s str,
                voice_id: &'s str,
                bg_fill: &'s str,
                text_fill: &'s str,
                accent_fill: &'s str,
                pill_bg: &'s str,
                pill_border: &'s str,
                is_light: bool,
            }
            let cuts = [
                FlashAccent {
                    name: "BRITISH",
                    code: "UK",
                    voice_id: "studio_uk_alex · London Crisp",
                    bg_fill: "url(#vi_cobalt_stage)",
                    text_fill: WHITE,
                    accent_fill: COBALT_CYAN,
                    pill_bg: "#142D8F",
                    pill_border: "#60A5FA",
                    is_light: false,
                },
                FlashAccent {
                    name: "SCOTTISH",
                    code: "SCT",
                    voice_id: "studio_sct_scotty · Highland Chief",
                    bg_fill: "url(#vi_emerald_stage)",
                    text_fill: WHITE,
                    accent_fill: EMERALD_MINT,
                    pill_bg: EMERALD_CARD,
                    pill_border: EMERALD_MINT,
                    is_light: false,
                },
                FlashAccent {
                    name: "IRISH",
                    code: "IE",
                    voice_id: "studio_ie_maya · Dublin Studio",
                    bg_fill: "url(#vi_amber_stage)",
                    text_fill: WHITE,
                    accent_fill: AMBER_POP,
                    pill_bg: AMBER_SOFT_DARK,
                    pill_border: AMBER_POP,
                    is_light: false,
                },
                FlashAccent {
                    name: "AUSTRALIAN",
                    code: "AU",
                    voice_id: "studio_au_liam · Sydney Clear",
                    bg_fill: "url(#vi_coral_stage)",
                    text_fill: WHITE,
                    accent_fill: CORAL_POP,
                    pill_bg: CORAL_SOFT_DARK,
                    pill_border: CORAL_POP,
                    is_light: false,
                },
                FlashAccent {
                    name: "CANADIAN",
                    code: "CA",
                    voice_id: "studio_ca_claire · Toronto Warm",
                    bg_fill: PORCELAIN_1,
                    text_fill: INK_DARK,
                    accent_fill: COBALT_ELECTRIC,
                    pill_bg: WHITE,
                    pill_border: COBALT_BORDER_LIGHT,
                    is_light: true,
                },
                FlashAccent {
                    name: "AMERICAN",
                    code: "US",
                    voice_id: "studio_us_owen · Warm Podcast",
                    bg_fill: "url(#vi_violet_stage)",
                    text_fill: WHITE,
                    accent_fill: VIOLET_POP,
                    pill_bg: VIOLET_SOFT_DARK,
                    pill_border: VIOLET_POP,
                    is_light: false,
                },
            ];

            let c = &cuts[idx];
            let slam_sc = lerp_unclamped(1.10, 1.0, ease_out_cubic(progress(local_p, 0.0, 0.55)));
            let flash_op = (1.0 - progress(local_p, 0.0, 0.35)) * 0.20;
            let watermark_op = if c.is_light { 0.08 } else { 0.11 };
            let sub_fill = if c.is_light { INK_DARK_MUTED } else { INK_LIGHT_MUTED };

            return fframes::svgr!(
                <g>
                    <rect width="1920" height="1080" fill={c.bg_fill} />

                    // Monumental translucent region code watermark behind kinetic type
                    <text
                        x="960"
                        y="610"
                        text-anchor="middle"
                        font-family={FONT_DISPLAY}
                        font-weight="800"
                        font-size="360"
                        letter-spacing="-14"
                        fill={c.accent_fill}
                        opacity={watermark_op}
                    >{c.code}</text>

                    // Eyebrow pill (top center, tight symmetrical padding)
                    {status_pill(
                        742.0,
                        132.0,
                        436.0,
                        46.0,
                        c.pill_bg,
                        c.pill_border,
                        if c.is_light { COBALT_ELECTRIC } else { WHITE },
                        "33 LOCAL STUDIO VOICES · 6 ACCENTS",
                        None,
                        17.0,
                        true,
                    )}

                    // Giant slamming accent typography
                    {camera_rig(
                        960.0,
                        450.0,
                        slam_sc,
                        0.0,
                        0.0,
                        0.0,
                        fframes::svgr!(
                            <g>
                                <text
                                    x="960"
                                    y="500"
                                    text-anchor="middle"
                                    font-family={FONT_DISPLAY}
                                    font-weight="800"
                                    font-size="148"
                                    letter-spacing="-5"
                                    fill={c.text_fill}
                                >{c.name}</text>
                            </g>
                        ),
                    )}

                    // Voice identity strip
                    <text
                        x="960"
                        y="584"
                        text-anchor="middle"
                        font-family={FONT_MONO}
                        font-weight="700"
                        font-size="24"
                        letter-spacing="1.2"
                        fill={sub_fill}
                    >{c.voice_id}</text>

                    // 44-bar live reactive equalizer ribbon
                    {waveform_bars(
                        296.0,
                        728.0,
                        44,
                        14.0,
                        16.5,
                        136.0,
                        eq_energy,
                        t * 1.4,
                        c.accent_fill,
                        (idx as f32) * 1.9,
                    )}

                    // Crisp 2-frame impact strobe sheen
                    <rect width="1920" height="1080" fill={c.accent_fill} opacity={flash_op} />
                </g>
            );
        }

        // ACT 4C (5.65 .. 10.67s): 0.6B FAST -> 1.7B STUDIO HD NEURAL-CORE UPGRADE + ANAMORPHIC SWEEP!
        if t >= S4_VOICE_SNAP_AT {
            let nt = t - S4_VOICE_SNAP_AT;
            let whip_p = ease_out_expo(progress(nt, 0.0, 0.24));
            let whip_x = lerp(-96.0, 0.0, whip_p);
            let use_whip_blur = nt < 0.13;

            let upgraded = t >= S4_MODEL_UPGRADE_AT;
            let up_p = spring_pop(t, S4_MODEL_UPGRADE_AT);
            let sweep_p = progress(t, S4_MODEL_UPGRADE_AT - 0.18, S4_MODEL_UPGRADE_AT + 0.62);
            let sweep_x = lerp(-0.25, 1.35, ease_in_out_cubic(sweep_p));
            let flash = if t >= S4_MODEL_UPGRADE_AT - 0.18 && t <= S4_MODEL_UPGRADE_AT + 0.72 {
                (sweep_p * std::f32::consts::PI).sin().max(0.0)
            } else {
                0.0
            };

            let bg_layer = self.anamorphic.draw(
                &frame,
                ShaderUniforms::new()
                    .float("uTime", t)
                    .float("uSweepX", sweep_x)
                    .float("uFlash", flash)
                    .float("uMode", 1.0)
                    .float("uBeat", pulse),
            );

            let card_06_op = if upgraded {
                lerp(1.0, 0.56, ease_out_cubic(progress(t, S4_MODEL_UPGRADE_AT, S4_MODEL_UPGRADE_AT + 0.45)))
            } else {
                1.0
            };
            let card_06_stroke = if upgraded { DARK_BORDER } else { COBALT_CYAN };

            let card_17_sc = if upgraded {
                lerp_unclamped(0.96, 1.03, up_p)
            } else {
                0.96
            };
            let card_17_op = if upgraded { 1.0 } else { 0.58 };
            let card_17_stroke = if upgraded { EMERALD_MINT } else { DARK_BORDER };

            // Expanding harmonic shockwave ring around 1.7B HD core on upgrade flash
            let hd_ring = if upgraded {
                let rp = progress(t, S4_MODEL_UPGRADE_AT, S4_MODEL_UPGRADE_AT + 0.85);
                let rop = (1.0 - rp) * 0.62;
                Some(fframes::svgr!(
                    <rect
                        x={992.0 - rp * 24.0}
                        y={224.0 - rp * 20.0}
                        width={800.0 + rp * 48.0}
                        height={396.0 + rp * 40.0}
                        rx={34.0 + rp * 12.0}
                        fill="none"
                        stroke={EMERALD_MINT}
                        stroke-width="3.5"
                        opacity={rop}
                    />
                ))
            } else {
                None
            };

            // Full-width bottom harmonic ribbon doubles in density (28 -> 56 bars) on 1.7B HD upgrade!
            let stage_wave = if upgraded {
                waveform_bars(160.0, 728.0, 56, 11.0, 17.8, 124.0, (eq_energy * 1.15).min(1.0), t * 1.2, EMERALD_MINT, 2.2)
            } else {
                waveform_bars(320.0, 728.0, 28, 16.0, 30.0, 74.0, eq_energy * 0.85, t, COBALT_CYAN, 0.7)
            };

            let stage_content = fframes::svgr!(
                <g transform={Transform::translate(whip_x, 0.0)}>
                    // Top eyebrow & monumental dual-model header
                    {status_pill(128.0, 82.0, 312.0, 42.0, COBALT_SOFT_DARK, COBALT_LIGHT, COBALT_CYAN, "TWO LOCAL NEURAL CORES", Some(COBALT_CYAN), 16.0, true)}
                    <text x="128" y="182" font-family={FONT_DISPLAY} font-weight="800" font-size="66" letter-spacing="-2.4" fill={WHITE}>
                        {if upgraded { "Studio HD neural voice." } else { "Fast local to Studio HD." }}
                    </text>

                    // LEFT CORE: 0.6B FAST (clean uniform border, ZERO colored side bars!)
                    <g opacity={card_06_op}>
                        {dark_card(128.0, 224.0, 800.0, 396.0, 32.0, "#0D1529", card_06_stroke)}
                        {status_pill(
                            172.0,
                            264.0,
                            184.0,
                            38.0,
                            COBALT_SOFT_DARK,
                            COBALT_LIGHT,
                            COBALT_CYAN,
                            if upgraded { "STANDBY" } else { "ACTIVE · FAST" },
                            Some(COBALT_CYAN),
                            15.0,
                            true,
                        )}
                        <text x="172" y="408" font-family={FONT_DISPLAY} font-weight="800" font-size="112" letter-spacing="-4.5" fill={WHITE}>
                            "0.6B"
                        </text>
                        <text x="454" y="380" font-family={FONT_DISPLAY} font-weight="800" font-size="38" letter-spacing="-1" fill={COBALT_CYAN}>
                            "FAST LOCAL"
                        </text>
                        <text x="454" y="418" font-family={FONT_SANS} font-weight="500" font-size="23" fill={INK_LIGHT_MUTED}>
                            "Ultra-lightweight · Instant TTS"
                        </text>

                        // Inner acoustic preview well
                        <rect x="172" y="460" width="712" height="118" rx="22" fill="#080E1E" stroke={DARK_BORDER} stroke-width="1.3" />
                        {waveform_bars(204.0, 519.0, 28, 12.0, 11.8, 68.0, if upgraded { 0.24 } else { eq_energy }, t, COBALT_LIGHT, 0.5)}
                    </g>

                    // RIGHT CORE: 1.7B STUDIO HD (ignites on anamorphic light sweep!)
                    {hd_ring}
                    <g opacity={card_17_op}>
                        {camera_rig(
                            1392.0,
                            422.0,
                            card_17_sc,
                            0.0,
                            0.0,
                            0.0,
                            fframes::svgr!(
                                <g>
                                    {dark_card(992.0, 224.0, 800.0, 396.0, 32.0, if upgraded { "#0C212A" } else { "#0D1529" }, card_17_stroke)}
                                    {status_pill(
                                        1036.0,
                                        264.0,
                                        218.0,
                                        38.0,
                                        if upgraded { EMERALD_SOFT_DARK } else { "#182238" },
                                        if upgraded { EMERALD_MINT } else { DARK_BORDER_STRONG },
                                        if upgraded { EMERALD_MINT } else { INK_LIGHT_MUTED },
                                        if upgraded { "STUDIO HD · ACTIVE" } else { "STUDIO HD" },
                                        Some(if upgraded { EMERALD_MINT } else { INK_LIGHT_MUTED }),
                                        15.0,
                                        true,
                                    )}
                                    <text x="1036" y="408" font-family={FONT_DISPLAY} font-weight="800" font-size="112" letter-spacing="-4.5" fill={WHITE}>
                                        "1.7B"
                                    </text>
                                    <text x="1306" y="380" font-family={FONT_DISPLAY} font-weight="800" font-size="38" letter-spacing="-1" fill={if upgraded { EMERALD_MINT } else { WHITE }}>
                                        "STUDIO HD"
                                    </text>
                                    <text x="1306" y="418" font-family={FONT_SANS} font-weight="500" font-size="23" fill={if upgraded { EMERALD_PALE } else { INK_LIGHT_MUTED }}>
                                        "Rich prosody · 33 curated voices"
                                    </text>

                                    // High-density harmonic waveform well (doubles in bar density when active!)
                                    <rect x="1036" y="460" width="712" height="118" rx="22" fill={if upgraded { "#06191D" } else { "#080E1E" }} stroke={if upgraded { EMERALD_BORDER } else { DARK_BORDER }} stroke-width="1.4" />
                                    {waveform_bars(1062.0, 519.0, 44, 8.5, 6.8, 92.0, if upgraded { eq_energy } else { 0.16 }, t * 1.15, if upgraded { EMERALD_MINT } else { COBALT_LIGHT }, 1.8)}
                                </g>
                            ),
                        )}
                    </g>

                    // Full-width reactive studio waveform floor (doubles density on 1.7B upgrade!)
                    {stage_wave}

                    // Bottom telemetry pills (y=802..842, cleanly above caption pill!)
                    {status_pill(128.0, 802.0, 224.0, 40.0, "#0D1529", DARK_BORDER_STRONG, WHITE, "33 STUDIO VOICES", Some(COBALT_CYAN), 16.0, true)}
                    {status_pill(372.0, 802.0, 174.0, 40.0, "#0D1529", DARK_BORDER_STRONG, WHITE, "6 ACCENTS", Some(EMERALD_MINT), 16.0, true)}
                    {status_pill(566.0, 802.0, 214.0, 40.0, "#0D1529", DARK_BORDER_STRONG, WHITE, "100% ON-DEVICE", Some(AMBER_POP), 16.0, true)}
                    {status_pill(1492.0, 802.0, 300.0, 40.0, if upgraded { EMERALD_SOFT_DARK } else { COBALT_SOFT_DARK }, if upgraded { EMERALD_MINT } else { COBALT_LIGHT }, if upgraded { EMERALD_MINT } else { COBALT_CYAN }, if upgraded { "2× HARMONIC FIDELITY" } else { "INSTANT MODEL SWITCH" }, None, 16.0, true)}
                </g>
            );

            return fframes::svgr!(
                <g>
                    <image href={bg_layer.href()} x="0" y="0" width="1920" height="1080" />
                    {if use_whip_blur {
                        fframes::svgr!(<g filter="url(#vi_whip_blur)">{stage_content}</g>)
                    } else {
                        stage_content
                    }}
                </g>
            );
        }

        // ACT 4A (0.00 .. 4.25s): DIAGONAL SHUTTER WIPE ONTO 150ms RACING LIGHT-TRAIL STAGE!
        let shutter_p = ease_out_expo(progress(t, 0.0, OVERLAP));
        let lead_x = lerp(-20.0, 2340.0, shutter_p);
        let shutter_poly = if shutter_p >= 0.995 {
            "0,0 1920,0 1920,1080 0,1080".to_string()
        } else {
            format!("0,0 {:.1},0 {:.1},1080 0,1080", lead_x, (lead_x - 360.0).max(0.0))
        };
        let show_shutter_beam = shutter_p > 0.02 && shutter_p < 0.98;

        // Monumental 150ms fast rolling counter slamming to lock right on 0.58s (accent_snap.wav!)
        let roll_p = ease_out_cubic(progress(t, 0.08, S4_COUNTER_HIT_AT));
        let counter_val = (roll_p * 150.0).round() as u32;
        let counter_str = format!("{:03}", counter_val.min(150));
        let slam_s = spring_pop(t, S4_COUNTER_HIT_AT);
        let counter_scale = if t >= S4_COUNTER_HIT_AT {
            lerp_unclamped(1.12, 1.0, slam_s) * (1.0 + 0.015 * pulse)
        } else {
            lerp(0.92, 1.04, roll_p)
        };

        // Anamorphic lens-flare streak fires right across the 150ms slam at 0.58s!
        let slam_sweep_p = progress(t, S4_COUNTER_HIT_AT - 0.06, S4_COUNTER_HIT_AT + 0.58);
        let slam_sweep_x = lerp(-0.2, 1.35, ease_out_cubic(slam_sweep_p));
        let slam_flash = if t >= S4_COUNTER_HIT_AT - 0.06 && t <= S4_COUNTER_HIT_AT + 0.65 {
            (slam_sweep_p * std::f32::consts::PI).sin().max(0.0)
        } else {
            0.0
        };

        let bg_layer = self.anamorphic.draw(
            &frame,
            ShaderUniforms::new()
                .float("uTime", t)
                .float("uSweepX", slam_sweep_x)
                .float("uFlash", slam_flash)
                .float("uMode", 0.0)
                .float("uBeat", pulse),
        );

        // Live racing acoustic light-trail highway (0.0 .. 3.6s race cycle)
        let race_p = (((t - 0.28).max(0.0) % 3.7) / 3.4).clamp(0.0, 1.0);
        let lane_x0 = 176.0_f32;
        let lane_w = 1568.0_f32;
        let playhead_x = lane_x0 + race_p * lane_w;
        let live_ms = (race_p * 3400.0).round() as u32;
        let race_badge = if live_ms < 150 {
            format!("{:03} ms · LAUNCHING", live_ms)
        } else if live_ms < 1450 {
            format!("{} ms · INTRO LIVE", live_ms)
        } else {
            format!("{} ms · SEAMLESS BODY", live_ms)
        };

        // Lane 1: Cached Intro fires at 150ms (offset ~68px) -> streaks to 650px
        let intro_w = (612.0 * ease_out_cubic(progress(race_p, 0.03, 0.42))).max(2.0);
        let intro_head_x = lane_x0 + 66.0 + intro_w;
        let intro_txt_op = ease_out_cubic(progress(race_p, 0.12, 0.26));

        // Lane 2: Parallel synth accelerates immediately underneath -> Body hands off seamlessly in Emerald Mint!
        let synth_w = (678.0 * ease_out_cubic(progress(race_p, 0.0, 0.42))).max(2.0);
        let body_w = (886.0 * ease_out_cubic(progress(race_p, 0.42, 0.96))).max(2.0);
        let body_op = progress(race_p, 0.41, 0.45);
        let body_head_x = lane_x0 + 682.0 + body_w;

        let shutter_beam = if show_shutter_beam {
            Some(fframes::svgr!(
                <line
                    x1={lead_x}
                    y1="0"
                    x2={(lead_x - 360.0).max(0.0)}
                    y2="1080"
                    stroke={COBALT_CYAN}
                    stroke-width="10"
                    opacity="0.92"
                />
            ))
        } else {
            None
        };

        fframes::svgr!(
            <g>
                <defs>
                    <clipPath id="s4_shutter_clip">
                        <polygon points={shutter_poly} />
                    </clipPath>
                </defs>
                <g clip-path="url(#s4_shutter_clip)">
                    <image href={bg_layer.href()} x="0" y="0" width="1920" height="1080" />
                    <rect width="1920" height="1080" fill="url(#vi_dark_grid)" />

                    // Top studio eyebrow (clean, viewer-facing, zero internal act labels)
                    {status_pill(772.0, 74.0, 376.0, 44.0, "#102880", "#60A5FA", WHITE, "ZERO-LATENCY VOICE ENGINE", None, 16.0, true)}

                    // Monumental centered 150ms kinetic velocity counter
                    {camera_rig(
                        960.0,
                        270.0,
                        counter_scale,
                        0.0,
                        0.0,
                        0.0,
                        fframes::svgr!(
                            <g>
                                <text
                                    x="890"
                                    y="356"
                                    text-anchor="end"
                                    font-family={FONT_DISPLAY}
                                    font-weight="800"
                                    font-size="248"
                                    letter-spacing="-11"
                                    fill={WHITE}
                                >{counter_str}</text>
                                <text
                                    x="914"
                                    y="356"
                                    font-family={FONT_DISPLAY}
                                    font-weight="800"
                                    font-size="112"
                                    letter-spacing="-4"
                                    fill="#E0F2FE"
                                >"ms"</text>
                                <text
                                    x="918"
                                    y="222"
                                    font-family={FONT_MONO}
                                    font-weight="700"
                                    font-size="22"
                                    letter-spacing="2"
                                    fill="#6EE7B7"
                                >"INSTANT INTRO"</text>
                                <text
                                    x="918"
                                    y="256"
                                    font-family={FONT_SANS}
                                    font-weight="500"
                                    font-size="26"
                                    fill={WHITE}
                                >"Cached audio fires while body synthesizes."</text>
                            </g>
                        ),
                    )}

                    // Live Racing Acoustic Light-Trail Chamber (clean uniform border, ZERO colored side bars!)
                    <rect x="128" y="454" width="1664" height="378" rx="32" fill="#08133A" fill-opacity="0.78" stroke="#4D7BF7" stroke-opacity="0.52" stroke-width="1.6" />

                    <text x="176" y="504" font-family={FONT_MONO} font-weight="700" font-size="17" letter-spacing="1.8" fill={COBALT_CYAN}>
                        "LIVE PARALLEL ACOUSTIC RACE"
                    </text>
                    <text x="1744" y="504" text-anchor="end" font-family={FONT_MONO} font-weight="700" font-size="18" fill={EMERALD_MINT}>
                        {race_badge}
                    </text>

                    // LANE 1: CACHED INTRO LIGHT-TRAIL
                    <text x="176" y="556" font-family={FONT_MONO} font-weight="700" font-size="17" fill={WHITE}>
                        "LANE 1  ·  CACHED INTRO  (150ms INSTANT)"
                    </text>
                    <rect x="176" y="572" width="1568" height="66" rx="18" fill="#050B24" stroke="#2342A8" stroke-width="1.2" />
                    <rect x="242" y="578" width={intro_w} height="54" rx="14" fill="url(#vi_cyan_trail)" />
                    <circle cx={intro_head_x} cy="605" r="22" fill={COBALT_CYAN} opacity="0.34" />
                    <circle cx={intro_head_x} cy="605" r="8" fill={WHITE} />
                    <text x="266" y="613" font-family={FONT_SANS} font-weight="800" font-size="22" fill="#08143B" opacity={intro_txt_op}>
                        "0.15s · Cached intro live in ears"
                    </text>

                    // LANE 2: PARALLEL BODY SYNTHESIS -> SEAMLESS HANDOFF
                    <text x="176" y="692" font-family={FONT_MONO} font-weight="700" font-size="17" fill={COBALT_PALE}>
                        "LANE 2  ·  PARALLEL NEURAL SYNTHESIS  →  SEAMLESS BODY"
                    </text>
                    <rect x="176" y="708" width="1568" height="66" rx="18" fill="#050B24" stroke="#2342A8" stroke-width="1.2" />
                    <rect x="176" y="714" width={synth_w} height="54" rx="14" fill="#2563EB" opacity="0.92" />
                    <text x="200" y="749" font-family={FONT_SANS} font-weight="700" font-size="21" fill={WHITE} opacity={ease_out_cubic(progress(race_p, 0.16, 0.30))}>
                        "Synthesizing body in parallel..."
                    </text>
                    <rect x="858" y="714" width={body_w} height="54" rx="14" fill="url(#vi_emerald_trail)" opacity={body_op} />
                    <circle cx={body_head_x} cy="741" r="22" fill={EMERALD_MINT} opacity={0.35 * body_op} />
                    <circle cx={body_head_x} cy="741" r="8" fill={WHITE} opacity={body_op} />
                    <text x="884" y="749" font-family={FONT_SANS} font-weight="800" font-size="21" fill={EMERALD_DEEP} opacity={ease_out_cubic(progress(race_p, 0.46, 0.58))}>
                        "Seamless body playback · Zero dead air"
                    </text>

                    // Laser playhead sweeping cleanly across both lanes
                    <line x1={playhead_x} y1="532" x2={playhead_x} y2="796" stroke={WHITE} stroke-width="2.8" stroke-linecap="round" opacity="0.95" />
                    <circle cx={playhead_x} cy="532" r="6.5" fill={COBALT_CYAN} />
                </g>
                {shutter_beam}
            </g>
        )
    }
}

// ============================================================================
// SCENE 5: 3D DEPTH-OF-FIELD CAMERA FOCUS-RACK & PLASMA ORBS (42.10 .. 49.07s)
// ============================================================================

pub struct SessionsScene {
    aurora: Shader,
}

impl std::fmt::Debug for SessionsScene {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionsScene").finish()
    }
}

impl SessionsScene {
    pub fn new() -> Self {
        Self {
            aurora: Shader::sksl(SHADER_ACOUSTIC_AURORA),
        }
    }
}

impl Scene for SessionsScene {
    fn duration(&self) -> Duration<'_> {
        Duration::Seconds(S5_DUR)
    }

    fn overlap(&self) -> Overlap {
        Overlap::Previous(OVERLAP)
    }

    fn audio(&self) -> AudioMap<'_> {
        AudioMap::from([
            AudioTrack::new("s5_narr.wav", Second(S5_NARR_AT)..Eof).voice(),
            AudioTrack::new("glass_swell.wav", Second(S5_RACK_SCOTTY_AT)..Eof).gain_db(-8.0),
            AudioTrack::new("glass_swell.wav", Second(S5_RACK_MAYA_AT)..Eof).gain_db(-10.0),
        ])
    }

    fn render_frame<'a>(&'a self, frame: Frame, _ctx: &FFramesContext<'a, '_>) -> Svgr<'a> {
        let t = frame.seconds();
        let global_t = S5_GLOBAL_START + t;
        let pulse = beat_pulse(global_t);
        let enter_op = ease_out_cubic(progress(t, 0.0, OVERLAP));

        // Cinema camera focus-rack along the 4-orb 3D soundstage:
        //   0.00 .. 2.35s (42.10..44.45s): Focus on Alex · UK (0.0)
        //   2.35 .. 4.40s (44.45..46.50s): Spring focus-rack to Scotty · SCT (1.0)
        //   4.40 .. 6.97s (46.50..49.07s): Spring focus-rack to Maya · IE (2.0)
        let rack1 = spring_snap(t, S5_RACK_SCOTTY_AT).clamp(0.0, 1.04);
        let rack2 = spring_snap(t, S5_RACK_MAYA_AT).clamp(0.0, 1.04);
        let cam_focus = rack1 + rack2; // smoothly glides 0.0 -> 1.0 -> 2.0!

        struct SpeakerOrb<'s> {
            name: &'s str,
            agent: &'s str,
            channel: &'s str,
            initials: &'s str,
            color: &'s str,
            soft_bg: &'s str,
            rgb: (f32, f32, f32),
        }
        let speakers = [
            SpeakerOrb {
                name: "Alex · UK",
                agent: "Main Claude",
                channel: "billing-api · London Studio",
                initials: "MC",
                color: COBALT_CYAN,
                soft_bg: COBALT_SOFT_DARK,
                rgb: (0.22, 0.74, 0.97),
            },
            SpeakerOrb {
                name: "Scotty · SCT",
                agent: "Build Engineer",
                channel: "ci-runner · Highland Chief",
                initials: "BE",
                color: EMERALD_MINT,
                soft_bg: EMERALD_SOFT_DARK,
                rgb: (0.20, 0.83, 0.60),
            },
            SpeakerOrb {
                name: "Maya · IE",
                agent: "Antigravity",
                channel: "ui-studio · Dublin Warm",
                initials: "AG",
                color: AMBER_POP,
                soft_bg: AMBER_SOFT_DARK,
                rgb: (0.96, 0.62, 0.04),
            },
            SpeakerOrb {
                name: "Owen · US",
                agent: "OpenCode",
                channel: "infra-ops · Podcast US",
                initials: "OC",
                color: VIOLET_POP,
                soft_bg: VIOLET_SOFT_DARK,
                rgb: (0.65, 0.55, 0.98),
            },
        ];

        // Smoothly interpolate aurora accent RGB along cam_focus so light glides seamlessly!
        let f_clamped = cam_focus.clamp(0.0, 2.0);
        let seg_i = (f_clamped.floor() as usize).min(1);
        let seg_frac = (f_clamped - (seg_i as f32)).clamp(0.0, 1.0);
        let rgb_a = speakers[seg_i].rgb;
        let rgb_b = speakers[seg_i + 1].rgb;
        let cur_rgb = (
            lerp(rgb_a.0, rgb_b.0, seg_frac),
            lerp(rgb_a.1, rgb_b.1, seg_frac),
            lerp(rgb_a.2, rgb_b.2, seg_frac),
        );

        let bg_layer = self.aurora.draw(
            &frame,
            ShaderUniforms::new()
                .float("uTime", t)
                .float("uActiveX", 0.50)
                .float("uCamPan", cam_focus)
                .float3("uAccent", cur_rgb.0, cur_rgb.1, cur_rgb.2)
                .float("uBeat", pulse),
        );

        let wave_energy = (speech_energy(t, 0.42, S5_NARR_AT + DUR_S5_NARR + 1.4) + 0.14 * pulse)
            .clamp(0.10, 1.0);
        let head_ty = lerp_unclamped(26.0, 0.0, spring_snap(t, 0.10));

        // Sort orbs back-to-front by distance from focal plane (true 3D painter's order!)
        let mut order: Vec<(usize, f32)> = (0..4)
            .map(|i| (i, ((i as f32) - cam_focus).abs()))
            .collect();
        order.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

        let mut orb_layers = Vec::with_capacity(4);
        for (i, abs_d) in order {
            let sp = &speakers[i];
            let dist = (i as f32) - cam_focus;
            let sign = if dist < 0.0 { -1.0 } else { 1.0 };

            // Non-linear cinema perspective foreshortening (always cleanly inside 0..1920!)
            let offset_x = sign
                * (abs_d.min(1.0) * 435.0
                    + (abs_d - 1.0).clamp(0.0, 1.0) * 200.0
                    + (abs_d - 2.0).max(0.0) * 125.0);
            let sx = 960.0 + offset_x;
            let sy = 486.0 - abs_d.min(2.2) * 24.0;

            // Hero surges forward to 1.35x razor-sharp macro focus; others recede into soft bokeh!
            let focus_w = (1.0 - abs_d / 0.85).clamp(0.0, 1.0);
            let sc = lerp(0.60, 1.35, ease_out_cubic((1.0 - abs_d / 2.2).clamp(0.0, 1.0)))
                * (1.0 + 0.02 * pulse * focus_w);
            let op = lerp(0.40, 1.0, (1.0 - abs_d / 1.9).clamp(0.0, 1.0));
            let bar_e = lerp(0.16, wave_energy, focus_w);

            let is_sharp_hero = abs_d < 0.28;
            let is_mid_blur = !is_sharp_hero && abs_d < 1.35;

            // Orbiting dual harmonic rings exclusively on the razor-sharp foreground hero orb!
            let hero_rings = if is_sharp_hero {
                let rot1 = (t * 48.0) as f64;
                let rot2 = (-t * 34.0) as f64;
                let rp = ((t * 0.95) % 1.0).clamp(0.0, 1.0);
                let rr = (158.0 + rp * 115.0).max(2.0);
                let rop = (1.0 - rp) * 0.56 * focus_w;
                Some(fframes::svgr!(
                    <g opacity={focus_w}>
                        <circle cx={sx} cy={sy} r={rr} fill="none" stroke={sp.color} stroke-width="2.6" opacity={rop} />
                        <g transform={Transform {
                            translate_x: sx as f64,
                            translate_y: sy as f64,
                            rotate: Rotate { angle: rot1, origin: None },
                            ..Default::default()
                        }}>
                            <circle cx="0" cy="0" r="174" fill="none" stroke={sp.color} stroke-width="2.4" stroke-dasharray="92 54 34 62" opacity="0.68" />
                        </g>
                        <g transform={Transform {
                            translate_x: sx as f64,
                            translate_y: sy as f64,
                            rotate: Rotate { angle: rot2, origin: None },
                            ..Default::default()
                        }}>
                            <circle cx="0" cy="0" r="196" fill="none" stroke={WHITE} stroke-width="1.6" stroke-dasharray="48 96" opacity="0.34" />
                        </g>
                    </g>
                ))
            } else {
                None
            };

            // Floating studio session card under the focused hero orb (clean uniform border, ZERO colored side bars!)
            let hero_card = if focus_w > 0.25 {
                let card_ty = lerp(24.0, 0.0, focus_w);
                Some(fframes::svgr!(
                    <g opacity={focus_w} transform={Transform::translate(0.0, card_ty)}>
                        {dark_card(sx - 286.0, 686.0, 572.0, 134.0, 28.0, "#0B1328", sp.color)}
                        <circle cx={sx - 236.0} cy="753" r="28" fill={sp.soft_bg} stroke={sp.color} stroke-width="1.8" />
                        <text
                            x={sx - 236.0}
                            y="761"
                            text-anchor="middle"
                            font-family={FONT_MONO}
                            font-weight="700"
                            font-size="19"
                            fill={sp.color}
                        >{sp.initials}</text>

                        <text
                            x={sx - 190.0}
                            y="742"
                            font-family={FONT_DISPLAY}
                            font-weight="800"
                            font-size="31"
                            letter-spacing="-0.6"
                            fill={WHITE}
                        >{sp.name}</text>
                        <text
                            x={sx - 190.0}
                            y="776"
                            font-family={FONT_MONO}
                            font-weight="500"
                            font-size="18"
                            fill={INK_LIGHT_MUTED}
                        >{sp.channel}</text>

                        {status_pill(
                            sx + 66.0,
                            720.0,
                            196.0,
                            38.0,
                            sp.soft_bg,
                            sp.color,
                            sp.color,
                            sp.agent,
                            Some(sp.color),
                            16.0,
                            true,
                        )}
                    </g>
                ))
            } else {
                None
            };

            // Compact out-of-focus background label for bokeh depth cue
            let bg_label = if !is_sharp_hero {
                Some(fframes::svgr!(
                    <text
                        x={sx}
                        y={sy + 144.0}
                        text-anchor="middle"
                        font-family={FONT_DISPLAY}
                        font-weight="700"
                        font-size="26"
                        fill={INK_LIGHT_MUTED}
                    >{sp.name}</text>
                ))
            } else {
                None
            };

            let orb_core = camera_rig(
                sx,
                sy,
                sc,
                0.0,
                0.0,
                0.0,
                fframes::svgr!(
                    <g>
                        // Deep ambient shadow & luminous plasma halo
                        <circle cx={sx} cy={sy + 14.0} r="112" fill="#02040B" opacity="0.58" />
                        <circle cx={sx} cy={sy} r="112" fill="#0C1428" stroke={sp.color} stroke-width={if is_sharp_hero { 3.2 } else { 2.0 }} />
                        <circle cx={sx} cy={sy} r="94" fill={sp.soft_bg} opacity={if is_sharp_hero { 0.85 } else { 0.55 }} />
                        <circle cx={sx} cy={sy} r="72" fill={sp.color} opacity={if is_sharp_hero { 0.16 } else { 0.08 }} />

                        // Centered live broadcast equalizer inside plasma orb
                        {waveform_bars(
                            sx - 66.0,
                            sy,
                            11,
                            7.4,
                            5.8,
                            96.0,
                            bar_e,
                            t * 1.15,
                            sp.color,
                            (i as f32) * 1.5,
                        )}
                        {bg_label}
                    </g>
                ),
            );

            let wrapped_orb = if is_sharp_hero {
                fframes::svgr!(
                    <g opacity={op}>
                        {hero_rings}
                        {orb_core}
                        {hero_card}
                    </g>
                )
            } else if is_mid_blur {
                fframes::svgr!(
                    <g opacity={op} filter="url(#vi_dof_mid)">
                        {orb_core}
                    </g>
                )
            } else {
                fframes::svgr!(
                    <g opacity={op} filter="url(#vi_dof_far)">
                        {orb_core}
                    </g>
                )
            };

            orb_layers.push(wrapped_orb);
        }

        fframes::svgr!(
            <g opacity={enter_op}>
                <image href={bg_layer.href()} x="0" y="0" width="1920" height="1080" />

                // Monumental Editorial Headline (compact top stage so 3D orbs breathe!)
                <g transform={Transform::translate(0.0, head_ty)}>
                    <text
                        x="960"
                        y="138"
                        text-anchor="middle"
                        font-family={FONT_DISPLAY}
                        font-weight="800"
                        font-size="88"
                        letter-spacing="-3"
                        fill={WHITE}
                    >"Know who's talking "</text>
                    <text
                        x="960"
                        y="224"
                        text-anchor="middle"
                        font-family={FONT_DISPLAY}
                        font-weight="800"
                        font-size="88"
                        letter-spacing="-3"
                        fill={EMERALD_MINT}
                    >"by ear."</text>
                </g>

                // 3D painter-sorted plasma orbs with optical Gaussian DoF bokeh
                {orb_layers}
            </g>
        )
    }
}

// ============================================================================
// SCENE 6: 3-SHOT WHIP-PAN MONTAGE + KINETIC SLAMS + VACUUM BREATH (48.73 .. 56.77s)
// ============================================================================

pub struct PlatformsScene {
    tunnel: Shader,
}

impl std::fmt::Debug for PlatformsScene {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlatformsScene").finish()
    }
}

impl PlatformsScene {
    pub fn new() -> Self {
        Self {
            tunnel: Shader::sksl(SHADER_TENSION_TUNNEL),
        }
    }
}

impl Scene for PlatformsScene {
    fn duration(&self) -> Duration<'_> {
        Duration::Seconds(S6_DUR)
    }

    fn overlap(&self) -> Overlap {
        Overlap::Previous(OVERLAP)
    }

    fn audio(&self) -> AudioMap<'_> {
        AudioMap::from([
            AudioTrack::new("whip_pan.wav", Second(S6_ENTRY_WHIP_AT)..Eof).gain_db(-7.5),
            AudioTrack::new("s6_narr.wav", Second(S6_NARR_AT)..Eof).voice(),
            AudioTrack::new("whip_pan.wav", Second(S6_SHOT_B_AT - 0.04)..Eof).gain_db(-8.0),
            AudioTrack::new("accent_snap.wav", Second(S6_SLAM_RUST_AT)..Eof).gain_db(-7.5),
            AudioTrack::new("accent_snap.wav", Second(S6_SLAM_NODE_AT)..Eof).gain_db(-7.5),
            AudioTrack::new("accent_snap.wav", Second(S6_SLAM_LOCAL_AT)..Eof).gain_db(-7.5),
            AudioTrack::new("riser_tension.wav", Second(S6_RISER_SFX_AT)..Eof).gain_db(-10.5),
        ])
    }

    fn render_frame<'a>(&'a self, frame: Frame, _ctx: &FFramesContext<'a, '_>) -> Svgr<'a> {
        let t = frame.seconds();
        let global_t = S6_GLOBAL_START + t;
        let pulse = beat_pulse(global_t);
        let wave_e = (speech_energy(t, 0.45, S6_NARR_AT + DUR_S6_NARR + 0.5) + 0.14 * pulse)
            .clamp(0.10, 1.0);

        // 125ms DRAMATIC VACUUM BREATH (local 7.572 .. 7.700s / global 56.305 .. 56.433s)
        if t >= S6_VACUUM_START_AT {
            let vt = t - S6_VACUUM_START_AT;
            let spark_r = lerp(6.0, 1.0, progress(vt, 0.0, 0.12)).max(1.0);
            let spark_op = (1.0 - progress(vt, 0.0, 0.12)) * 0.72;
            return fframes::svgr!(
                <g>
                    <rect width="1920" height="1080" fill="#04060A" />
                    <circle cx="960" cy="500" r={spark_r} fill={COBALT_CYAN} opacity={spark_op} />
                </g>
            );
        }

        // SHOT 6C-RISER (6.07 .. 7.572s): ACCELERATING CONVERGING LIGHT-TUNNEL INTO CLIMAX!
        if t >= S6_TUNNEL_AT {
            let rt = t - S6_TUNNEL_AT;
            let charge = ease_in_cubic(progress(rt, 0.0, S6_VACUUM_START_AT - S6_TUNNEL_AT));
            let bg_layer = self.tunnel.draw(
                &frame,
                ShaderUniforms::new()
                    .float("uTime", rt)
                    .float("uCharge", charge),
            );

            // Converging speed-rings collapsing rapidly toward the glowing VoxLoop emblem!
            let mut rings = Vec::with_capacity(4);
            for i in 0..4 {
                let rp = (1.0 - ((rt * (1.5 + 1.8 * charge) + (i as f32) * 0.25) % 1.0)).clamp(0.0, 1.0);
                let rr = (64.0 + rp * 540.0).max(2.0);
                let rop = (1.0 - rp) * (0.28 + 0.55 * charge);
                rings.push(fframes::svgr!(
                    <circle
                        cx="960"
                        cy="508"
                        r={rr}
                        fill="none"
                        stroke={if i % 2 == 0 { COBALT_CYAN } else { EMERALD_MINT }}
                        stroke-width={2.0 + 2.5 * charge}
                        opacity={rop}
                    />
                ));
            }

            let emblem_sc = lerp(0.68, 1.24, charge);
            let emblem_op = ease_out_cubic(progress(rt, 0.0, 0.25));

            return fframes::svgr!(
                <g>
                    <image href={bg_layer.href()} x="0" y="0" width="1920" height="1080" />
                    {rings}
                    <g opacity={emblem_op}>
                        {camera_rig(
                            960.0,
                            508.0,
                            emblem_sc,
                            0.0,
                            0.0,
                            0.0,
                            brand_logo(888.0, 436.0, 144.0, true),
                        )}
                    </g>
                    <text
                        x="960"
                        y="732"
                        text-anchor="middle"
                        font-family={FONT_MONO}
                        font-weight="700"
                        font-size="24"
                        letter-spacing="4.5"
                        fill={COBALT_PALE}
                        opacity={0.45 + 0.55 * charge}
                    >"PRIVATE  ·  LOCAL  ·  INSTANT"</text>
                </g>
            );
        }

        // SHOT 6C-SLAMS (3.55 .. 6.07s): 3 FULL-BLEED RAPID KINETIC TYPOGRAPHIC SLAM CUTS!
        if t >= S6_SLAM_RUST_AT {
            let (bg, fg, accent, pill_bg, pill_border, headline, sub, start_t) =
                if t < S6_SLAM_NODE_AT {
                    (
                        PORCELAIN_1,
                        INK_DARK,
                        COBALT_ELECTRIC,
                        WHITE,
                        LIGHT_BORDER_STRONG,
                        "100% RUST.",
                        "NATIVE BINARIES  ·  ZERO BLOAT",
                        S6_SLAM_RUST_AT,
                    )
                } else if t < S6_SLAM_LOCAL_AT {
                    (
                        "url(#vi_cobalt_stage)",
                        WHITE,
                        COBALT_CYAN,
                        "#142E96",
                        COBALT_LIGHT,
                        "ZERO NODE.",
                        "NO ELECTRON  ·  NO JS RUNTIME",
                        S6_SLAM_NODE_AT,
                    )
                } else {
                    (
                        "url(#vi_emerald_stage)",
                        EMERALD_MINT,
                        WHITE,
                        EMERALD_CARD,
                        EMERALD_MINT,
                        "100% LOCAL.",
                        "PRIVATE OVER TAILSCALE MESH",
                        S6_SLAM_LOCAL_AT,
                    )
                };

            let st = t - start_t;
            let slam_s = spring_pop(st, 0.0);
            let text_sc = lerp_unclamped(1.16, 1.0, ease_out_cubic(progress(st, 0.0, 0.24)))
                * (1.0 + 0.018 * pulse);
            let sub_op = ease_out_cubic(progress(st, 0.06, 0.22));
            let flash_op = (1.0 - progress(st, 0.0, 0.14)) * 0.26;
            let shock_r = (140.0 + ease_out_cubic(progress(st, 0.0, 0.55)) * 680.0).max(2.0);
            let shock_op = (1.0 - progress(st, 0.0, 0.55)) * 0.34;

            return fframes::svgr!(
                <g>
                    <rect width="1920" height="1080" fill={bg} />
                    <circle cx="960" cy="472" r={shock_r} fill="none" stroke={accent} stroke-width="4" opacity={shock_op} />

                    {camera_rig(
                        960.0,
                        472.0,
                        text_sc,
                        0.0,
                        0.0,
                        0.0,
                        fframes::svgr!(
                            <text
                                x="960"
                                y="534"
                                text-anchor="middle"
                                font-family={FONT_DISPLAY}
                                font-weight="800"
                                font-size="190"
                                letter-spacing="-7"
                                fill={fg}
                            >{headline}</text>
                        ),
                    )}

                    <g opacity={sub_op} transform={Transform::translate(0.0, lerp_unclamped(22.0, 0.0, slam_s))}>
                        {status_pill(
                            720.0,
                            618.0,
                            480.0,
                            54.0,
                            pill_bg,
                            pill_border,
                            if start_t == S6_SLAM_RUST_AT { COBALT_ELECTRIC } else { WHITE },
                            sub,
                            None,
                            20.0,
                            true,
                        )}
                    </g>

                    <rect width="1920" height="1080" fill={accent} opacity={flash_op} />
                </g>
            );
        }

        // SHOT 6B (1.82 .. 3.55s): HORIZONTAL WHIP-PAN -> WINDOWS 10/11 + macOS + ANDROID LOCKSCREEN & EARBUDS!
        if t >= S6_SHOT_B_AT {
            let bt = t - S6_SHOT_B_AT;
            let whip_p = ease_out_expo(progress(bt, 0.0, 0.20));
            let whip_x = lerp(-96.0, 0.0, whip_p);
            let use_blur = bt < 0.12;
            let push_sc = lerp(1.0, 1.04, progress(bt, 0.0, 1.73));

            // Animated Tailscale encrypted mesh pulse traveling between desktop & Android phone
            let sync_p = ((bt * 0.85) % 1.0).clamp(0.0, 1.0);
            let inv = 1.0 - sync_p;
            let px = inv * inv * 860.0 + 2.0 * inv * sync_p * 1020.0 + sync_p * sync_p * 1168.0;
            let py = inv * inv * 470.0 + 2.0 * inv * sync_p * 330.0 + sync_p * sync_p * 470.0;

            let ear_p = ((bt * 1.65) % 1.0).clamp(0.0, 1.0);
            let ear_op = (1.0 - ear_p) * 0.88;

            let content = fframes::svgr!(
                <g transform={Transform::translate(whip_x, 0.0)}>
                    {camera_rig(
                        960.0,
                        480.0,
                        push_sc,
                        0.0,
                        0.0,
                        0.0,
                        fframes::svgr!(
                            <g>
                                // Top editorial header
                                {status_pill(120.0, 74.0, 386.0, 44.0, COBALT_SOFT_DARK, COBALT_CYAN, COBALT_CYAN, "WINDOWS · macOS · ANDROID", Some(COBALT_CYAN), 16.0, true)}
                                <text x="120" y="182" font-family={FONT_DISPLAY} font-weight="800" font-size="64" letter-spacing="-2.2" fill={WHITE}>
                                    "Desktop to earbuds."
                                </text>

                                // Encrypted Tailscale bridge arc
                                <path
                                    d="M 860 470 Q 1020 330 1168 470"
                                    fill="none"
                                    stroke={COBALT_CYAN}
                                    stroke-opacity="0.48"
                                    stroke-width="3.5"
                                    stroke-dasharray="10 10"
                                />
                                <circle cx={px} cy={py} r="18" fill={COBALT_CYAN} opacity="0.28" />
                                <circle cx={px} cy={py} r="7.5" fill={WHITE} />

                                // LEFT: Dual-Desktop Studio Stack (Windows 10/11 + macOS)
                                // Rear macOS glass window
                                {dark_card(120.0, 234.0, 624.0, 326.0, 26.0, "#101B36", "#31497A")}
                                <circle cx="154" cy="268" r="7" fill="#FB7185" />
                                <circle cx="178" cy="268" r="7" fill="#FBBF24" />
                                <circle cx="202" cy="268" r="7" fill="#34D399" />
                                <text x="232" y="275" font-family={FONT_MONO} font-weight="700" font-size="17" fill={INK_LIGHT_MUTED}>
                                    "macOS  ·  Menu Bar & CoreAudio"
                                </text>
                                <rect x="152" y="302" width="560" height="74" rx="16" fill="#091124" stroke="#243861" stroke-width="1.2" />
                                {waveform_bars(184.0, 339.0, 24, 9.0, 11.5, 44.0, wave_e * 0.72, t, COBALT_LIGHT, 1.1)}

                                // Foreground Hero Windows 10/11 Native Studio Card
                                {dark_card(224.0, 386.0, 668.0, 388.0, 28.0, "#0B152C", COBALT_CYAN)}
                                {brand_logo(262.0, 424.0, 52.0, false)}
                                <text x="332" y="454" font-family={FONT_DISPLAY} font-weight="800" font-size="30" fill={WHITE}>
                                    "Windows 10 / 11"
                                </text>
                                <text x="332" y="484" font-family={FONT_MONO} font-weight="500" font-size="17" fill={COBALT_PALE}>
                                    "Native Win32 · Global RightAlt"
                                </text>
                                {status_pill(708.0, 428.0, 152.0, 38.0, EMERALD_SOFT_DARK, EMERALD_MINT, EMERALD_MINT, "CONNECTED", Some(EMERALD_MINT), 15.0, true)}

                                <rect x="262" y="520" width="592" height="114" rx="20" fill="#060E20" stroke="#25427A" stroke-width="1.3" />
                                {waveform_bars(292.0, 577.0, 32, 9.0, 8.2, 76.0, wave_e, t, COBALT_CYAN, 2.0)}

                                {status_pill(262.0, 666.0, 224.0, 42.0, COBALT_SOFT_DARK, COBALT_LIGHT, WHITE, "NATIVE AUDIO ENGINE", None, 15.0, true)}
                                {status_pill(504.0, 666.0, 206.0, 42.0, "#122142", "#31497A", COBALT_PALE, "TAILSCALE SYNCED", None, 15.0, true)}

                                // RIGHT: Hero Glowing Android Lockscreen + Sculptural Wireless Earbuds
                                <g transform={Transform::translate(1152.0, 156.0)}>
                                    // Phone studio glow halo & sculpted obsidian frame (316x618)
                                    <rect x="0" y="16" width="316" height="618" rx="48" fill="#02050D" opacity="0.65" />
                                    <rect x="0" y="0" width="316" height="618" rx="48" fill="#0B1120" stroke={COBALT_CYAN} stroke-width="2.4" />
                                    <rect x="14" y="14" width="288" height="590" rx="38" fill="#071329" />
                                    // Camera pill notch
                                    <rect x="118" y="28" width="80" height="12" rx="6" fill="#030712" />
                                    // Lockscreen clock
                                    <text x="158" y="112" text-anchor="middle" font-family={FONT_DISPLAY} font-weight="800" font-size="60" letter-spacing="-2" fill={WHITE}>
                                        "09:42"
                                    </text>
                                    <text x="158" y="140" text-anchor="middle" font-family={FONT_MONO} font-weight="600" font-size="16" fill={COBALT_PALE}>
                                        "ANDROID LOCKSCREEN"
                                    </text>
                                    // Live Walkie-Talkie lockscreen card
                                    <rect x="30" y="168" width="256" height="142" rx="22" fill="#102145" stroke="#3B68FA" stroke-width="1.5" />
                                    {brand_logo(46.0, 184.0, 34.0, false)}
                                    <text x="90" y="206" font-family={FONT_DISPLAY} font-weight="800" font-size="18" fill={WHITE}>
                                        "Main Claude"
                                    </text>
                                    <text x="90" y="226" font-family={FONT_MONO} font-weight="500" font-size="13" fill={EMERALD_MINT}>
                                        "SPEAKING VIA EARBUDS"
                                    </text>
                                    {waveform_bars(50.0, 268.0, 16, 6.0, 7.6, 38.0, wave_e, t, COBALT_CYAN, 3.2)}

                                    // Giant glowing PTT circle
                                    <circle cx="158" cy="434" r="88" fill={COBALT_ELECTRIC} opacity="0.22" />
                                    <circle cx="158" cy="434" r="64" fill={COBALT_ELECTRIC} stroke={COBALT_CYAN} stroke-width="2" />
                                    <text x="158" y="443" text-anchor="middle" font-family={FONT_MONO} font-weight="700" font-size="22" fill={WHITE}>
                                        "TALK"
                                    </text>
                                    <text x="158" y="556" text-anchor="middle" font-family={FONT_MONO} font-weight="700" font-size="14" letter-spacing="1.2" fill={EMERALD_MINT}>
                                        "HANDS-FREE MEDIA KEY"
                                    </text>
                                </g>

                                // Sculptural Glowing Wireless Earbuds beside Android phone
                                <g transform={Transform::translate(1646.0, 466.0)}>
                                    <circle cx="0" cy="-12" r="124" fill={COBALT_CYAN} opacity="0.09" />
                                    // Pulsing cyan-emerald Bluetooth wave arcs
                                    <path d="M -78 -86 A 78 78 0 0 1 78 -86" fill="none" stroke={COBALT_CYAN} stroke-width="4" stroke-linecap="round" opacity={ear_op} />
                                    <path d="M -48 -58 A 48 48 0 0 1 48 -58" fill="none" stroke={EMERALD_MINT} stroke-width="3.4" stroke-linecap="round" opacity={0.42 + 0.52 * (1.0 - ear_p)} />

                                    // Left earbud
                                    <rect x="-74" y="18" width="26" height="96" rx="13" fill={WHITE} stroke={COBALT_PALE} stroke-width="1.6" />
                                    <circle cx="-60" cy="12" r="32" fill={WHITE} stroke={COBALT_PALE} stroke-width="1.6" />
                                    <circle cx="-69" cy="12" r="11" fill="#0B1120" />

                                    // Right earbud
                                    <rect x="48" y="18" width="26" height="96" rx="13" fill={WHITE} stroke={COBALT_PALE} stroke-width="1.6" />
                                    <circle cx="60" cy="12" r="32" fill={WHITE} stroke={COBALT_PALE} stroke-width="1.6" />
                                    <circle cx="69" cy="12" r="11" fill="#0B1120" />

                                    {status_pill(-114.0, 152.0, 228.0, 42.0, COBALT_SOFT_DARK, COBALT_CYAN, WHITE, "EARBUD CONTROLS", Some(EMERALD_MINT), 16.0, true)}
                                </g>
                            </g>
                        ),
                    )}
                </g>
            );

            return fframes::svgr!(
                <g>
                    <rect width="1920" height="1080" fill="url(#vi_mobile_stage)" />
                    <rect width="1920" height="1080" fill="url(#vi_dark_grid)" />
                    {if use_blur {
                        fframes::svgr!(<g filter="url(#vi_whip_blur)">{content}</g>)
                    } else {
                        content
                    }}
                </g>
            );
        }

        // SHOT 6A (0.00 .. 1.82s): MACRO ANGLED KDE WAYLAND DARK DESKTOP CORNER + GLOWING TRAY POPOVER!
        let whip_in = ease_out_expo(progress(t, 0.0, 0.22));
        let enter_x = lerp(-92.0, 0.0, whip_in);
        let use_entry_blur = t < 0.13;

        let push_p = progress(t, 0.0, S6_SHOT_B_AT);
        let cam_sc = lerp(1.00, 1.06, push_p);
        let cam_rot = lerp(-2.6, -1.2, push_p);

        // Pulsing beacon ring around the KDE system tray icon
        let beacon_p = ((t * 1.45) % 1.0).clamp(0.0, 1.0);
        let beacon_r = (26.0 + beacon_p * 68.0).max(2.0);
        let beacon_op = (1.0 - beacon_p) * 0.72;

        let kde_stage = fframes::svgr!(
            <g transform={Transform::translate(enter_x, 0.0)}>
                // Top-left editorial title lockup (clean 2-line subtitle well clear of KDE popover!)
                {status_pill(118.0, 86.0, 294.0, 44.0, COBALT_SOFT_DARK, COBALT_CYAN, COBALT_CYAN, "LINUX  ·  KDE WAYLAND", Some(EMERALD_MINT), 16.0, true)}
                <text x="118" y="218" font-family={FONT_DISPLAY} font-weight="800" font-size="88" letter-spacing="-3" fill={WHITE}>
                    "Native Tray."
                </text>
                <text x="118" y="308" font-family={FONT_DISPLAY} font-weight="800" font-size="88" letter-spacing="-3" fill={COBALT_CYAN}>
                    "Global RightAlt."
                </text>
                <text x="118" y="370" font-family={FONT_SANS} font-weight="500" font-size="28" fill={INK_LIGHT_MUTED}>
                    "Zero Electron."
                </text>
                <text x="118" y="408" font-family={FONT_SANS} font-weight="500" font-size="28" fill={INK_LIGHT_MUTED}>
                    "Native Wayland popover."
                </text>

                // Macro angled KDE Plasma dark desktop corner + live floating popover!
                {camera_rig(
                    1240.0,
                    560.0,
                    cam_sc,
                    cam_rot,
                    0.0,
                    0.0,
                    fframes::svgr!(
                        <g>
                            // Oversized glowing VoxLoop live tray popover hovering cleanly above the Plasma panel
                            {dark_card(808.0, 174.0, 916.0, 492.0, 32.0, "#0F182D", COBALT_CYAN)}
                            {brand_logo(852.0, 214.0, 56.0, false)}
                            <text x="928" y="246" font-family={FONT_DISPLAY} font-weight="800" font-size="34" fill={WHITE}>
                                "VoxLoop · KDE Tray"
                            </text>
                            <text x="928" y="278" font-family={FONT_MONO} font-weight="500" font-size="18" fill={COBALT_PALE}>
                                "Main Claude · billing-api"
                            </text>
                            {status_pill(1504.0, 222.0, 176.0, 40.0, EMERALD_SOFT_DARK, EMERALD_MINT, EMERALD_MINT, "LIVE STREAM", Some(EMERALD_MINT), 16.0, true)}

                            <text x="852" y="352" font-family={FONT_SANS} font-weight="600" font-size="32" fill={INK_LIGHT}>
                                "\"Ready to deploy staging across 42 tables?\""
                            </text>

                            <rect x="852" y="388" width="828" height="122" rx="22" fill="#070E20" stroke="#264075" stroke-width="1.4" />
                            {waveform_bars(886.0, 449.0, 42, 10.0, 8.6, 84.0, wave_e, t, COBALT_CYAN, 0.9)}

                            // Tactile popover action pills
                            <rect x="852" y="548" width="224" height="64" rx="32" fill={COBALT_ELECTRIC} />
                            <text x="964" y="588" text-anchor="middle" font-family={FONT_SANS} font-weight="700" font-size="22" fill={WHITE}>
                                "Deploy now"
                            </text>
                            {status_pill(1098.0, 548.0, 280.0, 64.0, "#142240", "#33528F", COBALT_PALE, "HOLD RightAlt TO REPLY", None, 17.0, true)}

                            // Sleek dark KDE Plasma bottom taskbar dock (y = 708..804, uniform border!)
                            {dark_card(540.0, 708.0, 1244.0, 96.0, 28.0, "#0A101F", "#2A3C63")}
                            // Plasma launcher + workspace dots on left
                            <circle cx="602" cy="756" r="20" fill="#1E293B" stroke="#3B5284" stroke-width="1.4" />
                            <circle cx="602" cy="756" r="7" fill={COBALT_CYAN} />
                            <rect x="652" y="742" width="112" height="28" rx="14" fill="#131E36" stroke="#2B3F6B" stroke-width="1.2" />
                            <text x="708" y="761" text-anchor="middle" font-family={FONT_MONO} font-weight="700" font-size="14" fill={INK_LIGHT_MUTED}>
                                "WAYLAND"
                            </text>

                            // Right system tray cluster with glowing pulsing VoxLoop tray icon!
                            <circle cx="1584" cy="756" r={beacon_r} fill="none" stroke={COBALT_CYAN} stroke-width="3" opacity={beacon_op} />
                            <circle cx="1584" cy="756" r="34" fill={COBALT_ELECTRIC} opacity="0.28" />
                            {brand_logo(1558.0, 730.0, 52.0, false)}
                            <text x="1698" y="764" text-anchor="middle" font-family={FONT_MONO} font-weight="700" font-size="24" fill={WHITE}>
                                "09:42"
                            </text>
                        </g>
                    ),
                )}
            </g>
        );

        fframes::svgr!(
            <g>
                <rect width="1920" height="1080" fill="url(#vi_kde_desktop)" />
                <rect width="1920" height="1080" fill="url(#vi_dark_grid)" />
                {if use_entry_blur {
                    fframes::svgr!(<g filter="url(#vi_whip_blur)">{kde_stage}</g>)
                } else {
                    kde_stage
                }}
            </g>
        )
    }
}

// ============================================================================
// SCENE 7: MASSIVE SUB-DROP FINALE (56.433 .. 63.50s)
// ============================================================================

pub struct CtaScene {
    spotlight: Shader,
}

impl std::fmt::Debug for CtaScene {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CtaScene").finish()
    }
}

impl CtaScene {
    pub fn new() -> Self {
        Self {
            spotlight: Shader::sksl(SHADER_FINALE_SPOTLIGHT),
        }
    }
}

impl Scene for CtaScene {
    fn duration(&self) -> Duration<'_> {
        Duration::Seconds(S7_DUR)
    }

    fn overlap(&self) -> Overlap {
        Overlap::Previous(OVERLAP)
    }

    fn audio(&self) -> AudioMap<'_> {
        AudioMap::from([
            AudioTrack::new("sub_drop.wav", Second(S7_DROP_AT)..Eof).gain_db(-6.0),
            AudioTrack::new("glass_swell.wav", Second(S7_BLOOM_AT)..Eof).gain_db(-7.5),
            AudioTrack::new("s7_narr.wav", Second(S7_NARR_AT)..Eof).voice(),
            AudioTrack::new("accent_snap.wav", Second(S7_LOCK_AT)..Eof).gain_db(-8.5),
        ])
    }

    fn render_frame<'a>(&'a self, frame: Frame, _ctx: &FFramesContext<'a, '_>) -> Svgr<'a> {
        // Starts IMMEDIATELY at local t = 0.00s (global 56.433s) exploding out of Scene 6's 125ms vacuum breath!
        let ft = frame.seconds();
        let global_t = S7_GLOBAL_START + ft;
        let pulse = beat_pulse(global_t);

        let drop_flash = (1.0 - ease_out_cubic(progress(ft, 0.0, 0.56))).max(0.0);
        let reveal_p = ease_out_cubic(progress(ft, 1.56, 2.38));

        // Sweeping anamorphic cobalt/cyan volumetric light cone across the emblem & install pill
        let sweep_p = ((ft - 1.55).max(0.0) / 3.8).clamp(0.0, 1.0);
        let sweep_x = lerp(-0.15, 1.15, ease_in_out_cubic(sweep_p));

        let bg_layer = self.spotlight.draw(
            &frame,
            ShaderUniforms::new()
                .float("uTime", ft)
                .float("uReveal", reveal_p)
                .float("uDropFlash", drop_flash)
                .float("uSweepX", sweep_x),
        );

        // Explosive concentric sub-drop shockwave rings at t = 0.00..0.90s
        let mut drop_rings = Vec::with_capacity(2);
        if ft < 0.92 {
            for i in 0..2 {
                let rp = progress(ft, (i as f32) * 0.08, 0.78 + (i as f32) * 0.12);
                let rr = (120.0 + ease_out_cubic(rp) * 860.0).max(2.0);
                let rop = (1.0 - rp) * 0.58;
                drop_rings.push(fframes::svgr!(
                    <circle
                        cx="960"
                        cy="510"
                        r={rr}
                        fill="none"
                        stroke={if i == 0 { COBALT_CYAN } else { WHITE }}
                        stroke-width={if i == 0 { 4.5 } else { 2.2 }}
                        opacity={rop}
                    />
                ));
            }
        }

        // Phase A: Climax Kinetic Punch (0.00 .. 1.72s)
        //   0.00 .. 0.84s: SPEAK ONCE. (explodes directly on +26.7 dB sub-drop!)
        //   0.84 .. 1.72s: EVERY AGENT LISTENS.
        let show_punch1 = ft < 0.84;
        let show_punch2 = ft >= 0.84 && ft < 1.72;
        let punch1_sc = lerp_unclamped(1.16, 1.0, ease_out_expo(progress(ft, 0.0, 0.30)));
        let punch2_sc = lerp_unclamped(1.09, 1.0, ease_out_cubic(progress(ft, 0.84, 1.10)));
        let punch2_exit = 1.0 - progress(ft, 1.48, 1.72);
        let punch2_ty = -42.0 * ease_in_out_cubic(progress(ft, 1.48, 1.72));

        // Phase B: Iconic Finale Lockup (ft >= 1.56s -> holds cleanly to 63.50s!)
        let lock_op = ease_out_cubic(progress(ft, 1.56, 1.94));
        let logo_s = spring_pop(ft, 1.58);
        let logo_scale = lerp_unclamped(0.74, 1.0, logo_s) * (1.0 + 0.015 * pulse);
        let pill_s = spring_snap(ft, 1.84);
        let pill_op = ease_out_cubic(progress(ft, 1.80, 2.14));
        let url_op = ease_out_cubic(progress(ft, 2.24, 2.66));
        let url_ty = lerp(22.0, 0.0, ease_out_cubic(progress(ft, 2.24, 2.68)));

        // Smooth typed-on 1-line curl command locking right on S7_LOCK_AT (local 3.05s / global 59.483s!)
        const CMD: &str = "curl -fsSL https://raw.githubusercontent.com/milansimek/voxloop/main/scripts/install.sh | bash";
        let type_p = ease_out_cubic(progress(ft, 1.92, S7_LOCK_AT));
        let chars_shown = ((CMD.len() as f32) * type_p).round() as usize;
        let cmd_slice = &CMD[..chars_shown.min(CMD.len())];
        let cursor_blink = if (ft * 4.2).sin() > 0.0 { 1.0 } else { 0.2 };
        let locked = ft >= S7_LOCK_AT;
        let lock_flash = if locked {
            (1.0 - progress(ft, S7_LOCK_AT, S7_LOCK_AT + 0.55)) * 0.85
        } else {
            0.0
        };

        // Subtle breathing cobalt studio rings behind emblem
        let ring_p = ((ft - 1.56).max(0.0) * 0.46) % 1.0;
        let ring_r = (86.0 + ring_p * 195.0).max(2.0);
        let ring_op = (1.0 - ring_p) * 0.34 * lock_op;

        let punch1_el = if show_punch1 {
            Some(camera_rig(
                960.0,
                500.0,
                punch1_sc,
                0.0,
                0.0,
                0.0,
                fframes::svgr!(
                    <g>
                        <text
                            x="960"
                            y="554"
                            text-anchor="middle"
                            font-family={FONT_DISPLAY}
                            font-weight="800"
                            font-size="174"
                            letter-spacing="-6"
                            fill={WHITE}
                        >"SPEAK ONCE."</text>
                    </g>
                ),
            ))
        } else {
            None
        };

        let punch2_el = if show_punch2 {
            Some(fframes::svgr!(
                <g opacity={punch2_exit} transform={Transform::translate(0.0, punch2_ty)}>
                    {camera_rig(
                        960.0,
                        500.0,
                        punch2_sc,
                        0.0,
                        0.0,
                        0.0,
                        fframes::svgr!(
                            <g>
                                <text
                                    x="960"
                                    y="472"
                                    text-anchor="middle"
                                    font-family={FONT_DISPLAY}
                                    font-weight="800"
                                    font-size="124"
                                    letter-spacing="-4"
                                    fill={WHITE}
                                >"EVERY AGENT"</text>
                                <text
                                    x="960"
                                    y="612"
                                    text-anchor="middle"
                                    font-family={FONT_DISPLAY}
                                    font-weight="800"
                                    font-size="140"
                                    letter-spacing="-4.5"
                                    fill={COBALT_CYAN}
                                >"LISTENS."</text>
                            </g>
                        ),
                    )}
                </g>
            ))
        } else {
            None
        };

        let lockup_el = if lock_op > 0.01 {
            let pill_border = if locked { EMERALD_MINT } else { "#2B3E66" };
            Some(fframes::svgr!(
                <g opacity={lock_op}>
                    // Breathing cobalt-cyan acoustic ring
                    <circle cx="960" cy="210" r={ring_r} fill="none" stroke={COBALT_CYAN} stroke-width="2.2" opacity={ring_op} />

                    // Centered Cobalt VoxLoop Emblem
                    {camera_rig(
                        960.0,
                        210.0,
                        logo_scale,
                        0.0,
                        0.0,
                        0.0,
                        brand_logo(886.0, 136.0, 148.0, false),
                    )}

                    // Monumental Wordmark
                    <text
                        x="960"
                        y="394"
                        text-anchor="middle"
                        font-family={FONT_DISPLAY}
                        font-weight="800"
                        font-size="108"
                        letter-spacing="-3.5"
                        fill={WHITE}
                    >"VoxLoop"</text>

                    // Sleek Dark 1-Line curl Command Pill (clean uniform border, ZERO colored side bars!)
                    <g opacity={pill_op} transform={Transform::translate(0.0, lerp_unclamped(28.0, 0.0, pill_s))}>
                        <rect x="270" y="476" width="1380" height="92" rx="46" fill="#03050A" opacity="0.72" />
                        <rect x="270" y="466" width="1380" height="92" rx="46" fill="#0F1524" stroke={pill_border} stroke-width="1.9" />
                        <rect
                            x="270"
                            y="466"
                            width="1380"
                            height="92"
                            rx="46"
                            fill="none"
                            stroke={EMERALD_MINT}
                            stroke-width="4"
                            opacity={lock_flash}
                        />
                        <text x="318" y="520" font-family={FONT_MONO} font-weight="700" font-size="23" fill={EMERALD_MINT}>
                            "$"
                        </text>
                        <text x="350" y="520" font-family={FONT_MONO} font-weight="500" font-size="21.5" fill={INK_LIGHT}>
                            {cmd_slice}
                        </text>
                        <rect
                            x={356.0 + (chars_shown as f32) * 12.9}
                            y="499"
                            width="10"
                            height="26"
                            rx="2"
                            fill={COBALT_CYAN}
                            opacity={cursor_blink}
                        />
                    </g>

                    // Hero GitHub URL & Open Source Multi-Platform Footer
                    <g opacity={url_op} transform={Transform::translate(0.0, url_ty)}>
                        <rect x="540" y="608" width="840" height="74" rx="37" fill="#13224A" stroke={COBALT_CYAN} stroke-opacity="0.78" stroke-width="1.6" />
                        <text
                            x="960"
                            y="656"
                            text-anchor="middle"
                            font-family={FONT_MONO}
                            font-weight="700"
                            font-size="34"
                            fill="#BAE6FD"
                        >"github.com/milansimek/voxloop"</text>

                        <text
                            x="960"
                            y="756"
                            text-anchor="middle"
                            font-family={FONT_SANS}
                            font-weight="600"
                            font-size="27"
                            letter-spacing="0.2"
                            fill={INK_LIGHT_MUTED}
                        >"MIT Open Source  ·  Built in Rust  ·  Linux · Windows · macOS · Android"</text>
                    </g>
                </g>
            ))
        } else {
            None
        };

        fframes::svgr!(
            <g>
                <image href={bg_layer.href()} x="0" y="0" width="1920" height="1080" />
                {drop_rings}
                {punch1_el}
                {punch2_el}
                {lockup_el}
            </g>
        )
    }
}
