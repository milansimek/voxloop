//! Scenes 1-3 of the VoxLoop Director's Cut commercial launch promo:
//! 1. HookScene       — Warm Porcelain kinetic type slam -> giant Electric Cobalt circular aperture wipe (Beat 1 drop).
//! 2. TrayScene       — Macro camera zoom on Porcelain Light tray -> HARD GRAPHIC CUT to Deep Highland Emerald "AYE, CAPTAIN!" -> tray stack action reveal.
//! 3. PttRoutingScene — Pure Obsidian + SkSL Coral Spotlight -> hero 480px tactile RightAlt keycap -> Parakeet filler collapse -> luminous Smart Routing beam -> pre-gear-shift diagonal shutter wipe.

use fframes::{
    AudioMap, AudioTimestamp::*, AudioTrack, Duration, FFramesContext, Frame, Overlap, Rotate, Scale,
    Scene, Shader, ShaderUniforms, Svgr, Transform,
};

use crate::{FONT_DISPLAY, FONT_MONO, FONT_SANS};

use super::shaders::SHADER_PTT_SPOTLIGHT;
use super::timing::*;
use super::ui::*;

// ============================================================================
// SCENE 1: KINETIC TYPOGRAPHY SLAM & APERTURE WIPE (0.00 .. 5.95s)
// ============================================================================

#[derive(Debug)]
pub struct HookScene;

