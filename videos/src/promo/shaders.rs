//! SkSL GPU shaders (Skia Vulkan) for commercial studio lighting, anamorphic sweeps,
//! fluid acoustic plasma, converging tension light-tunnels, and volumetric finale spotlights.

/// Scene 3: Pure Obsidian studio floor (`#080A0F`) with beat-reactive Coral-Red (`#F43F5E`)
/// PTT spotlight that smoothly blends into Cobalt/Emerald routing illumination.
pub const SHADER_PTT_SPOTLIGHT: &str = r#"
uniform float3 iResolution;
uniform float uTime;
uniform float uTx;
uniform float uRoute;
uniform float uFocusX;
uniform float uBeat;

half4 main(float2 coord) {
    float2 uv = coord / max(iResolution.xy, float2(1.0));
    float aspect = iResolution.x / max(iResolution.y, 1.0);
    float2 p = float2((uv.x - uFocusX) * aspect, uv.y - 0.50);
    float d = length(p);

    // Pure Obsidian base (#080A0F)
    float3 col = float3(0.031, 0.039, 0.059);

    // Subtle overhead studio vignette sheen
    float topGlow = exp(-pow((uv.y - 0.08) * 2.2, 2.0)) * exp(-pow((uv.x - 0.5) * 1.4, 2.0));
    col += float3(0.045, 0.068, 0.135) * topGlow * (0.55 + 0.14 * uBeat);

    // Keycap spotlight pool: shifts cool cobalt -> hot coral on PTT press
    float spot = exp(-d * d * 4.2);
    float halo = exp(-d * d * 1.5);
    float3 idleTint = float3(0.141, 0.318, 0.910);   // Electric Cobalt #2451E8
    float3 coralTint = float3(0.957, 0.247, 0.369);  // Coral #F43F5E
    float3 activeTint = mix(idleTint, coralTint, uTx);

    col += activeTint * spot * (0.20 + 0.36 * uTx + 0.06 * uBeat);
    col += activeTint * halo * (0.06 + 0.15 * uTx + 0.04 * uBeat);

    // Subtle radial acoustic shimmer when transmitting
    float wave = 0.5 + 0.5 * sin(d * 34.0 - uTime * 8.5);
    float ringBand = exp(-pow((d - 0.32) * 3.8, 2.0));
    col += coralTint * wave * ringBand * 0.11 * uTx;

    // Right-stage emerald/cobalt glow when Smart Routing fires
    float2 rp = float2((uv.x - 0.72) * aspect, uv.y - 0.54);
    float rd = length(rp);
    float routeGlow = exp(-rd * rd * 2.6);
    col += mix(float3(0.14, 0.35, 0.92), float3(0.06, 0.72, 0.51), 0.55) * routeGlow * 0.26 * uRoute;

    // Crisp studio edge falloff
    float vig = 1.0 - 0.35 * dot(uv - 0.5, uv - 0.5);
    col *= clamp(vig, 0.65, 1.0);

    return half4(half3(col), 1.0);
}
"#;

/// Scene 4: Electric Cobalt / Neural Obsidian stage with high-speed acoustic light-streaks
/// and a cinematic horizontal anamorphic lens-flare sweep for the 150ms slam & 1.7B HD upgrade.
pub const SHADER_ANAMORPHIC_SWEEP: &str = r#"
uniform float3 iResolution;
uniform float uTime;
uniform float uSweepX;
uniform float uFlash;
uniform float uMode;
uniform float uBeat;

half4 main(float2 coord) {
    float2 uv = coord / max(iResolution.xy, float2(1.0));
    float aspect = iResolution.x / max(iResolution.y, 1.0);

    // Mode 0 = Electric Cobalt velocity stage; Mode 1 = Deep Neural Obsidian HD core stage
    float3 cobaltBase = mix(float3(0.065, 0.155, 0.520), float3(0.110, 0.260, 0.800), exp(-pow((uv.y - 0.35) * 1.4, 2.0)));
    float3 neuralBase = float3(0.028, 0.042, 0.095);
    float3 col = mix(cobaltBase, neuralBase, uMode);

    // Center studio radial glow
    float2 cp = float2((uv.x - 0.5) * aspect, uv.y - 0.44);
    float cd = length(cp);
    float3 cobalt = float3(0.145, 0.365, 0.960);
    float3 cyan = float3(0.220, 0.760, 0.980);
    float3 mint = float3(0.204, 0.827, 0.600);

    float coreGlow = exp(-cd * cd * 2.2);
    float3 modeTint = mix(cyan, mint, uMode * 0.55);
    col += mix(cobalt, modeTint, 0.45) * coreGlow * (0.28 + 0.16 * uMode + 0.08 * uBeat);

    // High-speed racing acoustic light-streaks
    float streakY1 = exp(-pow((uv.y - 0.66) * 28.0, 2.0));
    float streakY2 = exp(-pow((uv.y - 0.76) * 24.0, 2.0));
    float race1 = 0.5 + 0.5 * sin(uv.x * 16.0 - uTime * 11.5);
    float race2 = 0.5 + 0.5 * sin(uv.x * 12.0 - uTime * 8.2 + 2.1);
    col += cyan * streakY1 * race1 * (0.16 + 0.10 * uBeat) * (1.0 - 0.45 * uMode);
    col += mint * streakY2 * race2 * (0.12 + 0.12 * uMode);

    // Subtle diagonal volumetric light bands
    float diag = exp(-pow(((uv.x - 0.5) * 0.9 + (uv.y - 0.5) * 0.55) * 3.2, 2.0));
    col += cobalt * diag * 0.14;

    // Anamorphic horizontal light sweep + specular flare bar
    float dx = uv.x - uSweepX;
    float sweepBeam = exp(-dx * dx * 26.0);
    float horizFlare = exp(-pow((uv.y - 0.48) * 16.0, 2.0)) * exp(-dx * dx * 3.8);
    float thinStreak = exp(-pow((uv.y - 0.48) * 58.0, 2.0)) * exp(-dx * dx * 1.4);
    float3 flareCol = mix(cyan, float3(0.88, 0.96, 1.0), 0.65);

    col += flareCol * sweepBeam * 0.48 * uFlash;
    col += flareCol * horizFlare * 0.72 * uFlash;
    col += float3(1.0, 1.0, 1.0) * thinStreak * 0.85 * uFlash;

    // Crisp vignette
    float vig = 1.0 - 0.34 * dot(uv - 0.5, uv - 0.5);
    col *= clamp(vig, 0.64, 1.0);

    return half4(half3(col), 1.0);
}
"#;

