//! Exact audio-driven scene timings, 120 BPM beat grid, and spring/easing helpers
//! for the VoxLoop Director's Cut commercial launch promo.
//!
//! All timestamps align to `cue_sheet.json` (120 BPM, 5-act score) and `promo_captions.vtt`
//! so every kinetic slam, focus-rack, whip-pan, keycap press, and hard cut lands frame-exact.

/// Crossfade / wipe overlap between consecutive scenes (seconds).
pub const OVERLAP: f32 = 0.35;

/// 120 BPM musical grid anchors from `cue_sheet.json`.
pub const BPM_BEAT_S: f32 = 0.50;
pub const BEAT_1_ANCHOR_S: f32 = 2.30;
pub const CLIMAX_ANCHOR_S: f32 = 56.433;

/// Measured WAV durations (`ffprobe` on `promo-crisp-tech-lead`).
pub const DUR_S1_NARR: f32 = 4.573;
pub const DUR_S2_INTRO: f32 = 1.613;
pub const DUR_S2_CLAUDE: f32 = 3.761;
pub const DUR_S2_SCOTTY: f32 = 3.778;
pub const DUR_S3_USER: f32 = 2.463;
pub const DUR_S4_NARR: f32 = 7.007;
pub const DUR_S5_NARR: f32 = 4.517;
pub const DUR_S6_NARR: f32 = 6.065;

/// Scene durations (sum = 63.60s nominal, 63.50s / 1905 frames @ 30fps with integer frame rounding).
pub const S1_DUR: f32 = 5.95;
pub const S2_DUR: f32 = 14.55;
pub const S3_DUR: f32 = 11.65;
pub const S4_DUR: f32 = 10.35;
pub const S5_DUR: f32 = 6.65;
pub const S6_DUR: f32 = 7.70;
pub const S7_DUR: f32 = 6.75;

pub const TOTAL_DUR: f32 = S1_DUR + S2_DUR + S3_DUR + S4_DUR + S5_DUR + S6_DUR + S7_DUR;

/// Approximate global start times of each scene (for 120 BPM global beat-pulse sync).
pub const S1_GLOBAL_START: f32 = 0.000;
pub const S2_GLOBAL_START: f32 = 5.600;
pub const S3_GLOBAL_START: f32 = 20.133;
pub const S4_GLOBAL_START: f32 = 31.767;
pub const S5_GLOBAL_START: f32 = 42.100;
pub const S6_GLOBAL_START: f32 = 48.733;
pub const S7_GLOBAL_START: f32 = 56.433;

/// Scene 1 internal cues (global 0.000 .. 5.950s).
pub const S1_NARR_AT: f32 = 0.15;
pub const S1_WHOOSH_AT: f32 = 2.18; // Pre-aperture silky air sweep
pub const S1_APERTURE_AT: f32 = 2.30; // Beat 1 Drop — Cobalt Aperture Reveal

/// Scene 2 internal cues (global 5.600 .. 20.470s; local 0.00 .. 14.87s).
pub const S2_ARRIVAL_AT: f32 = 0.36; // Main Claude card glass_swell
pub const S2_INTRO_AT: f32 = 0.48;
pub const S2_CLAUDE_AT: f32 = 2.18;
pub const S2_SCOTTY_SWIPE_AT: f32 = 5.80; // Pre-cut whip_pan into Scotty
pub const S2_SCOTTY_CUT_AT: f32 = 6.12; // Hard graphic cut to Highland Emerald + sub_drop
pub const S2_SCOTTY_AT: f32 = 6.24;
pub const S2_RETURN_SWIPE_AT: f32 = 10.08; // Crisp return whip_pan to Porcelain tray
pub const S2_NARR_AT: f32 = 10.22;

/// Scene 3 internal cues (global 20.133 .. 32.100s; local 0.00 .. 11.97s).
pub const S3_NARR1_AT: f32 = 0.42;
pub const S3_PTT_ON_AT: f32 = 3.36; // ptt_engage
pub const S3_USER_AT: f32 = 3.54;
pub const S3_PTT_OFF_AT: f32 = 6.05; // ptt_release
pub const S3_CLEANUP_WHOOSH_AT: f32 = 6.19; // aperture_whoosh filler cleanup glide
pub const S3_NARR2_AT: f32 = 6.28;
pub const S3_LOCK_AT: f32 = 10.20; // glass_swell route lock

/// Scene 4 internal cues (global 31.767 .. 42.433s; local 0.00 .. 10.67s).
pub const S4_NARR_AT: f32 = 0.42;
pub const S4_COUNTER_HIT_AT: f32 = 0.58; // accent_snap on 150ms counter lock
pub const S4_ACCENTS_START_AT: f32 = 4.25; // 6 rapid beat-locked accent flash-cuts
pub const S4_VOICE_SNAP_AT: f32 = 5.65; // whip_pan into 0.6B -> 1.7B neural-core stage
pub const S4_MODEL_UPGRADE_AT: f32 = 7.10; // Anamorphic light flash upgrade 0.6B -> 1.7B Studio HD

/// Scene 5 internal cues (global 42.100 .. 49.067s; local 0.00 .. 6.97s).
pub const S5_NARR_AT: f32 = 0.42;
pub const S5_RACK_SCOTTY_AT: f32 = 2.35; // global 44.450s — glass_swell focus rack to Scotty
pub const S5_RACK_MAYA_AT: f32 = 4.40; // global 46.500s — glass_swell focus rack to Maya