impl Scene for HookScene {
    fn duration(&self) -> Duration<'_> {
        Duration::Seconds(S1_DUR)
    }

    fn audio(&self) -> AudioMap<'_> {
        AudioMap::from([
            AudioTrack::new("s1_narr.wav", Second(S1_NARR_AT)..Eof).voice(),
            AudioTrack::new("aperture_whoosh.wav", Second(S1_WHOOSH_AT)..Eof).gain_db(-9.0),
            AudioTrack::new("sub_drop.wav", Second(S1_APERTURE_AT)..Eof).gain_db(-7.5),
        ])
    }

    fn render_frame<'a>(&'a self, frame: Frame, _ctx: &FFramesContext<'a, '_>) -> Svgr<'a> {
        let t = frame.seconds();
        let global_t = S1_GLOBAL_START + t;
        let pulse = beat_pulse(global_t);

        // Phase A: Kinetic word slams on Warm Studio Porcelain (#F6F5F0)
        let stop_scale = lerp_unclamped(1.07, 1.0, ease_out_cubic(progress(t, 0.0, 0.28)));

        let baby_s = spring_pop(t, 0.42);
        let baby_op = ease_out_cubic(progress(t, 0.40, 0.56));
        let baby_ty = lerp_unclamped(54.0, 0.0, baby_s);

        let six_s = spring_pop(t, 1.02);
        let six_op = ease_out_cubic(progress(t, 1.00, 1.18));
        let six_ty = lerp_unclamped(54.0, 0.0, six_s);

        // 4 tactile monospace agent pills floating in outer corners -> slingshotting to center at 1.84..2.32s
        let converge = ease_in_out_cubic(progress(t, 1.84, 2.34));
        let pill_fade = 1.0 - progress(t, 2.24, 2.38);

        struct AgentPillSpec<'s> {
            label: &'s str,
            dot: &'s str,
            x0: f32,
            y0: f32,
            w: f32,
            tilt: f32,
            appear: f32,
            phase: f32,
        }
        let pill_specs = [
            AgentPillSpec {
                label: "claude",
                dot: COBALT_ELECTRIC,
                x0: 146.0,
                y0: 146.0,
                w: 196.0,
                tilt: -3.4,
                appear: 0.06,
                phase: 0.0,
            },
            AgentPillSpec {
                label: "agy",
                dot: CORAL_POP,
                x0: 1594.0,
                y0: 154.0,
                w: 164.0,
                tilt: 3.1,
                appear: 0.24,
                phase: 1.5,
            },
            AgentPillSpec {
                label: "opencode",
                dot: EMERALD_DARK_TEXT,
                x0: 136.0,
                y0: 762.0,
                w: 224.0,
                tilt: 2.6,
                appear: 0.46,
                phase: 2.9,
            },
            AgentPillSpec {
                label: "hermes",
                dot: AMBER_POP,
                x0: 1556.0,
                y0: 754.0,
                w: 196.0,
                tilt: -2.9,
                appear: 0.68,
                phase: 4.3,
            },
        ];

        let mut pill_nodes = Vec::with_capacity(4);
        for p in pill_specs {
            let pop = spring_pop(t, p.appear);
            let op = (ease_out_cubic(progress(t, p.appear, p.appear + 0.16)) * pill_fade).clamp(0.0, 1.0);
            if op <= 0.01 {
                continue;
            }
            let bob_y = (t * 3.1 + p.phase).sin() * 8.0 * (1.0 - converge);
            let cx = lerp(p.x0, 960.0 - p.w * 0.5, converge);
            let cy = lerp(p.y0 + bob_y, 450.0, converge);
            let rot = p.tilt * (1.0 - converge);
            let sc = lerp(0.82, 1.0, pop.min(1.06)) * lerp(1.0, 0.55, converge);

            pill_nodes.push(fframes::svgr!(
                <g opacity={op} transform={Transform {
                    translate_x: (cx + p.w * 0.5) as f64,
                    translate_y: (cy + 30.0) as f64,
                    rotate: Rotate { angle: rot as f64, origin: None },
                    scale: Scale { x: sc as f64, y: sc as f64 },
                    ..Default::default()
                }}>
                    <g transform={Transform::translate(-p.w * 0.5, -30.0)}>
                        <rect x="0" y="9" width={p.w} height="60" rx="30" fill="#0B101B" opacity="0.09" />
                        <rect x="0" y="0" width={p.w} height="60" rx="30" fill={WHITE} stroke={LIGHT_BORDER_STRONG} stroke-width="1.6" />
                        <circle cx="28" cy="30" r="6.5" fill={p.dot} />
                        <text
                            x="50"
                            y="38.5"
                            font-family={FONT_MONO}
                            font-weight="700"
                            font-size="24"
                            fill={INK_DARK}
                        >{p.label}</text>
                    </g>
                </g>
            ));
        }

        // Phase B: Giant Circular Electric Cobalt Aperture Wipe at t = 2.30s (Beat 1 Drop)
        let ap_p = ease_out_expo(progress(t, S1_APERTURE_AT, S1_APERTURE_AT + 0.56));
        let show_aperture = t >= S1_APERTURE_AT - 0.02;
        let aperture_r = (2.0 + ap_p * 1280.0).max(2.0);
        let ap_rim_op = if show_aperture && ap_p < 0.96 {
            (1.0 - ap_p) * 0.85
        } else {
            0.0
        };

        let logo_s = spring_pop(t, S1_APERTURE_AT + 0.08);
        let logo_scale = lerp_unclamped(0.68, 1.0, logo_s) * (1.0 + 0.022 * pulse);
        let title_op = ease_out_cubic(progress(t, S1_APERTURE_AT + 0.24, S1_APERTURE_AT + 0.52));
        let title_ty = lerp_unclamped(36.0, 0.0, spring_snap(t, S1_APERTURE_AT + 0.24));
        let sub_op = ease_out_cubic(progress(t, S1_APERTURE_AT + 0.44, S1_APERTURE_AT + 0.78));
        let wave_op = ease_out_cubic(progress(t, S1_APERTURE_AT + 0.32, S1_APERTURE_AT + 0.72));

        // Breathing white acoustic rings around the emblem inside the Cobalt stage
        let ring1_p = ((t - S1_APERTURE_AT).max(0.0) * 0.62) % 1.0;
        let ring1_r = (82.0 + ring1_p * 195.0).max(2.0);
        let ring1_op = if t >= S1_APERTURE_AT {
            (1.0 - ring1_p) * (0.34 + 0.14 * pulse)
        } else {
            0.0
        };
        let ring2_p = (((t - S1_APERTURE_AT).max(0.0) + 0.5) * 0.62) % 1.0;
        let ring2_r = (82.0 + ring2_p * 195.0).max(2.0);
        let ring2_op = if t >= S1_APERTURE_AT + 0.35 {
            (1.0 - ring2_p) * (0.22 + 0.10 * pulse)
        } else {
            0.0
        };

        let wave_energy = (speech_energy(t, S1_APERTURE_AT, S1_NARR_AT + DUR_S1_NARR + 0.15)
            + 0.12 * pulse)
            .clamp(0.08, 1.0);
        let wave_scale_y = 1.0 + 0.05 * pulse;

        let cobalt_layer = if show_aperture {
            Some(fframes::svgr!(
                <g>
                    <defs>
                        <clipPath id="s1_aperture_clip">
                            <circle cx="960" cy="480" r={aperture_r} />
                        </clipPath>
                    </defs>
                    <g clip-path="url(#s1_aperture_clip)">
                        <rect width="1920" height="1080" fill="url(#vi_cobalt_stage)" />

                        // Expanding beat-synced acoustic studio rings
                        <circle cx="960" cy="278" r={ring1_r} fill="none" stroke={WHITE} stroke-width="2.2" opacity={ring1_op} />
                        <circle cx="960" cy="278" r={ring2_r} fill="none" stroke={WHITE} stroke-width="1.6" opacity={ring2_op} />

                        // Crisp White VoxLoop emblem
                        {camera_rig(
                            960.0,
                            278.0,
                            logo_scale,
                            0.0,
                            0.0,
                            0.0,
                            brand_logo(888.0, 206.0, 144.0, true),
                        )}

                        // Monumental White Wordmark
                        <g opacity={title_op} transform={Transform::translate(0.0, title_ty)}>
                            <text
                                x="960"
                                y="486"
                                text-anchor="middle"
                                font-family={FONT_DISPLAY}
                                font-weight="800"
                                font-size="136"
                                letter-spacing="-4.5"
                                fill={WHITE}
                            >"VoxLoop"</text>
                        </g>

                        // Crisp commercial tagline
                        <g opacity={sub_op}>
                            <text
                                x="960"
                                y="556"
                                text-anchor="middle"
                                font-family={FONT_SANS}
                                font-weight="500"
                                font-size="40"
                                letter-spacing="-0.4"
                                fill={COBALT_PALE}
                            >"Voice walkie-talkie for AI."</text>
                        </g>

                        // 48-bar full-width live beat-breathing acoustic wave ribbon
                        <g opacity={wave_op} transform={Transform {
                            translate_x: 960.0,
                            translate_y: 738.0,
                            scale: Scale { x: 1.0, y: wave_scale_y as f64 },
                            ..Default::default()
                        }}>
                            <g transform={Transform::translate(-960.0, -738.0)}>
                                {waveform_bars(248.0, 738.0, 48, 14.0, 16.0, 164.0, wave_energy, t, WHITE, 0.6)}
                            </g>
                        </g>
                    </g>
                    // Crisp luminous rim along the opening Cobalt aperture edge
                    <circle cx="960" cy="480" r={aperture_r} fill="none" stroke={COBALT_CYAN} stroke-width="8" opacity={ap_rim_op} />
                </g>
            ))
        } else {
            None
        };

        fframes::svgr!(
            <g>
                // Warm Studio Porcelain (#F6F5F0) base with architectural hairline grid
                <rect width="1920" height="1080" fill={PORCELAIN_1} />
                <rect width="1920" height="1080" fill="url(#vi_porcelain_grid)" opacity="0.6" />

                // Kinetic Typography Slam (172px ExtraBold)
                {camera_rig(
                    960.0,
                    310.0,
                    stop_scale,
                    0.0,
                    0.0,
                    0.0,
                    fframes::svgr!(
                        <text
                            x="960"
                            y="338"
                            text-anchor="middle"
                            font-family={FONT_DISPLAY}
                            font-weight="800"
                            font-size="172"
                            letter-spacing="-6"
                            fill={INK_DARK}
                        >"STOP"</text>
                    ),
                )}

                <g opacity={baby_op} transform={Transform::translate(0.0, baby_ty)}>
                    <text
                        x="960"
                        y="518"
                        text-anchor="middle"
                        font-family={FONT_DISPLAY}
                        font-weight="800"
                        font-size="168"
                        letter-spacing="-6"
                        fill={COBALT_ELECTRIC}
                    >"BABYSITTING"</text>
                </g>

                <g opacity={six_op} transform={Transform::translate(0.0, six_ty)}>
                    <text
                        x="960"
                        y="698"
                        text-anchor="middle"
                        font-family={FONT_DISPLAY}
                        font-weight="800"
                        font-size="168"
                        letter-spacing="-6"
                        fill={INK_DARK}
                    >"SIX AGENTS."</text>
                </g>

                // Converging monospace agent pills
                {pill_nodes}

                // Giant circular Electric Cobalt aperture wipe
                {cobalt_layer}
            </g>
        )
    }
}