/// Scene 5: Deep Midnight (`#080C1A`) 3D Soundstage with parallax fluid acoustic plasma aurora
/// and reactive harmonic waves that physically glide with the cinema focus-rack camera.
pub const SHADER_ACOUSTIC_AURORA: &str = r#"
uniform float3 iResolution;
uniform float uTime;
uniform float uActiveX;
uniform float uCamPan;
uniform float3 uAccent;
uniform float uBeat;

half4 main(float2 coord) {
    float2 uv = coord / max(iResolution.xy, float2(1.0));
    float aspect = iResolution.x / max(iResolution.y, 1.0);

    // Deep Midnight soundstage base (#070B18)
    float3 col = float3(0.027, 0.043, 0.094);

    // Parallax-shifted coordinate for fluid plasma depth
    float px = uv.x + uCamPan * 0.18;
    float yMid = uv.y - 0.52;

    float w1 = sin(px * 5.6 + uTime * 1.65) * 0.060 + cos(px * 10.2 - uTime * 1.15) * 0.026;
    float w2 = cos(px * 4.3 - uTime * 1.35 + 1.4) * 0.075 + sin(px * 8.4 + uTime * 1.85) * 0.024;
    float w3 = sin(px * 3.1 + uTime * 0.90 + 2.6) * 0.105;

    float ribbon1 = exp(-pow((yMid - w1) * 10.5, 2.0));
    float ribbon2 = exp(-pow((yMid - w2) * 7.8, 2.0));
    float ribbon3 = exp(-pow((yMid - w3) * 4.6, 2.0));

    float3 cobalt = float3(0.141, 0.318, 0.910);
    float3 cyan = float3(0.180, 0.680, 0.960);

    col += cobalt * ribbon1 * (0.26 + 0.08 * uBeat);
    col += mix(cyan, uAccent, 0.65) * ribbon2 * (0.24 + 0.10 * uBeat);
    col += uAccent * ribbon3 * 0.17;

    // Active foreground speaker volumetric plasma bloom
    float2 sp = float2((uv.x - uActiveX) * aspect, uv.y - 0.53);
    float sd = length(sp);
    float aura = exp(-sd * sd * 2.8);
    float core = exp(-sd * sd * 9.0);
    float ripple = 0.5 + 0.5 * sin(sd * 30.0 - uTime * 6.5);
    col += uAccent * aura * (0.34 + 0.08 * uBeat);
    col += mix(uAccent, float3(0.95, 0.98, 1.0), 0.35) * core * 0.20;
    col += uAccent * ripple * exp(-sd * 3.4) * 0.09;

    // Subtle cinema studio floor horizon reflection
    float floorGlow = exp(-pow((uv.y - 0.84) * 7.0, 2.0)) * exp(-pow((uv.x - uActiveX) * 1.6, 2.0));
    col += uAccent * floorGlow * 0.14;

    // Rich cinema vignette
    float vig = 1.0 - 0.44 * dot(uv - 0.5, uv - 0.5);
    col *= clamp(vig, 0.58, 1.0);

    return half4(half3(col), 1.0);
}
"#;

/// Scene 6C Riser: Accelerating converging radial light-tunnel & tension shimmer
/// building straight into the 125ms pre-climax vacuum breath.
pub const SHADER_TENSION_TUNNEL: &str = r#"
uniform float3 iResolution;
uniform float uTime;
uniform float uCharge;

