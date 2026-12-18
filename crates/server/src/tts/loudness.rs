use super::{SynthesizedAudio, TtsError, pcm_f32_to_ogg_opus};
use std::f64::consts::PI;
use std::process::Stdio;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

/// Target integrated broadcast speech loudness: `-15.0 LUFS` (ITU-R BS.1770-4 / EBU R128).
pub const TARGET_SPEECH_LUFS: f64 = -15.0;

/// Stage 1 pre-level target so the vocal compressor operates identically regardless of input level.
const PRE_LEVEL_LUFS: f64 = -18.0;

/// Clips quieter than `-55.0 LUFS` are treated as silence/noise floor and left untouched.
const SILENCE_FLOOR_LUFS: f64 = -55.0;

/// ITU-R BS.1770-4 absolute gating threshold (`-70.0 LKFS/LUFS`).
const ABSOLUTE_GATE_LUFS: f64 = -70.0;

/// ITU-R BS.1770-4 relative gating offset (`-10.0 LU` below ungated mean loudness).
const RELATIVE_GATE_OFFSET_LU: f64 = -10.0;

/// Stage 1 pre-gain clamp (`[-14 dB, +15.56 dB]`).
const PRE_GAIN_MIN: f64 = 0.2;
const PRE_GAIN_MAX: f64 = 6.0;

/// Combined static gain (`pre_gain * makeup_gain`) clamp (`[-14 dB, +18 dB]`).
const MIN_TOTAL_GAIN: f64 = 0.199_526_231_496_887_97; // 10^(-14 / 20)
const MAX_TOTAL_GAIN: f64 = 7.943_282_347_242_815; // 10^(+18 / 20)

/// Stage 2 gentle broadcast vocal compressor parameters.
const COMP_THRESHOLD_DB: f64 = -21.0; // ~0.0891 linear
const COMP_RATIO: f64 = 2.8;
const COMP_KNEE_DB: f64 = 6.0;
const COMP_ATTACK_SECS: f64 = 0.020; // 20 ms
const COMP_RELEASE_SECS: f64 = 0.140; // 140 ms

/// Soft peak limiter knee (`-2.16 dBFS`) and asymptotic ceiling (`-1.0 dBFS`).
const LIMITER_KNEE: f32 = 0.78;
const LIMITER_CEILING: f32 = 0.891_250_9; // 10^(-1.0 / 20.0)

/// Skip re-encoding already-Opus clips when static gain is within ±0.25 dB of unity,
/// the vocal compressor did not engage meaningfully, and no peaks hit the soft limiter.
const OPUS_PASSTHROUGH_GAIN_EPSILON: f32 = 0.03;
const OPUS_PASSTHROUGH_MAX_COMP_DB: f32 = 0.25;

/// Sample rate used when decoding compressed TTS audio (Ogg/Opus, MP3, etc.) via `ffmpeg`.
const FFMPEG_DECODE_SAMPLE_RATE: u32 = 48_000;

/// Summary returned by [`normalize_speech_loudness`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LoudnessNormalization {
    /// Measured ITU-R BS.1770-4 integrated loudness (LUFS) before normalization,
    /// or `None` if input was empty/below `-70.0 LUFS`.
    pub input_lufs: Option<f64>,
    /// Measured ITU-R BS.1770-4 integrated loudness (LUFS) after normalization,
    /// or `None` if input was empty/below `-70.0 LUFS`.
    pub output_lufs: Option<f64>,
    /// Combined linear static gain (`pre_gain * makeup_gain`; `1.0` when untouched).
    pub gain: f32,
    /// Peak vocal compressor gain reduction in dB (`0.0` when untouched/uncompressed).
    pub max_compression_db: f32,
    /// Whether any sample crossed the soft-limiter knee (`0.78`).
    pub peak_limited: bool,
}

impl LoudnessNormalization {
    const fn untouched(input_lufs: Option<f64>) -> Self {
        Self {
            input_lufs,
            output_lufs: input_lufs,
            gain: 1.0,
            max_compression_db: 0.0,
            peak_limited: false,
        }
    }
}

