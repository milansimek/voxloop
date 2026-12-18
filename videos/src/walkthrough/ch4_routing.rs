use fframes::{
    AudioMap, AudioTimestamp::*, AudioTrack, Duration, FFramesContext, Frame, Overlap, Scene, Svgr,
    Transform,
};

use crate::{FONT_DISPLAY, FONT_MONO, FONT_SANS};

use super::theme::*;

#[derive(Debug)]
pub struct Ch4RoutingScene;

/// Evaluate a point along the 3-segment rounded-elbow routing conduit from Spoken Quote
/// through the clear y=293 corridor and down the x=1248 gutter into Target Session.
fn conduit_point(target_y: f32, u: f32) -> (f32, f32) {
    // Segments: (296,266)->(296,293) [27], (296,293)->(1248,293) [952],
    //           (1248,293)->(1248,target_y) [target_y-293], (1248,target_y)->(1282,target_y) [34]
    let d1 = 27.0_f32;
    let d2 = 952.0_f32;
    let d3 = (target_y - 293.0).max(1.0);
    let d4 = 34.0_f32;
    let total = d1 + d2 + d3 + d4;
    let s = u.clamp(0.0, 1.0) * total;
    if s < d1 {
        (296.0, 266.0 + s)
    } else if s < d1 + d2 {
        (296.0 + (s - d1), 293.0)
    } else if s < d1 + d2 + d3 {
        (1248.0, 293.0 + (s - d1 - d2))
    } else {
        (1248.0 + (s - d1 - d2 - d3), target_y)
    }
}