half4 main(float2 coord) {
    float2 uv = coord / max(iResolution.xy, float2(1.0));
    float aspect = iResolution.x / max(iResolution.y, 1.0);
    float2 p = float2((uv.x - 0.5) * aspect, uv.y - 0.47);
    float r = max(length(p), 0.002);
    float a = atan(p.y, p.x);

    // Deep void base
    float3 col = float3(0.020, 0.028, 0.055);

    // Accelerating converging radial speed-lines
    float speed = 6.0 + 18.0 * uCharge;
    float rays1 = pow(0.5 + 0.5 * sin(a * 18.0 + uTime * 2.4), 5.0);
    float rays2 = pow(0.5 + 0.5 * sin(a * 32.0 - uTime * 3.8 + 1.2), 7.0);
    float radialPulse = 0.5 + 0.5 * sin(1.6 / (r + 0.08) + uTime * speed);

    // Concentric imploding rings pulled into the center core
    float rings = pow(0.5 + 0.5 * sin(r * 28.0 + uTime * (10.0 + 16.0 * uCharge)), 4.0);

    float3 cobalt = float3(0.145, 0.380, 0.980);
    float3 cyan = float3(0.240, 0.820, 1.000);
    float3 mint = float3(0.204, 0.827, 0.600);

    float tunnelMask = smoothstep(0.05, 0.72, r);
    col += cobalt * rays1 * radialPulse * tunnelMask * (0.45 + 0.55 * uCharge);
    col += cyan * rays2 * tunnelMask * (0.35 + 0.55 * uCharge);
    col += mix(cobalt, mint, 0.45) * rings * exp(-r * 1.4) * (0.28 + 0.48 * uCharge);

    // Blinding energy singularity growing in the center as riser peaks
    float coreRadius = 5.5 - 2.6 * uCharge;
    float core = exp(-r * r * coreRadius * coreRadius);
    float flare = exp(-pow(p.y * 22.0, 2.0)) * exp(-abs(p.x) * (2.6 - 1.4 * uCharge));
    col += mix(cyan, float3(1.0, 1.0, 1.0), uCharge * 0.75) * core * (0.35 + 0.95 * uCharge);
    col += cyan * flare * (0.25 + 0.85 * uCharge);

    return half4(half3(col), 1.0);
}
"#;

/// Scene 7: Pure Obsidian (`#07090E`) Finale Stage with explosive sub-drop shockwave,
/// overhead Electric Cobalt/Cyan volumetric spotlight cone, and sweeping anamorphic lens flare.
pub const SHADER_FINALE_SPOTLIGHT: &str = r#"
uniform float3 iResolution;
uniform float uTime;
uniform float uReveal;
uniform float uDropFlash;
uniform float uSweepX;

half4 main(float2 coord) {
    float2 uv = coord / max(iResolution.xy, float2(1.0));
    float aspect = iResolution.x / max(iResolution.y, 1.0);

    // Pure Obsidian (#06080E)
    float3 col = float3(0.024, 0.031, 0.055);

    // Overhead Electric Cobalt/Cyan volumetric spotlight cone focusing on the emblem
    float2 p = float2((uv.x - 0.5) * aspect, uv.y - 0.22);
    float d = length(p);
    float core = exp(-d * d * 3.4);
    float beam = exp(-pow((uv.x - 0.5) * (1.75 - uv.y * 0.62), 2.0)) * exp(-pow((uv.y - 0.25) * 1.35, 2.0));

    float breathe = 0.90 + 0.10 * sin(uTime * 2.1);
    float3 cobalt = float3(0.141, 0.318, 0.910);
    float3 cyan = float3(0.240, 0.740, 0.990);

    col += cobalt * core * (0.26 + 0.28 * uReveal) * breathe;
    col += mix(cobalt, cyan, 0.45) * beam * (0.16 + 0.20 * uReveal);

    // Massive sub-drop impact flash & horizontal anamorphic streak at t = 0.0..0.55s
    float2 cp = float2((uv.x - 0.5) * aspect, uv.y - 0.48);
    float cd = length(cp);
    float dropCore = exp(-cd * cd * 2.4);
    float dropFlare = exp(-pow((uv.y - 0.48) * 26.0, 2.0)) * exp(-abs(uv.x - 0.5) * 1.4);
    col += mix(cyan, float3(1.0, 1.0, 1.0), 0.55) * dropCore * 0.65 * uDropFlash;
    col += float3(0.85, 0.96, 1.0) * dropFlare * 0.90 * uDropFlash;

    // Cinematic anamorphic cobalt/cyan light sweep across emblem & install command pill
    float sx = uv.x - uSweepX;
    float sweepCone = exp(-pow(sx * 4.5 + (uv.y - 0.35) * 1.1, 2.0));
    float sweepFlare = exp(-pow((uv.y - 0.21) * 32.0, 2.0)) * exp(-sx * sx * 8.0);
    col += cyan * sweepCone * 0.16 * uReveal;
    col += float3(0.82, 0.95, 1.0) * sweepFlare * 0.55 * uReveal;

    // Subtle lower horizon line sheen under the install command pill
    float horizon = exp(-pow((uv.y - 0.54) * 8.5, 2.0)) * exp(-pow((uv.x - 0.5) * 1.5, 2.0));
    col += mix(cobalt, cyan, 0.35) * horizon * 0.18 * uReveal;

    return half4(half3(col), 1.0);
}
"#;