/// Direct Form II Transposed biquad filter running in `f64` for IIR stability at all sample rates.
#[derive(Debug, Clone, Copy)]
struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl Biquad {
    const fn new(b0: f64, b1: f64, b2: f64, a1: f64, a2: f64) -> Self {
        Self {
            b0,
            b1,
            b2,
            a1,
            a2,
            z1: 0.0,
            z2: 0.0,
        }
    }

    #[inline]
    fn process(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

fn effective_sample_rate(sample_rate: u32) -> f64 {
    if sample_rate == 0 {
        f64::from(FFMPEG_DECODE_SAMPLE_RATE)
    } else {
        f64::from(sample_rate).max(8_000.0)
    }
}

/// Compute exact ITU-R BS.1770-4 K-weighting Stage 1 (pre-filter high-shelf) and
/// Stage 2 (RLB high-pass) biquad filters via bilinear transform for any `sample_rate`.
///
/// At 48 kHz these coefficients match ITU-R BS.1770-4 Table 1 & Table 2 to full IEEE-754 precision.
fn k_weighting_stages(sample_rate: u32) -> (Biquad, Biquad) {
    let fs = effective_sample_rate(sample_rate);

    // Stage 1: acoustic head-model high-shelf (+4.0 dB at ~1681.97 Hz, Q = 0.7071752369554196).
    const SHELF_DB: f64 = 3.999_843_853_973_347;
    const SHELF_F0: f64 = 1681.974_450_955_533;
    const SHELF_Q: f64 = 0.707_175_236_955_419_6;
    const SHELF_VB_EXP: f64 = 0.499_666_774_154_541_6;

    let k1 = (PI * SHELF_F0 / fs).tan();
    let vh = 10.0_f64.powf(SHELF_DB / 20.0);
    let vb = vh.powf(SHELF_VB_EXP);
    let a0_1 = 1.0 + k1 / SHELF_Q + k1 * k1;
    let stage1 = Biquad::new(
        (vh + vb * k1 / SHELF_Q + k1 * k1) / a0_1,
        2.0 * (k1 * k1 - vh) / a0_1,
        (vh - vb * k1 / SHELF_Q + k1 * k1) / a0_1,
        2.0 * (k1 * k1 - 1.0) / a0_1,
        (1.0 - k1 / SHELF_Q + k1 * k1) / a0_1,
    );

    // Stage 2: RLB weighting high-pass (~38.135 Hz, Q = 0.5003270373238773).
    const HP_F0: f64 = 38.135_470_876_024_44;
    const HP_Q: f64 = 0.500_327_037_323_877_3;

    let k2 = (PI * HP_F0 / fs).tan();
    let a0_2 = 1.0 + k2 / HP_Q + k2 * k2;
    let stage2 = Biquad::new(
        1.0,
        -2.0,
        1.0,
        2.0 * (k2 * k2 - 1.0) / a0_2,
        (1.0 - k2 / HP_Q + k2 * k2) / a0_2,
    );

    (stage1, stage2)
}

fn apply_k_weighting_f64(samples: &[f32], sample_rate: u32) -> Vec<f64> {
    let (mut stage1, mut stage2) = k_weighting_stages(sample_rate);
    let mut out = Vec::with_capacity(samples.len());
    for &s in samples {
        let x = if s.is_finite() { f64::from(s) } else { 0.0 };
        let y1 = stage1.process(x);
        let y2 = stage2.process(y1);
        out.push(y2);
    }
    out
}

/// Apply the 2-stage ITU-R BS.1770-4 K-weighting filter (high-shelf + RLB high-pass)
/// at any sample rate (`24 kHz`, `44.1 kHz`, `48 kHz`, etc.).
pub fn apply_k_weighting(samples: &[f32], sample_rate: u32) -> Vec<f32> {
    apply_k_weighting_f64(samples, sample_rate)
        .into_iter()
        .map(|y| y as f32)
        .collect()
}

/// Measure true EBU R128 / ITU-R BS.1770-4 integrated loudness in LUFS.
///
/// Uses K-weighting followed by 400 ms overlapping blocks (100 ms hop = 75% overlap;
/// clips shorter than 400 ms fall back to a single block over the full clip), with
/// `-70.0 LUFS` absolute gating and `-10.0 LU` relative gating.
///
/// Returns `None` for empty clips or clips with no blocks above `-70.0 LUFS`.
pub fn measure_integrated_lufs(samples: &[f32], sample_rate: u32) -> Option<f64> {
    if samples.is_empty() {
        return None;
    }

    let weighted = apply_k_weighting_f64(samples, sample_rate);
    let fs = effective_sample_rate(sample_rate);
    let hop_len = ((fs * 0.1).round() as usize).max(1);
    let block_len = hop_len * 4; // 400 ms = 4 * 100 ms (75% overlap)

    let mut abs_gated: Vec<(f64, f64)> = Vec::new();

    if weighted.len() < block_len {
        let sum_sq: f64 = weighted.iter().map(|&v| v * v).sum();
        let mean_sq = sum_sq / weighted.len() as f64;
        if mean_sq > 0.0 {
            let l_j = -0.691 + 10.0 * mean_sq.log10();
            if l_j > ABSOLUTE_GATE_LUFS {
                abs_gated.push((mean_sq, l_j));
            }
        }
    } else {
        let hop_count = weighted.len() / hop_len;
        let mut hop_sums = Vec::with_capacity(hop_count);
        for chunk in weighted.chunks_exact(hop_len) {
            let sum_sq: f64 = chunk.iter().map(|&v| v * v).sum();
            hop_sums.push(sum_sq);
        }

        let inv_block_len = 1.0 / block_len as f64;
        abs_gated.reserve(hop_sums.len().saturating_sub(3));
        for w in hop_sums.windows(4) {
            let mean_sq = (w[0] + w[1] + w[2] + w[3]) * inv_block_len;
            if mean_sq > 0.0 {
                let l_j = -0.691 + 10.0 * mean_sq.log10();
                if l_j > ABSOLUTE_GATE_LUFS {
                    abs_gated.push((mean_sq, l_j));
                }
            }
        }
    }

    if abs_gated.is_empty() {
        return None;
    }

    let mean_sq_abs: f64 =
        abs_gated.iter().map(|&(ms, _)| ms).sum::<f64>() / abs_gated.len() as f64;
    if mean_sq_abs <= 0.0 || !mean_sq_abs.is_finite() {
        return None;
    }
    let gamma_r = (-0.691 + 10.0 * mean_sq_abs.log10()) + RELATIVE_GATE_OFFSET_LU;

    let mut rel_sum_sq = 0.0_f64;
    let mut rel_count = 0usize;
    for &(mean_sq, l_j) in &abs_gated {
        if l_j > gamma_r {
            rel_sum_sq += mean_sq;
            rel_count += 1;
        }
    }

    if rel_count == 0 {
        return None;
    }

    let mean_sq_rel = rel_sum_sq / rel_count as f64;
    if mean_sq_rel <= 0.0 || !mean_sq_rel.is_finite() {
        return None;
    }
    Some(-0.691 + 10.0 * mean_sq_rel.log10())
}

/// Stage 2 gentle broadcast vocal compressor:
/// smooth RMS/peak envelope follower (`20 ms` attack, `140 ms` release),
/// `-21.0 dBFS` threshold, `2.8:1` ratio, `6.0 dB` soft knee.
///
/// Returns the maximum gain reduction applied in dB.
fn apply_vocal_compressor(samples: &mut [f32], sample_rate: u32) -> f32 {
    let fs = effective_sample_rate(sample_rate);
    let attack_coeff = 1.0 - (-1.0 / (fs * COMP_ATTACK_SECS)).exp();
    let release_coeff = 1.0 - (-1.0 / (fs * COMP_RELEASE_SECS)).exp();
    let half_knee = COMP_KNEE_DB * 0.5;
    let slope = 1.0 - 1.0 / COMP_RATIO;
    // Squared linear amplitude at the bottom edge of the soft knee (-24.0 dBFS).
    let knee_low_sq = 10.0_f64.powf((COMP_THRESHOLD_DB - half_knee) / 10.0);

    let mut env_sq = 0.0_f64;
    let mut max_gr_db = 0.0_f64;

    for sample in samples.iter_mut() {
        let x = f64::from(*sample);
        let sq = x * x;
        let coeff = if sq > env_sq {
            attack_coeff
        } else {
            release_coeff
        };
        env_sq += coeff * (sq - env_sq);

        if env_sq <= knee_low_sq {
            continue;
        }

        let level_db = 10.0 * env_sq.log10();
        let over = level_db - COMP_THRESHOLD_DB;
        let gr_db = if over >= half_knee {
            over * slope
        } else {
            let t = over + half_knee;
            slope * (t * t) / (2.0 * COMP_KNEE_DB)
        };

        if gr_db > max_gr_db {
            max_gr_db = gr_db;
        }
        let gain = 10.0_f64.powf(-gr_db / 20.0);
        *sample = (x * gain) as f32;
    }

    max_gr_db as f32
}

/// Transparent C2-smooth soft peak limiter:
/// - Linear (`1:1`) for `|x| <= 0.78` (`-2.16 dBFS`).
/// - Smooth `tanh` knee above `0.78` asymptotically capped at `-1.0 dBFS` (`0.89125`).
#[inline]
pub fn soft_limit_sample(x: f32) -> f32 {
    if !x.is_finite() {
        return 0.0;
    }
    let abs = x.abs();
    if abs <= LIMITER_KNEE {
        return x;
    }
    let headroom = LIMITER_CEILING - LIMITER_KNEE;
    let limited = LIMITER_KNEE + headroom * ((abs - LIMITER_KNEE) / headroom).tanh();
    limited.min(LIMITER_CEILING).copysign(x)
}

/// Normalize mono `f32` speech samples in-place using a 3-stage ITU-R BS.1770-4 / EBU R128
/// broadcast speech leveling pipeline:
///
/// 0. Silence check: clips returning `None` or `< -55.0 LUFS` are left completely untouched.
/// 1. Pre-level to `-18.0 LUFS` (gain clamped to `[0.2, 6.0]`) so compressor behavior is
///    invariant across quiet (`-28 LUFS`) and hot (`-8 LUFS`) TTS voices.
/// 2. Gentle vocal compressor (`20 ms` attack, `140 ms` release, `-21.0 dBFS` threshold,
///    `2.8:1` ratio, `6.0 dB` soft knee) to tame vowel spikes and lift soft words smoothly.
/// 3. Final K-weighted makeup gain to `-15.0 LUFS` (combined static gain clamped to
///    `[-14 dB, +18 dB]`) followed by a `-1.0 dBFS` C2 `tanh` soft peak limiter.
pub fn normalize_speech_loudness(samples: &mut [f32], sample_rate: u32) -> LoudnessNormalization {
    let Some(input_lufs) = measure_integrated_lufs(samples, sample_rate) else {
        return LoudnessNormalization::untouched(None);
    };
    if !input_lufs.is_finite() || input_lufs < SILENCE_FLOOR_LUFS {
        return LoudnessNormalization::untouched(Some(input_lufs));
    }

    // Stage 1: pre-level to -18.0 LUFS.
    let pre_gain = 10.0_f64
        .powf((PRE_LEVEL_LUFS - input_lufs) / 20.0)
        .clamp(PRE_GAIN_MIN, PRE_GAIN_MAX);
    let pre_gain_f32 = pre_gain as f32;
    for sample in samples.iter_mut() {
        *sample = if sample.is_finite() {
            *sample * pre_gain_f32
        } else {
            0.0
        };
    }

    // Stage 2: gentle broadcast vocal compressor.
    let max_compression_db = apply_vocal_compressor(samples, sample_rate);

    // Stage 3: final K-weighted makeup gain to -15.0 LUFS + soft peak limiter.
    let post_comp_lufs = measure_integrated_lufs(samples, sample_rate);
    let makeup_gain = match post_comp_lufs {
        Some(lufs) if lufs.is_finite() => {
            let min_makeup = MIN_TOTAL_GAIN / pre_gain;
            let max_makeup = MAX_TOTAL_GAIN / pre_gain;
            10.0_f64
                .powf((TARGET_SPEECH_LUFS - lufs) / 20.0)
                .clamp(min_makeup, max_makeup)
        }
        _ => 1.0,
    };

    let makeup_f32 = makeup_gain as f32;
    let mut peak_limited = false;
    for sample in samples.iter_mut() {
        let scaled = *sample * makeup_f32;
        if scaled.abs() > LIMITER_KNEE {
            peak_limited = true;
            *sample = soft_limit_sample(scaled);
        } else {
            *sample = scaled;
        }
    }

    let output_lufs = if peak_limited {
        measure_integrated_lufs(samples, sample_rate)
    } else {
        post_comp_lufs.map(|lufs| lufs + 20.0 * makeup_gain.log10())
    };

    LoudnessNormalization {
        input_lufs: Some(input_lufs),
        output_lufs,
        gain: (pre_gain * makeup_gain) as f32,
        max_compression_db,
        peak_limited,
    }
}

/// Pure-Rust fast path for standard RIFF WAVE PCM audio (16/24/32-bit signed int or 32-bit float,
/// mono or multi-channel downmixed to mono, any standard sample rate). Returns `None` for any
/// non-WAV or compressed format so callers seamlessly fall back to `ffmpeg`.
pub fn try_decode_wav_pcm_f32(bytes: &[u8]) -> Option<(Vec<f32>, u32)> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }

    #[derive(Clone, Copy)]
    struct WavFmt {
        audio_format: u16,
        channels: u16,
        sample_rate: u32,
        bits_per_sample: u16,
    }

    let mut offset = 12usize;
    let mut fmt: Option<WavFmt> = None;
    let mut data_slice: Option<&[u8]> = None;
    let mut streaming_data = false;

    while offset.checked_add(8).is_some_and(|end| end <= bytes.len()) {
        let chunk_id = &bytes[offset..offset + 4];
        let chunk_size_u32 = u32::from_le_bytes([
            bytes[offset + 4],
            bytes[offset + 5],
            bytes[offset + 6],
            bytes[offset + 7],
        ]);
        let data_start = offset + 8;

        // Handle streaming WAVs where the data chunk size is unknown (0xFFFF_FFFF).
        if chunk_id == b"data" && chunk_size_u32 == u32::MAX {
            data_slice = Some(&bytes[data_start..]);
            streaming_data = true;
            break;
        }

        let chunk_size = chunk_size_u32 as usize;
        let data_end = data_start.checked_add(chunk_size)?;
        if data_end > bytes.len() {
            return None;
        }

        if chunk_id == b"fmt " {
            if chunk_size < 16 {
                return None;
            }
            let audio_format = u16::from_le_bytes([bytes[data_start], bytes[data_start + 1]]);
            let channels = u16::from_le_bytes([bytes[data_start + 2], bytes[data_start + 3]]);
            let sample_rate = u32::from_le_bytes([
                bytes[data_start + 4],
                bytes[data_start + 5],
                bytes[data_start + 6],
                bytes[data_start + 7],
            ]);
            let bits_per_sample =
                u16::from_le_bytes([bytes[data_start + 14], bytes[data_start + 15]]);

            let supported = matches!(
                (audio_format, bits_per_sample),
                (1, 16) | (1, 24) | (1, 32) | (3, 32)
            );
            if !supported || channels == 0 || !(8_000..=192_000).contains(&sample_rate) {
                return None;
            }
            fmt = Some(WavFmt {
                audio_format,
                channels,
                sample_rate,
                bits_per_sample,
            });
        } else if chunk_id == b"data" {
            data_slice = Some(&bytes[data_start..data_end]);
        }

        if fmt.is_some() && data_slice.is_some() {
            break;
        }

        // RIFF chunks with odd lengths are padded by one alignment byte.
        let padded = chunk_size.checked_add(chunk_size & 1)?;
        offset = data_start.checked_add(padded)?;
    }

    let fmt = fmt?;
    let raw = data_slice?;
    let bytes_per_sample = (fmt.bits_per_sample / 8) as usize;
    let channels = fmt.channels as usize;
    let frame_bytes = bytes_per_sample.checked_mul(channels)?;
    if frame_bytes == 0 || raw.len() < frame_bytes {
        return None;
    }
    if !streaming_data && !raw.len().is_multiple_of(frame_bytes) {
        return None;
    }

    let usable_len = (raw.len() / frame_bytes) * frame_bytes;
    let frame_count = usable_len / frame_bytes;
    let inv_channels = 1.0_f32 / channels as f32;
    let mut pcm = Vec::with_capacity(frame_count);

    for frame in raw[..usable_len].chunks_exact(frame_bytes) {
        let mut sum = 0.0_f32;
        for ch_bytes in frame.chunks_exact(bytes_per_sample) {
            let s = match (fmt.audio_format, fmt.bits_per_sample) {
                (1, 16) => i16::from_le_bytes([ch_bytes[0], ch_bytes[1]]) as f32 / 32768.0,
                (1, 24) => {
                    i32::from_le_bytes([0, ch_bytes[0], ch_bytes[1], ch_bytes[2]]) as f32
                        / 2_147_483_648.0
                }
                (1, 32) => {
                    i32::from_le_bytes([ch_bytes[0], ch_bytes[1], ch_bytes[2], ch_bytes[3]]) as f32
                        / 2_147_483_648.0
                }
                (3, 32) => f32::from_le_bytes([ch_bytes[0], ch_bytes[1], ch_bytes[2], ch_bytes[3]]),
                _ => return None,
            };
            sum += s;
        }
        pcm.push(sum * inv_channels);
    }

    Some((pcm, fmt.sample_rate))
}

