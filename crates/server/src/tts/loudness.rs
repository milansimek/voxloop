use super::{SynthesizedAudio, TtsError, pcm_f32_to_ogg_opus};
use std::process::Stdio;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

/// Target active-speech RMS level: -16.0 dBFS (~ -16 LUFS for speech).
pub const TARGET_SPEECH_RMS_DBFS: f32 = -16.0;
/// Linear amplitude corresponding to `-16.0 dBFS` (`10^(-16/20)`).
pub const TARGET_SPEECH_RMS: f32 = 0.158_489_32;

/// Minimum window RMS (~ -46 dBFS) to treat a 20 ms window as active speech rather than silence/noise.
const ACTIVE_RMS_ABS_FLOOR: f64 = 0.005;
/// Relative gating ratio (~ -16.5 dB below the loudest 20 ms window, ITU-R BS.1770 / EBU R128 style).
const ACTIVE_RMS_REL_RATIO: f64 = 0.15;

/// Sane gain clamp bounds (`[-12 dB, +12 dB]`) so quiet noise isn't amplified into hiss.
const MIN_GAIN: f64 = 0.25;
const MAX_GAIN: f64 = 4.0;

/// Soft peak limiter knee (`-2.16 dBFS`) and asymptotic ceiling (`-1.0 dBFS`).
const LIMITER_KNEE: f32 = 0.78;
const LIMITER_CEILING: f32 = 0.891_250_9; // 10^(-1.0 / 20.0)

/// Skip re-encoding already-Opus clips when gain is within ±0.25 dB of unity and no peaks hit the limiter.
const OPUS_PASSTHROUGH_GAIN_EPSILON: f32 = 0.03;

/// Sample rate used when decoding compressed TTS audio (Ogg/Opus, MP3, etc.) via `ffmpeg`.
const FFMPEG_DECODE_SAMPLE_RATE: u32 = 48_000;

/// Summary returned by [`normalize_speech_loudness`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LoudnessNormalization {
    /// Measured active-speech RMS before normalization, or `None` if input was silent/near-silent.
    pub active_rms_before: Option<f32>,
    /// Linear gain applied to samples (`1.0` when untouched).
    pub gain: f32,
    /// Whether any sample crossed the soft-limiter knee (`0.78`).
    pub peak_limited: bool,
}

impl LoudnessNormalization {
    const fn untouched() -> Self {
        Self {
            active_rms_before: None,
            gain: 1.0,
            peak_limited: false,
        }
    }
}

fn window_len_for_sample_rate(sample_rate: u32) -> usize {
    if sample_rate == 0 {
        480
    } else {
        ((sample_rate as usize) / 50).max(1)
    }
}