impl Scene for Ch4RoutingScene {
    fn name(&self) -> &'static str {
        "Ch4Routing"
    }

    fn overlap(&self) -> Overlap {
        Overlap::Previous(OVERLAP_SEC)
    }

    fn duration(&self) -> Duration<'_> {
        Duration::Seconds(CH4_DUR)
    }

    fn audio(&self) -> AudioMap<'_> {
        // Measured duration: ch4_routing.wav (studio_ie_female) = 26.831s (0.65..27.481)
        AudioMap::from([
            AudioTrack::new("chime.wav", Second(0.35)..Eof).gain_db(-12.5),
            AudioTrack::new("ch4_routing.wav", Second(0.65)..Eof)
                .gain_db(-1.8)
                .voice(),
            AudioTrack::new("pop.wav", Second(10.35)..Eof).gain_db(-15.0),
            AudioTrack::new("pop.wav", Second(17.70)..Eof).gain_db(-15.0),
        ])
    }

    fn render_frame<'a>(&'a self, frame: Frame, _ctx: &FFramesContext<'a, '_>) -> Svgr<'a> {
        let t = frame.seconds();
        let total_local = CH4_DUR + OVERLAP_SEC;
        let fade = scene_fade(t, total_local, false, false);

        // Narrative beats synced to ch4_routing.wav:
        // 0.65..6.40s:  "Main Claude, check the mobile tables" -> beam fires straight to Main Claude!
        // 6.40..10.40s: "Billing API, rerun tests" (bypassing open ops-runner card!) -> beam hits billing-api!
        // 10.40..17.70s: Smart Routing (typos, "no wait" self-corrections, optional LLM fallback)
        // 17.70..28.3s: Dynamic 3-Device Room Stage (Kubuntu 75% DND, Windows 60% Silent, Android 90% Active Speaker!)
        let show_second_ex = t >= 6.4 && t < 10.4;
        let router_lit = t >= 10.4 && t < 17.8;
        let self_corr_lit = t >= 13.0 && t < 17.6;
        let llm_lit = t >= 14.8 && t < 17.8;
        let sync_lit = t >= 17.6;

        let claude_selected = !show_second_ex;
        let billing_selected = show_second_ex;

        let enter = ease_out(t, 0.25, 0.48);
        let dash = -(t * 72.0) % 32.0;

        // Animated glowing routing conduit sweeping cleanly through the dedicated y=293 corridor
        // ABOVE the bypassed Open Card & Smart Router (zero overlap!) and turning down x=1248 gutter!
        let target_y = if claude_selected { 430.0 } else { 546.0 };
        let beam_path = format!(
            "M 296 266 Q 296 293 324 293 L 1222 293 Q 1248 293 1248 319 L 1248 {:.1} Q 1248 {:.1} 1278 {:.1}",
            target_y - 24.0,
            target_y,
            target_y
        );
        let orb_u = (t * 0.58) % 1.0;
        let (orb_x, orb_y) = conduit_point(target_y, orb_u);

        // Live animated Volume Slider thumbs (glide smoothly when device stage spotlights at t >= 17.6s!)
        let vol_glide = ease_in_out(t, 18.2, 2.2);
        let vol_kubuntu = lerp(0.28, 0.75, vol_glide);
        let vol_windows = lerp(0.22, 0.60, vol_glide);
        let vol_android = lerp(0.35, 0.90, vol_glide);
        let kubuntu_pct = format!("{}%", (vol_kubuntu * 100.0).round() as i32);
        let windows_pct = format!("{}%", (vol_windows * 100.0).round() as i32);
        let android_pct = format!("{}%", (vol_android * 100.0).round() as i32);

        // Active Speaker concentric emerald sound rings ONLY on Android Earbuds!
        let ring1_r = 22.0 + ((t * 36.0) % 44.0);
        let ring1_a = (1.0 - (ring1_r - 22.0) / 44.0).clamp(0.0, 1.0) * 0.65;
        let ring2_r = 22.0 + (((t + 0.6) * 36.0) % 44.0);
        let ring2_a = (1.0 - (ring2_r - 22.0) / 44.0).clamp(0.0, 1.0) * 0.65;

        // Subtle focus lift on the 3-device room stage during 17.6..28.3s
        let room_lift = ease_in_out(t, 17.6, 0.55);
        let top_dim = lerp(1.0, 0.76, room_lift);
        let room_scale = lerp(0.99, 1.02, room_lift);

        let agent_badge_txt = if show_second_ex { "Billing API" } else { "Main Claude" };
        let agent_badge_w = if show_second_ex { 256.0 } else { 290.0 };
        let rest_quote = if show_second_ex {
            ", rerun the tests\""
        } else {
            ", check the mobile tables\""
        };
        let rest_x = 152.0 + agent_badge_w + 6.0;

        fframes::svgr!(
            <g opacity={fade}>
                // Crisp Warm Porcelain Studio Canvas (#F4F3EE)
                <rect width="1920" height="1080" fill={LIGHT_BG_ALT} />
                <circle cx="960" cy="400" r="780" fill="#FFFFFF" opacity="0.68" />
                <circle cx="1560" cy="780" r="420" fill={EMERALD} opacity={if sync_lit { "0.09" } else { "0.04" }} />

                // Adaptive Header & Narrator Pill
                <g opacity={enter}>
                    <rect x="80" y="98" width="248" height="34" rx="17" fill={COBALT_LIGHT_TINT} stroke={COBALT_LIGHT_BORDER} stroke-width="1" />
                    <text x="204" y="121" text-anchor="middle" font-family={FONT_MONO} font-size="14" font-weight="700" letter-spacing="1" fill={ELECTRIC_COBALT}>
                        "04 · SMART ROUTING"
                    </text>
                    <text x="348" y="124" font-family={FONT_DISPLAY} font-size="30" font-weight="800" letter-spacing="-0.5" fill={LIGHT_INK}>
                        "Name any agent anytime — synced cleanly across every device"
                    </text>
                    {narrator_voice_pill("Voice: Irish Studio Female · IE", true, enter)}
                </g>

                // ── Top Giant Spoken Quote Banner (y = 148..272) ─────────────
                <g opacity={(enter * top_dim).clamp(0.0, 1.0)} transform={Transform::translate(0.0, lerp(16.0, 0.0, enter))}>
                    <rect x="86" y="156" width="1760" height="118" rx="24" fill={LIGHT_SHADOW} opacity="0.07" />
                    <rect x="80" y="148" width="1760" height="118" rx="24" fill={LIGHT_SURFACE} stroke={ELECTRIC_COBALT} stroke-width="1.8" />

                    // Giant kinetic spoken quote with cobalt highlight pill on the agent name!
                    <text x="116" y="222" font-family={FONT_DISPLAY} font-size="48" font-weight="800" fill={LIGHT_INK_MUTED}>
                        "\""
                    </text>
                    <rect
                        x="152" y="172" width={agent_badge_w} height="68" rx="18"
                        fill={ELECTRIC_COBALT}
                    />
                    <text
                        x={152.0 + agent_badge_w / 2.0} y="222" text-anchor="middle"
                        font-family={FONT_DISPLAY} font-size="44" font-weight="800" letter-spacing="-1" fill="#FFFFFF"
                    >
                        {agent_badge_txt}
                    </text>
                    <text
                        x={rest_x} y="222"
                        font-family={FONT_DISPLAY} font-size="44" font-weight="800" letter-spacing="-1" fill={LIGHT_INK}
                    >
                        {rest_quote}
                    </text>

                    // Self-correction awareness pill on far right
                    <rect
                        x="1308" y="182" width="500" height="50" rx="25"
                        fill={if self_corr_lit { AMBER_LIGHT_TINT } else { LIGHT_WELL }}
                        stroke={if self_corr_lit { AMBER } else { LIGHT_BORDER }}
                        stroke-width={if self_corr_lit { "1.8" } else { "1.1" }}
                    />
                    <text
                        x="1558" y="214" text-anchor="middle"
                        font-family={FONT_SANS} font-size="18" font-weight="700"
                        fill={if self_corr_lit { "#92400E" } else { LIGHT_INK_SEC }}
                    >
                        "Handles \"no wait, send to mobile-app\""
                    </text>
                </g>

                // ── Middle Routing Stage (y = 294..622) ──────────────────────
                <g opacity={(enter * top_dim).clamp(0.0, 1.0)}>
                    // Left: Dimmed Currently Open Card (visibly bypassed by the arc!)
                    <rect x="80" y="320" width="414" height="296" rx="22" fill={LIGHT_WELL} stroke={LIGHT_BORDER} stroke-width="1.3" />
                    <text x="110" y="358" font-family={FONT_MONO} font-size="14" font-weight="700" letter-spacing="0.8" fill={LIGHT_INK_MUTED}>
                        "CURRENTLY OPEN CARD"
                    </text>
                    {pill(352.0, 336.0, 118.0, 28.0, "Bypassed", "#E7E5DE", LIGHT_BORDER_STRONG, LIGHT_INK_MUTED, 13.0)}

                    <rect x="110" y="382" width="354" height="132" rx="16" fill={LIGHT_SURFACE} opacity="0.72" stroke={LIGHT_BORDER} stroke-width="1" />
                    {pill(130.0, 400.0, 128.0, 28.0, "ops-runner", LIGHT_WELL, LIGHT_BORDER, LIGHT_INK_SEC, 14.0)}
                    <text x="130" y="458" font-family={FONT_SANS} font-size="21" font-weight="600" fill={LIGHT_INK_SEC}>
                        "Nightly backup finished."
                    </text>
                    <text x="130" y="492" font-family={FONT_SANS} font-size="16" font-weight="500" fill={LIGHT_INK_MUTED}>
                        "Open on screen — untouched"
                    </text>
                    <text x="110" y="556" font-family={FONT_SANS} font-size="17" font-weight="500" fill={LIGHT_INK_MUTED}>
                        "Say another agent's name and it routes"
                    </text>
                    <text x="110" y="582" font-family={FONT_SANS} font-size="17" font-weight="500" fill={LIGHT_INK_MUTED}>
                        "past this card automatically."
                    </text>

                    // Center: Smart Routing Engine Hub
                    <rect x="556" y="328" width="664" height="296" rx="24" fill={LIGHT_SHADOW} opacity="0.06" />
                    <rect
                        x="550" y="320" width="664" height="296" rx="24"
                        fill={LIGHT_SURFACE}
                        stroke={if router_lit { ELECTRIC_COBALT } else { LIGHT_BORDER }}
                        stroke-width={if router_lit { "2.2" } else { "1.4" }}
                    />
                    <text x="582" y="366" font-family={FONT_DISPLAY} font-size="28" font-weight="800" fill={LIGHT_INK}>
                        "Smart Routing Engine"
                    </text>
                    {pill(992.0, 340.0, 192.0, 32.0, "Instant + Fallback", COBALT_LIGHT_TINT, COBALT_LIGHT_BORDER, ELECTRIC_COBALT, 15.0)}

                    <rect x="582" y="394" width="600" height="94" rx="16" fill={LIGHT_WELL} stroke={EMERALD_LIGHT_BORDER} stroke-width="1.3" />
                    {pill(602.0, 410.0, 108.0, 26.0, "STAGE 1", EMERALD_LIGHT_TINT, EMERALD_LIGHT_BORDER, EMERALD_DARK, 13.0)}
                    <text x="726" y="430" font-family={FONT_SANS} font-size="21" font-weight="700" fill={LIGHT_INK}>
                        "Typos, Phonetics & Self-Corrections"
                    </text>
                    <text x="602" y="468" font-family={FONT_SANS} font-size="17" font-weight="500" fill={LIGHT_INK_SEC}>
                        "Matches spoken names & strips \"no wait...\" in milliseconds"
                    </text>

                    <rect
                        x="582" y="504" width="600" height="90" rx="16"
                        fill={if llm_lit { VIOLET_LIGHT_TINT } else { LIGHT_WELL }}
                        stroke={if llm_lit { VIOLET } else { LIGHT_BORDER }}
                        stroke-width={if llm_lit { "1.8" } else { "1.1" }}
                    />
                    {pill(602.0, 518.0, 178.0, 26.0, "STAGE 2 · OPTIONAL", VIOLET_LIGHT_TINT, VIOLET_LIGHT_BORDER, VIOLET, 13.0)}
                    <text x="796" y="538" font-family={FONT_SANS} font-size="21" font-weight="700" fill={LIGHT_INK}>
                        "Optional LLM Fallback Router"
                    </text>
                    <text x="602" y="574" font-family={FONT_SANS} font-size="17" font-weight="500" fill={LIGHT_INK_SEC}>
                        "Resolves natural phrasing when several sessions could match"
                    </text>

                    // Right: Live Agent Target Cards
                    <rect x="1282" y="320" width="558" height="296" rx="24" fill={LIGHT_SURFACE} stroke={EMERALD} stroke-width="1.6" />
                    <text x="1312" y="358" font-family={FONT_MONO} font-size="14" font-weight="700" letter-spacing="0.8" fill={EMERALD_DARK}>
                        "DELIVERED STRAIGHT TO SESSION"
                    </text>

                    // Target 1: Main Claude
                    <rect
                        x="1312" y="378" width="498" height="106" rx="16"
                        fill={if claude_selected { EMERALD_LIGHT_TINT } else { LIGHT_WELL }}
                        stroke={if claude_selected { EMERALD } else { LIGHT_BORDER }}
                        stroke-width={if claude_selected { "2" } else { "1.1" }}
                    />
                    <circle cx="1342" cy="414" r="8" fill={if claude_selected { EMERALD } else { LIGHT_INK_MUTED }} />
                    <text x="1364" y="422" font-family={FONT_DISPLAY} font-size="25" font-weight="800" fill={LIGHT_INK}>
                        "Main Claude"
                    </text>
                    {if claude_selected {
                        pill(1614.0, 396.0, 174.0, 32.0, "✓ Routed Here", EMERALD, EMERALD, "#FFFFFF", 15.0)
                    } else {
                        pill(1660.0, 396.0, 128.0, 32.0, "Listening", LIGHT_SURFACE, LIGHT_BORDER, LIGHT_INK_MUTED, 14.0)
                    }}
                    <text x="1342" y="462" font-family={FONT_SANS} font-size="19" font-weight="600" fill={if claude_selected { EMERALD_DARK } else { LIGHT_INK_MUTED }}>
                        {if claude_selected { "→ \"check the mobile tables\"" } else { "Standing by cleanly" }}
                    </text>

                    // Target 2: billing-api
                    <rect
                        x="1312" y="498" width="498" height="98" rx="16"
                        fill={if billing_selected { EMERALD_LIGHT_TINT } else { LIGHT_WELL }}
                        stroke={if billing_selected { EMERALD } else { LIGHT_BORDER }}
                        stroke-width={if billing_selected { "2" } else { "1.1" }}
                    />
                    <circle cx="1342" cy="534" r="8" fill={if billing_selected { EMERALD } else { LIGHT_INK_MUTED }} />
                    <text x="1364" y="542" font-family={FONT_DISPLAY} font-size="25" font-weight="800" fill={LIGHT_INK}>
                        "billing-api"
                    </text>
                    {if billing_selected {
                        pill(1614.0, 516.0, 174.0, 32.0, "✓ Routed Here", EMERALD, EMERALD, "#FFFFFF", 15.0)
                    } else {
                        pill(1660.0, 516.0, 128.0, 32.0, "Listening", LIGHT_SURFACE, LIGHT_BORDER, LIGHT_INK_MUTED, 14.0)
                    }}
                    <text x="1342" y="578" font-family={FONT_SANS} font-size="19" font-weight="600" fill={if billing_selected { EMERALD_DARK } else { LIGHT_INK_MUTED }}>
                        {if billing_selected { "→ \"rerun the tests\"" } else { "Standing by cleanly" }}
                    </text>

                    // DRAMATIC ANIMATED ROUTING ARC BEAM (sweeping over the bypassed Open Card!)
                    <path
                        d={beam_path.clone()}
                        fill="none" stroke={ELECTRIC_COBALT} stroke-width="10"
                        stroke-linecap="round" opacity="0.14"
                    />
                    <path
                        d={beam_path}
                        fill="none" stroke={ELECTRIC_COBALT} stroke-width="3.6"
                        stroke-dasharray="14 10" stroke-dashoffset={dash}
                        stroke-linecap="round"
                    />
                    <circle cx={orb_x} cy={orb_y} r="13" fill={ELECTRIC_COBALT} opacity="0.26" />
                    <circle cx={orb_x} cy={orb_y} r="6.5" fill={EMERALD} stroke="#FFFFFF" stroke-width="2" />
                </g>

                // ── Bottom Dynamic 3-Device Room Stage (y = 644..916) ────────
                <g transform={camera_transform(960.0, 780.0, room_scale, 0.0, lerp(0.0, -6.0, room_lift))}>
                    <rect x="86" y="652" width="1760" height="266" rx="24" fill={LIGHT_SHADOW} opacity={lerp(0.06, 0.12, room_lift)} />
                    <rect
                        x="80" y="644" width="1760" height="266" rx="24"
                        fill={LIGHT_SURFACE}
                        stroke={if sync_lit { EMERALD } else { LIGHT_BORDER }}
                        stroke-width={if sync_lit { "2.2" } else { "1.4" }}
                    />
                    <text x="114" y="692" font-family={FONT_DISPLAY} font-size="27" font-weight="800" fill={LIGHT_INK}>
                        "Synced Across Every Device — Active Speaker, DND & Per-Device Volume"
                    </text>
                    {pill(1442.0, 664.0, 366.0, 36.0, "Never speaks on two devices at once", EMERALD_LIGHT_TINT, EMERALD_LIGHT_BORDER, EMERALD_DARK, 15.0)}

                    // Device 1: Kubuntu Desktop (75% · Silent DND)
                    <rect x="114" y="718" width="540" height="168" rx="18" fill={LIGHT_WELL} stroke={LIGHT_BORDER} stroke-width="1.2" />
                    <text x="142" y="758" font-family={FONT_DISPLAY} font-size="23" font-weight="800" fill={LIGHT_INK}>
                        "Kubuntu Desktop"
                    </text>
                    {pill(484.0, 734.0, 146.0, 30.0, "Silent · DND", AMBER_LIGHT_TINT, AMBER_LIGHT_BORDER, "#92400E", 14.0)}
                    <text x="142" y="794" font-family={FONT_SANS} font-size="17" font-weight="500" fill={LIGHT_INK_MUTED}>
                        "Cards still arrive quietly in your tray"
                    </text>
                    // Animated Volume Slider -> 75%
                    <text x="142" y="852" font-family={FONT_MONO} font-size="15" font-weight="700" fill={LIGHT_INK_SEC}>"VOL"</text>
                    <rect x="190" y="841" width="368" height="11" rx="5.5" fill="#D5D2C8" />
                    <rect x="190" y="841" width={(368.0 * vol_kubuntu).max(4.0)} height="11" rx="5.5" fill="#64748B" />
                    <circle cx={190.0 + 368.0 * vol_kubuntu} cy="846.5" r="11" fill={LIGHT_SURFACE} stroke="#475569" stroke-width="2.5" />
                    <text x="630" y="852" text-anchor="end" font-family={FONT_MONO} font-size="17" font-weight="700" fill={LIGHT_INK_SEC}>
                        {kubuntu_pct}
                    </text>

                    // Device 2: Windows 10 Tray (60% · Silent)
                    <rect x="686" y="718" width="540" height="168" rx="18" fill={LIGHT_WELL} stroke={LIGHT_BORDER} stroke-width="1.2" />
                    <text x="714" y="758" font-family={FONT_DISPLAY} font-size="23" font-weight="800" fill={LIGHT_INK}>
                        "Windows 10 Tray"
                    </text>
                    {pill(1086.0, 734.0, 116.0, 30.0, "Silent", LIGHT_SURFACE, LIGHT_BORDER, LIGHT_INK_MUTED, 14.0)}
                    <text x="714" y="794" font-family={FONT_SANS} font-size="17" font-weight="500" fill={LIGHT_INK_MUTED}>
                        "One click claims Active Speaker here"
                    </text>
                    // Animated Volume Slider -> 60%
                    <text x="714" y="852" font-family={FONT_MONO} font-size="15" font-weight="700" fill={LIGHT_INK_SEC}>"VOL"</text>
                    <rect x="762" y="841" width="368" height="11" rx="5.5" fill="#D5D2C8" />
                    <rect x="762" y="841" width={(368.0 * vol_windows).max(4.0)} height="11" rx="5.5" fill={ELECTRIC_COBALT} />
                    <circle cx={762.0 + 368.0 * vol_windows} cy="846.5" r="11" fill={LIGHT_SURFACE} stroke={ELECTRIC_COBALT} stroke-width="2.5" />
                    <text x="1202" y="852" text-anchor="end" font-family={FONT_MONO} font-size="17" font-weight="700" fill={ELECTRIC_COBALT}>
                        {windows_pct}
                    </text>

                    // Device 3: Android Earbuds (90% · ONLY Active Speaker with radiating sound rings!)
                    <rect x="1258" y="718" width="550" height="168" rx="18" fill={EMERALD_LIGHT_TINT} stroke={EMERALD} stroke-width="2" />
                    <text x="1286" y="758" font-family={FONT_DISPLAY} font-size="23" font-weight="800" fill={LIGHT_INK}>
                        "Android Earbuds"
                    </text>
                    {pill(1522.0, 734.0, 178.0, 30.0, "● Active Speaker", EMERALD, EMERALD, "#FFFFFF", 14.0)}
                    <text x="1286" y="794" font-family={FONT_SANS} font-size="17" font-weight="600" fill="#065F46">
                        "Only device speaking · Web Push live"
                    </text>

                    // Radiating sound rings ONLY on the Active Speaker!
                    <circle cx="1752" cy="774" r={ring1_r} fill="none" stroke={EMERALD} stroke-width="2.2" opacity={ring1_a} />
                    <circle cx="1752" cy="774" r={ring2_r} fill="none" stroke={EMERALD_DARK} stroke-width="1.8" opacity={ring2_a} />
                    <circle cx="1752" cy="774" r="16" fill={EMERALD} />
                    <circle cx="1752" cy="774" r="6" fill="#FFFFFF" />

                    // Animated Volume Slider -> 90%
                    <text x="1286" y="852" font-family={FONT_MONO} font-size="15" font-weight="700" fill={EMERALD_DARK}>"VOL"</text>
                    <rect x="1334" y="841" width="376" height="11" rx="5.5" fill="#A7F3D0" />
                    <rect x="1334" y="841" width={(376.0 * vol_android).max(4.0)} height="11" rx="5.5" fill={EMERALD_DARK} />
                    <circle cx={1334.0 + 376.0 * vol_android} cy="846.5" r="11" fill={LIGHT_SURFACE} stroke={EMERALD_DARK} stroke-width="2.8" />
                    <text x="1784" y="852" text-anchor="end" font-family={FONT_MONO} font-size="17" font-weight="700" fill={EMERALD_DARK}>
                        {android_pct}
                    </text>
                </g>
            </g>
        )
    }
}
