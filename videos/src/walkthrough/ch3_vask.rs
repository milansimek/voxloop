use fframes::{
    AudioMap, AudioTimestamp::*, AudioTrack, Duration, FFramesContext, Frame, Overlap, Rotate,
    Scene, Svgr, Transform,
};

use crate::{FONT_DISPLAY, FONT_MONO, FONT_SANS};

use super::theme::*;

#[derive(Debug)]
pub struct Ch3VaskScene;

impl Scene for Ch3VaskScene {
    fn name(&self) -> &'static str {
        "Ch3EverydayFlow"
    }

    fn overlap(&self) -> Overlap {
        Overlap::Previous(OVERLAP_SEC)
    }

    fn duration(&self) -> Duration<'_> {
        Duration::Seconds(CH3_DUR)
    }

    fn audio(&self) -> AudioMap<'_> {
        // Measured durations:
        //   ch3a_vask.wav       (studio_au_male)   =  9.697s (0.65..10.347)
        //   ch3_demo_intro.wav  (us_podcast_male)  =  1.685s (10.55..12.235)
        //   ch3_demo_body.wav   (us_calm_male)     =  3.403s (12.40..15.803)
        //   ch3b_vask.wav       (studio_au_male)   = 15.659s (16.20..31.859)
        AudioMap::from([
            AudioTrack::new("chime.wav", Second(0.35)..Eof).gain_db(-12.5),
            AudioTrack::new("ch3a_vask.wav", Second(0.65)..Eof)
                .gain_db(-1.6)
                .voice(),
            AudioTrack::new("pop.wav", Second(10.35)..Eof).gain_db(-14.0),
            AudioTrack::new("ch3_demo_intro.wav", Second(10.55)..Eof)
                .gain_db(0.0)
                .voice(),
            AudioTrack::new("ch3_demo_body.wav", Second(12.40)..Eof)
                .gain_db(-1.6)
                .voice(),
            AudioTrack::new("ch3b_vask.wav", Second(16.20)..Eof)
                .gain_db(-1.8)
                .voice(),
            AudioTrack::new("pop.wav", Second(16.90)..Eof).gain_db(-15.0),
            AudioTrack::new("pop.wav", Second(25.75)..Eof).gain_db(-15.0),
        ])
    }

    fn render_frame<'a>(&'a self, frame: Frame, _ctx: &FFramesContext<'a, '_>) -> Svgr<'a> {
        let t = frame.seconds();
        let total_local = CH3_DUR + OVERLAP_SEC;
        let fade = scene_fade(t, total_local, false, false);

        // Two-Act Choreography:
        // Act A (0.00..16.20s): Macro camera push-in on Hero Tray Popover + Floating Android Phone
        // Pan Morph (15.85..16.65s): Smooth cinema horizontal camera pan to Act B
        // Act B (15.90..32.70s): Tactile glowing coral-red RightAlt keycap + word-by-word filler
        //                        vanish + 5s radial countdown + animated Mic-Bleed Shield catching alert
        let pan_p = ease_in_out(t, 15.85, 0.80);
        let show_act_a = pan_p < 0.995;
        let show_act_b = pan_p > 0.005;

        let intro_speaking = t >= 10.50 && t < 12.30;
        let body_speaking = t >= 12.35 && t < 15.85;
        let links_glow = t >= 6.8 && t < 15.85;
        let recording = t >= 16.8 && t < 25.6;
        let countdown_lit = t >= 25.6;

        // ── Act A: Agent Speaks (Macro Tray Popover + Floating Phone) ────────
        let act_a = if show_act_a {
            let enter_a = ease_out(t, 0.25, 0.55);
            // Smooth macro push-in during the live voice intro + message demo!
            let zoom_in = ease_in_out(t, 10.2, 1.4);
            let cam_s = lerp(0.985, 1.045, zoom_in);
            let pan_dx = lerp(0.0, -56.0, pan_p);
            let exit_scale = lerp(1.0, 0.94, pan_p);
            let act_a_alpha = (enter_a * (1.0 - ease_in_out(t, 15.85, 0.55))).clamp(0.0, 1.0);
            let pulse = (t * 4.2).sin() * 0.5 + 0.5;
            let deploy_glow_a = if links_glow { 0.16 + 0.18 * pulse } else { 0.0 };

            // Floating Android phone slight dynamic hover
            let phone_bob = (t * 1.9).sin() * 6.0;
            let phone_tr = Transform {
                translate_x: 1228.0,
                translate_y: 206.0 + f64::from(phone_bob),
                rotate: Rotate {
                    angle: -1.8,
                    origin: Some((220.0, 340.0)),
                },
                ..Default::default()
            };

            fframes::svgr!(
                <g transform={camera_transform(960.0, 540.0, exit_scale, pan_dx, 0.0)} opacity={act_a_alpha}>
                    <g transform={camera_transform(640.0, 520.0, cam_s, 0.0, 0.0)}>
                        // ── Hero Desktop Tray Popover (x = 120..1084, y = 176..888) ──
                        <rect x="134" y="192" width="964" height="712" rx="28" fill="#02040A" opacity="0.72" />
                        <rect
                            x="120" y="176" width="964" height="712" rx="28"
                            fill="#141824"
                            stroke={if intro_speaking { VIOLET_LIGHT } else if body_speaking { COBALT_LIGHT } else { "#2A344D" }}
                            stroke-width={if intro_speaking || body_speaking { "2.2" } else { "1.5" }}
                        />

                        // Tray Top Chrome
                        <rect x="121" y="177" width="962" height="88" rx="27" fill="#1A2030" />
                        <rect x="121" y="236" width="962" height="29" fill="#1A2030" />
                        <line x1="120" y1="265" x2="1084" y2="265" stroke="#283248" stroke-width="1" />

                        <rect x="152" y="199" width="44" height="44" rx="12" fill={ELECTRIC_COBALT} />
                        <g transform="translate(162, 209)" stroke="#FFFFFF" stroke-width="2.2" fill="none" stroke-linecap="round" stroke-linejoin="round">
                            <rect x="8" y="2" width="8" height="12" rx="4" />
                            <path d="M5 11a7 7 0 0 0 14 0" />
                            <line x1="12" y1="18" x2="12" y2="22" />
                        </g>
                        <text x="212" y="220" font-family={FONT_DISPLAY} font-size="24" font-weight="700" fill={INK_PRIMARY}>
                            "VoxLoop"
                        </text>
                        <rect x="324" y="199" width="32" height="26" rx="13" fill={ELECTRIC_COBALT} />
                        <text x="340" y="218" text-anchor="middle" font-family={FONT_MONO} font-size="15" font-weight="700" fill="#FFFFFF">
                            "1"
                        </text>
                        <circle cx="218" cy="244" r="5" fill={EMERALD_LIGHT} />
                        <text x="232" y="250" font-family={FONT_SANS} font-size="16" font-weight="500" fill={INK_MUTED}>
                            "Desktop Tray · Active Speaker"
                        </text>

                        {pill(768.0, 203.0, 184.0, 36.0, "● Speaking here", EMERALD_SOFT, BORDER_EMERALD, EMERALD_LIGHT, 15.0)}
                        {pill(966.0, 203.0, 88.0, 36.0, "DND", "#22293A", "#364159", INK_MUTED, 15.0)}

                        // Main Interactive Notification Card inside Popover
                        <rect
                            x="152" y="294" width="900" height="562" rx="22"
                            fill="#0D111A"
                            stroke={if intro_speaking { "#8B5CF6" } else if body_speaking { BORDER_COBALT } else { "#252F45" }}
                            stroke-width={if intro_speaking || body_speaking { "1.8" } else { "1.2" }}
                        />

                        {pill(184.0, 322.0, 148.0, 34.0, "billing-api", COBALT_SOFT, BORDER_COBALT, COBALT_LIGHT, 16.0)}
                        {pill(346.0, 322.0, 148.0, 34.0, "Antigravity", "#1C2334", "#323D54", INK_SECONDARY, 15.0)}
                        <text x="1020" y="346" text-anchor="end" font-family={FONT_MONO} font-size="16" font-weight="500" fill={INK_FAINT}>
                            "just now"
                        </text>

                        // Live Voice Playback Strip (Instant Intro -> Main Voice)
                        <rect
                            x="184" y="378" width="836" height="80" rx="18"
                            fill={if intro_speaking { "#20193E" } else if body_speaking { "#122342" } else { "#141B2B" }}
                            stroke={if intro_speaking { "#8B5CF6" } else if body_speaking { COBALT_LIGHT } else { "#27324A" }}
                            stroke-width="1.4"
                        />
                        <circle
                            cx="218" cy="418" r="14"
                            fill={if intro_speaking { VIOLET } else if body_speaking { ELECTRIC_COBALT } else { "#25314A" }}
                        />
                        <circle
                            cx="218" cy="418" r="5"
                            fill="#FFFFFF"
                        />
                        <text
                            x="248" y="413"
                            font-family={FONT_SANS} font-size="19" font-weight="700"
                            fill={if intro_speaking { VIOLET_LIGHT } else if body_speaking { COBALT_LIGHT } else { INK_SECONDARY }}
                        >
                            {if intro_speaking {
                                "Instant Intro · \"New message from billing-api.\""
                            } else if body_speaking {
                                "Speaking Aloud · US Calm Studio"
                            } else {
                                "Instant Voice Intro + Message Playback"
                            }}
                        </text>
                        <text x="248" y="440" font-family={FONT_SANS} font-size="15" font-weight="500" fill={INK_MUTED}>
                            {if intro_speaking {
                                "Plays immediately while main voice synthesizes in parallel"
                            } else if body_speaking {
                                "Live local Qwen3-TTS audio · zero cloud round-trip"
                            } else {
                                "Tap a quick choice, open a link, or hold one key to reply"
                            }}
                        </text>
                        {waveform_bars(
                            730.0,
                            418.0,
                            24,
                            5.5,
                            5.5,
                            42.0,
                            if intro_speaking { VIOLET_LIGHT } else { COBALT_LIGHT },
                            t,
                            intro_speaking || body_speaking,
                            1.9,
                        )}

                        // Giant Clear Spoken Message Copy
                        <text x="184" y="528" font-family={FONT_DISPLAY} font-size="36" font-weight="700" letter-spacing="-0.6" fill={INK_PRIMARY}>
                            "Staging tests passed. Release to"
                        </text>
                        <text x="184" y="574" font-family={FONT_DISPLAY} font-size="36" font-weight="700" letter-spacing="-0.6" fill={INK_PRIMARY}>
                            "production now, or wait?"
                        </text>

                        // Clickable Links Row (↗ Open PR #42 glows!)
                        <text x="184" y="632" font-family={FONT_MONO} font-size="14" font-weight="700" letter-spacing="1" fill={INK_FAINT}>
                            "CLICKABLE LINKS"
                        </text>
                        {if links_glow {
                            fframes::svgr!(
                                <rect x="178" y="644" width="240" height="62" rx="16" fill={COBALT_LIGHT} opacity={0.14 + 0.12 * pulse} />
                            )
                        } else {
                            Svgr::empty()
                        }}
                        <rect
                            x="184" y="650" width="228" height="50" rx="13"
                            fill={if links_glow { "#182D54" } else { "#162035" }}
                            stroke={if links_glow { COBALT_LIGHT } else { BORDER_COBALT }}
                            stroke-width={if links_glow { "1.8" } else { "1.2" }}
                        />
                        <text x="298" y="682" text-anchor="middle" font-family={FONT_SANS} font-size="20" font-weight="600" fill={COBALT_LIGHT}>
                            "↗ Open PR #42"
                        </text>

                        <rect x="430" y="650" width="228" height="50" rx="13" fill="#162035" stroke={BORDER_COBALT} stroke-width="1.2" />
                        <text x="544" y="682" text-anchor="middle" font-family={FONT_SANS} font-size="20" font-weight="600" fill={COBALT_LIGHT}>
                            "↗ Open Report"
                        </text>

                        // One-Tap Choices Row (Deploy now pulses!)
                        <text x="184" y="742" font-family={FONT_MONO} font-size="14" font-weight="700" letter-spacing="1" fill={INK_FAINT}>
                            "ONE-TAP CHOICES"
                        </text>
                        {if deploy_glow_a > 0.01 {
                            fframes::svgr!(
                                <rect x="176" y="754" width="256" height="74" rx="18" fill={COBALT_LIGHT} opacity={deploy_glow_a} />
                            )
                        } else {
                            Svgr::empty()
                        }}
                        <rect x="184" y="762" width="240" height="58" rx="14" fill={ELECTRIC_COBALT} />
                        <text x="304" y="799" text-anchor="middle" font-family={FONT_SANS} font-size="22" font-weight="700" fill="#FFFFFF">
                            "Deploy now"
                        </text>

                        <rect x="444" y="762" width="168" height="58" rx="14" fill="#1E2536" stroke="#37435C" stroke-width="1.2" />
                        <text x="528" y="799" text-anchor="middle" font-family={FONT_SANS} font-size="22" font-weight="600" fill={INK_SECONDARY}>
                            "Hold"
                        </text>

                        <text x="638" y="798" font-family={FONT_SANS} font-size="19" font-weight="500" fill={INK_MUTED}>
                            "Or hold RightAlt to speak"
                        </text>
                    </g>

                    // ── Floating Android Phone PWA Companion Card (Right) ────
                    <g transform={phone_tr}>
                        <rect x="18" y="24" width="440" height="676" rx="48" fill="#010207" opacity="0.72" />
                        <rect x="0" y="0" width="440" height="676" rx="48" fill="#131825" stroke="#313D58" stroke-width="2" />
                        <rect x="14" y="14" width="412" height="648" rx="38" fill="#0B0F1A" stroke="#222C42" stroke-width="1" />
                        // Speaker notch
                        <rect x="166" y="28" width="108" height="12" rx="6" fill="#1D2538" />

                        <text x="40" y="78" font-family={FONT_DISPLAY} font-size="22" font-weight="700" fill={INK_PRIMARY}>
                            "Android PWA"
                        </text>
                        {pill(260.0, 54.0, 140.0, 30.0, "Earbuds Live", EMERALD_SOFT, BORDER_EMERALD, EMERALD_LIGHT, 13.0)}

                        // Mirrored message card on phone
                        <rect x="34" y="106" width="372" height="316" rx="22" fill="#121826" stroke={if body_speaking { BORDER_COBALT } else { "#263149" }} stroke-width="1.4" />
                        {pill(54.0, 126.0, 126.0, 28.0, "billing-api", COBALT_SOFT, BORDER_COBALT, COBALT_LIGHT, 14.0)}
                        <text x="54" y="196" font-family={FONT_DISPLAY} font-size="24" font-weight="700" fill={INK_PRIMARY}>
                            "Staging tests passed."
                        </text>
                        <text x="54" y="228" font-family={FONT_DISPLAY} font-size="24" font-weight="700" fill={INK_PRIMARY}>
                            "Release now, or wait?"
                        </text>

                        {waveform_bars(56.0, 282.0, 24, 6.0, 7.5, 42.0, if intro_speaking { VIOLET_LIGHT } else { EMERALD_LIGHT }, t, intro_speaking || body_speaking, 3.2)}

                        <rect x="54" y="340" width="160" height="52" rx="13" fill={ELECTRIC_COBALT} />
                        <text x="134" y="373" text-anchor="middle" font-family={FONT_SANS} font-size="18" font-weight="700" fill="#FFFFFF">
                            "Deploy now"
                        </text>
                        <rect x="228" y="340" width="158" height="52" rx="13" fill="#1E2536" stroke="#364159" stroke-width="1" />
                        <text x="307" y="373" text-anchor="middle" font-family={FONT_SANS} font-size="18" font-weight="600" fill={INK_SECONDARY}>
                            "↗ PR #42"
                        </text>

                        // Big Thumb Hold-to-Talk Button at bottom of phone
                        <circle cx="220" cy="534" r="76" fill={CORAL} opacity="0.16" />
                        <circle cx="220" cy="534" r="58" fill="#1C2232" stroke={CORAL_LIGHT} stroke-width="2" />
                        <g transform="translate(204, 514) scale(1.4)" stroke={CORAL_LIGHT} stroke-width="2.2" fill="none" stroke-linecap="round" stroke-linejoin="round">
                            <rect x="8" y="2" width="8" height="12" rx="4" />
                            <path d="M5 11a7 7 0 0 0 14 0" />
                            <line x1="12" y1="18" x2="12" y2="22" />
                        </g>
                        <text x="220" y="628" text-anchor="middle" font-family={FONT_SANS} font-size="16" font-weight="600" fill={INK_MUTED}>
                            "Hold Thumb to Reply"
                        </text>
                    </g>
                </g>
            )
        } else {
            Svgr::empty()
        };

        // ── Act B: Human Replies (Tactile RightAlt + Filler Vanish + Countdown + Shield) ──
        let act_b = if show_act_b {
            let pan_dx = lerp(52.0, 0.0, pan_p);
            let enter_scale = lerp(1.03, 1.0, pan_p);
            let act_b_alpha = ease_out(t, 16.00, 0.55);
            let key_pressed = recording;
            let key_depress = if key_pressed {
                lerp(0.0, 8.0, ease_out(t, 16.8, 0.18))
            } else {
                0.0
            };
            let rec_ring_r = 104.0 + ((t - 16.8).max(0.0) * 62.0) % 110.0;
            let rec_ring_a = if key_pressed {
                (1.0 - (rec_ring_r - 104.0) / 110.0).clamp(0.0, 1.0) * 0.55
            } else {
                0.0
            };

            let win_lit = t >= 18.2 && t < 19.9;
            let and_lit = t >= 19.9 && t < 22.0;

            // Live word-by-word transcription + filler vanish animation (22.2..25.6s)
            let filler_in = ease_out(t, 22.2, 0.30);
            let filler_strike = ease_in_out(t, 23.4, 0.40);
            let filler_vanish = 1.0 - ease_in(t, 24.0, 0.50);
            let clean_shift = ease_in_out(t, 24.0, 0.50);

            let w1_a = ease_out(t, 22.40, 0.25);
            let w2_a = ease_out(t, 22.65, 0.25);
            let w3_a = ease_out(t, 22.90, 0.25);
            let w4_a = ease_out(t, 23.15, 0.25);
            let w5_a = ease_out(t, 23.40, 0.25);
            let w6_a = ease_out(t, 23.65, 0.25);

            // 5s countdown ring (25.8..30.8s)
            let cd_elapsed = (t - 25.8).clamp(0.0, 4.99);
            let cd_num = (5 - cd_elapsed.floor() as i32).max(1);
            let cd_frac = if t >= 25.8 { 1.0 - (cd_elapsed / 5.0) } else { 1.0 };
            let ring_circ = 2.0 * std::f32::consts::PI * 52.0;
            let ring_offset = ring_circ * (1.0 - cd_frac);

            // Mic-bleed shield catches sliding incoming alert card at t = 27.6..28.4s!
            let incoming_p = spring_out(t, 27.6, 0.75);
            let incoming_dx = lerp(84.0, 0.0, incoming_p.clamp(0.0, 1.0));
            let shield_pulse = if countdown_lit {
                0.28 + 0.22 * ((t * 5.0).sin() * 0.5 + 0.5)
            } else {
                0.10
            };

            fframes::svgr!(
                <g transform={camera_transform(960.0, 540.0, enter_scale, pan_dx, 0.0)} opacity={act_b_alpha}>
                    // ── TOP LEFT: Tactile 3D Mechanical RightAlt Hardware Keycap ──
                    <rect
                        x="80" y="166" width="846" height="364" rx="26"
                        fill="#121622"
                        stroke={if key_pressed { CORAL } else { "#2A344D" }}
                        stroke-width={if key_pressed { "2" } else { "1.3" }}
                    />
                    {pill(114.0, 194.0, 216.0, 32.0, "TACTILE PUSH-TO-TALK", CORAL_SOFT, CORAL, CORAL_LIGHT, 14.0)}
                    {if key_pressed {
                        pill(694.0, 194.0, 198.0, 32.0, "● MIC RECORDING", CORAL_SOFT, CORAL, CORAL_LIGHT, 14.0)
                    } else {
                        pill(700.0, 194.0, 192.0, 32.0, "Hold 1 Key to Reply", "#1A2234", BORDER_STRONG, INK_SECONDARY, 14.0)
                    }}

                    // Glowing coral-red hardware keycap stage on left of card
                    <g>
                        <circle cx="304" cy="368" r="142" fill={CORAL} opacity={if key_pressed { "0.20" } else { "0.08" }} />
                        {if rec_ring_a > 0.01 {
                            fframes::svgr!(
                                <circle cx="304" cy="368" r={rec_ring_r} fill="none" stroke={CORAL_LIGHT} stroke-width="2.5" opacity={rec_ring_a} />
                            )
                        } else {
                            Svgr::empty()
                        }}

                        // Keycap base housing (3D bevel depth)
                        <rect x="134" y="294" width="340" height="156" rx="28" fill="#090C14" stroke={if key_pressed { CORAL } else { "#37425E" }} stroke-width="2" />
                        // Animated depressed keycap top face
                        <g transform={Transform::translate(0.0, key_depress)}>
                            <rect
                                x="148" y="280" width="312" height="136" rx="22"
                                fill={if key_pressed { "#3C141C" } else { "#1E2538" }}
                                stroke={if key_pressed { CORAL_LIGHT } else { "#475577" }}
                                stroke-width="2"
                            />
                            <rect x="164" y="294" width="280" height="106" rx="16" fill={if key_pressed { "#4E1722" } else { "#252E45" }} />
                            <text x="304" y="354" text-anchor="middle" font-family={FONT_MONO} font-size="38" font-weight="700" fill="#FFFFFF">
                                "RightAlt"
                            </text>
                            <text x="304" y="384" text-anchor="middle" font-family={FONT_SANS} font-size="16" font-weight="600" fill={if key_pressed { CORAL_LIGHT } else { INK_MUTED }}>
                                "Linux Wayland / X11"
                            </text>
                        </g>
                    </g>

                    // Companion platform keys stacked cleanly on right side of PTT card
                    <rect
                        x="512" y="264" width="380" height="108" rx="18"
                        fill={if win_lit { "#17294F" } else { BG_WELL }}
                        stroke={if win_lit { COBALT_LIGHT } else { BORDER_SUBTLE }}
                        stroke-width={if win_lit { "2" } else { "1.2" }}
                    />
                    <text x="540" y="312" font-family={FONT_MONO} font-size="24" font-weight="700" fill={INK_PRIMARY}>
                        "Ctrl+Shift+Space"
                    </text>
                    <text x="540" y="346" font-family={FONT_SANS} font-size="17" font-weight="500" fill={INK_MUTED}>
                        "Windows 10 / 11 global shortcut"
                    </text>

                    <rect
                        x="512" y="390" width="380" height="108" rx="18"
                        fill={if and_lit { "#102B27" } else { BG_WELL }}
                        stroke={if and_lit { EMERALD_LIGHT } else { BORDER_SUBTLE }}
                        stroke-width={if and_lit { "2" } else { "1.2" }}
                    />
                    <circle cx="546" cy="436" r="14" fill={CORAL_SOFT} stroke={CORAL} stroke-width="1.5" />
                    <circle cx="546" cy="436" r="5.5" fill={CORAL_LIGHT} />
                    <text x="574" y="442" font-family={FONT_DISPLAY} font-size="23" font-weight="700" fill={INK_PRIMARY}>
                        "Thumb Hold-to-Talk"
                    </text>
                    <text x="540" y="474" font-family={FONT_SANS} font-size="17" font-weight="500" fill={INK_MUTED}>
                        "Android PWA & Bluetooth earbuds"
                    </text>

                    // ── TOP RIGHT: Live Word-by-Word Transcription & Filler Vanish ──
                    <rect
                        x="956" y="166" width="884" height="364" rx="26"
                        fill="#121622"
                        stroke={if t >= 22.0 && t < 25.8 { BORDER_EMERALD } else { "#2A344D" }}
                        stroke-width={if t >= 22.0 && t < 25.8 { "2" } else { "1.3" }}
                    />
                    {pill(990.0, 194.0, 268.0, 32.0, "NATURAL SPEECH · LOCAL STT", EMERALD_SOFT, BORDER_EMERALD, EMERALD_LIGHT, 14.0)}
                    <text x="990" y="270" font-family={FONT_DISPLAY} font-size="30" font-weight="700" fill={INK_PRIMARY}>
                        "Speak Naturally — Fillers Vanish Live"
                    </text>

                    // Live waveform bar
                    <rect x="990" y="294" width="816" height="66" rx="16" fill={BG_WELL} stroke={BORDER_SUBTLE} stroke-width="1" />
                    {waveform_bars(1018.0, 327.0, 44, 6.0, 6.5, 40.0, if recording { EMERALD_LIGHT } else { COBALT_LIGHT }, t, recording, 2.7)}
                    <text x="1784" y="334" text-anchor="end" font-family={FONT_MONO} font-size="16" font-weight="700" fill={EMERALD_LIGHT}>
                        "< 300 ms"
                    </text>

                    // Live Transcript Well where "Um," and "uh," visibly strike & vanish!
                    <rect x="990" y="382" width="816" height="118" rx="18" fill="#0A0F1A" stroke={BORDER_EMERALD} stroke-width="1.3" />
                    // Disappearing filler chips
                    {if filler_vanish > 0.02 {
                        let s = lerp(0.5, 1.0, filler_vanish);
                        fframes::svgr!(
                            <g opacity={(filler_in * filler_vanish).clamp(0.0, 1.0)} transform={camera_transform(1110.0, 434.0, s, 0.0, 0.0)}>
                                <rect x="1018" y="408" width="82" height="44" rx="11" fill={CORAL_SOFT} stroke={CORAL} stroke-width="1.2" />
                                <text x="1059" y="438" text-anchor="middle" font-family={FONT_MONO} font-size="22" font-weight="700" fill={CORAL_LIGHT}>"Um,"</text>
                                <line
                                    x1="1028" y1="430"
                                    x2={lerp(1028.0, 1090.0, filler_strike)} y2="430"
                                    stroke="#FFFFFF" stroke-width="2.6"
                                />

                                <rect x="1114" y="408" width="76" height="44" rx="11" fill={CORAL_SOFT} stroke={CORAL} stroke-width="1.2" />
                                <text x="1152" y="438" text-anchor="middle" font-family={FONT_MONO} font-size="22" font-weight="700" fill={CORAL_LIGHT}>"uh,"</text>
                                <line
                                    x1="1124" y1="430"
                                    x2={lerp(1124.0, 1180.0, filler_strike)} y2="430"
                                    stroke="#FFFFFF" stroke-width="2.6"
                                />
                            </g>
                        )
                    } else {
                        Svgr::empty()
                    }}

                    // Clean sentence smoothly slides left to close the gap as fillers vanish!
                    <g transform={Transform::translate(lerp(182.0, 0.0, clean_shift), 0.0)}>
                        <text x="1020" y="440" font-family={FONT_DISPLAY} font-size="29" font-weight="700" fill={EMERALD_LIGHT}>
                            <tspan opacity={w1_a}>"Deploy "</tspan>
                            <tspan opacity={w2_a}>"now "</tspan>
                            <tspan opacity={w3_a}>"and "</tspan>
                            <tspan opacity={w4_a}>"run "</tspan>
                            <tspan opacity={w5_a}>"the "</tspan>
                            <tspan opacity={w6_a}>"smoke tests."</tspan>
                        </text>
                    </g>
                    <g opacity={clean_shift}>
                        {pill(1510.0, 456.0, 276.0, 30.0, "✓ Fillers stripped automatically", EMERALD_SOFT, BORDER_EMERALD, EMERALD_LIGHT, 14.0)}
                    </g>

                    // ── BOTTOM LEFT: 5s Editable Countdown Stage ──────────────
                    <rect
                        x="80" y="556" width="846" height="350" rx="26"
                        fill={if countdown_lit { "#122038" } else { "#121622" }}
                        stroke={if countdown_lit { COBALT_LIGHT } else { "#2A344D" }}
                        stroke-width={if countdown_lit { "2" } else { "1.3" }}
                    />
                    <text x="114" y="608" font-family={FONT_DISPLAY} font-size="28" font-weight="700" fill={INK_PRIMARY}>
                        "5-Second Editable Countdown"
                    </text>
                    <text x="114" y="640" font-family={FONT_SANS} font-size="19" font-weight="400" fill={INK_MUTED}>
                        "Glance, tweak a word, or send immediately before delivery"
                    </text>

                    // Large Radial Countdown Ring
                    <circle cx="192" cy="744" r="52" fill="none" stroke="#1E293B" stroke-width="8" />
                    <circle
                        cx="192" cy="744" r="52" fill="none"
                        stroke={COBALT_LIGHT} stroke-width="8" stroke-linecap="round"
                        stroke-dasharray={ring_circ} stroke-dashoffset={ring_offset}
                        transform="rotate(-90 192 744)"
                    />
                    <text x="192" y="759" text-anchor="middle" font-family={FONT_DISPLAY} font-size="42" font-weight="800" fill={INK_PRIMARY}>
                        {format!("{cd_num}s")}
                    </text>

                    <rect x="278" y="684" width="612" height="114" rx="16" fill="#0A0F1A" stroke={BORDER_COBALT} stroke-width="1.3" />
                    <text x="306" y="732" font-family={FONT_SANS} font-size="24" font-weight="600" fill={INK_PRIMARY}>
                        "\"Deploy now and run the smoke tests.\""
                    </text>
                    <text x="306" y="770" font-family={FONT_SANS} font-size="17" font-weight="500" fill={COBALT_LIGHT}>
                        "Delivering to billing-api · auto-sends at 0s"
                    </text>

                    <rect x="278" y="822" width="236" height="52" rx="14" fill={EMERALD} />
                    <text x="396" y="856" text-anchor="middle" font-family={FONT_SANS} font-size="20" font-weight="700" fill="#FFFFFF">
                        "Send Now"
                    </text>
                    <rect x="534" y="822" width="186" height="52" rx="14" fill="#1D263A" stroke={BORDER_STRONG} stroke-width="1.2" />
                    <text x="627" y="856" text-anchor="middle" font-family={FONT_SANS} font-size="20" font-weight="600" fill={INK_SECONDARY}>
                        "Edit Text"
                    </text>
                    <rect x="738" y="822" width="152" height="52" rx="14" fill="#1A1F2E" stroke="#313B52" stroke-width="1" />
                    <text x="814" y="856" text-anchor="middle" font-family={FONT_SANS} font-size="19" font-weight="500" fill={INK_MUTED}>
                        "Cancel"
                    </text>

                    // ── BOTTOM RIGHT: Animated Mic-Bleed Shield Catching Incoming Alert ──
                    <rect
                        x="956" y="556" width="884" height="350" rx="26"
                        fill={if countdown_lit { "#1B1914" } else { "#121622" }}
                        stroke={if countdown_lit { BORDER_AMBER } else { "#2A344D" }}
                        stroke-width={if countdown_lit { "2" } else { "1.3" }}
                    />
                    {pill(990.0, 586.0, 224.0, 32.0, "MIC-BLEED SHIELD", AMBER_SOFT, BORDER_AMBER, AMBER_LIGHT, 14.0)}
                    <text x="1232" y="611" font-family={FONT_DISPLAY} font-size="26" font-weight="700" fill={INK_PRIMARY}>
                        "Incoming Alerts Auto-Pause"
                    </text>
                    <text x="990" y="652" font-family={FONT_SANS} font-size="19" font-weight="400" fill={INK_MUTED}>
                        "Zero speaker bleed into your microphone while Push-to-Talk is held"
                    </text>

                    // Shield Emblem + Glowing Barrier Arc
                    <g>
                        <circle cx="1096" cy="774" r="76" fill={AMBER_LIGHT} opacity={shield_pulse * 0.4} />
                        <circle cx="1096" cy="774" r="56" fill={AMBER_SOFT} stroke={BORDER_AMBER} stroke-width="2" />
                        // Crisp vector Shield icon
                        <path
                            d="M 1096 742 L 1122 752 V 775 C 1122 792 1110 804 1096 810 C 1082 804 1070 792 1070 775 V 752 Z"
                            fill="#3A2B12" stroke={AMBER_LIGHT} stroke-width="2.6" stroke-linejoin="round"
                        />
                        <path
                            d="M 1085 776 L 1093 784 L 1109 766"
                            fill="none" stroke={EMERALD_LIGHT} stroke-width="3" stroke-linecap="round" stroke-linejoin="round"
                        />
                        // Curved barrier wave catching the alert card
                        <path
                            d="M 1184 700 Q 1218 774 1184 848"
                            fill="none" stroke={AMBER_LIGHT} stroke-width="4" stroke-linecap="round" opacity={shield_pulse + 0.45}
                        />
                    </g>

                    // Incoming alert card sliding in from right and caught cleanly by the shield!
                    {if t < 27.55 {
                        fframes::svgr!(
                            <g>
                                <rect x="1230" y="692" width="574" height="174" rx="20" fill="#0E131F" stroke="#273147" stroke-width="1.2" stroke-dasharray="7 6" />
                                <text x="1517" y="772" text-anchor="middle" font-family={FONT_DISPLAY} font-size="22" font-weight="700" fill={INK_SECONDARY}>
                                    "Shield Armed While Mic Is Open"
                                </text>
                                <text x="1517" y="806" text-anchor="middle" font-family={FONT_SANS} font-size="17" font-weight="400" fill={INK_MUTED}>
                                    "Any agent alert arriving now will auto-pause cleanly"
                                </text>
                            </g>
                        )
                    } else {
                        let card_a = ease_out(t, 27.55, 0.25);
                        fframes::svgr!(
                            <g clip-path="url(#ch3-shield-clip)" opacity={card_a}>
                                <g transform={Transform::translate(incoming_dx, 0.0)}>
                                    <rect x="1230" y="692" width="574" height="174" rx="20" fill="#101521" stroke={BORDER_AMBER} stroke-width="1.6" />
                                    {pill(1258.0, 716.0, 146.0, 30.0, "mobile-app", "#1C2436", BORDER_SUBTLE, INK_SECONDARY, 15.0)}
                                    {pill(1564.0, 716.0, 214.0, 30.0, "● Paused for Mic", AMBER_SOFT, BORDER_AMBER, AMBER_LIGHT, 14.0)}
                                    <text x="1258" y="786" font-family={FONT_DISPLAY} font-size="23" font-weight="700" fill={INK_PRIMARY}>
                                        "\"Schema ready — review migration?\""
                                    </text>
                                    <text x="1258" y="826" font-family={FONT_SANS} font-size="18" font-weight="500" fill={AMBER_LIGHT}>
                                        "Held cleanly in queue · resumes once you release PTT"
                                    </text>
                                </g>
                            </g>
                        )
                    }}
                </g>
            )
        } else {
            Svgr::empty()
        };

        fframes::svgr!(
            <g opacity={fade}>
                <defs>
                    <clipPath id="ch3-shield-clip">
                        <rect x="1210" y="676" width="614" height="208" rx="16" />
                    </clipPath>
                </defs>

                // Deep Obsidian Studio World (#090C14)
                <rect width="1920" height="1080" fill={OBSIDIAN_BG} />
                <circle
                    cx={if pan_p < 0.5 { "520" } else { "320" }}
                    cy="420"
                    r="520"
                    fill={if pan_p > 0.5 && recording { CORAL } else if intro_speaking { VIOLET } else { ELECTRIC_COBALT }}
                    opacity={if pan_p > 0.5 && recording { "0.14" } else { "0.16" }}
                />
                <circle
                    cx="1540" cy="760" r="460"
                    fill={if countdown_lit { AMBER } else { EMERALD }}
                    opacity="0.10"
                />

                // Persistent Chapter Eyebrow & Adaptive Narrator Pill
                <rect x="80" y="98" width="268" height="34" rx="17" fill={COBALT_SOFT} stroke={BORDER_COBALT} stroke-width="1" />
                <text x="214" y="121" text-anchor="middle" font-family={FONT_MONO} font-size="14" font-weight="700" letter-spacing="1" fill={COBALT_LIGHT}>
                    {if pan_p < 0.5 { "03 · AGENT SPEAKS" } else { "03 · HUMAN REPLIES" }}
                </text>
                <text x="370" y="124" font-family={FONT_DISPLAY} font-size="30" font-weight="700" fill={INK_PRIMARY}>
                    {if pan_p < 0.5 {
                        "Everyday Hands-Free Flow — Listen, Tap, or Open Links"
                    } else {
                        "Everyday Hands-Free Flow — Hold One Key & Speak Naturally"
                    }}
                </text>
                {narrator_voice_pill("Voice: Australian Studio Male · AU", false, 1.0)}

                {act_a}
                {act_b}
            </g>
        )
    }
}