/// Measure active-speech gated RMS across ~20 ms windows.
///
/// Windows below `max(0.005, peak_window_rms * 0.15)` are excluded so leading/trailing
/// silence and inter-sentence pauses do not skew perceived loudness. Returns `None` for
/// empty, silent, or near-silent noise inputs.
pub fn measure_active_speech_rms(samples: &[f32], sample_rate: u32) -> Option<f32> {
    if samples.is_empty() {
        return None;
    }

    let window_len = window_len_for_sample_rate(sample_rate);
    let ignore_short_tail = samples.len() >= window_len;
    let min_chunk_len = (window_len / 2).max(1);

    // Pass 1: find peak 20 ms window RMS.
    let mut peak_window_ms = 0.0_f64;
    for chunk in samples.chunks(window_len) {
        if ignore_short_tail && chunk.len() < min_chunk_len {
            continue;
        }
        let sum_sq: f64 = chunk
            .iter()
            .map(|&s| {
                if s.is_finite() {
                    let v = f64::from(s);
                    v * v
                } else {
                    0.0
                }
            })
            .sum();
        let mean_sq = sum_sq / chunk.len() as f64;
        if mean_sq > peak_window_ms {
            peak_window_ms = mean_sq;
        }
    }

    let peak_window_rms = peak_window_ms.sqrt();
    if !peak_window_rms.is_finite() || peak_window_rms < ACTIVE_RMS_ABS_FLOOR {
        return None;
    }

    let gate_rms = ACTIVE_RMS_ABS_FLOOR.max(peak_window_rms * ACTIVE_RMS_REL_RATIO);
    let gate_ms = gate_rms * gate_rms;

    // Pass 2: average mean-square energy across active windows only.
    let mut active_sum_sq = 0.0_f64;
    let mut active_samples = 0usize;
    for chunk in samples.chunks(window_len) {
        if ignore_short_tail && chunk.len() < min_chunk_len {
            continue;
        }
        let sum_sq: f64 = chunk
            .iter()
            .map(|&s| {
                if s.is_finite() {
                    let v = f64::from(s);
                    v * v
                } else {
                    0.0
                }
            })
            .sum();
        let mean_sq = sum_sq / chunk.len() as f64;
        if mean_sq >= gate_ms {
            active_sum_sq += sum_sq;
            active_samples += chunk.len();
        }
    }

    if active_samples == 0 {
        return None;
    }

    let active_rms = (active_sum_sq / active_samples as f64).sqrt();
    if !active_rms.is_finite() || active_rms < ACTIVE_RMS_ABS_FLOOR {
        return None;
    }
    Some(active_rms as f32)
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

/// Normalize mono `f32` speech samples in-place to `-16.0 dBFS` active-speech gated RMS
/// with gain clamped to `[0.25x, 4.0x]` (`[-12 dB, +12 dB]`) and a `-1.0 dBFS` soft peak limiter.
///
/// Silent or near-silent noise clips (peak 20 ms RMS `< 0.005`) are left untouched.
pub fn normalize_speech_loudness(samples: &mut [f32], sample_rate: u32) -> LoudnessNormalization {
    let Some(active_rms) = measure_active_speech_rms(samples, sample_rate) else {
        return LoudnessNormalization::untouched();
    };

    let gain = (f64::from(TARGET_SPEECH_RMS) / f64::from(active_rms)).clamp(MIN_GAIN, MAX_GAIN);
    let gain_f32 = gain as f32;
    let mut peak_limited = false;

    for sample in samples.iter_mut() {
        let scaled = if sample.is_finite() {
            *sample * gain_f32
        } else {
            0.0
        };
        if scaled.abs() > LIMITER_KNEE {
            peak_limited = true;
            *sample = soft_limit_sample(scaled);
        } else {
            *sample = scaled;
        }
    }

    LoudnessNormalization {
        active_rms_before: Some(active_rms),
        gain: gain_f32,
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

/// Normalize encoded audio returned by a remote TTS provider to consistent `-16.0 dBFS`
/// active-speech loudness and return Ogg/Opus output.
///
/// - WAV inputs are decoded in pure Rust (zero decode subprocess) and encoded once to Ogg/Opus.
/// - Compressed inputs (Ogg/Opus, MP3, etc.) are decoded via `ffmpeg`, normalized in pure Rust,
///   and re-encoded to Ogg/Opus — skipping re-encode when an already-Opus clip is within
///   ±0.25 dB of target with no peaks crossing the soft limiter.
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
        && (report.gain - 1.0).abs() < OPUS_PASSTHROUGH_GAIN_EPSILON
    {
        tracing::debug!(
            gain = report.gain,
            active_rms_before = ?report.active_rms_before,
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
                peak_limited = report.peak_limited,
                active_rms_before = ?report.active_rms_before,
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

    fn dbfs_to_linear(db: f32) -> f32 {
        10.0_f32.powf(db / 20.0)
    }

    fn linear_to_dbfs(amp: f32) -> f32 {
        20.0 * amp.log10()
    }

    /// Generate a realistic speech-like waveform (multi-harmonic voiced bursts separated by
    /// short syllable pauses) scaled to exact `target_dbfs` active-speech RMS.
    fn synth_speech_like(sample_rate: u32, duration_secs: f32, target_dbfs: f32) -> Vec<f32> {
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
            let carrier = 0.55 * (TAU * 165.0 * t).sin()
                + 0.30 * (TAU * 330.0 * t).sin()
                + 0.15 * (TAU * 520.0 * t).sin();
            samples.push(env * carrier);
        }

        let current_rms =
            measure_active_speech_rms(&samples, sample_rate).expect("speech signal must be active");
        let scale = dbfs_to_linear(target_dbfs) / current_rms;
        for s in &mut samples {
            *s *= scale;
        }
        samples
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
    fn quiet_and_loud_speech_normalize_within_half_db_of_minus_16_dbfs() {
        let sr = 24_000;

        let mut quiet = synth_speech_like(sr, 1.5, -28.0);
        let quiet_before_db =
            linear_to_dbfs(measure_active_speech_rms(&quiet, sr).expect("quiet active"));
        assert!((quiet_before_db - (-28.0)).abs() < 0.05);

        let quiet_report = normalize_speech_loudness(&mut quiet, sr);
        assert!(quiet_report.gain > 3.5 && quiet_report.gain <= 4.0);
        let quiet_after_db =
            linear_to_dbfs(measure_active_speech_rms(&quiet, sr).expect("quiet normalized"));
        assert!(
            (quiet_after_db - TARGET_SPEECH_RMS_DBFS).abs() <= 0.5,
            "quiet speech normalized to {quiet_after_db:.2} dBFS, expected -16.0 ± 0.5 dBFS"
        );

        let mut loud = synth_speech_like(sr, 1.5, -8.0);
        let loud_before_db =
            linear_to_dbfs(measure_active_speech_rms(&loud, sr).expect("loud active"));
        assert!((loud_before_db - (-8.0)).abs() < 0.05);

        let loud_report = normalize_speech_loudness(&mut loud, sr);
        assert!(loud_report.gain >= 0.25 && loud_report.gain < 0.5);
        let loud_after_db =
            linear_to_dbfs(measure_active_speech_rms(&loud, sr).expect("loud normalized"));
        assert!(
            (loud_after_db - TARGET_SPEECH_RMS_DBFS).abs() <= 0.5,
            "loud speech normalized to {loud_after_db:.2} dBFS, expected -16.0 ± 0.5 dBFS"
        );
    }

    #[test]
    fn silent_and_near_silent_noise_are_left_untouched() {
        let sr = 24_000;

        // Pure silence
        let mut silence = vec![0.0_f32; sr as usize];
        let rep_silence = normalize_speech_loudness(&mut silence, sr);
        assert_eq!(rep_silence.active_rms_before, None);
        assert_eq!(rep_silence.gain, 1.0);
        assert!(!rep_silence.peak_limited);
        assert!(silence.iter().all(|&s| s == 0.0));

        // -70 dBFS noise floor (~0.000316 RMS)
        let noise_amp = dbfs_to_linear(-70.0) * std::f32::consts::SQRT_2;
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
        assert_eq!(rep_noise.active_rms_before, None);
        assert_eq!(rep_noise.gain, 1.0);
        assert!(!rep_noise.peak_limited);
        assert_eq!(
            noise, orig_noise,
            "-70 dBFS noise must not be amplified or altered"
        );
    }

    #[test]
    fn long_silence_padding_does_not_skew_active_speech_loudness() {
        let sr = 24_000;
        let speech = synth_speech_like(sr, 1.2, -24.0);

        let mut unpadded = speech.clone();
        normalize_speech_loudness(&mut unpadded, sr);
        let unpadded_db =
            linear_to_dbfs(measure_active_speech_rms(&unpadded, sr).expect("unpadded active"));

        // Pad with 3 seconds of leading silence and 3 seconds of trailing silence
        let pad_len = (sr * 3) as usize;
        let mut padded = Vec::with_capacity(pad_len * 2 + speech.len());
        padded.resize(pad_len, 0.0);
        padded.extend_from_slice(&speech);
        padded.resize(padded.len() + pad_len, 0.0);

        normalize_speech_loudness(&mut padded, sr);
        let padded_db =
            linear_to_dbfs(measure_active_speech_rms(&padded, sr).expect("padded active"));

        assert!(
            (unpadded_db - TARGET_SPEECH_RMS_DBFS).abs() <= 0.1,
            "unpadded active RMS was {unpadded_db:.2} dBFS"
        );
        assert!(
            (padded_db - TARGET_SPEECH_RMS_DBFS).abs() <= 0.1,
            "padded active RMS was {padded_db:.2} dBFS"
        );
        assert!(
            (padded_db - unpadded_db).abs() <= 0.1,
            "silence padding skewed active loudness: unpadded={unpadded_db:.2} dBFS vs padded={padded_db:.2} dBFS"
        );
    }

    #[test]
    fn high_crest_transients_are_softly_limited_without_hard_clipping() {
        let sr = 24_000;
        let mut samples = synth_speech_like(sr, 1.0, -24.0);

        // Inject sharp high-crest positive & negative transients that will exceed 1.0 after ~+8 dB gain,
        // plus two mid-knee transients (scaled to ~0.95 and ~0.85) to verify smooth monotonic knee behavior.
        for &idx in &[2_000usize, 8_000, 14_000, 20_000] {
            samples[idx] = 0.85;
            samples[idx + 1] = -0.92;
            samples[idx + 2] = 0.38;
            samples[idx + 3] = 0.34;
        }

        let report = normalize_speech_loudness(&mut samples, sr);
        assert!(report.peak_limited, "expected soft limiter to engage");

        let max_abs = samples
            .iter()
            .map(|s| s.abs())
            .fold(0.0_f32, f32::max);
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
        let mono_orig = synth_speech_like(sr, 0.25, -18.0);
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
        let quiet_pcm = synth_speech_like(sr, 1.2, -27.0);
        let loud_pcm = synth_speech_like(sr, 1.2, -9.0);

        // Quiet intro arrives as PCM WAV; loud body arrives as Ogg/Opus
        let quiet_wav = encode_wav_s16(&quiet_pcm, sr, 1);
        let loud_ogg = pcm_f32_to_ogg_opus(&loud_pcm, sr)
            .await
            .expect("encode loud opus");

        let norm_intro =
            normalize_encoded_audio_to_ogg_opus(quiet_wav, "audio/wav".to_string(), 1200).await;
        let norm_body = normalize_encoded_audio_to_ogg_opus(
            loud_ogg,
            "audio/ogg;codecs=opus".to_string(),
            1200,
        )
        .await;

        assert!(norm_intro.bytes.starts_with(b"OggS"));
        assert!(norm_body.bytes.starts_with(b"OggS"));
        assert_eq!(norm_intro.content_type, "audio/ogg;codecs=opus");
        assert_eq!(norm_body.content_type, "audio/ogg;codecs=opus");
        assert_eq!(norm_intro.duration_ms, 1200);
        assert_eq!(norm_body.duration_ms, 1200);

        let (intro_pcm, intro_sr) = decode_audio_to_pcm_f32(&norm_intro.bytes)
            .await
            .expect("decode normalized intro");
        let (body_pcm, body_sr) = decode_audio_to_pcm_f32(&norm_body.bytes)
            .await
            .expect("decode normalized body");

        let intro_db = linear_to_dbfs(
            measure_active_speech_rms(&intro_pcm, intro_sr).expect("intro active"),
        );
        let body_db =
            linear_to_dbfs(measure_active_speech_rms(&body_pcm, body_sr).expect("body active"));

        assert!(
            (intro_db - TARGET_SPEECH_RMS_DBFS).abs() <= 0.6,
            "normalized intro Ogg/Opus active RMS was {intro_db:.2} dBFS"
        );
        assert!(
            (body_db - TARGET_SPEECH_RMS_DBFS).abs() <= 0.6,
            "normalized body Ogg/Opus active RMS was {body_db:.2} dBFS"
        );
        assert!(
            (intro_db - body_db).abs() <= 0.6,
            "intro ({intro_db:.2} dBFS) and body ({body_db:.2} dBFS) must match closely"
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

        let sr = 24_000;
        let quiet_qwen_ogg = Arc::new(
            pcm_f32_to_ogg_opus(&synth_speech_like(sr, 1.0, -26.5), sr)
                .await
                .expect("encode quiet qwen opus"),
        );
        let loud_chirp_ogg = pcm_f32_to_ogg_opus(&synth_speech_like(sr, 1.0, -9.5), sr)
            .await
            .expect("encode loud chirp opus");
        let loud_chirp_b64 = Arc::new(base64::engine::general_purpose::STANDARD.encode(&loud_chirp_ogg));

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
        let intro_db = linear_to_dbfs(
            measure_active_speech_rms(&intro_pcm, intro_sr).expect("intro active"),
        );
        let body_db =
            linear_to_dbfs(measure_active_speech_rms(&body_pcm, body_sr).expect("body active"));

        assert!(
            (intro_db - TARGET_SPEECH_RMS_DBFS).abs() <= 0.6,
            "qwen intro RMS was {intro_db:.2} dBFS"
        );
        assert!(
            (body_db - TARGET_SPEECH_RMS_DBFS).abs() <= 0.6,
            "chirp body RMS was {body_db:.2} dBFS"
        );
        assert!(
            (intro_db - body_db).abs() <= 0.6,
            "qwen intro ({intro_db:.2} dBFS) and chirp body ({body_db:.2} dBFS) must match"
        );
    }
}