/// Decode encoded TTS audio bytes (WAV, Ogg/Opus, MP3, FLAC, etc.) into mono `f32` PCM.
/// Uses the pure-Rust fast path for PCM WAV (no subprocess) and falls back to `ffmpeg` otherwise.
pub async fn decode_audio_to_pcm_f32(bytes: &[u8]) -> Result<(Vec<f32>, u32), TtsError> {
    if bytes.is_empty() {
        return Ok((Vec::new(), FFMPEG_DECODE_SAMPLE_RATE));
    }

    if let Some(decoded) = try_decode_wav_pcm_f32(bytes) {
        return Ok(decoded);
    }

    let mut child = Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-i",
            "pipe:0",
            "-ac",
            "1",
            "-ar",
            &FFMPEG_DECODE_SAMPLE_RATE.to_string(),
            "-f",
            "f32le",
            "pipe:1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| TtsError::Encode(format!("failed to spawn ffmpeg decoder: {e}")))?;

    let input_bytes = bytes.to_vec();
    let writer = child.stdin.take().map(|mut stdin| {
        tokio::spawn(async move {
            let _ = stdin.write_all(&input_bytes).await;
            let _ = stdin.shutdown().await;
        })
    });

    let output = child
        .wait_with_output()
        .await
        .map_err(|e| TtsError::Encode(format!("ffmpeg decoder wait error: {e}")))?;

    if let Some(handle) = writer {
        let _ = handle.await;
    }

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(TtsError::Encode(format!(
            "ffmpeg decoder exited with {}: {}",
            output.status,
            stderr.trim()
        )));
    }

    let raw = output.stdout;
    let mut pcm = Vec::with_capacity(raw.len() / 4);
    for &chunk in raw.as_chunks::<4>().0 {
        pcm.push(f32::from_le_bytes(chunk));
    }
    Ok((pcm, FFMPEG_DECODE_SAMPLE_RATE))
}