// ============================================================================
// SCENE 2: MACRO CAMERA ZOOM + EXPLOSIVE "AYE, CAPTAIN!" CUT (5.60 .. 20.47s)
// ============================================================================

#[derive(Debug)]
pub struct TrayScene;

impl Scene for TrayScene {
    fn duration(&self) -> Duration<'_> {
        Duration::Seconds(S2_DUR)
    }

    fn overlap(&self) -> Overlap {
        Overlap::Previous(OVERLAP)
    }

    fn audio(&self) -> AudioMap<'_> {
        AudioMap::from([
            AudioTrack::new("glass_swell.wav", Second(S2_ARRIVAL_AT)..Eof).gain_db(-8.5),
            AudioTrack::new("s2_intro.wav", Second(S2_INTRO_AT)..Eof).voice(),
            AudioTrack::new("s2_claude.wav", Second(S2_CLAUDE_AT)..Eof).voice(),
            AudioTrack::new("whip_pan.wav", Second(S2_SCOTTY_SWIPE_AT)..Eof).gain_db(-9.0),
            AudioTrack::new("sub_drop.wav", Second(S2_SCOTTY_CUT_AT)..Eof).gain_db(-7.0),
            AudioTrack::new("s2_scotty.wav", Second(S2_SCOTTY_AT)..Eof).voice(),
            AudioTrack::new("whip_pan.wav", Second(S2_RETURN_SWIPE_AT)..Eof).gain_db(-9.5),
            AudioTrack::new("s2_narr.wav", Second(S2_NARR_AT)..Eof).voice(),
        ])
    }

    fn render_frame<'a>(&'a self, frame: Frame, _ctx: &FFramesContext<'a, '_>) -> Svgr<'a> {
        let t = frame.seconds();
        let global_t = S2_GLOBAL_START + t;
        let pulse = beat_pulse(global_t);

        // Crisp dissolve entry over Scene 1's Cobalt stage (no dip to black!)
        let enter_op = ease_out_cubic(progress(t, 0.0, OVERLAP));

        let in_scotty_cut = t >= S2_SCOTTY_CUT_AT && t < 10.10;
        let in_stack_finale = t >= 10.10;

        if in_scotty_cut {
            let st = t - S2_SCOTTY_CUT_AT;
            let scotty_energy = (speech_energy(t, S2_SCOTTY_AT, S2_SCOTTY_AT + DUR_S2_SCOTTY)
                + 0.10 * pulse)
                .clamp(0.08, 1.0);

            // Punchy camera slam onto Scotty's card on the exact sub_drop cut
            let slam_s = spring_pop(st, 0.0);
            let card_scale = lerp_unclamped(0.90, 1.0, slam_s) * (1.0 + 0.012 * pulse);
            let watermark_drift = st * 24.0;
            let impact_flash = (1.0 - progress(st, 0.0, 0.16)) * 0.24;

            // 3 pulsing concentric sonar rings behind Scotty's card
            let mut sonar = Vec::with_capacity(3);
            for i in 0..3 {
                let p = ((st * 0.72 + (i as f32) * 0.33) % 1.0).clamp(0.0, 1.0);
                let r = (180.0 + p * 460.0).max(2.0);
                let op = (1.0 - p) * (0.36 + 0.14 * pulse);
                sonar.push(fframes::svgr!(
                    <circle cx="960" cy="468" r={r} fill="none" stroke={EMERALD_MINT} stroke-width="2.4" opacity={op} />
                ));
            }

            return fframes::svgr!(
                <g>
                    // Deep Highland Emerald (#062E28) canvas
                    <rect width="1920" height="1080" fill="url(#vi_emerald_stage)" />

                    // Giant kinetic background watermark typography
                    <text
                        x={940.0 + watermark_drift * 0.45}
                        y="240"
                        text-anchor="middle"
                        font-family={FONT_DISPLAY}
                        font-weight="800"
                        font-size="168"
                        letter-spacing="-5"
                        fill={EMERALD_MINT}
                        opacity="0.14"
                    >"AYE, CAPTAIN!"</text>
                    <text
                        x={980.0 - watermark_drift * 0.45}
                        y="842"
                        text-anchor="middle"
                        font-family={FONT_DISPLAY}
                        font-weight="800"
                        font-size="168"
                        letter-spacing="-5"
                        fill={EMERALD_MINT}
                        opacity="0.11"
                    >"AYE, CAPTAIN!"</text>

                    // Pulsing sonar rings
                    {sonar}

                    // Scotty's lively studio card (uniform border, zero colored side bars!)
                    {camera_rig(
                        960.0,
                        468.0,
                        card_scale,
                        0.0,
                        0.0,
                        0.0,
                        fframes::svgr!(
                            <g>
                                {dark_card(440.0, 224.0, 1040.0, 488.0, 32.0, EMERALD_CARD, EMERALD_BORDER)}

                                // Avatar circle + Title + Accent tag + Live badge
                                <circle cx="516" cy="296" r="34" fill={EMERALD_MINT} />
                                <text
                                    x="516"
                                    y="305"
                                    text-anchor="middle"
                                    font-family={FONT_MONO}
                                    font-weight="700"
                                    font-size="24"
                                    fill={EMERALD_DEEP}
                                >"BE"</text>

                                <text x="572" y="294" font-family={FONT_DISPLAY} font-weight="800" font-size="34" fill={WHITE}>
                                    "Build Engineer"
                                </text>
                                <text x="572" y="326" font-family={FONT_MONO} font-weight="500" font-size="19" fill={EMERALD_PALE}>
                                    "Scottish Chief Engineer · studio_sct_scotty"
                                </text>

                                {status_pill(1260.0, 270.0, 174.0, 42.0, EMERALD_DEEP, EMERALD_MINT, EMERALD_MINT, "TESTS GREEN", Some(EMERALD_MINT), 17.0, true)}

                                // Quote
                                <text x="488" y="412" font-family={FONT_DISPLAY} font-weight="700" font-size="38" letter-spacing="-0.6" fill="#ECFDF5">
                                    "\"Aye Captain! All tests are green"
                                </text>
                                <text x="488" y="464" font-family={FONT_DISPLAY} font-weight="800" font-size="38" letter-spacing="-0.6" fill={EMERALD_MINT}>
                                    "and she's 50% faster!\""
                                </text>

                                // Vibrant Mint live waveform well
                                <rect x="488" y="504" width="944" height="114" rx="22" fill={EMERALD_DEEP} stroke={EMERALD_BORDER} stroke-width="1.4" />
                                {waveform_bars(516.0, 561.0, 46, 10.5, 9.0, 82.0, scotty_energy, t, EMERALD_MINT, 2.4)}

                                // Footer telemetry pills
                                {status_pill(488.0, 642.0, 198.0, 40.0, EMERALD_DEEP, EMERALD_BORDER, EMERALD_MINT, "+50% FASTER", None, 17.0, true)}
                                {status_pill(702.0, 642.0, 250.0, 40.0, EMERALD_DEEP, EMERALD_BORDER, EMERALD_PALE, "42 / 42 SUITES GREEN", None, 17.0, true)}
                            </g>
                        ),
                    )}

                    // Brief specular emerald flash on the exact sub_drop hard cut
                    <rect width="1920" height="1080" fill={EMERALD_MINT} opacity={impact_flash} />
                </g>
            );
        }

        if in_stack_finale {
            let ft = t - 10.10;
            let stack_s = spring_snap(ft, 0.0);
            let stack_ty = lerp_unclamped(26.0, 0.0, stack_s);

            // Tactile "Deploy now" button depression + concentric cobalt ripple
            let press_down = progress(ft, 1.12, 1.26) * (1.0 - progress(ft, 1.38, 1.60));
            let btn_scale = 1.0 - 0.06 * press_down;
            let btn_dy = 4.0 * press_down;
            let deployed = ft >= 1.32;

            let rip1_p = progress(ft, 1.18, 2.05);
            let rip1_r = (32.0 + ease_out_cubic(rip1_p) * 145.0).max(2.0);
            let rip1_op = if ft >= 1.18 && ft <= 2.10 {
                (1.0 - rip1_p) * 0.58
            } else {
                0.0
            };
            let rip2_p = progress(ft, 1.34, 2.25);
            let rip2_r = (32.0 + ease_out_cubic(rip2_p) * 165.0).max(2.0);
            let rip2_op = if ft >= 1.34 && ft <= 2.30 {
                (1.0 - rip2_p) * 0.42
            } else {
                0.0
            };

            let link_s = spring_pop(ft, 2.05);
            let link_op = ease_out_cubic(progress(ft, 2.02, 2.24));
            let link_scale = lerp_unclamped(0.76, 1.0, link_s);

            let claude_pill = if deployed {
                status_pill(1248.0, 148.0, 172.0, 40.0, EMERALD_TINT_LIGHT, EMERALD_BORDER_LIGHT, EMERALD_DARK_TEXT, "DEPLOYING ✓", Some(EMERALD_DARK_TEXT), 17.0, true)
            } else {
                status_pill(1288.0, 148.0, 132.0, 40.0, COBALT_TINT_LIGHT, COBALT_BORDER_LIGHT, COBALT_ELECTRIC, "WAITING", Some(COBALT_ELECTRIC), 17.0, true)
            };

            let calm_energy = (0.22 + 0.10 * (ft * 3.5).sin().abs() + 0.08 * pulse).clamp(0.08, 1.0);

            return fframes::svgr!(
                <g>
                    // Crisp Studio Light Porcelain (#F4F3EE)
                    <rect width="1920" height="1080" fill={PORCELAIN_2} />
                    <rect width="1920" height="1080" fill="url(#vi_porcelain_lit)" />

                    // Minimal editorial top header
                    <text x="460" y="84" font-family={FONT_MONO} font-weight="700" font-size="18" letter-spacing="2.2" fill={INK_DARK_MUTED}>
                        "VOXLOOP · MULTI-AGENT TRAY"
                    </text>

                    <g transform={Transform::translate(0.0, stack_ty)}>
                        // CARD 1: Main Claude (Porcelain Light, clean uniform border, ZERO colored side bars)
                        {light_card(460.0, 114.0, 1000.0, 442.0, 30.0)}
                        {brand_logo(502.0, 144.0, 48.0, false)}
                        <text x="568" y="174" font-family={FONT_DISPLAY} font-weight="800" font-size="30" fill={INK_DARK}>
                            "Main Claude"
                        </text>
                        {status_pill(772.0, 148.0, 150.0, 36.0, PORCELAIN_WELL, LIGHT_BORDER_STRONG, INK_DARK_MUTED, "billing-api", None, 16.0, true)}
                        {claude_pill}

                        <text x="502" y="246" font-family={FONT_SANS} font-weight="600" font-size="28.5" letter-spacing="-0.3" fill={INK_DARK}>
                            "\"Staging migration passed across 42 tables. Ready to deploy?\""
                        </text>

                        // Calm porcelain acoustic ribbon
                        <rect x="502" y="280" width="916" height="84" rx="18" fill="#F5F7FC" stroke="#DCE3F2" stroke-width="1.2" />
                        {waveform_bars(528.0, 322.0, 46, 10.0, 9.0, 56.0, calm_energy, t, COBALT_ELECTRIC, 0.8)}

                        // Concentric cobalt click ripples centered on Deploy now button (616, 438)
                        <circle cx="616" cy="438" r={rip1_r} fill="none" stroke={COBALT_ELECTRIC} stroke-width="3" opacity={rip1_op} />
                        <circle cx="616" cy="438" r={rip2_r} fill="none" stroke={COBALT_LIGHT} stroke-width="2" opacity={rip2_op} />

                        // Tactile "Deploy now" primary pill
                        {camera_rig(
                            616.0,
                            438.0,
                            btn_scale,
                            0.0,
                            0.0,
                            btn_dy,
                            fframes::svgr!(
                                <g>
                                    <rect x="502" y="406" width="228" height="64" rx="32" fill={COBALT_ELECTRIC} />
                                    <text
                                        x="616"
                                        y="446"
                                        text-anchor="middle"
                                        font-family={FONT_SANS}
                                        font-weight="700"
                                        font-size="22"
                                        fill={WHITE}
                                    >{if deployed { "Deployed ✓" } else { "Deploy now" }}</text>
                                </g>
                            ),
                        )}

                        // Secondary "Hold off" pill
                        <rect x="750" y="406" width="174" height="64" rx="32" fill={WHITE} stroke={LIGHT_BORDER_STRONG} stroke-width="1.6" />
                        <text x="837" y="446" text-anchor="middle" font-family={FONT_SANS} font-weight="600" font-size="22" fill={INK_DARK_MUTED}>
                            "Hold off"
                        </text>

                        // Clickable link pill "↗ Open Migration Report"
                        <g opacity={link_op}>
                            {camera_rig(
                                1142.0,
                                438.0,
                                link_scale,
                                0.0,
                                0.0,
                                0.0,
                                fframes::svgr!(
                                    <g>
                                        <rect x="944" y="406" width="396" height="64" rx="32" fill={EMERALD_TINT_LIGHT} stroke={EMERALD_BORDER_LIGHT} stroke-width="1.8" />
                                        <text
                                            x="1142"
                                            y="446"
                                            text-anchor="middle"
                                            font-family={FONT_SANS}
                                            font-weight="700"
                                            font-size="22"
                                            fill={EMERALD_DARK_TEXT}
                                        >"↗ Open Migration Report"</text>
                                    </g>
                                ),
                            )}
                        </g>

                        // CARD 2: Build Engineer Scotty delivered cleanly right below
                        {light_card(460.0, 584.0, 1000.0, 212.0, 28.0)}
                        <circle cx="526" cy="650" r="28" fill={EMERALD_TINT_LIGHT} stroke={EMERALD_BORDER_LIGHT} stroke-width="1.5" />
                        <text x="526" y="658" text-anchor="middle" font-family={FONT_MONO} font-weight="700" font-size="20" fill={EMERALD_DARK_TEXT}>
                            "BE"
                        </text>
                        <text x="572" y="648" font-family={FONT_DISPLAY} font-weight="800" font-size="28" fill={INK_DARK}>
                            "Build Engineer"
                        </text>
                        {status_pill(792.0, 624.0, 162.0, 34.0, PORCELAIN_WELL, LIGHT_BORDER_STRONG, INK_DARK_MUTED, "Scottish · SCT", None, 15.0, true)}
                        {status_pill(1252.0, 624.0, 166.0, 36.0, EMERALD_TINT_LIGHT, EMERALD_BORDER_LIGHT, EMERALD_DARK_TEXT, "TESTS GREEN", Some(EMERALD_DARK_TEXT), 16.0, true)}

                        <text x="502" y="732" font-family={FONT_SANS} font-weight="500" font-size="28" fill={INK_DARK}>
                            "\"Aye Captain! All tests are green and she's 50% faster!\""
                        </text>
                    </g>
                </g>
            );
        }

        // ACT A (0.00 .. 6.12s): Macro Camera Zoom (1.55x, -1.8deg) -> Pull-back (1.05x, 0deg)
        let pull_p = ease_in_out_cubic(progress(t, 2.35, 4.75));
        let cam_scale = lerp(1.55, 1.05, pull_p);
        let cam_rot = lerp(-1.8, 0.0, pull_p);
        let cam_pan_y = lerp(46.0, 0.0, pull_p);

        let claude_energy = (if t >= S2_INTRO_AT && t < S2_CLAUDE_AT {
            speech_energy(t, S2_INTRO_AT, S2_INTRO_AT + DUR_S2_INTRO) * 0.78
        } else {
            speech_energy(t, S2_CLAUDE_AT, S2_CLAUDE_AT + DUR_S2_CLAUDE)
        } + 0.08 * pulse)
            .clamp(0.08, 1.0);

        let report_pop_op = ease_out_cubic(progress(t, 4.05, 4.45));
        let report_pop_s = spring_pop(t, 4.05);

        fframes::svgr!(
            <g opacity={enter_op}>
                // Studio Light Porcelain (#F4F3EE)
                <rect width="1920" height="1080" fill={PORCELAIN_2} />
                <rect width="1920" height="1080" fill="url(#vi_porcelain_lit)" />

                <g opacity={ease_out_cubic(progress(t, 3.25, 4.25))}>
                    <text x="480" y="138" font-family={FONT_MONO} font-weight="700" font-size="18" letter-spacing="2.2" fill={INK_DARK_MUTED}>
                        "VOXLOOP · LIVE TRAY POPOVER"
                    </text>
                </g>

                {camera_rig(
                    960.0,
                    448.0,
                    cam_scale,
                    cam_rot,
                    0.0,
                    cam_pan_y,
                    fframes::svgr!(
                        <g>
                            {light_card(480.0, 198.0, 960.0, 494.0, 32.0)}

                            {brand_logo(524.0, 236.0, 52.0, false)}
                            <text x="594" y="268" font-family={FONT_DISPLAY} font-weight="800" font-size="32" fill={INK_DARK}>
                                "Main Claude"
                            </text>
                            {status_pill(808.0, 242.0, 152.0, 36.0, PORCELAIN_WELL, LIGHT_BORDER_STRONG, INK_DARK_MUTED, "billing-api", None, 16.0, true)}
                            {status_pill(1254.0, 240.0, 144.0, 40.0, COBALT_TINT_LIGHT, COBALT_BORDER_LIGHT, COBALT_ELECTRIC, "SPEAKING", Some(COBALT_ELECTRIC), 17.0, true)}

                            <text x="524" y="352" font-family={FONT_SANS} font-weight="600" font-size="34" letter-spacing="-0.4" fill={INK_DARK}>
                                "\"Staging migration passed across 42 tables."
                            </text>
                            <text x="524" y="398" font-family={FONT_SANS} font-weight="600" font-size="34" letter-spacing="-0.4" fill={INK_DARK}>
                                "Ready to deploy?\""
                            </text>

                            <rect x="524" y="432" width="872" height="108" rx="22" fill="#F4F7FE" stroke="#D5E0FB" stroke-width="1.4" />
                            {waveform_bars(552.0, 486.0, 44, 10.0, 9.0, 78.0, claude_energy, t, COBALT_ELECTRIC, 0.4)}

                            <rect x="524" y="576" width="224" height="62" rx="31" fill={COBALT_ELECTRIC} />
                            <text x="636" y="615" text-anchor="middle" font-family={FONT_SANS} font-weight="700" font-size="22" fill={WHITE}>
                                "Deploy now"
                            </text>

                            <rect x="766" y="576" width="168" height="62" rx="31" fill={WHITE} stroke={LIGHT_BORDER_STRONG} stroke-width="1.6" />
                            <text x="850" y="615" text-anchor="middle" font-family={FONT_SANS} font-weight="600" font-size="22" fill={INK_DARK_MUTED}>
                                "Hold off"
                            </text>

                            <g opacity={report_pop_op}>
                                {camera_rig(
                                    1150.0,
                                    607.0,
                                    lerp_unclamped(0.84, 1.0, report_pop_s),
                                    0.0,
                                    0.0,
                                    0.0,
                                    fframes::svgr!(
                                        <g>
                                            <rect x="952" y="576" width="396" height="62" rx="31" fill={EMERALD_TINT_LIGHT} stroke={EMERALD_BORDER_LIGHT} stroke-width="1.6" />
                                            <text x="1150" y="615" text-anchor="middle" font-family={FONT_SANS} font-weight="700" font-size="21" fill={EMERALD_DARK_TEXT}>
                                                "↗ Open Migration Report"
                                            </text>
                                        </g>
                                    ),
                                )}
                            </g>
                        </g>
                    ),
                )}
            </g>
        )
    }
}

