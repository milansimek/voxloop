use fframes::{
    AudioMap, AudioTimestamp::*, AudioTrack, Duration, FFramesContext, Frame, Overlap, Scene, Svgr,
    Transform,
};

use crate::{FONT_DISPLAY, FONT_MONO, FONT_SANS};

use super::theme::*;

#[derive(Debug)]
pub struct Ch2InstallScene;

impl Scene for Ch2InstallScene {
    fn name(&self) -> &'static str {
        "Ch2Setup"
    }

    fn overlap(&self) -> Overlap {
        Overlap::Previous(OVERLAP_SEC)
    }

    fn duration(&self) -> Duration<'_> {
        Duration::Seconds(CH2_DUR)
    }

    fn audio(&self) -> AudioMap<'_> {
        // Measured duration: ch2_install.wav (studio_ca_female) = 23.450s (0.65..24.100)
        AudioMap::from([
            AudioTrack::new("chime.wav", Second(0.35)..Eof).gain_db(-12.5),
            AudioTrack::new("ch2_install.wav", Second(0.65)..Eof)
                .gain_db(-1.9)
                .voice(),
            AudioTrack::new("pop.wav", Second(9.25)..Eof).gain_db(-15.0),
            AudioTrack::new("pop.wav", Second(17.20)..Eof).gain_db(-15.0),
        ])
    }

    fn render_frame<'a>(&'a self, frame: Frame, _ctx: &FFramesContext<'a, '_>) -> Svgr<'a> {
        let t = frame.seconds();
        let total_local = CH2_DUR + OVERLAP_SEC;
        let fade = scene_fade(t, total_local, false, false);

        // Narrative timeline synced to ch2_install.wav:
        // 0.00..2.25s:  Full-bleed Electric Cobalt (#1E44D8) chapter slam ("02 · THIRTY-SECOND SETUP")
        // 2.25..2.90s:  Geometric diagonal/horizontal wipe into Bright Studio Light Canvas (#F5F4EF)
        // 2.25..9.25s:  Step 01 spotlighted (scale 1.07) — One Command Installs Everything
        // 9.25..17.20s: Step 01 -> Emerald Checkmark! Camera pans to Step 02 (Zero Agent Wiring)
        // 17.20..24.9s: Steps 01 & 02 -> Emerald Checkmarks! Camera pans to Step 03 (Paste URL -> Connected!)
        let wipe_p = ease_in_out(t, 2.25, 0.65);
        let wipe_w = lerp(0.5, 1920.0, wipe_p).max(0.5);

        let show_slam = wipe_p < 0.995;
        let show_studio = wipe_p > 0.005;

        // ── Act A: Electric Cobalt Full-Bleed Opener ─────────────────────────
        let slam_layer = if show_slam {
            let p_tag = ease_out(t, 0.20, 0.35);
            let p_title = spring_out(t, 0.30, 0.55);
            let p_sub = ease_out(t, 0.55, 0.40);

            fframes::svgr!(
                <g>
                    <rect width="1920" height="1080" fill={ELECTRIC_COBALT} />
                    <circle cx="1540" cy="540" r="560" fill="#3B82F6" opacity="0.28" />
                    <circle cx="320" cy="840" r="420" fill="#10299E" opacity="0.50" />

                    // Giant kinetic watermark "02"
                    <text
                        x="1760" y="740" text-anchor="end"
                        font-family={FONT_DISPLAY} font-size="440" font-weight="800"
                        letter-spacing="-14" fill="#FFFFFF" opacity="0.09"
                    >"02"</text>

                    {narrator_voice_pill("Voice: Canadian Studio Female · CA", false, p_tag)}

                    <g transform={Transform::translate(0.0, lerp(24.0, 0.0, p_tag))} opacity={p_tag}>
                        <rect x="140" y="346" width="318" height="44" rx="22" fill="#FFFFFF" opacity="0.16" stroke="#FFFFFF" stroke-width="1.2" />
                        <text x="299" y="375" text-anchor="middle" font-family={FONT_MONO} font-size="18" font-weight="700" letter-spacing="2" fill="#FFFFFF">
                            "02 · THIRTY-SECOND SETUP"
                        </text>
                    </g>

                    <g transform={Transform::translate(lerp(-36.0, 0.0, p_title), 0.0)} opacity={ease_out(t, 0.25, 0.35)}>
                        <text
                            x="140" y="528"
                            font-family={FONT_DISPLAY} font-size="122" font-weight="800"
                            letter-spacing="-4" fill="#FFFFFF"
                        >"One command."</text>
                        <text
                            x="140" y="656"
                            font-family={FONT_DISPLAY} font-size="122" font-weight="800"
                            letter-spacing="-4" fill="#BFDBFE"
                        >"Zero wiring."</text>
                    </g>

                    <g transform={Transform::translate(0.0, lerp(18.0, 0.0, p_sub))} opacity={p_sub}>
                        <text x="140" y="736" font-family={FONT_SANS} font-size="30" font-weight="500" fill="#DBEAFE">
                            "Linux · macOS · Windows · Docker — ready to talk in thirty seconds."
                        </text>
                    </g>
                </g>
            )
        } else {
            Svgr::empty()
        };

        // ── Act B: Crisp Light Studio (#F5F4EF) Step-by-Step Camera Pan ──────
        let studio_layer = if show_studio {
            // Smooth sequential focus weights for steps 1 -> 2 -> 3
            let s1_to_s2 = ease_in_out(t, 9.10, 0.65);
            let s2_to_s3 = ease_in_out(t, 17.05, 0.65);

            let f1 = 1.0 - s1_to_s2;
            let f2 = s1_to_s2 * (1.0 - s2_to_s3);
            let f3 = s2_to_s3;

            let sc1 = lerp(0.95, 1.07, f1);
            let sc2 = lerp(0.95, 1.07, f2);
            let sc3 = lerp(0.95, 1.07, f3);

            // Gentle studio camera pan following the active step
            let cam_dx = lerp(34.0, 0.0, s1_to_s2) + lerp(0.0, -34.0, s2_to_s3);

            let done1 = s1_to_s2 > 0.5;
            let done2 = s2_to_s3 > 0.5;
            let active1 = f1 > 0.5;
            let active2 = f2 > 0.5;
            let active3 = f3 > 0.5;

            let connect_pressed = t >= 20.5;
            let connected_pop = spring_out(t, 20.7, 0.55);

            // Skill badges inside Step 02 animate in sequentially when Step 02 spotlights
            let skill_p = |idx: usize| ease_out(t, 9.60 + (idx as f32) * 0.22, 0.42);

            fframes::svgr!(
                <g clip-path="url(#ch2-wipe)">
                    <rect width="1920" height="1080" fill="#F5F4EF" />
                    <circle cx="960" cy="520" r="760" fill="#FFFFFF" opacity="0.65" />

                    // Crisp Light Studio Header
                    <rect x="80" y="98" width="234" height="34" rx="17" fill={COBALT_LIGHT_TINT} stroke={COBALT_LIGHT_BORDER} stroke-width="1" />
                    <text x="197" y="121" text-anchor="middle" font-family={FONT_MONO} font-size="14" font-weight="700" letter-spacing="1" fill={ELECTRIC_COBALT}>
                        "02 · 30-SECOND SETUP"
                    </text>
                    <text x="336" y="125" font-family={FONT_DISPLAY} font-size="32" font-weight="800" letter-spacing="-0.6" fill={LIGHT_INK}>
                        "Three fast steps from zero to hands-free"
                    </text>
                    {narrator_voice_pill("Voice: Canadian Studio Female · CA", true, 1.0)}

                    // Horizontal connecting step rail behind cards
                    <g transform={Transform::translate(cam_dx, 0.0)}>
                        <line x1="376" y1="264" x2="1544" y2="264" stroke="#DCD8CE" stroke-width="4" stroke-linecap="round" />
                        <line
                            x1="376" y1="264"
                            x2={lerp(376.0, 960.0, s1_to_s2) + lerp(0.0, 584.0, s2_to_s3)}
                            y2="264"
                            stroke={EMERALD} stroke-width="4" stroke-linecap="round"
                        />

                        // ── CARD 01: Run One Command (center 376, 540) ───────────
                        <g transform={camera_transform(376.0, 540.0, sc1, 0.0, 0.0)} opacity={lerp(0.76, 1.0, f1)}>
                            <rect x="114" y="246" width="540" height="624" rx="26" fill={LIGHT_SHADOW} opacity={lerp(0.05, 0.14, f1)} />
                            <rect
                                x="106" y="234" width="540" height="624" rx="26"
                                fill={LIGHT_SURFACE}
                                stroke={if active1 { ELECTRIC_COBALT } else if done1 { EMERALD } else { LIGHT_BORDER }}
                                stroke-width={if active1 { "2.4" } else { "1.5" }}
                            />

                            // Oversized step number + done checkmark
                            <text x="138" y="330" font-family={FONT_DISPLAY} font-size="88" font-weight="800" letter-spacing="-3" fill={if active1 { ELECTRIC_COBALT } else if done1 { EMERALD } else { "#CBD5E1" }}>
                                "01"
                            </text>
                            {if done1 {
                                fframes::svgr!(
                                    <g>
                                        <rect x="490" y="268" width="124" height="38" rx="19" fill={EMERALD_LIGHT_TINT} stroke={EMERALD_LIGHT_BORDER} stroke-width="1.2" />
                                        <text x="552" y="293" text-anchor="middle" font-family={FONT_SANS} font-size="16" font-weight="700" fill={EMERALD_DARK}>
                                            "✓ Installed"
                                        </text>
                                    </g>
                                )
                            } else {
                                pill(496.0, 268.0, 118.0, 36.0, "STEP ONE", COBALT_LIGHT_TINT, COBALT_LIGHT_BORDER, ELECTRIC_COBALT, 14.0)
                            }}

                            <text x="138" y="378" font-family={FONT_DISPLAY} font-size="30" font-weight="800" fill={LIGHT_INK}>
                                "Run One Command"
                            </text>
                            <text x="138" y="410" font-family={FONT_SANS} font-size="18" font-weight="500" fill={LIGHT_INK_MUTED}>
                                "Installs local server, speech models & tray"
                            </text>

                            // Crisp dark terminal command wells on porcelain card (high contrast!)
                            <rect x="138" y="436" width="476" height="128" rx="16" fill="#0D1322" stroke="#22304C" stroke-width="1" />
                            {pill(156.0, 452.0, 190.0, 26.0, "Linux · KDE · macOS", "#18284D", BORDER_COBALT, COBALT_LIGHT, 13.0)}
                            <text x="156" y="510" font-family={FONT_MONO} font-size="17" font-weight="500" fill={EMERALD_LIGHT}>
                                "curl -fsSL .../voxloop/ \\"
                            </text>
                            <text x="172" y="540" font-family={FONT_MONO} font-size="17" font-weight="700" fill={AMBER_LIGHT}>
                                "scripts/install.sh | bash -s -- --all"
                            </text>

                            <rect x="138" y="582" width="476" height="106" rx="16" fill="#0D1322" stroke="#22304C" stroke-width="1" />
                            {pill(156.0, 598.0, 152.0, 26.0, "Windows 10 / 11", "#1B253B", BORDER_STRONG, INK_SECONDARY, 13.0)}
                            <text x="156" y="660" font-family={FONT_MONO} font-size="17" font-weight="500" fill={COBALT_LIGHT}>
                                "irm .../scripts/install.ps1 | iex"
                            </text>

                            <rect x="138" y="706" width="476" height="114" rx="16" fill="#0D1322" stroke="#22304C" stroke-width="1" />
                            {pill(156.0, 722.0, 138.0, 26.0, "Docker Image", EMERALD_SOFT, BORDER_EMERALD, EMERALD_LIGHT, 13.0)}
                            <text x="156" y="778" font-family={FONT_MONO} font-size="16" font-weight="500" fill={INK_PRIMARY}>
                                "docker run -p 8787:8787"
                            </text>
                            <text x="156" y="802" font-family={FONT_MONO} font-size="16" font-weight="700" fill={EMERALD_LIGHT}>
                                "ghcr.io/milansimek/voxloop"
                            </text>
                        </g>

                        // ── CARD 02: Zero Manual Agent Wiring (center 960, 540) ──
                        <g transform={camera_transform(960.0, 540.0, sc2, 0.0, 0.0)} opacity={lerp(0.76, 1.0, f2)}>
                            <rect x="698" y="246" width="540" height="624" rx="26" fill={LIGHT_SHADOW} opacity={lerp(0.05, 0.14, f2)} />
                            <rect
                                x="690" y="234" width="540" height="624" rx="26"
                                fill={LIGHT_SURFACE}
                                stroke={if active2 { ELECTRIC_COBALT } else if done2 { EMERALD } else { LIGHT_BORDER }}
                                stroke-width={if active2 { "2.4" } else { "1.5" }}
                            />

                            <text x="722" y="330" font-family={FONT_DISPLAY} font-size="88" font-weight="800" letter-spacing="-3" fill={if active2 { ELECTRIC_COBALT } else if done2 { EMERALD } else { "#CBD5E1" }}>
                                "02"
                            </text>
                            {if done2 {
                                fframes::svgr!(
                                    <g>
                                        <rect x="1084" y="268" width="114" height="38" rx="19" fill={EMERALD_LIGHT_TINT} stroke={EMERALD_LIGHT_BORDER} stroke-width="1.2" />
                                        <text x="1141" y="293" text-anchor="middle" font-family={FONT_SANS} font-size="16" font-weight="700" fill={EMERALD_DARK}>
                                            "✓ Wired"
                                        </text>
                                    </g>
                                )
                            } else {
                                pill(1042.0, 268.0, 156.0, 36.0, "AUTO-DETECT", COBALT_LIGHT_TINT, COBALT_LIGHT_BORDER, ELECTRIC_COBALT, 14.0)
                            }}

                            <text x="722" y="378" font-family={FONT_DISPLAY} font-size="30" font-weight="800" fill={LIGHT_INK}>
                                "Zero Manual Wiring"
                            </text>
                            <text x="722" y="410" font-family={FONT_SANS} font-size="18" font-weight="500" fill={LIGHT_INK_MUTED}>
                                "Drops the skill where your coding agents look"
                            </text>

                            // 4 auto-detected agent rows with crisp animated emerald check pills
                            <g opacity={lerp(0.6, 1.0, skill_p(0))}>
                                <rect x="722" y="440" width="476" height="82" rx="16" fill={LIGHT_WELL} stroke={if active2 { COBALT_LIGHT_BORDER } else { LIGHT_BORDER }} stroke-width="1.2" />
                                <circle cx="754" cy="481" r="10" fill={ELECTRIC_COBALT} />
                                <text x="778" y="489" font-family={FONT_DISPLAY} font-size="24" font-weight="700" fill={LIGHT_INK}>"Claude Code"</text>
                                {pill(1058.0, 465.0, 120.0, 32.0, "✓ Auto-loaded", EMERALD_LIGHT_TINT, EMERALD_LIGHT_BORDER, EMERALD_DARK, 14.0)}
                            </g>

                            <g opacity={lerp(0.6, 1.0, skill_p(1))}>
                                <rect x="722" y="536" width="476" height="82" rx="16" fill={LIGHT_WELL} stroke={if active2 { EMERALD_LIGHT_BORDER } else { LIGHT_BORDER }} stroke-width="1.2" />
                                <circle cx="754" cy="577" r="10" fill={EMERALD_DARK} />
                                <text x="778" y="585" font-family={FONT_DISPLAY} font-size="24" font-weight="700" fill={LIGHT_INK}>"Antigravity"</text>
                                {pill(1058.0, 561.0, 120.0, 32.0, "✓ Auto-loaded", EMERALD_LIGHT_TINT, EMERALD_LIGHT_BORDER, EMERALD_DARK, 14.0)}
                            </g>

                            <g opacity={lerp(0.6, 1.0, skill_p(2))}>
                                <rect x="722" y="632" width="476" height="82" rx="16" fill={LIGHT_WELL} stroke={if active2 { VIOLET_LIGHT_BORDER } else { LIGHT_BORDER }} stroke-width="1.2" />
                                <circle cx="754" cy="673" r="10" fill={VIOLET} />
                                <text x="778" y="681" font-family={FONT_DISPLAY} font-size="24" font-weight="700" fill={LIGHT_INK}>"OpenCode"</text>
                                {pill(1058.0, 657.0, 120.0, 32.0, "✓ Auto-loaded", EMERALD_LIGHT_TINT, EMERALD_LIGHT_BORDER, EMERALD_DARK, 14.0)}
                            </g>

                            <g opacity={lerp(0.6, 1.0, skill_p(3))}>
                                <rect x="722" y="728" width="476" height="82" rx="16" fill={LIGHT_WELL} stroke={if active2 { AMBER_LIGHT_BORDER } else { LIGHT_BORDER }} stroke-width="1.2" />
                                <circle cx="754" cy="769" r="10" fill={AMBER} />
                                <text x="778" y="777" font-family={FONT_DISPLAY} font-size="24" font-weight="700" fill={LIGHT_INK}>"Hermes"</text>
                                {pill(1058.0, 753.0, 120.0, 32.0, "✓ Auto-loaded", EMERALD_LIGHT_TINT, EMERALD_LIGHT_BORDER, EMERALD_DARK, 14.0)}
                            </g>
                        </g>

                        // ── CARD 03: Paste Tailscale URL -> Ready! (center 1544, 540) ──
                        <g transform={camera_transform(1544.0, 540.0, sc3, 0.0, 0.0)} opacity={lerp(0.76, 1.0, f3)}>
                            <rect x="1282" y="246" width="540" height="624" rx="26" fill={LIGHT_SHADOW} opacity={lerp(0.05, 0.14, f3)} />
                            <rect
                                x="1274" y="234" width="540" height="624" rx="26"
                                fill={LIGHT_SURFACE}
                                stroke={if connect_pressed { EMERALD } else if active3 { ELECTRIC_COBALT } else { LIGHT_BORDER }}
                                stroke-width={if active3 { "2.4" } else { "1.5" }}
                            />

                            <text x="1306" y="330" font-family={FONT_DISPLAY} font-size="88" font-weight="800" letter-spacing="-3" fill={if connect_pressed { EMERALD } else if active3 { ELECTRIC_COBALT } else { "#CBD5E1" }}>
                                "03"
                            </text>
                            {if connect_pressed {
                                pill(1656.0, 268.0, 126.0, 36.0, "✓ Live Now", EMERALD_LIGHT_TINT, EMERALD_LIGHT_BORDER, EMERALD_DARK, 15.0)
                            } else {
                                pill(1656.0, 268.0, 126.0, 36.0, "STEP THREE", COBALT_LIGHT_TINT, COBALT_LIGHT_BORDER, ELECTRIC_COBALT, 14.0)
                            }}

                            <text x="1306" y="378" font-family={FONT_DISPLAY} font-size="30" font-weight="800" fill={LIGHT_INK}>
                                "Paste URL & Talk"
                            </text>
                            <text x="1306" y="410" font-family={FONT_SANS} font-size="18" font-weight="500" fill={LIGHT_INK_MUTED}>
                                "Open Desktop Tray or install Phone PWA"
                            </text>

                            // Two crisp device tiles
                            <rect x="1306" y="438" width="228" height="106" rx="16" fill={LIGHT_WELL} stroke={LIGHT_BORDER} stroke-width="1" />
                            <text x="1328" y="476" font-family={FONT_DISPLAY} font-size="20" font-weight="700" fill={LIGHT_INK}>"Desktop Tray"</text>
                            <text x="1328" y="504" font-family={FONT_SANS} font-size="15" font-weight="500" fill={LIGHT_INK_MUTED}>"Linux · Win · macOS"</text>
                            <text x="1328" y="528" font-family={FONT_SANS} font-size="14" font-weight="600" fill={ELECTRIC_COBALT}>"Global PTT shortcuts"</text>

                            <rect x="1554" y="438" width="228" height="106" rx="16" fill={LIGHT_WELL} stroke={LIGHT_BORDER} stroke-width="1" />
                            <text x="1576" y="476" font-family={FONT_DISPLAY} font-size="20" font-weight="700" fill={LIGHT_INK}>"Android PWA"</text>
                            <text x="1576" y="504" font-family={FONT_SANS} font-size="15" font-weight="500" fill={LIGHT_INK_MUTED}>"Install from Chrome"</text>
                            <text x="1576" y="528" font-family={FONT_SANS} font-size="14" font-weight="600" fill={EMERALD_DARK}>"Earbuds + Web Push"</text>

                            // Tailscale URL Input Mockup
                            <text x="1306" y="582" font-family={FONT_MONO} font-size="14" font-weight="700" fill={LIGHT_INK_MUTED}>
                                "SERVER URL (HTTPS VIA TAILSCALE)"
                            </text>
                            <rect x="1306" y="596" width="476" height="58" rx="14" fill="#0D1322" stroke={ELECTRIC_COBALT} stroke-width="1.6" />
                            <text x="1328" y="633" font-family={FONT_MONO} font-size="21" font-weight="500" fill="#F8FAFC">
                                "https://voxloop.example.ts.net"
                            </text>

                            // Animated Connect Button + Live Connected Confirmation
                            <rect
                                x="1306" y="672" width="476" height="54" rx="14"
                                fill={if connect_pressed { EMERALD } else { ELECTRIC_COBALT }}
                            />
                            <text x="1544" y="707" text-anchor="middle" font-family={FONT_SANS} font-size="21" font-weight="700" fill="#FFFFFF">
                                {if connect_pressed { "✓ Connected to Private Server" } else { "Connect & Start Listening" }}
                            </text>

                            <g
                                opacity={if connect_pressed { connected_pop.clamp(0.0, 1.0) } else { 0.45 }}
                                transform={Transform::translate(0.0, if connect_pressed { lerp(10.0, 0.0, connected_pop.clamp(0.0, 1.0)) } else { 0.0 })}
                            >
                                <rect x="1306" y="744" width="476" height="82" rx="16" fill={EMERALD_LIGHT_TINT} stroke={EMERALD_LIGHT_BORDER} stroke-width="1.4" />
                                <circle cx="1338" cy="785" r="8" fill={EMERALD} />
                                <text x="1360" y="778" font-family={FONT_DISPLAY} font-size="21" font-weight="700" fill={EMERALD_DARK}>
                                    "Ready to Talk Hands-Free"
                                </text>
                                <text x="1360" y="807" font-family={FONT_SANS} font-size="16" font-weight="500" fill="#065F46">
                                    "Your coding agents are already listening."
                                </text>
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
                    <clipPath id="ch2-wipe">
                        <rect x="0" y="0" width={wipe_w} height="1080" />
                    </clipPath>
                </defs>
                {slam_layer}
                {studio_layer}
            </g>
        )
    }
}
