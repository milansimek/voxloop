//! Pure PCM audio helpers for native desktop microphone capture:
//! 16 kHz mono 16-bit WAV encoding and 5-bar live VU metering.

/// Target sample rate for Whisper/STT upload (`16 kHz` mono 16-bit PCM WAV).
pub const NATIVE_CAPTURE_SAMPLE_RATE: u32 = 16_000;

/// Minimum baseline height for each VU meter bar when silent.
pub const IDLE_VU_LEVEL: f32 = 0.16;

/// Encode mono `f32` PCM samples (`[-1.0, 1.0]`) into a standard 44-byte RIFF/WAVE
/// 16 kHz mono 16-bit little-endian PCM payload.
pub fn encode_mono_wav_16k(samples: &[f32], input_rate: u32) -> Vec<u8> {
    let resampled: std::borrow::Cow<'_, [f32]> =
        if input_rate == 0 || input_rate == NATIVE_CAPTURE_SAMPLE_RATE || samples.is_empty() {
            std::borrow::Cow::Borrowed(samples)
        } else {
            let ratio = input_rate as f64 / NATIVE_CAPTURE_SAMPLE_RATE as f64;
            let out_len = ((samples.len() as f64 / ratio).floor() as usize).max(1);
            let mut out = Vec::with_capacity(out_len);
            let last_idx = samples.len() - 1;
            for i in 0..out_len {
                let pos = i as f64 * ratio;
                let idx = (pos.floor() as usize).min(last_idx);
                let frac = (pos - idx as f64) as f32;
                let a = sanitize_sample(samples[idx]);
                let b = sanitize_sample(samples[(idx + 1).min(last_idx)]);
                out.push(a + (b - a) * frac);
            }
            std::borrow::Cow::Owned(out)
        };

    let data_bytes = (resampled.len() * 2) as u32;
    let mut wav = Vec::with_capacity(44 + data_bytes as usize);

    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36u32.saturating_add(data_bytes)).to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes()); // PCM fmt chunk size
    wav.extend_from_slice(&1u16.to_le_bytes()); // AudioFormat = PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // NumChannels = 1 (mono)
    wav.extend_from_slice(&NATIVE_CAPTURE_SAMPLE_RATE.to_le_bytes());
    wav.extend_from_slice(&(NATIVE_CAPTURE_SAMPLE_RATE * 2).to_le_bytes()); // ByteRate
    wav.extend_from_slice(&2u16.to_le_bytes()); // BlockAlign
    wav.extend_from_slice(&16u16.to_le_bytes()); // BitsPerSample
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_bytes.to_le_bytes());

    for &raw in resampled.iter() {
        let clamped = sanitize_sample(raw);
        let quantized = if clamped < 0.0 {
            (clamped * 32768.0).round() as i32
        } else {
            (clamped * 32767.0).round() as i32
        };
        let s16 = quantized.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
        wav.extend_from_slice(&s16.to_le_bytes());
    }

    wav
}

/// Compute 5 normalized VU meter bars in `[IDLE_VU_LEVEL, 1.0]` from a PCM chunk.
pub fn compute_vu_bars(samples: &[f32]) -> [f32; 5] {
    if samples.is_empty() {
        return [IDLE_VU_LEVEL; 5];
    }

    // Divide the chunk into 5 overlapping sub-windows and combine RMS + peak energy
    // with a gentle center-weighted contour so speech drives all 5 bars smoothly.
    const WEIGHTS: [f32; 5] = [0.78, 0.94, 1.08, 0.94, 0.78];
    let slice_len = (samples.len() / 5).max(1);
    let mut bars = [IDLE_VU_LEVEL; 5];

    for (idx, bar) in bars.iter_mut().enumerate() {
        let start = (idx * slice_len).min(samples.len());
        let end = if idx == 4 {
            samples.len()
        } else {
            ((idx + 1) * slice_len).min(samples.len())
        };
        let seg = &samples[start..end];
        if seg.is_empty() {
            continue;
        }
        let mut sum_sq = 0.0f32;
        let mut peak = 0.0f32;
        for &raw in seg {
            let v = sanitize_sample(raw).abs();
            sum_sq += v * v;
            if v > peak {
                peak = v;
            }
        }
        let rms = (sum_sq / seg.len() as f32).sqrt();
        // Voice speech RMS typically sits around 0.03-0.25; apply perceptual boost.
        let energy = ((rms * 3.6 + peak * 0.65) * WEIGHTS[idx]).clamp(0.0, 1.0);
        *bar = (IDLE_VU_LEVEL + energy * (1.0 - IDLE_VU_LEVEL)).clamp(IDLE_VU_LEVEL, 1.0);
    }

    bars
}

#[inline]
fn sanitize_sample(sample: f32) -> f32 {
    if sample.is_finite() {
        sample.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_valid_16khz_mono_wav_header_and_samples() {
        let samples = [0.0f32, 0.5, -0.5, 1.5, -1.5, f32::NAN, f32::INFINITY];
        let wav = encode_mono_wav_16k(&samples, 16_000);

        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[12..16], b"fmt ");
        assert_eq!(u16::from_le_bytes([wav[20], wav[21]]), 1); // PCM
        assert_eq!(u16::from_le_bytes([wav[22], wav[23]]), 1); // mono
        assert_eq!(
            u32::from_le_bytes([wav[24], wav[25], wav[26], wav[27]]),
            16_000
        );
        assert_eq!(u16::from_le_bytes([wav[34], wav[35]]), 16); // 16-bit
        assert_eq!(&wav[36..40], b"data");

        let data_bytes = u32::from_le_bytes([wav[40], wav[41], wav[42], wav[43]]) as usize;
        assert_eq!(data_bytes, samples.len() * 2);
        assert_eq!(wav.len(), 44 + data_bytes);

        let decoded: Vec<i16> = wav[44..]
            .chunks_exact(2)
            .map(|c| i16::from_le_bytes([c[0], c[1]]))
            .collect();
        assert_eq!(decoded[0], 0);
        assert!(decoded[1] > 16_000 && decoded[1] < 16_500);
        assert!(decoded[2] < -16_000 && decoded[2] > -16_500);
        assert_eq!(decoded[3], i16::MAX);
        assert_eq!(decoded[4], i16::MIN);
        assert_eq!(decoded[5], 0);
        assert_eq!(decoded[6], 0);
    }

    #[test]
    fn resamples_48khz_to_16khz() {
        let samples = vec![0.25f32; 4800]; // 100ms @ 48kHz
        let wav = encode_mono_wav_16k(&samples, 48_000);
        let data_bytes = u32::from_le_bytes([wav[40], wav[41], wav[42], wav[43]]) as usize;
        assert_eq!(data_bytes, 1600 * 2); // 100ms @ 16kHz
    }

    #[test]
    fn vu_bars_stay_at_idle_on_silence_and_rise_on_speech() {
        assert_eq!(compute_vu_bars(&[]), [IDLE_VU_LEVEL; 5]);
        assert_eq!(compute_vu_bars(&[0.0; 640]), [IDLE_VU_LEVEL; 5]);

        let speech: Vec<f32> = (0..640)
            .map(|i| ((i as f32) * 0.25).sin() * 0.22)
            .collect();
        let bars = compute_vu_bars(&speech);
        for bar in bars {
            assert!(bar > 0.5, "expected active bar > 0.5, got {bar}");
            assert!(bar <= 1.0, "expected bar <= 1.0, got {bar}");
        }
        assert!(bars[2] >= bars[0]);
    }
}
