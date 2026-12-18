use fframes::{
    AudioMap, AudioTimestamp::*, AudioTrack, Duration, FFramesContext, Frame, Rotate, Scale, Scene,
    Svgr, Transform,
};

use crate::{FONT_DISPLAY, FONT_MONO, FONT_SANS};

use super::theme::*;

#[derive(Debug)]
pub struct Ch1ArchScene;

impl Scene for Ch1ArchScene {
    fn name(&self) -> &'static str {
        "Ch1HowItHelps"
    }

    fn duration(&self) -> Duration<'_> {
        Duration::Seconds(CH1_DUR)
    }

    fn audio(&self) -> AudioMap<'_> {
        // Measured duration: ch1_arch.wav (uk_london_male) = 18.186s (0.35..18.536)
        AudioMap::from([
            AudioTrack::new("chime.wav", Second(0.05)..Eof).gain_db(-12.5),
            AudioTrack::new("ch1_arch.wav", Second(0.35)..Eof)
                .gain_db(-1.5)
                .voice(),
            AudioTrack::new("pop.wav", Second(5.75)..Eof).gain_db(-15.0),
            AudioTrack::new("pop.wav", Second(9.75)..Eof).gain_db(-15.0),
            AudioTrack::new("pop.wav", Second(13.45)..Eof).gain_db(-15.0),
        ])
    }

    fn render_frame<'a>(&'a self, frame: Frame, _ctx: &FFramesContext<'a, '_>) -> Svgr<'a> {
        let t = frame.seconds();
        let fade = scene_fade(t, CH1_DUR, true, false);

        // Narrative choreography synced to ch1_arch.wav (uk_london_male, 18.186s):
        // 0.00..5.75s: Warm Porcelain Studio — Giant 130px "Six agents. One voice stream."
        //              + 6 noisy overlapping agent chat bubbles clamoring below.
        // 5.75..9.60s: Bubbles collapse into the glowing central VoxLoop Orb with calm waves!
        // 9.60..10.45s: Circular Cobalt Aperture Wipe expands from the orb into Deep Navy Architecture!
        // 10.45..19.5s: Crisp curved architectural flow: Agents -> Private Local Server -> Tray & Earbuds.
        let collapse_p = ease_in_out(t, 5.50, 0.95);
        let orb_in = spring_out(t, 5.80, 0.70);
        let aperture_p = ease_in_out(t, 9.60, 0.85);
        let aperture_r = lerp(1.0, 1420.0, aperture_p).max(1.0);

        let show_act_a = aperture_p < 0.995;
        let show_act_b = aperture_p > 0.005;

        // ── Act A: Warm Porcelain Studio + Kinetic Headline + Collapsing Bubbles ──
        let act_a = if show_act_a {
            let line1_p = ease_out(t, -0.35, 0.45); // already strong on frame 0
            let line2_p = ease_out(t, -0.10, 0.55); // already visible on frame 0 hook!
            let headline_lift = lerp(0.0, -26.0, collapse_p);

            // 6 chaotic agent notification bubbles that bob slightly then collapse into (960, 670)
            let noisy_bubbles: [(&str, &str, &str, f32, f32, f32, &str, &str); 6] = [
                ("Main Claude", "\"Deploy v2 now?\"", "WAITING", 210.0, 540.0, -3.5, AMBER, AMBER_LIGHT_TINT),
                ("billing-api", "\"2 staging tests failed\"", "BLOCKED", 575.0, 610.0, 2.4, CORAL_DARK, CORAL_LIGHT_TINT),
                ("mobile-app", "\"Schema ready — review?\"", "QUESTION", 1040.0, 535.0, -2.2, ELECTRIC_COBALT, COBALT_LIGHT_TINT),
                ("ops-runner", "\"Canary build green\"", "UPDATE", 1370.0, 615.0, 3.2, EMERALD_DARK, EMERALD_LIGHT_TINT),
                ("web-ui", "\"PR #88 needs sign-off\"", "WAITING", 355.0, 745.0, 2.8, VIOLET, VIOLET_LIGHT_TINT),
                ("db-migrate", "\"Approve prod migration?\"", "BLOCKED", 1185.0, 755.0, -3.0, CORAL_DARK, CORAL_LIGHT_TINT),
            ];

            let bubble_nodes: Vec<Svgr<'a>> = noisy_bubbles
                .iter()
                .enumerate()
                .map(|(i, (name, msg, tag, bx, by, rot, accent, tint))| {
                    let fi = i as f32;
                    let enter = ease_out(t, -0.30 + fi * 0.05, 0.42);
                    let bob = ((t * 2.6 + fi * 1.4).sin() * 5.0) * (1.0 - collapse_p);
                    let target_x = 960.0 - 160.0;
                    let target_y = 670.0 - 48.0;
                    let cur_x = lerp(*bx, target_x, collapse_p);
                    let cur_y = lerp(*by + bob, target_y, collapse_p);
                    let cur_scale = lerp(1.0, 0.22, collapse_p);
                    let cur_rot = lerp(*rot, 0.0, collapse_p);
                    let alpha = (enter * (1.0 - ease_in(t, 6.00, 0.42))).clamp(0.0, 1.0);
                    let ping_r = 5.5 + ((t * 4.5 + fi).sin() * 0.5 + 0.5) * 3.5;

                    let cs = f64::from(cur_scale);
                    let tr = Transform {
                        translate_x: f64::from(cur_x) + 160.0 * (1.0 - cs),
                        translate_y: f64::from(cur_y) + 48.0 * (1.0 - cs),
                        scale: Scale { x: cs, y: cs },
                        rotate: Rotate {
                            angle: f64::from(cur_rot),
                            origin: Some((160.0, 48.0)),
                        },
                        ..Default::default()
                    };

                    fframes::svgr!(
                        <g transform={tr} opacity={alpha}>
                            <rect x="6" y="10" width="330" height="96" rx="18" fill={LIGHT_SHADOW} opacity="0.09" />
                            <rect
                                x="0" y="0" width="330" height="96" rx="18"
                                fill={LIGHT_SURFACE} stroke={LIGHT_BORDER} stroke-width="1.3"
                            />
                            <circle cx="24" cy="30" r={ping_r} fill={*accent} opacity="0.22" />
                            <circle cx="24" cy="30" r="5" fill={*accent} />
                            <text x="42" y="37" font-family={FONT_DISPLAY} font-size="21" font-weight="700" fill={LIGHT_INK}>
                                {*name}
                            </text>
                            <rect x="218" y="15" width="96" height="26" rx="13" fill={*tint} stroke={*accent} stroke-width="1" />
                            <text x="266" y="33" text-anchor="middle" font-family={FONT_MONO} font-size="12" font-weight="700" fill={*accent}>
                                {*tag}
                            </text>
                            <text x="24" y="72" font-family={FONT_SANS} font-size="18" font-weight="500" fill={LIGHT_INK_SEC}>
                                {*msg}
                            </text>
                        </g>
                    )
                })
                .collect();

            // Calm VoxLoop Orb emerging at (960, 670) as bubbles collapse
            let orb_scale = lerp(0.45, 1.0, orb_in).max(0.05);
            let orb_alpha = ease_out(t, 5.70, 0.35);
            let wave1_r = (98.0 + ((t - 5.75).max(0.0) * 58.0) % 150.0).max(1.0);
            let wave1_a = (1.0 - (wave1_r - 98.0) / 150.0).clamp(0.0, 1.0) * 0.42 * orb_alpha;
            let wave2_r = (98.0 + ((t - 5.75 + 1.25).max(0.0) * 58.0) % 150.0).max(1.0);
            let wave2_a = (1.0 - (wave2_r - 98.0) / 150.0).clamp(0.0, 1.0) * 0.42 * orb_alpha;
            let sub_pill_p = ease_out(t, 6.45, 0.45);

            fframes::svgr!(
                <g>
                    // Warm Porcelain Studio backdrop
                    <rect width="1920" height="1080" fill={LIGHT_BG} />
                    <circle cx="960" cy="480" r="680" fill="#FFFFFF" opacity="0.72" />
                    <circle cx="960" cy="670" r="360" fill={ELECTRIC_COBALT} opacity={0.05 + 0.06 * orb_alpha} />

                    // Chapter eyebrow tag & adaptive narrator voice pill
                    <g opacity={line1_p}>
                        <rect x="80" y="98" width="234" height="34" rx="17" fill={COBALT_LIGHT_TINT} stroke={COBALT_LIGHT_BORDER} stroke-width="1" />
                        <text x="197" y="121" text-anchor="middle" font-family={FONT_MONO} font-size="14" font-weight="700" letter-spacing="1" fill={ELECTRIC_COBALT}>
                            "01 · HOW IT HELPS"
                        </text>
                    </g>
                    {narrator_voice_pill("Voice: Crisp Tech Lead · UK", true, line1_p)}

                    // Giant 130px Kinetic Typography
                    <g transform={Transform::translate(0.0, headline_lift)}>
                        <g transform={Transform::translate(0.0, lerp(36.0, 0.0, line1_p))} opacity={line1_p}>
                            <text
                                x="960" y="294" text-anchor="middle"
                                font-family={FONT_DISPLAY} font-size="130" font-weight="800"
                                letter-spacing="-4" fill={LIGHT_INK}
                            >"Six agents."</text>
                        </g>
                        <g transform={Transform::translate(0.0, lerp(44.0, 0.0, line2_p))} opacity={line2_p}>
                            <text
                                x="960" y="426" text-anchor="middle"
                                font-family={FONT_DISPLAY} font-size="130" font-weight="800"
                                letter-spacing="-4" fill={ELECTRIC_COBALT}
                            >"One voice stream."</text>
                        </g>
                    </g>

                    // 6 noisy overlapping bubbles collapsing into the orb
                    {bubble_nodes}

                    // Central VoxLoop Orb + Concentric Acoustic Rings
                    {if orb_alpha > 0.01 {
                        fframes::svgr!(
                            <g opacity={orb_alpha}>
                                <circle cx="960" cy="670" r={wave1_r} fill="none" stroke={ELECTRIC_COBALT} stroke-width="2.5" opacity={wave1_a} />
                                <circle cx="960" cy="670" r={wave2_r} fill="none" stroke={EMERALD} stroke-width="2" opacity={wave2_a} />

                                <g transform={camera_transform(960.0, 670.0, orb_scale, 0.0, 0.0)}>
                                    <circle cx="960" cy="680" r="88" fill={ELECTRIC_COBALT} opacity="0.16" />
                                    <circle cx="960" cy="670" r="84" fill={ELECTRIC_COBALT} />
                                    <circle cx="960" cy="670" r="76" fill="none" stroke="#FFFFFF" stroke-width="1.5" opacity="0.22" />
                                    // Crisp white mic emblem
                                    <g transform="translate(930, 636) scale(2.5)" stroke="#FFFFFF" stroke-width="2.1" fill="none" stroke-linecap="round" stroke-linejoin="round">
                                        <rect x="9" y="2" width="6" height="12" rx="3" />
                                        <path d="M5 10a7 7 0 0 0 14 0" />
                                        <line x1="12" y1="17" x2="12" y2="21" />
                                    </g>
                                </g>

                                // Flanking live calm waveforms
                                <g opacity={sub_pill_p}>
                                    {waveform_bars(624.0, 670.0, 18, 6.0, 6.0, 48.0, ELECTRIC_COBALT, t, true, 0.6)}
                                    {waveform_bars(1088.0, 670.0, 18, 6.0, 6.0, 48.0, EMERALD_DARK, t, true, 2.3)}

                                    <rect x="616" y="796" width="688" height="54" rx="27" fill={LIGHT_SURFACE} stroke={LIGHT_BORDER} stroke-width="1.2" />
                                    <circle cx="654" cy="823" r="6" fill={EMERALD} />
                                    <text x="676" y="831" font-family={FONT_SANS} font-size="22" font-weight="600" fill={LIGHT_INK}>
                                        "Zero terminal juggling · One calm hands-free stream"
                                    </text>
                                </g>
                            </g>
                        )
                    } else {
                        Svgr::empty()
                    }}
                </g>
            )
        } else {
            Svgr::empty()
        };

        // ── Act B: Cobalt Aperture Wipe -> Deep Navy Architectural Flow ──
        let act_b = if show_act_b {
            let server_focus = t >= 9.75 && t < 13.45;
            let tray_lit = t >= 13.35;
            let phone_lit = t >= 14.85;
            let dash = -(t * 62.0) % 28.0;

            let p_arch_l = ease_out(t, 10.00, 0.50);
            let p_arch_m = ease_out(t, 9.85, 0.50);
            let p_arch_r = ease_out(t, 10.20, 0.55);

            // Spring spotlights when narration reaches desktop tray (13.35s) & phone earbuds (14.85s)
            let tray_pop = spring_out(t, 13.35, 0.72);
            let phone_pop = spring_out(t, 14.85, 0.72);
            let tray_scale = lerp(1.0, 1.018, tray_pop);
            let phone_scale = lerp(1.0, 1.022, phone_pop);
            let phone_bob = if phone_lit { (t * 2.1).sin() * 3.5 } else { 0.0 };

            // Subtle camera push toward the 2-device showcase when narration talks about tray & earbuds
            let cam_p = ease_in_out(t, 13.25, 1.1);
            let cam_scale = lerp(0.99, 1.022, cam_p);
            let cam_dx = lerp(0.0, -18.0, cam_p);

            // Animated ripples: server orb (during server_focus), tray icon beacon, phone PTT pulse, earbud waves
            let srv_ring_p = ((t - 9.75).max(0.0) * 0.85) % 1.0;
            let srv_ring_r = (44.0 + srv_ring_p * 46.0).max(1.0);
            let srv_ring_a = if server_focus { (1.0 - srv_ring_p) * 0.52 } else { 0.0 };

            let tray_beacon_p = ((t - 13.35).max(0.0) * 1.15) % 1.0;
            let tray_beacon_r = (16.0 + tray_beacon_p * 34.0).max(1.0);
            let tray_beacon_a = if tray_lit { (1.0 - tray_beacon_p) * 0.68 } else { 0.0 };

            let ptt_ring_p = ((t - 14.85).max(0.0) * 1.05) % 1.0;
            let ptt_ring_r = (46.0 + ptt_ring_p * 30.0).max(1.0);
            let ptt_ring_a = if phone_lit { (1.0 - ptt_ring_p) * 0.58 } else { 0.0 };

            let ear_p = ((t * 1.35) % 1.0).clamp(0.0, 1.0);
            let ear_a1 = if phone_lit { 0.45 + 0.50 * (1.0 - ear_p) } else { 0.22 };
            let ear_a2 = if phone_lit { (1.0 - ear_p) * 0.85 } else { 0.16 };
            let ear_a3 = if phone_lit { (1.0 - ((ear_p + 0.35) % 1.0)) * 0.65 } else { 0.10 };

            // Traveling emerald signal bead on Server -> Desktop Tray beam
            let tray_bead_p = ((t - 13.2).max(0.0) * 1.25) % 1.0;
            let tray_bead_x = lerp(766.0, 848.0, tray_bead_p);

            // Traveling cobalt signal bead on Server -> Phone Tailnet bus
            let phone_bead_p = ((t - 14.6).max(0.0) * 0.55) % 1.0;
            let phone_bead_x = lerp(830.0, 1514.0, phone_bead_p);

            let agent_nodes: [(&str, &str, &str, &str); 4] = [
                ("Main Claude", "Claude Code", "WAITING", AMBER_LIGHT),
                ("billing-api", "Antigravity", "QUESTION", COBALT_LIGHT),
                ("mobile-app", "OpenCode", "UPDATE", EMERALD_LIGHT),
                ("ops-runner", "Hermes", "READY", VIOLET_LIGHT),
            ];

            let left_cards: Vec<Svgr<'a>> = agent_nodes
                .iter()
                .enumerate()
                .map(|(i, (name, tool, tag, col))| {
                    let y = 240.0 + (i as f32) * 136.0;
                    let cy = y + 57.0;
                    let item_p = ease_out(t, 10.05 + (i as f32) * 0.08, 0.42);
                    let path_d = format!("M 376 {cy:.1} C 412 {cy:.1}, 410 501, 442 501");

                    fframes::svgr!(
                        <g opacity={item_p}>
                            <path
                                d={path_d} fill="none" stroke={COBALT_LIGHT}
                                stroke-width="2.2" stroke-dasharray="8 6" stroke-dashoffset={dash}
                                opacity="0.80"
                            />
                            <rect
                                x="68" y={y} width="308" height="114" rx="18"
                                fill={COBALT_CARD} stroke="#28407A" stroke-width="1.3"
                            />
                            <circle cx="92" cy={y + 38.0} r="6" fill={*col} />
                            <text x="108" y={y + 45.0} font-family={FONT_DISPLAY} font-size="21" font-weight="700" fill={INK_PRIMARY}>
                                {*name}
                            </text>
                            {pill(274.0, y + 23.0, 88.0, 26.0, tag, "#0B1633", "#2A4175", col, 11.5)}
                            <text x="108" y={y + 84.0} font-family={FONT_SANS} font-size="15.5" font-weight="500" fill="#9DB4E0">
                                {*tool} " · connected"
                            </text>
                        </g>
                    )
                })
                .collect();

            // Left & right earbud transforms (sculpted outward tilt)
            let left_bud_tr = Transform {
                translate_x: 1730.0,
                translate_y: 492.0 + f64::from(phone_bob * 0.7),
                rotate: Rotate {
                    angle: -7.5,
                    origin: Some((0.0, 10.0)),
                },
                ..Default::default()
            };
            let right_bud_tr = Transform {
                translate_x: 1806.0,
                translate_y: 492.0 - f64::from(phone_bob * 0.7),
                rotate: Rotate {
                    angle: 7.5,
                    origin: Some((0.0, 10.0)),
                },
                ..Default::default()
            };

            fframes::svgr!(
                <g clip-path="url(#ch1-aperture)">
                    // Rich Deep Cobalt-Navy Stage
                    <rect width="1920" height="1080" fill={COBALT_DEEP} />
                    <circle cx="620" cy="520" r="460" fill={ELECTRIC_COBALT} opacity={if server_focus { "0.24" } else { "0.15" }} />
                    <circle cx="1140" cy="480" r="380" fill={EMERALD} opacity={if tray_lit { "0.13" } else { "0.05" }} />
                    <circle cx="1620" cy="520" r="380" fill={ELECTRIC_COBALT} opacity={if phone_lit { "0.19" } else { "0.07" }} />

                    // Header eyebrow + narrator voice pill
                    <rect x="80" y="98" width="290" height="34" rx="17" fill="#172A57" stroke={BORDER_COBALT} stroke-width="1" />
                    <text x="225" y="121" text-anchor="middle" font-family={FONT_MONO} font-size="14" font-weight="700" letter-spacing="1" fill={COBALT_LIGHT}>
                        "01 · PRIVATE LOCAL SERVER"
                    </text>
                    <text x="392" y="124" font-family={FONT_DISPLAY} font-size="30" font-weight="700" fill={INK_PRIMARY}>
                        "Agents connect automatically — one update speaks at a time"
                    </text>
                    {narrator_voice_pill("Voice: Crisp Tech Lead · UK", false, 1.0)}

                    // Camera-animated architectural flow stage
                    <g transform={camera_transform(960.0, 540.0, cam_scale, cam_dx, 0.0)}>
                        // ── LEFT: 4 Parallel Coding Agents + Converging Beams ──
                        <g transform={Transform::translate(lerp(-24.0, 0.0, p_arch_l), 0.0)} opacity={p_arch_l}>
                            <text x="68" y="212" font-family={FONT_MONO} font-size="14" font-weight="700" letter-spacing="1.2" fill="#8EA7DB">
                                "PARALLEL AGENTS"
                            </text>
                            {left_cards}
                        </g>

                        // ── CENTER: Luminous Private Local Server Hub ──
                        <g transform={Transform::translate(0.0, lerp(20.0, 0.0, p_arch_m))} opacity={p_arch_m}>
                            <rect x="450" y="250" width="324" height="522" rx="26" fill="#040917" opacity="0.45" />
                            <rect
                                x="442" y="240" width="324" height="522" rx="26"
                                fill={if server_focus { "#162A59" } else { COBALT_CARD }}
                                stroke={if server_focus { "#60A5FA" } else { "#2D4785" }}
                                stroke-width={if server_focus { "2.2" } else { "1.4" }}
                            />

                            // Glowing central VoxLoop Orb
                            {if srv_ring_a > 0.01 {
                                fframes::svgr!(
                                    <circle cx="604" cy="330" r={srv_ring_r} fill="none" stroke={COBALT_LIGHT} stroke-width="2" opacity={srv_ring_a} />
                                )
                            } else {
                                Svgr::empty()
                            }}
                            <circle cx="604" cy="330" r="58" fill={ELECTRIC_COBALT} opacity="0.28" />
                            <circle cx="604" cy="330" r="42" fill={ELECTRIC_COBALT} />
                            <circle cx="604" cy="330" r="36" fill="none" stroke="#FFFFFF" stroke-width="1.2" opacity="0.22" />
                            <g transform="translate(587, 312) scale(1.42)" stroke="#FFFFFF" stroke-width="2.2" fill="none" stroke-linecap="round" stroke-linejoin="round">
                                <rect x="9" y="2" width="6" height="12" rx="3" />
                                <path d="M5 10a7 7 0 0 0 14 0" />
                                <line x1="12" y1="17" x2="12" y2="21" />
                            </g>

                            <text x="604" y="412" text-anchor="middle" font-family={FONT_DISPLAY} font-size="25" font-weight="800" fill={INK_PRIMARY}>
                                "Private Local Server"
                            </text>
                            <text x="604" y="441" text-anchor="middle" font-family={FONT_SANS} font-size="16" font-weight="400" fill="#A5BCE6">
                                "100% on your own machine"
                            </text>

                            <rect x="468" y="472" width="272" height="60" rx="14" fill={COBALT_WELL} stroke="#28407A" stroke-width="1.1" />
                            <text x="604" y="509" text-anchor="middle" font-family={FONT_SANS} font-size="17.5" font-weight="600" fill={EMERALD_LIGHT}>
                                "Local Speech (STT + TTS)"
                            </text>

                            <rect x="468" y="548" width="272" height="60" rx="14" fill={COBALT_WELL} stroke="#28407A" stroke-width="1.1" />
                            <text x="604" y="585" text-anchor="middle" font-family={FONT_SANS} font-size="17.5" font-weight="600" fill={COBALT_LIGHT}>
                                "Serial Queue · One at a Time"
                            </text>

                            <rect x="468" y="624" width="272" height="60" rx="14" fill={COBALT_WELL} stroke="#28407A" stroke-width="1.1" />
                            <text x="604" y="661" text-anchor="middle" font-family={FONT_SANS} font-size="17.5" font-weight="600" fill={INK_PRIMARY}>
                                "Zero Cloud · Private Tailnet"
                            </text>

                            {pill(504.0, 706.0, 200.0, 30.0, "● 4 agents connected", EMERALD_SOFT, BORDER_EMERALD, EMERALD_LIGHT, 13.0)}
                        </g>

                        // ── OUTPUT SIGNAL BEAMS: Server -> Desktop Tray & Phone Earbuds ──
                        <g opacity={p_arch_r}>
                            // Upper direct emerald beam -> Desktop Tray
                            <path
                                d="M 766 458 L 844 458"
                                fill="none" stroke={EMERALD_LIGHT} stroke-width="3"
                                stroke-dasharray="10 7" stroke-dashoffset={dash}
                                opacity={if tray_lit { "1.0" } else { "0.65" }}
                            />
                            <polygon points="838,450 852,458 838,466" fill={EMERALD_LIGHT} />
                            {if tray_lit {
                                fframes::svgr!(
                                    <g>
                                        <circle cx={tray_bead_x} cy="458" r="10" fill={EMERALD_LIGHT} opacity="0.28" />
                                        <circle cx={tray_bead_x} cy="458" r="4.5" fill="#FFFFFF" />
                                    </g>
                                )
                            } else {
                                Svgr::empty()
                            }}

                            // Lower architectural Cobalt Tailnet bus -> Smartphone bottom
                            <path
                                d="M 766 618 L 800 618 Q 814 618 814 632 L 814 824 Q 814 838 828 838 L 1518 838 Q 1532 838 1532 824 L 1532 806"
                                fill="none" stroke={COBALT_LIGHT} stroke-width="2.8"
                                stroke-dasharray="10 7" stroke-dashoffset={dash}
                                opacity={if phone_lit { "0.96" } else { "0.58" }}
                            />
                            <polygon points="1524,812 1532,798 1540,812" fill={COBALT_LIGHT} />
                            {if phone_lit {
                                fframes::svgr!(
                                    <g>
                                        <circle cx={phone_bead_x} cy="838" r="10" fill={COBALT_LIGHT} opacity="0.28" />
                                        <circle cx={phone_bead_x} cy="838" r="4.5" fill="#FFFFFF" />
                                    </g>
                                )
                            } else {
                                Svgr::empty()
                            }}
                            {pill(
                                1042.0,
                                823.0,
                                260.0,
                                30.0,
                                "Private Tailnet · Web Push",
                                if phone_lit { "#122654" } else { "#0E1D42" },
                                if phone_lit { BORDER_COBALT } else { "#2D4B8E" },
                                if phone_lit { INK_PRIMARY } else { COBALT_LIGHT },
                                13.0,
                            )}
                        </g>

                        // ── RIGHT: 2-DEVICE VISUAL SHOWCASE (Desktop Corner + Phone & Earbuds) ──
                        <g transform={Transform::translate(lerp(24.0, 0.0, p_arch_r), 0.0)} opacity={p_arch_r}>
                            <text x="852" y="212" font-family={FONT_MONO} font-size="14" font-weight="700" letter-spacing="1.2" fill="#8EA7DB">
                                "ONE CALM VOICE STREAM · DESKTOP TRAY & PHONE EARBUDS"
                            </text>

                            // ── DEVICE 1: MINI DESKTOP CORNER + TASKBAR + LIVE TRAY POPOVER ──
                            <g transform={camera_transform(1107.0, 478.0, tray_scale, 0.0, 0.0)}>
                                // Soft ambient shadow
                                <rect x="860" y="250" width="510" height="476" rx="22" fill="#030712" opacity="0.55" />

                                // Desktop Viewport Content (clipped cleanly to rounded desktop frame)
                                <g clip-path="url(#ch1-desktop-clip)">
                                    // Dark desktop wallpaper + subtle atmospheric glow
                                    <rect x="852" y="240" width="510" height="476" fill="#0A1328" />
                                    <circle cx="910" cy="310" r="210" fill={ELECTRIC_COBALT} opacity="0.16" />
                                    <circle cx="1310" cy="660" r="180" fill={EMERALD} opacity={if tray_lit { "0.14" } else { "0.05" }} />

                                    // Background blurred-style terminal window peeking on desktop left
                                    <rect x="870" y="260" width="234" height="260" rx="12" fill="#070D1B" stroke="#1E2E52" stroke-width="1" opacity="0.88" />
                                    <circle cx="888" cy="278" r="4.5" fill={CORAL_LIGHT} opacity="0.45" />
                                    <circle cx="904" cy="278" r="4.5" fill={AMBER_LIGHT} opacity="0.45" />
                                    <circle cx="920" cy="278" r="4.5" fill={EMERALD_LIGHT} opacity="0.45" />
                                    <rect x="884" y="302" width="110" height="8" rx="4" fill="#22355E" opacity="0.65" />
                                    <rect x="884" y="322" width="154" height="8" rx="4" fill="#1B2B4D" opacity="0.60" />
                                    <rect x="884" y="342" width="88" height="8" rx="4" fill="#1B2B4D" opacity="0.55" />
                                    <rect x="884" y="368" width="136" height="8" rx="4" fill="#173847" opacity="0.65" />
                                    <rect x="884" y="388" width="102" height="8" rx="4" fill="#1B2B4D" opacity="0.50" />
                                    <rect x="884" y="408" width="144" height="8" rx="4" fill="#1B2B4D" opacity="0.45" />

                                    // Floating VoxLoop Tray Popover anchored right above the Cobalt tray icon (x=1256)!
                                    <rect x="942" y="270" width="408" height="356" rx="18" fill="#01040B" opacity="0.68" />
                                    <rect
                                        x="936" y="262" width="408" height="356" rx="18"
                                        fill="#111A2E"
                                        stroke={if tray_lit { EMERALD_LIGHT } else { "#314778" }}
                                        stroke-width={if tray_lit { "1.8" } else { "1.3" }}
                                    />
                                    // Popover anchor caret pointing straight at tray icon (cx=1256)
                                    <polygon
                                        points="1244,618 1256,632 1268,618"
                                        fill="#111A2E"
                                        stroke={if tray_lit { EMERALD_LIGHT } else { "#314778" }}
                                        stroke-width="1.4"
                                    />
                                    <rect x="1242" y="614" width="28" height="6" fill="#111A2E" />

                                    // Popover Top Chrome
                                    <rect x="937" y="263" width="406" height="54" rx="17" fill="#17233D" />
                                    <rect x="937" y="298" width="406" height="20" fill="#17233D" />
                                    <line x1="937" y1="318" x2="1343" y2="318" stroke="#26385E" stroke-width="1" />

                                    <rect x="954" y="276" width="28" height="28" rx="8" fill={ELECTRIC_COBALT} />
                                    <g transform="translate(960, 282) scale(0.70)" stroke="#FFFFFF" stroke-width="2.4" fill="none" stroke-linecap="round" stroke-linejoin="round">
                                        <rect x="8" y="2" width="8" height="12" rx="4" />
                                        <path d="M5 11a7 7 0 0 0 14 0" />
                                        <line x1="12" y1="18" x2="12" y2="22" />
                                    </g>
                                    <text x="992" y="296" font-family={FONT_DISPLAY} font-size="17" font-weight="700" fill={INK_PRIMARY}>
                                        "VoxLoop"
                                    </text>
                                    <rect x="1072" y="279" width="22" height="20" rx="10" fill={ELECTRIC_COBALT} />
                                    <text x="1083" y="293" text-anchor="middle" font-family={FONT_MONO} font-size="12" font-weight="700" fill="#FFFFFF">
                                        "1"
                                    </text>
                                    {if tray_lit {
                                        pill(1204.0, 277.0, 124.0, 26.0, "● Speaking", EMERALD_SOFT, BORDER_EMERALD, EMERALD_LIGHT, 12.5)
                                    } else {
                                        pill(1212.0, 277.0, 116.0, 26.0, "Tray Ready", COBALT_SOFT, BORDER_COBALT, COBALT_LIGHT, 12.5)
                                    }}

                                    // Popover Active Message Card
                                    <rect
                                        x="954" y="332" width="372" height="268" rx="14"
                                        fill="#0B1120" stroke="#243559" stroke-width="1.1"
                                    />
                                    {pill(970.0, 346.0, 118.0, 26.0, "Main Claude", COBALT_SOFT, BORDER_COBALT, COBALT_LIGHT, 12.5)}
                                    <text x="1310" y="364" text-anchor="end" font-family={FONT_MONO} font-size="12" font-weight="500" fill={INK_FAINT}>
                                        "just now"
                                    </text>

                                    <text x="970" y="404" font-family={FONT_DISPLAY} font-size="20" font-weight="700" fill={INK_PRIMARY}>
                                        "Staging tests passed."
                                    </text>
                                    <text x="970" y="430" font-family={FONT_DISPLAY} font-size="20" font-weight="700" fill={INK_PRIMARY}>
                                        "Deploy to prod now?"
                                    </text>

                                    // Live Waveform Well inside Popover
                                    <rect
                                        x="970" y="448" width="340" height="64" rx="12"
                                        fill="#060B17" stroke={if tray_lit { "#1A4D43" } else { "#1F2E4D" }} stroke-width="1.1"
                                    />
                                    {waveform_bars(993.0, 480.0, 25, 5.5, 6.5, 42.0, EMERALD_LIGHT, t, tray_lit, 1.2)}

                                    // Action Buttons ("Deploy now" / "Hold off")
                                    <rect x="970" y="532" width="162" height="46" rx="11" fill={ELECTRIC_COBALT} />
                                    <text x="1051" y="561" text-anchor="middle" font-family={FONT_SANS} font-size="16" font-weight="700" fill="#FFFFFF">
                                        "Deploy now"
                                    </text>
                                    <rect x="1148" y="532" width="162" height="46" rx="11" fill="#1A243B" stroke="#33456B" stroke-width="1.1" />
                                    <text x="1229" y="561" text-anchor="middle" font-family={FONT_SANS} font-size="16" font-weight="600" fill={INK_SECONDARY}>
                                        "Hold off"
                                    </text>

                                    // ── Recognizable Bottom Desktop Taskbar (y = 648..716) ──
                                    <rect x="852" y="648" width="510" height="68" fill="#070C1A" />
                                    <line x1="852" y1="648" x2="1362" y2="648" stroke="#223359" stroke-width="1.1" />

                                    // Left Launcher + Pinned Apps
                                    <circle cx="886" cy="682" r="14" fill="#172442" stroke="#334C82" stroke-width="1.2" />
                                    <circle cx="886" cy="682" r="5" fill={COBALT_LIGHT} />

                                    <rect x="916" y="667" width="30" height="30" rx="8" fill="#131E36" stroke="#273A63" stroke-width="1" />
                                    <text x="931" y="687" text-anchor="middle" font-family={FONT_MONO} font-size="12" font-weight="700" fill="#7D96C9">">_"</text>

                                    <rect x="956" y="667" width="30" height="30" rx="8" fill="#131E36" stroke="#24355C" stroke-width="1" />
                                    <text x="971" y="687" text-anchor="middle" font-family={FONT_MONO} font-size="12" font-weight="700" fill="#7D96C9">"{}"</text>

                                    <rect x="998" y="669" width="96" height="26" rx="7" fill="#122142" stroke="#2A437A" stroke-width="1" />
                                    <text x="1046" y="687" text-anchor="middle" font-family={FONT_MONO} font-size="12" font-weight="600" fill="#9DB4E0">
                                        "IDE · main"
                                    </text>

                                    // System Tray Divider + Wi-Fi + Speaker Icons
                                    <line x1="1156" y1="668" x2="1156" y2="696" stroke="#1E2F54" stroke-width="1.2" />

                                    // Mini Wi-Fi Icon
                                    <g transform="translate(1178, 686)" fill="none" stroke="#8EA7DB" stroke-width="1.8" stroke-linecap="round">
                                        <path d="M -8 -6 A 11 11 0 0 1 8 -6" />
                                        <path d="M -5 -2 A 7 7 0 0 1 5 -2" />
                                        <circle cx="0" cy="2" r="1.5" fill="#8EA7DB" stroke="none" />
                                    </g>

                                    // Mini Volume Speaker Icon
                                    <g transform="translate(1208, 682)" fill="none" stroke="#8EA7DB" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round">
                                        <polygon points="-6,-3 -2,-3 3,-7 3,7 -2,3 -6,3" fill="#8EA7DB" />
                                        <path d="M 7 -4 A 6 6 0 0 1 7 4" />
                                    </g>

                                    // Glowing Cobalt VoxLoop Tray Icon + Unread Badge "1"
                                    {if tray_beacon_a > 0.01 {
                                        fframes::svgr!(
                                            <circle cx="1256" cy="682" r={tray_beacon_r} fill="none" stroke={EMERALD_LIGHT} stroke-width="2.4" opacity={tray_beacon_a} />
                                        )
                                    } else {
                                        Svgr::empty()
                                    }}
                                    <circle cx="1256" cy="682" r="22" fill={ELECTRIC_COBALT} opacity={if tray_lit { "0.38" } else { "0.20" }} />
                                    <rect x="1241" y="667" width="30" height="30" rx="8" fill={ELECTRIC_COBALT} stroke={COBALT_LIGHT} stroke-width="1.1" />
                                    <g transform="translate(1247, 673) scale(0.75)" stroke="#FFFFFF" stroke-width="2.4" fill="none" stroke-linecap="round" stroke-linejoin="round">
                                        <rect x="8" y="2" width="8" height="12" rx="4" />
                                        <path d="M5 11a7 7 0 0 0 14 0" />
                                        <line x1="12" y1="18" x2="12" y2="22" />
                                    </g>
                                    // Unread badge "1"
                                    <circle cx="1271" cy="669" r="9.5" fill={CORAL} stroke="#070C1A" stroke-width="2" />
                                    <text x="1271" y="673" text-anchor="middle" font-family={FONT_MONO} font-size="11" font-weight="700" fill="#FFFFFF">
                                        "1"
                                    </text>

                                    // Taskbar Clock
                                    <text x="1346" y="688" text-anchor="end" font-family={FONT_MONO} font-size="16" font-weight="700" fill={INK_PRIMARY}>
                                        "09:42"
                                    </text>
                                </g>

                                // Uniform Outer Desktop Frame Stroke
                                <rect
                                    x="852" y="240" width="510" height="476" rx="22"
                                    fill="none"
                                    stroke={if tray_lit { BORDER_EMERALD } else { "#2D4785" }}
                                    stroke-width={if tray_lit { "2.1" } else { "1.4" }}
                                />

                                // Crisp Desktop Caption Row
                                {pill(852.0, 736.0, 186.0, 32.0, "Desktop Tray App", EMERALD_SOFT, BORDER_EMERALD, EMERALD_LIGHT, 14.0)}
                                <text x="1054" y="758" font-family={FONT_SANS} font-size="15.5" font-weight="500" fill="#9DB4E0">
                                    "Linux · Windows · macOS"
                                </text>
                            </g>

                            // ── DEVICE 2: SLEEK SMARTPHONE + GLOWING WIRELESS EARBUDS ──
                            <g transform={camera_transform(1624.0, 512.0, phone_scale, 0.0, 0.0)}>
                                // Sleek Dark-Bezel Smartphone (x=1398..1666, y=240..784)
                                <g transform={Transform::translate(0.0, phone_bob)}>
                                    // Phone studio shadow
                                    <rect x="1408" y="254" width="268" height="544" rx="42" fill="#02050D" opacity="0.65" />
                                    // Side hardware keys
                                    <rect x="1395" y="340" width="3" height="28" rx="1.5" fill="#3B5180" />
                                    <rect x="1395" y="378" width="3" height="28" rx="1.5" fill="#3B5180" />
                                    <rect x="1666" y="358" width="3" height="42" rx="1.5" fill="#3B5180" />

                                    // Obsidian outer chassis & OLED screen
                                    <rect
                                        x="1398" y="240" width="268" height="544" rx="42"
                                        fill="#0D1426"
                                        stroke={if phone_lit { COBALT_LIGHT } else { "#344978" }}
                                        stroke-width={if phone_lit { "2.2" } else { "1.6" }}
                                    />
                                    <rect x="1410" y="252" width="244" height="520" rx="34" fill="#080F22" stroke="#1E2D52" stroke-width="1" />

                                    // Smartphone Status Bar (09:42, dynamic camera pill, signal & battery)
                                    <text x="1430" y="281" font-family={FONT_MONO} font-size="13.5" font-weight="700" fill={INK_PRIMARY}>
                                        "09:42"
                                    </text>
                                    <rect x="1498" y="266" width="68" height="14" rx="7" fill="#02050D" />
                                    <circle cx="1552" cy="273" r="3" fill="#1E356B" />
                                    // Signal bars + battery
                                    <rect x="1596" y="277" width="3.5" height="5" rx="1" fill="#9DB4E0" />
                                    <rect x="1602" y="274" width="3.5" height="8" rx="1" fill="#9DB4E0" />
                                    <rect x="1608" y="271" width="3.5" height="11" rx="1" fill={INK_PRIMARY} />
                                    <rect x="1618" y="271" width="18" height="10" rx="2.5" fill="none" stroke="#9DB4E0" stroke-width="1.2" />
                                    <rect x="1620" y="273" width="12" height="6" rx="1" fill={EMERALD_LIGHT} />

                                    // App Header inside Phone
                                    <rect x="1426" y="306" width="24" height="24" rx="6" fill={ELECTRIC_COBALT} />
                                    <g transform="translate(1431, 311) scale(0.58)" stroke="#FFFFFF" stroke-width="2.5" fill="none" stroke-linecap="round" stroke-linejoin="round">
                                        <rect x="8" y="2" width="8" height="12" rx="4" />
                                        <path d="M5 11a7 7 0 0 0 14 0" />
                                        <line x1="12" y1="18" x2="12" y2="22" />
                                    </g>
                                    <text x="1458" y="324" font-family={FONT_DISPLAY} font-size="15.5" font-weight="700" fill={INK_PRIMARY}>
                                        "VoxLoop"
                                    </text>
                                    {pill(1574.0, 307.0, 64.0, 22.0, "● Live", EMERALD_SOFT, BORDER_EMERALD, EMERALD_LIGHT, 11.0)}

                                    // Live VoxLoop Card on Phone
                                    <rect
                                        x="1424" y="346" width="216" height="214" rx="18"
                                        fill="#101B38"
                                        stroke={if phone_lit { BORDER_COBALT } else { "#253966" }}
                                        stroke-width="1.4"
                                    />
                                    {pill(1438.0, 360.0, 96.0, 23.0, "billing-api", COBALT_SOFT, BORDER_COBALT, COBALT_LIGHT, 11.5)}
                                    <circle cx="1618" cy="372" r="4.5" fill={EMERALD_LIGHT} />

                                    <text x="1438" y="416" font-family={FONT_DISPLAY} font-size="18.5" font-weight="700" fill={INK_PRIMARY}>
                                        "Staging passed."
                                    </text>
                                    <text x="1438" y="442" font-family={FONT_DISPLAY} font-size="18.5" font-weight="700" fill={INK_PRIMARY}>
                                        "Release?"
                                    </text>

                                    // Glowing Animated Waveform inside Phone Card
                                    <rect
                                        x="1438" y="462" width="188" height="56" rx="12"
                                        fill="#060D20" stroke={if phone_lit { "#284E96" } else { "#1E2F54" }} stroke-width="1.1"
                                    />
                                    {waveform_bars(1452.0, 490.0, 16, 5.0, 5.4, 36.0, if phone_lit { COBALT_LIGHT } else { "#4D6EA8" }, t, phone_lit, 2.8)}

                                    <text x="1532" y="542" text-anchor="middle" font-family={FONT_MONO} font-size="11.5" font-weight="600" fill={EMERALD_LIGHT}>
                                        "Streaming to Earbuds"
                                    </text>

                                    // Large Cobalt HOLD TO TALK Thumb Button
                                    {if ptt_ring_a > 0.01 {
                                        fframes::svgr!(
                                            <circle cx="1532" cy="638" r={ptt_ring_r} fill="none" stroke={COBALT_LIGHT} stroke-width="2.2" opacity={ptt_ring_a} />
                                        )
                                    } else {
                                        Svgr::empty()
                                    }}
                                    <circle cx="1532" cy="638" r="62" fill={ELECTRIC_COBALT} opacity={if phone_lit { "0.26" } else { "0.14" }} />
                                    <circle cx="1532" cy="638" r="46" fill={ELECTRIC_COBALT} stroke={COBALT_LIGHT} stroke-width="2" />
                                    <circle cx="1532" cy="638" r="39" fill="none" stroke="#FFFFFF" stroke-width="1.1" opacity="0.22" />
                                    <g transform="translate(1514, 619) scale(1.5)" stroke="#FFFFFF" stroke-width="2.1" fill="none" stroke-linecap="round" stroke-linejoin="round">
                                        <rect x="8" y="2" width="8" height="12" rx="4" />
                                        <path d="M5 11a7 7 0 0 0 14 0" />
                                        <line x1="12" y1="18" x2="12" y2="22" />
                                    </g>
                                    <text x="1532" y="716" text-anchor="middle" font-family={FONT_MONO} font-size="14" font-weight="700" letter-spacing="0.8" fill={INK_PRIMARY}>
                                        "HOLD TO TALK"
                                    </text>
                                    // Home gesture bar
                                    <rect x="1492" y="752" width="80" height="4" rx="2" fill="#33456B" />
                                </g>

                                // ── Sculpted Wireless Earbuds + Acoustic Arcs (x=1684..1852) ──
                                <g>
                                    // Subtle wireless link bridge from phone to earbuds
                                    <path
                                        d="M 1668 456 Q 1688 440 1708 452"
                                        fill="none" stroke={EMERALD_LIGHT} stroke-width="2.2"
                                        stroke-dasharray="4 5" stroke-dashoffset={dash * 0.5}
                                        opacity={if phone_lit { "0.85" } else { "0.35" }}
                                    />

                                    // Ambient aura behind earbuds
                                    <circle cx="1768" cy="486" r="96" fill={EMERALD_LIGHT} opacity={if phone_lit { "0.12" } else { "0.04" }} />

                                    // Gentle emerald/cobalt acoustic arcs emitting from earbuds
                                    <path d="M 1732 422 A 42 42 0 0 1 1804 422" fill="none" stroke={EMERALD_LIGHT} stroke-width="3.2" stroke-linecap="round" opacity={ear_a1} />
                                    <path d="M 1712 398 A 66 66 0 0 1 1824 398" fill="none" stroke={COBALT_LIGHT} stroke-width="3.0" stroke-linecap="round" opacity={ear_a2} />
                                    <path d="M 1694 374 A 88 88 0 0 1 1842 374" fill="none" stroke={EMERALD_LIGHT} stroke-width="2.4" stroke-linecap="round" opacity={ear_a3} />

                                    // Left sculpted earbud
                                    <g transform={left_bud_tr}>
                                        <rect x="-8" y="16" width="22" height="76" rx="11" fill="#030712" opacity="0.45" />
                                        <rect x="-11" y="12" width="22" height="76" rx="11" fill="#F1F5F9" stroke="#93C5FD" stroke-width="1.3" />
                                        <rect x="-9" y="78" width="18" height="8" rx="4" fill="#94A3B8" />
                                        <circle cx="0" cy="4" r="24" fill="#FFFFFF" stroke="#BFDBFE" stroke-width="1.3" />
                                        <ellipse cx="-10" cy="4" rx="8.5" ry="11.5" fill="#0F172A" />
                                        <circle cx="-10" cy="4" r="3" fill={EMERALD_LIGHT} opacity={if phone_lit { "0.95" } else { "0.35" }} />
                                        <path d="M 4 -12 A 14 14 0 0 1 14 -2" fill="none" stroke="#E0F2FE" stroke-width="2.2" stroke-linecap="round" />
                                    </g>

                                    // Right sculpted earbud
                                    <g transform={right_bud_tr}>
                                        <rect x="-8" y="16" width="22" height="76" rx="11" fill="#030712" opacity="0.45" />
                                        <rect x="-11" y="12" width="22" height="76" rx="11" fill="#F1F5F9" stroke="#93C5FD" stroke-width="1.3" />
                                        <rect x="-9" y="78" width="18" height="8" rx="4" fill="#94A3B8" />
                                        <circle cx="0" cy="4" r="24" fill="#FFFFFF" stroke="#BFDBFE" stroke-width="1.3" />
                                        <ellipse cx="10" cy="4" rx="8.5" ry="11.5" fill="#0F172A" />
                                        <circle cx="10" cy="4" r="3" fill={COBALT_LIGHT} opacity={if phone_lit { "0.95" } else { "0.35" }} />
                                        <path d="M -4 -12 A 14 14 0 0 0 -14 -2" fill="none" stroke="#E0F2FE" stroke-width="2.2" stroke-linecap="round" />
                                    </g>

                                    // Earbuds live badge & hands-free caption
                                    {pill(1690.0, 610.0, 156.0, 32.0, "● Earbuds Live", EMERALD_SOFT, BORDER_EMERALD, EMERALD_LIGHT, 13.5)}
                                    <text x="1768" y="666" text-anchor="middle" font-family={FONT_SANS} font-size="14.5" font-weight="600" fill={INK_SECONDARY}>
                                        "Phone & Earbuds"
                                    </text>
                                    <text x="1768" y="688" text-anchor="middle" font-family={FONT_MONO} font-size="12" font-weight="500" fill="#8EA7DB">
                                        "Hands-Free PWA"
                                    </text>
                                </g>
                            </g>
                        </g>
                    </g>
                </g>
            )
        } else {
            Svgr::empty()
        };

        fframes::svgr!(
            <g opacity={fade}>
                <defs>
                    <clipPath id="ch1-aperture">
                        <circle cx="960" cy="670" r={aperture_r} />
                    </clipPath>
                    <clipPath id="ch1-desktop-clip">
                        <rect x="852" y="240" width="510" height="476" rx="22" />
                    </clipPath>
                </defs>
                {act_a}
                {act_b}
            </g>
        )
    }
}