/// Scene 6 internal cues (global 48.733 .. 56.767s; local 0.00 .. 8.03s).
pub const S6_ENTRY_WHIP_AT: f32 = 0.00; // global 48.733s — whip_pan into KDE Wayland
pub const S6_NARR_AT: f32 = 0.42;
pub const S6_SHOT_B_AT: f32 = 1.82; // global 50.553s — whip_pan into Win/macOS + Android & Earbuds
pub const S6_SLAM_RUST_AT: f32 = 3.55; // global 52.283s — accent_snap: 100% RUST.
pub const S6_SLAM_NODE_AT: f32 = 4.35; // global 53.083s — accent_snap: ZERO NODE.
pub const S6_SLAM_LOCAL_AT: f32 = 5.15; // global 53.883s — accent_snap: 100% LOCAL.
pub const S6_RISER_SFX_AT: f32 = 5.90; // global 54.633s — riser_tension layer
pub const S6_TUNNEL_AT: f32 = 6.07; // global 54.803s — converging light tunnel into climax
pub const S6_VACUUM_START_AT: f32 = 7.572; // global 56.305s — 125ms dramatic vacuum breath

/// Scene 7 internal cues (global 56.433 .. 63.500s; local 0.00 .. 7.07s).
pub const S7_DROP_AT: f32 = 0.00; // global 56.433s — +26.7 dB climax sub_drop (SPEAK ONCE.)
pub const S7_BLOOM_AT: f32 = 0.34; // global 56.773s — glass_swell volumetric bloom
pub const S7_NARR_AT: f32 = 0.52; // global 56.953s
pub const S7_LOCK_AT: f32 = 3.05; // global 59.483s — accent_snap curl command lock-in

#[inline]
pub fn clamp01(v: f32) -> f32 {
    v.clamp(0.0, 1.0)
}

#[inline]
pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * clamp01(t)
}

#[inline]
pub fn lerp_unclamped(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
pub fn progress(t: f32, start: f32, end: f32) -> f32 {
    if end <= start {
        return if t >= start { 1.0 } else { 0.0 };
    }
    clamp01((t - start) / (end - start))
}

#[inline]
pub fn ease_out_cubic(t: f32) -> f32 {
    let x = 1.0 - clamp01(t);
    1.0 - x * x * x
}

#[inline]
pub fn ease_in_cubic(t: f32) -> f32 {
    let x = clamp01(t);
    x * x * x
}

#[inline]
pub fn ease_out_expo(t: f32) -> f32 {
    let x = clamp01(t);
    if x >= 1.0 {
        1.0
    } else {
        1.0 - 2.0_f32.powf(-10.0 * x)
    }
}

#[inline]
pub fn ease_in_out_cubic(t: f32) -> f32 {
    let x = clamp01(t);
    if x < 0.5 {
        4.0 * x * x * x
    } else {
        1.0 - (-2.0 * x + 2.0).powi(3) / 2.0
    }
}

/// Crisp 120 BPM musical beat pulse (peaks at 1.0 right on each beat, decays smoothly).
/// Aligns to Beat 1 (`2.30s`) through `56.30s` and re-anchors on the `56.433s` climax drop.
#[inline]
pub fn beat_pulse(global_t: f32) -> f32 {
    if (56.30..CLIMAX_ANCHOR_S).contains(&global_t) || global_t > 59.8 {
        return 0.0;
    }
    let anchor = if global_t >= CLIMAX_ANCHOR_S {
        CLIMAX_ANCHOR_S
    } else {
        BEAT_1_ANCHOR_S
    };
    let phase = (global_t - anchor).rem_euclid(BPM_BEAT_S);
    (-phase * 7.5).exp()
}

/// Snappy damped spring (0 -> 1 with crisp subtle commercial overshoot, settles cleanly).
#[inline]
pub fn spring_snap(t: f32, start: f32) -> f32 {
    let dt = (t - start).max(0.0);
    if dt <= 0.0 {
        return 0.0;
    }
    if dt >= 0.95 {
        return 1.0;
    }
    let omega = 16.5_f32;
    let zeta = 0.74_f32;
    let decay = (-zeta * omega * dt).exp();
    let wd = omega * (1.0 - zeta * zeta).sqrt();
    let val =
        1.0 - decay * ((wd * dt).cos() + (zeta / (1.0 - zeta * zeta).sqrt()) * (wd * dt).sin());
    val.clamp(0.0, 1.10)
}

/// Playful bouncy spring for stamps, badges, and kinetic type slams.
#[inline]
pub fn spring_pop(t: f32, start: f32) -> f32 {
    let dt = (t - start).max(0.0);
    if dt <= 0.0 {
        return 0.0;
    }
    if dt >= 1.15 {
        return 1.0;
    }
    let omega = 15.0_f32;
    let zeta = 0.62_f32;
    let decay = (-zeta * omega * dt).exp();
    let wd = omega * (1.0 - zeta * zeta).sqrt();
    let val =
        1.0 - decay * ((wd * dt).cos() + (zeta / (1.0 - zeta * zeta).sqrt()) * (wd * dt).sin());
    val.clamp(0.0, 1.16)
}

/// Natural reactive speech energy envelope (0.08 idle -> 1.0 active speaking with syllabic cadence).
#[inline]
pub fn speech_energy(t: f32, start: f32, end: f32) -> f32 {
    if t < start - 0.08 || t > end + 0.14 {
        return 0.08;
    }
    let attack = progress(t, start - 0.05, start + 0.09);
    let release = 1.0 - progress(t, end - 0.06, end + 0.14);
    let env = clamp01(attack * release);
    let s1 = ((t - start) * 11.4).sin() * 0.5 + 0.5;
    let s2 = ((t - start) * 19.7 + 1.1).sin() * 0.5 + 0.5;
    let s3 = ((t - start) * 5.3 + 2.4).sin() * 0.5 + 0.5;
    let syllable = 0.36 + 0.64 * (0.45 * s1 + 0.35 * s2 + 0.20 * s3);
    0.08 + 0.92 * env * syllable
}