fn is_ogg_opus_payload(bytes: &[u8], content_type: &str) -> bool {
    bytes.starts_with(b"OggS") && {
        let lower = content_type.to_ascii_lowercase();
        lower.contains("ogg") || lower.contains("opus")
    }
}

/// Normalize encoded audio returned by a remote TTS provider to broadcast `-15.0 LUFS`
/// (ITU-R BS.1770-4 K-weighted EBU R128 + gentle vocal leveler) and return Ogg/Opus output.
///
/// - WAV inputs are decoded in pure Rust (zero decode subprocess) and encoded once to Ogg/Opus.
/// - Compressed inputs (Ogg/Opus, MP3, etc.) are decoded via `ffmpeg`, leveled in pure Rust,
///   and re-encoded to Ogg/Opus — skipping re-encode when an already-Opus clip is within
///   ±0.25 dB of target with negligible compression and no peaks crossing the soft limiter.
/// - If decoding or re-encoding fails (e.g. unrecognized format), logs a warning and returns
///   the original audio untouched so playback never fails.
pub async fn normalize_encoded_audio_to_ogg_opus(
    bytes: Vec<u8>,
    content_type: String,
    duration_ms: u64,
) -> SynthesizedAudio {
    if bytes.is_empty() {
        return SynthesizedAudio {
            bytes,
            content_type,
            duration_ms,
        };
    }

    let (mut pcm, sample_rate) = match decode_audio_to_pcm_f32(&bytes).await {
        Ok((pcm, sr)) if !pcm.is_empty() => (pcm, sr),
        Ok(_) => {
            return SynthesizedAudio {
                bytes,
                content_type,
                duration_ms,
            };
        }
        Err(err) => {
            tracing::warn!(
                content_type = %content_type,
                error = %err,
                "failed to decode TTS audio for loudness normalization; serving original audio"
            );
            return SynthesizedAudio {
                bytes,
                content_type,
                duration_ms,
            };
        }
    };

    let report = normalize_speech_loudness(&mut pcm, sample_rate);

    if is_ogg_opus_payload(&bytes, &content_type)
        && !report.peak_limited
        && report.max_compression_db < OPUS_PASSTHROUGH_MAX_COMP_DB
        && (report.gain - 1.0).abs() < OPUS_PASSTHROUGH_GAIN_EPSILON
    {
        tracing::debug!(
            gain = report.gain,
            input_lufs = ?report.input_lufs,
            output_lufs = ?report.output_lufs,
            max_compression_db = report.max_compression_db,
            "TTS Ogg/Opus already within loudness target; skipping re-encode"
        );
        return SynthesizedAudio {
            bytes,
            content_type,
            duration_ms,
        };
    }

    match pcm_f32_to_ogg_opus(&pcm, sample_rate).await {
        Ok(ogg_bytes) if !ogg_bytes.is_empty() => {
            let gain_db = 20.0 * report.gain.max(1e-6).log10();
            tracing::debug!(
                sample_rate,
                gain_db = format_args!("{gain_db:+.2}"),
                max_compression_db = format_args!("{:.2}", report.max_compression_db),
                peak_limited = report.peak_limited,
                input_lufs = ?report.input_lufs,
                output_lufs = ?report.output_lufs,
                "normalized TTS audio loudness"
            );
            SynthesizedAudio {
                bytes: ogg_bytes,
                content_type: "audio/ogg;codecs=opus".to_string(),
                duration_ms,
            }
        }
        Ok(_) => {
            tracing::warn!(
                "normalized TTS Ogg/Opus encode produced empty output; serving original audio"
            );
            SynthesizedAudio {
                bytes,
                content_type,
                duration_ms,
            }
        }
        Err(err) => {
            tracing::warn!(
                error = %err,
                "failed to re-encode normalized TTS audio; serving original audio"
            );
            SynthesizedAudio {
                bytes,
                content_type,
                duration_ms,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    fn db_to_linear(db: f64) -> f64 {
        10.0_f64.powf(db / 20.0)
    }

    /// Generate a realistic steady speech-like waveform (multi-harmonic voiced syllables
    /// separated by short gaps) scaled to exact `target_lufs` integrated loudness.
    fn synth_speech_like(sample_rate: u32, duration_secs: f32, target_lufs: f64) -> Vec<f32> {
        let total = (sample_rate as f32 * duration_secs) as usize;
        let mut samples = Vec::with_capacity(total);
        for i in 0..total {
            let t = i as f32 / sample_rate as f32;
            // 200 ms voiced syllables separated by 60 ms gaps
            let cycle = t % 0.26;
            let env = if cycle < 0.20 {
                let phase = cycle / 0.20;
                (phase * std::f32::consts::PI).sin().powf(0.4)
            } else {
                0.0
            };
            let carrier = 0.50 * (TAU * 180.0 * t).sin()
                + 0.30 * (TAU * 540.0 * t).sin()
                + 0.20 * (TAU * 1650.0 * t).sin();
            samples.push(env * carrier);
        }

        let current_lufs = measure_integrated_lufs(&samples, sample_rate)
            .expect("speech signal must exceed absolute gate");
        let scale = db_to_linear(target_lufs - current_lufs) as f32;
        for s in &mut samples {
            *s *= scale;
        }
        samples
    }

    /// Generate a dynamic, breathy speech-like waveform mimicking `en-US-Chirp3-HD-Leda`:
    /// warm low-mid fundamental energy with large soft/loud syllable swings (~12 dB range),
    /// scaled to exact `target_lufs` integrated loudness.
    fn synth_dynamic_leda_like(
        sample_rate: u32,
        syllable_gains: &[f32],
        target_lufs: f64,
    ) -> (Vec<f32>, usize, usize) {
        let syl_len = (sample_rate as f32 * 0.24) as usize;
        let gap_len = (sample_rate as f32 * 0.08) as usize;
        let mut samples = Vec::with_capacity(syllable_gains.len() * (syl_len + gap_len));

        for &amp in syllable_gains {
            for i in 0..syl_len {
                let t = i as f32 / sample_rate as f32;
                let phase = i as f32 / syl_len as f32;
                let env = (phase * std::f32::consts::PI).sin().powf(0.4);
                let carrier = 0.60 * (TAU * 210.0 * t).sin()
                    + 0.25 * (TAU * 315.0 * t).sin()
                    + 0.15 * (TAU * 1400.0 * t).sin();
                samples.push(amp * env * carrier);
            }
            samples.resize(samples.len() + gap_len, 0.0);
        }

        let current_lufs = measure_integrated_lufs(&samples, sample_rate)
            .expect("dynamic speech signal must exceed absolute gate");
        let scale = db_to_linear(target_lufs - current_lufs) as f32;
        for s in &mut samples {
            *s *= scale;
        }
        (samples, syl_len, gap_len)
    }

    fn syllable_rms_spread_db(samples: &[f32], syl_count: usize, syl_len: usize, gap_len: usize) -> f64 {
        let stride = syl_len + gap_len;
        let mut min_db = f64::INFINITY;
        let mut max_db = f64::NEG_INFINITY;
        for idx in 0..syl_count {
            let start = idx * stride;
            let chunk = &samples[start..start + syl_len];
            let mean_sq = chunk
                .iter()
                .map(|&s| f64::from(s) * f64::from(s))
                .sum::<f64>()
                / chunk.len() as f64;
            let db = 10.0 * mean_sq.max(1e-12).log10();
            min_db = min_db.min(db);
            max_db = max_db.max(db);
        }
        max_db - min_db
    }

    fn encode_wav_s16(samples: &[f32], sample_rate: u32, channels: u16) -> Vec<u8> {
        let data_bytes = (samples.len() * 2) as u32;
        let byte_rate = sample_rate * u32::from(channels) * 2;
        let block_align = channels * 2;
        let mut out = Vec::with_capacity(44 + data_bytes as usize);
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data_bytes).to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&sample_rate.to_le_bytes());
        out.extend_from_slice(&byte_rate.to_le_bytes());
        out.extend_from_slice(&block_align.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data_bytes.to_le_bytes());
        for &s in samples {
            let q = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
            out.extend_from_slice(&q.to_le_bytes());
        }
        out
    }

    #[test]
    fn k_weighting_matches_bs1770_calibration_at_24khz_and_48khz() {
        for &sr in &[24_000u32, 44_100, 48_000] {
            let len = (sr * 2) as usize;
            let sine = |freq: f32| -> Vec<f32> {
                (0..len)
                    .map(|i| (TAU * freq * i as f32 / sr as f32).sin())
                    .collect()
            };

            // Per ITU-R BS.1770-4, a 997 Hz 0 dBFS sine measures -3.01 LUFS.
            let ref_lufs = measure_integrated_lufs(&sine(997.0), sr).expect("997 Hz active");
            assert!(
                (ref_lufs - (-3.01)).abs() <= 0.05,
                "sr={sr}: 997 Hz 0 dBFS sine measured {ref_lufs:.3} LUFS, expected -3.01 ± 0.05"
            );

            // High-shelf boosts 4 kHz by ~+3.3 dB relative to 1 kHz; RLB high-pass attenuates 40 Hz.
            let kw_4k = apply_k_weighting(&sine(4_000.0), sr);
            let kw_40 = apply_k_weighting(&sine(40.0), sr);
            let skip = (sr / 4) as usize;
            let rms_db = |buf: &[f32]| -> f64 {
                let ms = buf[skip..]
                    .iter()
                    .map(|&s| f64::from(s) * f64::from(s))
                    .sum::<f64>()
                    / (buf.len() - skip) as f64;
                10.0 * ms.log10()
            };
            let db_4k = rms_db(&kw_4k) - (-3.0103);
            let db_40 = rms_db(&kw_40) - (-3.0103);
            assert!(
                (db_4k - 4.0).abs() <= 0.25,
                "sr={sr}: 4 kHz K-weight gain was {db_4k:+.2} dB, expected ~+4.0 dB"
            );
            assert!(
                db_40 < -4.0,
                "sr={sr}: 40 Hz K-weight gain was {db_40:+.2} dB, expected strong sub-bass rolloff"
            );
        }
    }

    #[test]
    fn quiet_normal_and_loud_speech_converge_to_minus_15_lufs_at_24khz_and_48khz() {
        for &sr in &[24_000u32, 48_000] {
            for &input_target in &[-28.0_f64, -18.0, -8.0] {
                let mut samples = synth_speech_like(sr, 2.0, input_target);
                let before = measure_integrated_lufs(&samples, sr).expect("input active");
                assert!(
                    (before - input_target).abs() < 0.05,
                    "sr={sr}: expected synthetic input near {input_target} LUFS, got {before:.2}"
                );

                let report = normalize_speech_loudness(&mut samples, sr);
                let after = measure_integrated_lufs(&samples, sr).expect("normalized active");
                assert!(
                    (after - TARGET_SPEECH_LUFS).abs() <= 0.5,
                    "sr={sr} in={input_target} LUFS -> out={after:.2} LUFS (expected -15.0 ± 0.5 LU)"
                );
                assert!(
                    (report.output_lufs.expect("reported output_lufs") - after).abs() <= 0.1,
                    "sr={sr}: reported output_lufs {:?} diverged from measured {after:.2}",
                    report.output_lufs
                );
            }
        }
    }

    #[test]
    fn dynamic_leda_like_voice_tightens_variance_and_matches_steady_voice() {
        let syllable_gains = [1.6_f32, 0.35, 0.40, 1.5, 0.35, 1.55, 0.38, 1.45];

        for &sr in &[24_000u32, 48_000] {
            let (mut dynamic, syl_len, gap_len) =
                synth_dynamic_leda_like(sr, &syllable_gains, -25.0);
            let spread_before =
                syllable_rms_spread_db(&dynamic, syllable_gains.len(), syl_len, gap_len);

            let dyn_report = normalize_speech_loudness(&mut dynamic, sr);
            let dyn_after = measure_integrated_lufs(&dynamic, sr).expect("dynamic normalized");
            let spread_after =
                syllable_rms_spread_db(&dynamic, syllable_gains.len(), syl_len, gap_len);

            let mut steady = synth_speech_like(sr, 2.4, -16.8);
            normalize_speech_loudness(&mut steady, sr);
            let steady_after = measure_integrated_lufs(&steady, sr).expect("steady normalized");

            assert!(
                dyn_report.max_compression_db >= 2.0,
                "sr={sr}: expected vocal compressor to tame loud vowel spikes, max_gr={:.2} dB",
                dyn_report.max_compression_db
            );
            assert!(
                spread_after < spread_before - 2.0,
                "sr={sr}: expected syllable spread to tighten by >2 dB: before={spread_before:.2} dB, after={spread_after:.2} dB"
            );
            assert!(
                (dyn_after - TARGET_SPEECH_LUFS).abs() <= 0.5,
                "sr={sr}: dynamic voice landed at {dyn_after:.2} LUFS"
            );
            assert!(
                (dyn_after - steady_after).abs() <= 0.5,
                "sr={sr}: dynamic ({dyn_after:.2} LUFS) and steady ({steady_after:.2} LUFS) must match within ±0.5 LU"
            );
        }
    }

    #[test]
    fn silent_and_near_silent_noise_are_left_untouched() {
        let sr = 24_000;

        // Pure silence
        let mut silence = vec![0.0_f32; sr as usize];
        let rep_silence = normalize_speech_loudness(&mut silence, sr);
        assert_eq!(rep_silence.input_lufs, None);
        assert_eq!(rep_silence.output_lufs, None);
        assert_eq!(rep_silence.gain, 1.0);
        assert_eq!(rep_silence.max_compression_db, 0.0);
        assert!(!rep_silence.peak_limited);
        assert!(silence.iter().all(|&s| s == 0.0));

        // -70 dBFS noise floor (~0.000316 RMS)
        let noise_amp = (db_to_linear(-70.0) * std::f64::consts::SQRT_2) as f32;
        let orig_noise: Vec<f32> = (0..sr as usize)
            .map(|i| {
                // Deterministic pseudo-noise via simple LCG in [-1, 1]
                let x = (i as u32).wrapping_mul(1664525).wrapping_add(1013904223);
                let unit = ((x >> 8) as f32 / ((1u32 << 24) as f32)) * 2.0 - 1.0;
                unit * noise_amp
            })
            .collect();
        let mut noise = orig_noise.clone();

        let rep_noise = normalize_speech_loudness(&mut noise, sr);
        assert_eq!(rep_noise.gain, 1.0);
        assert_eq!(rep_noise.max_compression_db, 0.0);
        assert!(!rep_noise.peak_limited);
        assert_eq!(
            noise, orig_noise,
            "-70 dBFS noise must not be amplified or altered"
        );
    }

    #[test]
    fn long_silence_padding_does_not_skew_integrated_lufs() {
        let sr = 24_000;
        let speech = synth_speech_like(sr, 1.6, -24.0);

        let mut unpadded = speech.clone();
        normalize_speech_loudness(&mut unpadded, sr);
        let unpadded_lufs = measure_integrated_lufs(&unpadded, sr).expect("unpadded active");

        // Pad with 3 seconds of leading silence and 3 seconds of trailing silence
        let pad_len = (sr * 3) as usize;
        let mut padded = Vec::with_capacity(pad_len * 2 + speech.len());
        padded.resize(pad_len, 0.0);
        padded.extend_from_slice(&speech);
        padded.resize(padded.len() + pad_len, 0.0);

        normalize_speech_loudness(&mut padded, sr);
        let padded_lufs = measure_integrated_lufs(&padded, sr).expect("padded active");

        assert!(
            (unpadded_lufs - TARGET_SPEECH_LUFS).abs() <= 0.2,
            "unpadded integrated LUFS was {unpadded_lufs:.2}"
        );
        assert!(
            (padded_lufs - TARGET_SPEECH_LUFS).abs() <= 0.2,
            "padded integrated LUFS was {padded_lufs:.2}"
        );
        assert!(
            (padded_lufs - unpadded_lufs).abs() <= 0.2,
            "silence padding skewed LUFS: unpadded={unpadded_lufs:.2} vs padded={padded_lufs:.2}"
        );
    }

    #[test]
    fn short_clips_under_400ms_normalize_cleanly() {
        let sr = 24_000;
        let mut short_clip = synth_speech_like(sr, 0.25, -24.0);
        normalize_speech_loudness(&mut short_clip, sr);
        let after = measure_integrated_lufs(&short_clip, sr).expect("short clip active");
        assert!(
            (after - TARGET_SPEECH_LUFS).abs() <= 0.5,
            "short clip (<400ms) normalized to {after:.2} LUFS, expected -15.0 ± 0.5"
        );
    }

    #[test]
    fn high_crest_transients_are_softly_limited_without_hard_clipping() {
        let sr = 24_000;
        let mut samples = synth_speech_like(sr, 1.2, -24.0);

        // Inject sharp high-crest positive & negative transients that will exceed 1.0 after gain,
        // plus two mid-knee transients to verify smooth monotonic knee behavior.
        for &idx in &[2_000usize, 8_000, 14_000, 20_000] {
            samples[idx] = 0.85;
            samples[idx + 1] = -0.92;
            samples[idx + 2] = 0.38;
            samples[idx + 3] = 0.32;
        }

        let report = normalize_speech_loudness(&mut samples, sr);
        assert!(report.peak_limited, "expected soft limiter to engage");

        let max_abs = samples.iter().map(|s| s.abs()).fold(0.0_f32, f32::max);
        assert!(
            max_abs <= 0.90 && max_abs < 1.0,
            "expected peak <= 0.90 with zero hard clipping, got {max_abs}"
        );
        // Verify smooth monotonic compression inside the soft knee (0.78..0.891)
        assert!(
            samples[2_002] > samples[2_003] && samples[2_003] > LIMITER_KNEE,
            "expected smooth monotonic compression in soft knee: hi={}, lo={}",
            samples[2_002],
            samples[2_003]
        );
        assert!(samples[2_000] >= samples[2_002] && samples[2_000] <= 0.90);
        assert!(samples[2_001] < -LIMITER_KNEE && samples[2_001] >= -0.90);

        // Direct limiter curve sanity: linear below knee, strictly capped at ceiling even for extreme spikes
        assert_eq!(soft_limit_sample(0.5), 0.5);
        assert_eq!(soft_limit_sample(-0.78), -0.78);
        assert!(soft_limit_sample(0.95) > soft_limit_sample(0.85));
        assert!(soft_limit_sample(10.0) <= 0.90);
        assert!(soft_limit_sample(-10.0) >= -0.90);
        assert_eq!(soft_limit_sample(f32::NAN), 0.0);
    }

    #[test]
    fn pure_rust_wav_decoder_handles_mono_and_stereo_pcm_without_ffmpeg() {
        let sr = 24_000;
        let mono_orig = synth_speech_like(sr, 0.45, -18.0);
        let mono_wav = encode_wav_s16(&mono_orig, sr, 1);
        let (decoded_mono, decoded_sr) =
            try_decode_wav_pcm_f32(&mono_wav).expect("mono WAV fast path");
        assert_eq!(decoded_sr, sr);
        assert_eq!(decoded_mono.len(), mono_orig.len());

        // Stereo WAV where L=+0.5, R=-0.1 -> mono downmix = +0.2
        let stereo_interleaved = vec![0.5_f32, -0.1, 0.5, -0.1, -0.6, 0.2];
        let stereo_wav = encode_wav_s16(&stereo_interleaved, 16_000, 2);
        let (decoded_stereo, sr2) =
            try_decode_wav_pcm_f32(&stereo_wav).expect("stereo WAV fast path");
        assert_eq!(sr2, 16_000);
        assert_eq!(decoded_stereo.len(), 3);
        assert!((decoded_stereo[0] - 0.2).abs() < 0.001);
        assert!((decoded_stereo[2] - (-0.2)).abs() < 0.001);
    }

    #[tokio::test]
    async fn encoded_wav_and_ogg_opus_from_different_levels_normalize_to_matching_loudness() {
        let sr = 24_000;
        let quiet_pcm = synth_speech_like(sr, 1.4, -27.0);
        let loud_pcm = synth_speech_like(sr, 1.4, -9.0);

        // Quiet intro arrives as PCM WAV; loud body arrives as Ogg/Opus
        let quiet_wav = encode_wav_s16(&quiet_pcm, sr, 1);
        let loud_ogg = pcm_f32_to_ogg_opus(&loud_pcm, sr)
            .await
            .expect("encode loud opus");

        let norm_intro =
            normalize_encoded_audio_to_ogg_opus(quiet_wav, "audio/wav".to_string(), 1400).await;
        let norm_body = normalize_encoded_audio_to_ogg_opus(
            loud_ogg,
            "audio/ogg;codecs=opus".to_string(),
            1400,
        )
        .await;

        assert!(norm_intro.bytes.starts_with(b"OggS"));
        assert!(norm_body.bytes.starts_with(b"OggS"));
        assert_eq!(norm_intro.content_type, "audio/ogg;codecs=opus");
        assert_eq!(norm_body.content_type, "audio/ogg;codecs=opus");
        assert_eq!(norm_intro.duration_ms, 1400);
        assert_eq!(norm_body.duration_ms, 1400);

        let (intro_pcm, intro_sr) = decode_audio_to_pcm_f32(&norm_intro.bytes)
            .await
            .expect("decode normalized intro");
        let (body_pcm, body_sr) = decode_audio_to_pcm_f32(&norm_body.bytes)
            .await
            .expect("decode normalized body");

        let intro_lufs = measure_integrated_lufs(&intro_pcm, intro_sr).expect("intro active");
        let body_lufs = measure_integrated_lufs(&body_pcm, body_sr).expect("body active");

        assert!(
            (intro_lufs - TARGET_SPEECH_LUFS).abs() <= 0.6,
            "normalized intro Ogg/Opus integrated loudness was {intro_lufs:.2} LUFS"
        );
        assert!(
            (body_lufs - TARGET_SPEECH_LUFS).abs() <= 0.6,
            "normalized body Ogg/Opus integrated loudness was {body_lufs:.2} LUFS"
        );
        assert!(
            (intro_lufs - body_lufs).abs() <= 0.6,
            "intro ({intro_lufs:.2} LUFS) and body ({body_lufs:.2} LUFS) must match closely"
        );
    }

    #[tokio::test]
    async fn composite_qwen_intro_and_chirp_body_normalize_to_matching_loudness() {
        use crate::tts::{
            CompositeTtsProvider, SynthesizeOptions, TtsProvider,
            cloud::{GoogleChirpProvider, GoogleTtsAuth, OpenAiCompatProvider},
        };
        use axum::http::header;
        use axum::routing::post;
        use axum::{Json, Router};
        use base64::Engine as _;
        use serde_json::json;
        use std::sync::Arc;
        use tokio::net::TcpListener;

        let sr = 48_000;
        let quiet_qwen_ogg = Arc::new(
            pcm_f32_to_ogg_opus(&synth_speech_like(sr, 1.2, -26.5), sr)
                .await
                .expect("encode quiet qwen opus"),
        );
        let loud_chirp_ogg = pcm_f32_to_ogg_opus(&synth_speech_like(sr, 1.2, -9.5), sr)
            .await
            .expect("encode loud chirp opus");
        let loud_chirp_b64 =
            Arc::new(base64::engine::general_purpose::STANDARD.encode(&loud_chirp_ogg));

        let qwen_payload = Arc::clone(&quiet_qwen_ogg);
        let qwen_app = Router::new().route(
            "/v1/audio/speech",
            post(move || {
                let bytes = Arc::clone(&qwen_payload);
                async move {
                    (
                        [(header::CONTENT_TYPE, "audio/ogg;codecs=opus")],
                        bytes.as_ref().clone(),
                    )
                }
            }),
        );
        let qwen_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let qwen_addr = qwen_listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(qwen_listener, qwen_app).await;
        });

        let chirp_payload = Arc::clone(&loud_chirp_b64);
        let chirp_app = Router::new().route(
            "/v1/text:synthesize",
            post(move || {
                let b64 = Arc::clone(&chirp_payload);
                async move { Json(json!({ "audioContent": b64.as_ref() })) }
            }),
        );
        let chirp_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let chirp_addr = chirp_listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(chirp_listener, chirp_app).await;
        });

        let qwen: Arc<dyn TtsProvider> = Arc::new(OpenAiCompatProvider::new(
            format!("http://{qwen_addr}"),
            None,
            "qwen3-tts-0.6b",
            Some("uk_london_male".to_string()),
        ));
        let chirp: Arc<dyn TtsProvider> = Arc::new(GoogleChirpProvider::new(
            format!("http://{chirp_addr}"),
            GoogleTtsAuth::ApiKey("k".to_string()),
            None,
            "en-GB-Chirp3-HD-Charon",
            "en-US",
        ));
        let composite = CompositeTtsProvider::new(qwen, chirp);

        let intro = composite
            .synthesize(
                "New message from Voxloop.",
                "uk_london_male",
                "en",
                SynthesizeOptions::default(),
            )
            .await
            .expect("qwen intro synthesis");
        let body = composite
            .synthesize(
                "Build passed and ready to deploy.",
                "en-GB-Chirp3-HD-Charon",
                "en",
                SynthesizeOptions::default(),
            )
            .await
            .expect("chirp body synthesis");

        let (intro_pcm, intro_sr) = decode_audio_to_pcm_f32(&intro.bytes).await.unwrap();
        let (body_pcm, body_sr) = decode_audio_to_pcm_f32(&body.bytes).await.unwrap();
        let intro_lufs = measure_integrated_lufs(&intro_pcm, intro_sr).expect("intro active");
        let body_lufs = measure_integrated_lufs(&body_pcm, body_sr).expect("body active");

        assert!(
            (intro_lufs - TARGET_SPEECH_LUFS).abs() <= 0.6,
            "qwen intro integrated loudness was {intro_lufs:.2} LUFS"
        );
        assert!(
            (body_lufs - TARGET_SPEECH_LUFS).abs() <= 0.6,
            "chirp body integrated loudness was {body_lufs:.2} LUFS"
        );
        assert!(
            (intro_lufs - body_lufs).abs() <= 0.6,
            "qwen intro ({intro_lufs:.2} LUFS) and chirp body ({body_lufs:.2} LUFS) must match"
        );
    }
}