// ============================================================================
// SCENE 3: TACTILE HARDWARE COMMERCIAL SHOT & SMART ROUTING (20.13 .. 32.10s)
// ============================================================================

pub struct PttRoutingScene {
    spotlight: Shader,
}

impl std::fmt::Debug for PttRoutingScene {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PttRoutingScene").finish()
    }
}

impl PttRoutingScene {
    pub fn new() -> Self {
        Self {
            spotlight: Shader::sksl(SHADER_PTT_SPOTLIGHT),
        }
    }
}

impl Scene for PttRoutingScene {
    fn duration(&self) -> Duration<'_> {
        Duration::Seconds(S3_DUR)
    }

    fn overlap(&self) -> Overlap {
        Overlap::Previous(OVERLAP)
    }

    fn audio(&self) -> AudioMap<'_> {
        AudioMap::from([
            AudioTrack::new("s3_narr1.wav", Second(S3_NARR1_AT)..Eof).voice(),
            AudioTrack::new("ptt_engage.wav", Second(S3_PTT_ON_AT)..Eof).gain_db(-5.5),
            AudioTrack::new("s3_user.wav", Second(S3_USER_AT)..Eof).voice(),
            AudioTrack::new("ptt_release.wav", Second(S3_PTT_OFF_AT)..Eof).gain_db(-6.0),
            AudioTrack::new("aperture_whoosh.wav", Second(S3_CLEANUP_WHOOSH_AT)..Eof).gain_db(-9.5),
            AudioTrack::new("s3_narr2.wav", Second(S3_NARR2_AT)..Eof).voice(),
            AudioTrack::new("glass_swell.wav", Second(S3_LOCK_AT)..Eof).gain_db(-8.5),
        ])
    }

    fn render_frame<'a>(&'a self, frame: Frame, _ctx: &FFramesContext<'a, '_>) -> Svgr<'a> {
        let t = frame.seconds();
        let global_t = S3_GLOBAL_START + t;
        let pulse = beat_pulse(global_t);

        // Crisp upward obsidian curtain wipe across overlap (0.0 .. 0.34s)
        let wipe_p = ease_out_cubic(progress(t, 0.0, OVERLAP));
        let curtain_y = lerp(1080.0, 0.0, wipe_p);
        let curtain_h = (1080.0 - curtain_y).max(2.0);

        // Keycap physical depression (14px down on keydown, crisp spring release on keyup)
        let press_in = spring_snap(t, S3_PTT_ON_AT);
        let press_out = ease_out_cubic(progress(t, S3_PTT_OFF_AT, S3_PTT_OFF_AT + 0.16));
        let tx_amount = (press_in.min(1.0) * (1.0 - press_out)).clamp(0.0, 1.0);
        let press_px = 14.0 * tx_amount;
        let is_tx = tx_amount > 0.35;

        // Camera smoothly slides hardware keycap left at t = 6.00..6.95s
        let slide_p = ease_in_out_cubic(progress(t, 6.00, 6.95));
        let key_cx = lerp(960.0, 326.0, slide_p);
        let key_cy = lerp(496.0, 492.0, slide_p);
        let key_scale = lerp(1.0, 0.72, slide_p) * (1.0 + 0.012 * pulse * (1.0 - slide_p * 0.5));

        let route_glow = ease_out_cubic(progress(t, 7.60, 10.30));
        let focus_x = lerp(0.50, 0.19, slide_p);

        // GPU SkSL Spotlight backdrop (beat-reactive keycap aura!)
        let bg_layer = self.spotlight.draw(
            &frame,
            ShaderUniforms::new()
                .float("uTime", t)
                .float("uTx", tx_amount)
                .float("uRoute", route_glow)
                .float("uFocusX", focus_x)
                .float("uBeat", pulse),
        );

        // Expanding Coral-Red (#F43F5E) acoustic shockwave rings when RightAlt is depressed
        let mut shockwaves = Vec::with_capacity(3);
        if tx_amount > 0.05 {
            for i in 0..3 {
                let rp = (((t - S3_PTT_ON_AT).max(0.0) * 1.15 + (i as f32) * 0.33) % 1.0).clamp(0.0, 1.0);
                let r = (180.0 + rp * 340.0).max(2.0);
                let op = (1.0 - rp) * (0.52 + 0.14 * pulse) * tx_amount;
                shockwaves.push(fframes::svgr!(
                    <circle cx={key_cx} cy={key_cy} r={r} fill="none" stroke={CORAL_POP} stroke-width="2.8" opacity={op} />
                ));
            }
        }

        let hero_head_op = (1.0 - progress(t, 5.85, 6.45)).clamp(0.0, 1.0);
        let mic_energy = (speech_energy(t, S3_USER_AT, S3_USER_AT + DUR_S3_USER) + 0.08 * pulse).clamp(0.08, 1.0);
        let live_quote_op = ease_out_cubic(progress(t, 3.65, 4.10)) * (1.0 - progress(t, 5.90, 6.35));

        let right_op = ease_out_cubic(progress(t, 6.20, 6.72));
        let strike_w = (108.0 * ease_out_cubic(progress(t, 6.65, 7.18))).max(1.0);
        let show_strike = t >= 6.64 && t < 7.62;
        let collapse_p = spring_snap(t, 7.26);
        let uh_op = (1.0 - progress(t, 7.24, 7.58)).clamp(0.0, 1.0);
        let cleaned_done = t >= 7.36;
        let main_line_x = lerp_unclamped(764.0, 636.0, collapse_p);

        let beam_p = ease_in_out_cubic(progress(t, 8.15, 10.12));
        let beam_len = 224.0_f32;
        let beam_dash_offset = beam_len * (1.0 - beam_p);
        let routed_locked = t >= S3_LOCK_AT;
        let lock_pop = spring_pop(t, S3_LOCK_AT);

        let u = beam_p;
        let inv = 1.0 - u;
        let pkt_x = inv * inv * inv * 918.0
            + 3.0 * inv * inv * u * 1018.0
            + 3.0 * inv * u * u * 1030.0
            + u * u * u * 1126.0;
        let pkt_y = inv * inv * inv * 568.0
            + 3.0 * inv * inv * u * 568.0
            + 3.0 * inv * u * u * 520.0
            + u * u * u * 520.0;
        let pkt_op = if beam_p > 0.02 && beam_p < 0.99 { 1.0 } else { 0.0 };

        let keycap_skirt = if is_tx { "url(#vi_keycap_tx)" } else { "url(#vi_keycap_idle)" };
        let keycap_top = if is_tx { "url(#vi_keycap_top_tx)" } else { "url(#vi_keycap_top_idle)" };
        let keycap_rim = if is_tx { "#FDA4AF" } else { "#475569" };
        let led_color = if is_tx { "#FFE4E6" } else { COBALT_LIGHT };

        let ptt_badge = if is_tx {
            status_pill(864.0, 182.0, 192.0, 44.0, CORAL_SOFT_DARK, CORAL_POP, "#FDA4AF", "TRANSMITTING", Some(CORAL_POP), 18.0, true)
        } else {
            status_pill(864.0, 182.0, 192.0, 44.0, COBALT_SOFT_DARK, COBALT_LIGHT, COBALT_LIGHT, "PUSH TO TALK", Some(COBALT_LIGHT), 18.0, true)
        };

        let parakeet_badge = if cleaned_done {
            status_pill(636.0, 128.0, 294.0, 42.0, EMERALD_SOFT_DARK, EMERALD_MINT, EMERALD_MINT, "PARAKEET V3 · CLEANED ✓", Some(EMERALD_MINT), 17.0, true)
        } else {
            status_pill(636.0, 128.0, 344.0, 42.0, CORAL_SOFT_DARK, CORAL_POP, "#FDA4AF", "PARAKEET V3 · FILLER CLEANUP", Some(CORAL_POP), 17.0, true)
        };

        let claude_stroke = if routed_locked { EMERALD_MINT } else { DARK_BORDER_STRONG };
        let claude_pill = if routed_locked {
            status_pill(1594.0, 474.0, 162.0, 38.0, EMERALD_SOFT_DARK, EMERALD_MINT, EMERALD_MINT, "UNBLOCKED ✓", Some(EMERALD_MINT), 16.0, true)
        } else {
            status_pill(1632.0, 474.0, 124.0, 38.0, AMBER_SOFT_DARK, AMBER_POP, AMBER_POP, "WAITING", Some(AMBER_POP), 16.0, true)
        };
        let scotty_dim = lerp(1.0, 0.36, ease_out_cubic(progress(t, 8.20, 9.15)));

        // Dramatic pre-gear-shift tension pulse & diagonal shutter charge (11.15..11.65s -> right into Act 4!)
        let pre_shift = ease_in_cubic(progress(t, 11.15, 11.65));
        let pre_shift_line = if pre_shift > 0.01 {
            let lx = lerp(1920.0, 1620.0, pre_shift);
            Some(fframes::svgr!(
                <g opacity={pre_shift * 0.85}>
                    <polygon
                        points={format!("{:.1},0 1920,0 1920,1080 {:.1},1080", lx, (lx - 260.0).max(0.0))}
                        fill={COBALT_ELECTRIC}
                        opacity="0.24"
                    />
                    <line
                        x1={lx}
                        y1="0"
                        x2={(lx - 260.0).max(0.0)}
                        y2="1080"
                        stroke={COBALT_CYAN}
                        stroke-width="4"
                    />
                </g>
            ))
        } else {
            None
        };

        let keycap_group = camera_rig(
            key_cx,
            key_cy,
            key_scale,
            0.0,
            0.0,
            0.0,
            fframes::svgr!(
                <g transform={Transform::translate(key_cx, key_cy)}>
                    <rect x="-266" y="-146" width="532" height="332" rx="46" fill="#020308" opacity="0.72" />
                    <rect x="-266" y="-166" width="532" height="332" rx="44" fill="#101521" stroke="#28334A" stroke-width="2" />
                    <rect x="-248" y="-148" width="496" height="296" rx="34" fill="#06080E" stroke="#1A2233" stroke-width="1.4" />

                    <rect
                        x="-240"
                        y={-122.0 + press_px * 0.4}
                        width="480"
                        height="274"
                        rx="30"
                        fill="#020307"
                        opacity={lerp(0.82, 0.35, tx_amount)}
                    />

                    <g transform={Transform::translate(0.0, press_px)}>
                        <rect x="-240" y="-140" width="480" height="276" rx="30" fill={keycap_skirt} stroke={keycap_rim} stroke-opacity="0.48" stroke-width="1.8" />
                        <rect x="-218" y="-126" width="436" height="224" rx="24" fill={keycap_top} stroke={WHITE} stroke-opacity="0.16" stroke-width="1.4" />
                        <line x1="-186" y1="-124" x2="186" y2="-124" stroke={WHITE} stroke-opacity="0.28" stroke-width="2" stroke-linecap="round" />

                        <text
                            x="-182"
                            y="-42"
                            font-family={FONT_MONO}
                            font-weight="700"
                            font-size="54"
                            letter-spacing="-1.5"
                            fill={WHITE}
                        >"RightAlt"</text>

                        <rect x="-182" y="48" width="76" height="9" rx="4.5" fill={led_color} />

                        <text
                            x="184"
                            y="60"
                            text-anchor="end"
                            font-family={FONT_MONO}
                            font-weight="700"
                            font-size="18"
                            letter-spacing="1.6"
                            fill={if is_tx { "#FFE4E6" } else { INK_LIGHT_MUTED }}
                        >{if is_tx { "MIC ACTIVE" } else { "HOLD TO TALK" }}</text>
                    </g>
                </g>
            ),
        );

        let strike_el = if show_strike {
            Some(fframes::svgr!(
                <rect x="634" y="254" width={strike_w} height="5" rx="2.5" fill={CORAL_POP} opacity={uh_op} />
            ))
        } else {
            None
        };

        let uh_el = if uh_op > 0.01 {
            Some(fframes::svgr!(
                <text
                    x="636"
                    y="272"
                    font-family={FONT_DISPLAY}
                    font-weight="800"
                    font-size="62"
                    letter-spacing="-1.5"
                    fill="#FB7185"
                    opacity={uh_op}
                >"Uh,"</text>
            ))
        } else {
            None
        };

        let lock_ring = if routed_locked {
            let rp = progress(t, S3_LOCK_AT, S3_LOCK_AT + 0.75);
            let op = (1.0 - rp) * 0.55;
            Some(fframes::svgr!(
                <rect
                    x={1126.0 - rp * 18.0}
                    y={446.0 - rp * 18.0}
                    width={654.0 + rp * 36.0}
                    height={158.0 + rp * 36.0}
                    rx={26.0 + rp * 10.0}
                    fill="none"
                    stroke={EMERALD_MINT}
                    stroke-width="3"
                    opacity={op}
                />
            ))
        } else {
            None
        };

        fframes::svgr!(
            <g>
                <defs>
                    <clipPath id="s3_curtain_clip">
                        <rect x="0" y={curtain_y} width="1920" height={curtain_h} />
                    </clipPath>
                </defs>
                <g clip-path="url(#s3_curtain_clip)">
                    <image href={bg_layer.href()} x="0" y="0" width="1920" height="1080" />

                    {shockwaves}

                    <g opacity={hero_head_op}>
                        <text
                            x="960"
                            y="140"
                            text-anchor="middle"
                            font-family={FONT_DISPLAY}
                            font-weight="800"
                            font-size="74"
                            letter-spacing="-2.5"
                            fill={WHITE}
                        >"Hold RightAlt. Speak naturally."</text>
                        {ptt_badge}
                    </g>

                    {keycap_group}

                    <g opacity={live_quote_op}>
                        {waveform_bars(696.0, 742.0, 32, 8.0, 9.0, 54.0, mic_energy, t, CORAL_POP, 1.3)}
                        <text
                            x="960"
                            y="822"
                            text-anchor="middle"
                            font-family={FONT_DISPLAY}
                            font-weight="700"
                            font-size="40"
                            fill={INK_LIGHT}
                        >"\"Uh, go ahead and deploy staging now.\""</text>
                    </g>

                    <g opacity={right_op}>
                        {parakeet_badge}

                        {uh_el}
                        {strike_el}
                        <text
                            x={main_line_x}
                            y="272"
                            font-family={FONT_DISPLAY}
                            font-weight="800"
                            font-size="62"
                            letter-spacing="-1.6"
                            fill={WHITE}
                        >{if cleaned_done { "\"Go ahead and" } else { "go ahead and" }}</text>
                        <text
                            x="636"
                            y="348"
                            font-family={FONT_DISPLAY}
                            font-weight="800"
                            font-size="62"
                            letter-spacing="-1.6"
                            fill={WHITE}
                        >"deploy staging now.\""</text>

                        {dark_card(636.0, 526.0, 282.0, 84.0, 42.0, DARK_SURFACE, COBALT_LIGHT)}
                        <circle cx="674" cy="568" r="8" fill={COBALT_LIGHT} />
                        <text x="698" y="576" font-family={FONT_MONO} font-weight="700" font-size="22" letter-spacing="0.8" fill={WHITE}>
                            "SMART ROUTE"
                        </text>

                        <path
                            d="M 918 568 C 1018 568, 1030 520, 1126 520"
                            fill="none"
                            stroke="#1E293B"
                            stroke-width="4"
                        />
                        <path
                            d="M 918 568 C 1018 568, 1030 520, 1126 520"
                            fill="none"
                            stroke="url(#vi_route_beam)"
                            stroke-width="6"
                            stroke-linecap="round"
                            stroke-dasharray="224"
                            stroke-dashoffset={beam_dash_offset}
                        />
                        <path
                            d="M 918 568 C 1018 568, 1030 698, 1126 698"
                            fill="none"
                            stroke="#1E293B"
                            stroke-width="2.5"
                            stroke-dasharray="8 8"
                            opacity="0.55"
                        />

                        <circle cx={pkt_x} cy={pkt_y} r="16" fill={COBALT_LIGHT} opacity={pkt_op * 0.35} />
                        <circle cx={pkt_x} cy={pkt_y} r="7.5" fill={WHITE} opacity={pkt_op} />

                        {lock_ring}
                        {camera_rig(
                            1453.0,
                            525.0,
                            if routed_locked { lerp_unclamped(1.03, 1.0, lock_pop) } else { 1.0 },
                            0.0,
                            0.0,
                            0.0,
                            fframes::svgr!(
                                <g>
                                    {dark_card(1126.0, 446.0, 654.0, 158.0, 26.0, DARK_SURFACE, claude_stroke)}
                                    {brand_logo(1158.0, 474.0, 46.0, false)}
                                    <text x="1220" y="504" font-family={FONT_DISPLAY} font-weight="800" font-size="30" fill={WHITE}>
                                        "Main Claude"
                                    </text>
                                    <text x="1220" y="534" font-family={FONT_MONO} font-weight="500" font-size="18" fill={INK_LIGHT_MUTED}>
                                        "billing-api · staging deploy"
                                    </text>
                                    {claude_pill}
                                    <text x="1158" y="578" font-family={FONT_SANS} font-weight="500" font-size="22" fill={if routed_locked { EMERALD_PALE } else { INK_LIGHT_MUTED }}>
                                        {if routed_locked { "Delivered: \"Go ahead and deploy staging now.\"" } else { "Awaiting confirmation on 42 tables..." }}
                                    </text>
                                </g>
                            ),
                        )}

                        <g opacity={scotty_dim}>
                            {dark_card(1126.0, 632.0, 654.0, 132.0, 24.0, DARK_SURFACE, DARK_BORDER)}
                            <circle cx="1181" cy="698" r="24" fill={EMERALD_SOFT_DARK} stroke={EMERALD_BORDER} stroke-width="1.4" />
                            <text x="1181" y="705" text-anchor="middle" font-family={FONT_MONO} font-weight="700" font-size="17" fill={EMERALD_MINT}>
                                "BE"
                            </text>
                            <text x="1220" y="692" font-family={FONT_DISPLAY} font-weight="700" font-size="26" fill={WHITE}>
                                "Build Engineer"
                            </text>
                            <text x="1220" y="724" font-family={FONT_MONO} font-weight="500" font-size="18" fill={INK_LIGHT_MUTED}>
                                "ci-runner · no pending question"
                            </text>
                        </g>
                    </g>

                    // Pre-gear-shift diagonal charge blade leading into Scene 4's 120 BPM drop
                    {pre_shift_line}
                </g>
            </g>
        )
    }
}
