use crate::download::{ensure_speaker_model, speaker_model_path};
use crate::ort_env::shared_ort_env;
use ort::session::Session;
use ort::value::Tensor;
use std::f64::consts::PI;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use tokio::sync::Mutex;
use tracing::info;

pub const SAMPLE_RATE: f64 = 16_000.0;
pub const FRAME_LEN: usize = 400;
pub const FRAME_SHIFT: usize = 160;
pub const N_FFT: usize = 512;
pub const NUM_FFT_BINS: usize = N_FFT / 2 + 1;
pub const NUM_MEL_BINS: usize = 80;
pub const LOW_FREQ: f64 = 20.0;
pub const HIGH_FREQ: f64 = 8_000.0;
pub const PREEMPH_COEFF: f32 = 0.97;
pub const MIN_EMBED_SAMPLES: usize = 4_800; // 300 ms at 16 kHz
pub const SPEECH_WINDOW_SAMPLES: usize = 320; // 20 ms at 16 kHz
pub const SPEECH_HANGOVER_WINDOWS: usize = 3; // 60 ms hangover pad on each side
pub const MIN_EXTRACTED_SPEECH_SAMPLES: usize = 6_400; // 400 ms at 16 kHz
pub const EMBEDDING_DIM: usize = 512;
pub const SHORT_SPEECH_FULL_MS: u64 = 2_000;
pub const SHORT_SPEECH_MIN_MS: u64 = 600;
pub const SHORT_SPEECH_MAX_RELAX: f32 = 0.14;
pub const SHORT_SPEECH_FLOOR: f32 = 0.36;

static POVEY_WINDOW: OnceLock<[f32; FRAME_LEN]> = OnceLock::new();
static MEL_FILTERBANK: OnceLock<Vec<Vec<(usize, f32)>>> = OnceLock::new();

fn povey_window() -> &'static [f32; FRAME_LEN] {
    POVEY_WINDOW.get_or_init(|| {
        let mut w = [0.0f32; FRAME_LEN];
        let denom = (FRAME_LEN - 1) as f64;
        for (i, slot) in w.iter_mut().enumerate() {
            let hann = 0.5 - 0.5 * (2.0 * PI * (i as f64) / denom).cos();
            *slot = hann.max(0.0).powf(0.85) as f32;
        }
        w
    })
}

#[inline]
fn hz_to_mel(freq_hz: f64) -> f64 {
    1127.0 * (1.0 + freq_hz / 700.0).ln()
}

fn mel_filterbank() -> &'static [Vec<(usize, f32)>] {
    MEL_FILTERBANK.get_or_init(|| {
        let mel_low = hz_to_mel(LOW_FREQ);
        let mel_high = hz_to_mel(HIGH_FREQ);
        let mel_delta = (mel_high - mel_low) / ((NUM_MEL_BINS + 1) as f64);
        let fft_bin_width = SAMPLE_RATE / (N_FFT as f64);

        let mut filters = Vec::with_capacity(NUM_MEL_BINS);
        for m in 0..NUM_MEL_BINS {
            let left_mel = mel_low + (m as f64) * mel_delta;
            let center_mel = mel_low + ((m + 1) as f64) * mel_delta;
            let right_mel = mel_low + ((m + 2) as f64) * mel_delta;

            let mut sparse = Vec::new();
            for k in 0..NUM_FFT_BINS {
                let freq = (k as f64) * fft_bin_width;
                let mel = hz_to_mel(freq);
                let up_slope = (mel - left_mel) / (center_mel - left_mel);
                let down_slope = (right_mel - mel) / (right_mel - center_mel);
                let weight = up_slope.min(down_slope).max(0.0) as f32;
                if weight > 0.0 {
                    sparse.push((k, weight));
                }
            }
            filters.push(sparse);
        }
        filters
    })
}

/// In-place iterative radix-2 Cooley-Tukey forward FFT (`re.len() == im.len()`, power of two).
pub fn fft_radix2(re: &mut [f64], im: &mut [f64]) {
    let n = re.len();
    debug_assert_eq!(n, im.len());
    debug_assert!(n.is_power_of_two());

    // Bit-reversal permutation
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }

    // Butterfly stages
    let mut len = 2usize;
    while len <= n {
        let half = len >> 1;
        let angle = -2.0 * PI / (len as f64);
        let wlen_re = angle.cos();
        let wlen_im = angle.sin();

        let mut start = 0usize;
        while start < n {
            let mut w_re = 1.0f64;
            let mut w_im = 0.0f64;
            for k in 0..half {
                let u_idx = start + k;
                let v_idx = u_idx + half;

                let v_re = re[v_idx] * w_re - im[v_idx] * w_im;
                let v_im = re[v_idx] * w_im + im[v_idx] * w_re;

                re[v_idx] = re[u_idx] - v_re;
                im[v_idx] = im[u_idx] - v_im;
                re[u_idx] += v_re;
                im[u_idx] += v_im;

                let next_w_re = w_re * wlen_re - w_im * wlen_im;
                let next_w_im = w_re * wlen_im + w_im * wlen_re;
                w_re = next_w_re;
                w_im = next_w_im;
            }
            start += len;
        }
        len <<= 1;
    }
}

/// Strips leading/trailing and long interior silence from 16 kHz mono PCM using
/// adaptive per-window RMS energy thresholding with a 60 ms hangover pad on
/// each side. Falls back to the original PCM if the clip is near-silent or if
/// fewer than 400 ms of active speech frames are retained.
pub fn extract_speech_frames(pcm: &[f32]) -> Vec<f32> {
    if pcm.is_empty() {
        return Vec::new();
    }

    let rms_values: Vec<f32> = pcm
        .chunks(SPEECH_WINDOW_SAMPLES)
        .map(|chunk| {
            let sum_sq: f64 = chunk.iter().map(|&s| f64::from(s) * f64::from(s)).sum();
            let rms = (sum_sq / (chunk.len() as f64)).sqrt() as f32;
            if rms.is_finite() { rms } else { 0.0 }
        })
        .collect();

    let mut sorted = rms_values.clone();
    sorted.sort_by(f32::total_cmp);

    let last = sorted.len() - 1;
    let peak_rms = sorted[(last * 95) / 100];
    if peak_rms < 1e-4 {
        return pcm.to_vec();
    }

    let noise_floor = sorted[(last * 20) / 100];
    let mut thresh = (peak_rms * 0.12).max(0.008);
    if noise_floor < peak_rms * 0.35 {
        thresh = thresh.max(noise_floor * 2.2);
    }

    let num_windows = rms_values.len();
    let mut keep = vec![false; num_windows];
    for (idx, &rms) in rms_values.iter().enumerate() {
        if rms >= thresh {
            let start = idx.saturating_sub(SPEECH_HANGOVER_WINDOWS);
            let end = (idx + SPEECH_HANGOVER_WINDOWS).min(num_windows - 1);
            for slot in &mut keep[start..=end] {
                *slot = true;
            }
        }
    }

    let mut out = Vec::with_capacity(pcm.len());
    for (chunk, &active) in pcm.chunks(SPEECH_WINDOW_SAMPLES).zip(keep.iter()) {
        if active {
            out.extend_from_slice(chunk);
        }
    }

    if out.len() >= MIN_EXTRACTED_SPEECH_SAMPLES {
        out
    } else {
        pcm.to_vec()
    }
}

/// Computes exact Kaldi 80-dim Log-Fbank features with per-utterance mean CMVN
/// on 16 kHz mono `f32` PCM in `[-1.0, 1.0]`.
///
/// Returns `(flat_features, num_frames)` in row-major `[num_frames, 80]` layout.
pub fn compute_kaldi_fbank(pcm: &[f32]) -> Result<(Vec<f32>, usize), String> {
    if pcm.len() < FRAME_LEN {
        return Err(format!(
            "audio too short for fbank: {} samples (minimum {})",
            pcm.len(),
            FRAME_LEN
        ));
    }

    let num_frames = 1 + (pcm.len() - FRAME_LEN) / FRAME_SHIFT;
    let window = povey_window();
    let filters = mel_filterbank();

    let mut features = vec![0.0f32; num_frames * NUM_MEL_BINS];
    let mut bin_sums = [0.0f64; NUM_MEL_BINS];

    let mut centered = [0.0f32; FRAME_LEN];
    let mut re = [0.0f64; N_FFT];
    let mut im = [0.0f64; N_FFT];
    let mut power = [0.0f32; NUM_FFT_BINS];

    for t in 0..num_frames {
        let start = t * FRAME_SHIFT;
        let frame = &pcm[start..start + FRAME_LEN];

        // 1. Remove DC offset (remove_dc_offset = true)
        let mean = (frame.iter().map(|&s| f64::from(s)).sum::<f64>() / (FRAME_LEN as f64)) as f32;
        for i in 0..FRAME_LEN {
            centered[i] = frame[i] - mean;
        }

        // 2. Pre-emphasis (0.97) + Povey window + zero-pad to 512
        let y0 = centered[0] * (1.0 - PREEMPH_COEFF);
        re[0] = f64::from(y0 * window[0]);
        for i in 1..FRAME_LEN {
            let y = centered[i] - PREEMPH_COEFF * centered[i - 1];
            re[i] = f64::from(y * window[i]);
        }
        re[FRAME_LEN..N_FFT].fill(0.0);
        im.fill(0.0);

        // 3. 512-point FFT -> power spectrum
        fft_radix2(&mut re, &mut im);
        for k in 0..NUM_FFT_BINS {
            power[k] = (re[k] * re[k] + im[k] * im[k]) as f32;
        }

        // 4. 80-bin Kaldi triangular Mel filterbank + log
        let row_offset = t * NUM_MEL_BINS;
        for (m, sparse_weights) in filters.iter().enumerate() {
            let mut energy = 0.0f32;
            for &(k, w) in sparse_weights {
                energy += w * power[k];
            }
            let log_e = energy.max(f32::EPSILON).ln();
            features[row_offset + m] = log_e;
            bin_sums[m] += f64::from(log_e);
        }
    }

    // 5. Per-utterance CMVN (global-mean)
    let inv_frames = 1.0 / (num_frames as f64);
    let mut bin_means = [0.0f32; NUM_MEL_BINS];
    for m in 0..NUM_MEL_BINS {
        bin_means[m] = (bin_sums[m] * inv_frames) as f32;
    }
    for t in 0..num_frames {
        let row_offset = t * NUM_MEL_BINS;
        for m in 0..NUM_MEL_BINS {
            features[row_offset + m] -= bin_means[m];
        }
    }

    Ok((features, num_frames))
}

pub fn l2_normalize(v: &[f32]) -> Vec<f32> {
    let norm_sq: f64 = v.iter().map(|&x| f64::from(x) * f64::from(x)).sum();
    let norm = norm_sq.sqrt() as f32;
    if norm <= 1e-12 || !norm.is_finite() {
        return vec![0.0; v.len()];
    }
    v.iter().map(|&x| x / norm).collect()
}

pub fn cosine_similarity(a: &[f32], b: &[f32]) -> f32 {
    if a.is_empty() || a.len() != b.len() {
        return 0.0;
    }
    let mut dot = 0.0f64;
    let mut na = 0.0f64;
    let mut nb = 0.0f64;
    for (&x, &y) in a.iter().zip(b.iter()) {
        let xf = f64::from(x);
        let yf = f64::from(y);
        dot += xf * yf;
        na += xf * xf;
        nb += yf * yf;
    }
    let denom = na.sqrt() * nb.sqrt();
    if denom <= 1e-12 || !denom.is_finite() {
        return 0.0;
    }
    (dot / denom).clamp(-1.0, 1.0) as f32
}

pub fn score_against_profile(probe: &[f32], centroid: &[f32], samples: &[Vec<f32>]) -> f32 {
    let centroid_score = cosine_similarity(probe, centroid);
    let best_sample_score = samples
        .iter()
        .map(|s| cosine_similarity(probe, s))
        .fold(f32::NEG_INFINITY, f32::max);
    centroid_score.max(best_sample_score)
}

/// Computes the duration-adaptive cosine-similarity threshold for CAM++ speaker verification.
///
/// Active speech clips at or above `SHORT_SPEECH_FULL_MS` (2.0 s) receive zero relaxation.
/// Shorter clips linearly relax by up to `SHORT_SPEECH_MAX_RELAX` (0.14) down to
/// `SHORT_SPEECH_MIN_MS` (0.6 s), clamped at `SHORT_SPEECH_FLOOR` (0.36) without ever
/// raising above a user-configured lower `base_threshold`.
pub fn effective_speaker_threshold(base_threshold: f32, speech_ms: u64) -> f32 {
    if speech_ms >= SHORT_SPEECH_FULL_MS {
        return base_threshold;
    }
    let clamped_ms = speech_ms.max(SHORT_SPEECH_MIN_MS);
    let span = (SHORT_SPEECH_FULL_MS - SHORT_SPEECH_MIN_MS) as f32;
    let fraction = ((SHORT_SPEECH_FULL_MS - clamped_ms) as f32) / span;
    let relax = SHORT_SPEECH_MAX_RELAX * fraction;
    (base_threshold - relax).max(SHORT_SPEECH_FLOOR.min(base_threshold))
}

#[derive(Debug, Clone)]
pub struct SpeakerEmbedding {
    pub embedding: Vec<f32>,
    pub speech_ms: u64,
}

pub fn average_embeddings(samples: &[Vec<f32>]) -> Vec<f32> {
    let Some(first) = samples.first() else {
        return Vec::new();
    };
    let dim = first.len();
    if dim == 0 {
        return Vec::new();
    }
    let mut acc = vec![0.0f64; dim];
    let mut count = 0usize;
    for sample in samples {
        if sample.len() != dim {
            continue;
        }
        let unit = l2_normalize(sample);
        for (slot, &val) in acc.iter_mut().zip(unit.iter()) {
            *slot += f64::from(val);
        }
        count += 1;
    }
    if count == 0 {
        return Vec::new();
    }
    let mean: Vec<f32> = acc.into_iter().map(|s| (s / (count as f64)) as f32).collect();
    l2_normalize(&mean)
}

pub struct SpeakerVerifier {
    data_dir: PathBuf,
    session: Arc<Mutex<Option<Session>>>,
    download_lock: Arc<Mutex<()>>,
}

impl SpeakerVerifier {
    pub fn new(data_dir: PathBuf) -> Self {
        Self {
            data_dir,
            session: Arc::new(Mutex::new(None)),
            download_lock: Arc::new(Mutex::new(())),
        }
    }

    pub fn model_path(&self) -> PathBuf {
        speaker_model_path(&self.data_dir)
    }

    pub fn is_model_present(&self) -> bool {
        let path = self.model_path();
        std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() > 0)
    }

    pub async fn embed_pcm16k(&self, pcm: Arc<Vec<f32>>) -> Result<SpeakerEmbedding, String> {
        if pcm.len() < MIN_EMBED_SAMPLES {
            return Err(format!(
                "audio too short for speaker verification: {} samples (minimum {} / 300 ms)",
                pcm.len(),
                MIN_EMBED_SAMPLES
            ));
        }

        let model_path = if self.is_model_present() {
            self.model_path()
        } else {
            let _dl_guard = self.download_lock.lock().await;
            ensure_speaker_model(&self.data_dir).await?
        };

        let session_mutex = Arc::clone(&self.session);

        tokio::task::spawn_blocking(move || -> Result<SpeakerEmbedding, String> {
            let speech_pcm = extract_speech_frames(&pcm);
            let speech_ms = ((speech_pcm.len() as u64) * 1_000) / 16_000;
            let (fbank, num_frames) = compute_kaldi_fbank(&speech_pcm)?;

            let mut guard = session_mutex.blocking_lock();
            if guard.is_none() {
                info!(path = %model_path.display(), "loading CAM++ speaker verification ONNX session");
                let loaded = load_speaker_session(&model_path)?;
                *guard = Some(loaded);
            }
            let session = guard.as_mut().expect("speaker ONNX session initialized");

            let input_t = Tensor::from_array(([1usize, num_frames, NUM_MEL_BINS], fbank))
                .map_err(|e| format!("speaker input tensor error: {e}"))?;

            let outputs = session
                .run(ort::inputs![
                    "x" => input_t,
                ])
                .map_err(|e| format!("speaker ONNX inference error: {e}"))?;

            let out_val = outputs.get("embedding").unwrap_or(&outputs[0]);
            let (_, emb_data) = out_val
                .try_extract_tensor::<f32>()
                .map_err(|e| format!("speaker embedding extraction error: {e}"))?;

            if emb_data.is_empty() {
                return Err("speaker model returned empty embedding".to_string());
            }
            if emb_data.iter().any(|v| !v.is_finite()) {
                return Err("speaker model returned non-finite embedding values".to_string());
            }

            Ok(SpeakerEmbedding {
                embedding: l2_normalize(emb_data),
                speech_ms,
            })
        })
        .await
        .map_err(|e| format!("speaker verification worker panicked: {e}"))?
    }
}

fn load_speaker_session(model_path: &Path) -> Result<Session, String> {
    let env = shared_ort_env()?;
    let threads = std::thread::available_parallelism()
        .map(|n| n.get().min(4))
        .unwrap_or(2);

    Session::builder(env)
        .map_err(|e| format!("ort session builder error: {e}"))?
        .with_intra_threads(threads)
        .map_err(|e| format!("ort intra_threads error: {e}"))?
        .commit_from_file(model_path)
        .map_err(|e| format!("failed loading speaker model {}: {e}", model_path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fft_radix2_matches_impulse_cosine_and_parseval() {
        // 1. Unit impulse at n=0 -> all bins equal (1, 0)
        let mut re = [0.0f64; N_FFT];
        let mut im = [0.0f64; N_FFT];
        re[0] = 1.0;
        fft_radix2(&mut re, &mut im);
        for k in 0..N_FFT {
            assert!((re[k] - 1.0).abs() < 1e-10, "bin {k} re={}", re[k]);
            assert!(im[k].abs() < 1e-10, "bin {k} im={}", im[k]);
        }

        // 2. Pure cosine at bin k=16 -> spikes at k=16 and k=N-16 with magnitude N/2
        let k_target = 16usize;
        let mut re = [0.0f64; N_FFT];
        let mut im = [0.0f64; N_FFT];
        let mut time_energy = 0.0f64;
        for n in 0..N_FFT {
            let val = (2.0 * PI * (k_target as f64) * (n as f64) / (N_FFT as f64)).cos();
            re[n] = val;
            time_energy += val * val;
        }
        fft_radix2(&mut re, &mut im);

        let expected_peak = (N_FFT as f64) / 2.0;
        assert!((re[k_target] - expected_peak).abs() < 1e-9);
        assert!(im[k_target].abs() < 1e-9);
        assert!((re[N_FFT - k_target] - expected_peak).abs() < 1e-9);
        assert!(im[N_FFT - k_target].abs() < 1e-9);

        // 3. Parseval's theorem
        let freq_energy: f64 = re
            .iter()
            .zip(im.iter())
            .map(|(&r, &i)| r * r + i * i)
            .sum::<f64>()
            / (N_FFT as f64);
        assert!((time_energy - freq_energy).abs() < 1e-9);
    }

    #[test]
    fn kaldi_fbank_shape_finiteness_and_cmvn_zero_mean() {
        // Reject clips shorter than one 25ms frame
        assert!(compute_kaldi_fbank(&vec![0.0f32; FRAME_LEN - 1]).is_err());

        // 1 second of 440 Hz sine wave at 16 kHz
        let len = 16_000usize;
        let pcm: Vec<f32> = (0..len)
            .map(|i| (2.0 * PI * 440.0 * (i as f64) / SAMPLE_RATE).sin() as f32 * 0.5)
            .collect();

        let (feats, num_frames) = compute_kaldi_fbank(&pcm).expect("fbank should succeed");
        let expected_frames = 1 + (len - FRAME_LEN) / FRAME_SHIFT;
        assert_eq!(num_frames, expected_frames);
        assert_eq!(feats.len(), expected_frames * NUM_MEL_BINS);
        assert!(feats.iter().all(|v| v.is_finite()));

        // Per-utterance CMVN must zero-mean every mel bin
        for m in 0..NUM_MEL_BINS {
            let sum: f64 = (0..num_frames)
                .map(|t| f64::from(feats[t * NUM_MEL_BINS + m]))
                .sum();
            let mean = sum / (num_frames as f64);
            assert!(
                mean.abs() < 1e-5,
                "mel bin {m} mean after CMVN should be ~0, got {mean}"
            );
        }
    }

    #[test]
    fn l2_normalize_cosine_similarity_and_centroid_averaging() {
        let u = l2_normalize(&[3.0, 4.0]);
        assert!((u[0] - 0.6).abs() < 1e-6);
        assert!((u[1] - 0.8).abs() < 1e-6);

        let zeros = l2_normalize(&[0.0, 0.0, 0.0]);
        assert_eq!(zeros, vec![0.0, 0.0, 0.0]);

        assert!((cosine_similarity(&[1.0, 0.0], &[1.0, 0.0]) - 1.0).abs() < 1e-6);
        assert!(cosine_similarity(&[1.0, 0.0], &[0.0, 1.0]).abs() < 1e-6);
        assert!((cosine_similarity(&[1.0, 0.0], &[-1.0, 0.0]) + 1.0).abs() < 1e-6);
        assert_eq!(cosine_similarity(&[1.0], &[1.0, 2.0]), 0.0);

        let centroid = average_embeddings(&[vec![1.0, 0.0], vec![0.0, 1.0]]);
        let inv_sqrt2 = std::f32::consts::FRAC_1_SQRT_2;
        assert!((centroid[0] - inv_sqrt2).abs() < 1e-6);
        assert!((centroid[1] - inv_sqrt2).abs() < 1e-6);
        let norm: f32 = centroid.iter().map(|x| x * x).sum::<f32>().sqrt();
        assert!((norm - 1.0).abs() < 1e-6);
    }

    #[test]
    fn extract_speech_frames_trims_trailing_silence_and_preserves_speech() {
        let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next_noise = |amp: f32| -> f32 {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let u = ((state >> 33) as f32) / (u32::MAX as f32 / 2.0) - 1.0;
            u * amp
        };

        // 400 ms pre-roll noise + 1.0 s synthetic voiced speech + 3.0 s trailing noise
        let pre_samples = 6_400usize;
        let speech_samples = 16_000usize;
        let trail_samples = 48_000usize;
        let mut padded = Vec::with_capacity(pre_samples + speech_samples + trail_samples);

        for _ in 0..pre_samples {
            padded.push(next_noise(0.008));
        }
        for i in 0..speech_samples {
            let t = (i as f64) / SAMPLE_RATE;
            let voiced = (2.0 * PI * 180.0 * t).sin() * 0.22
                + (2.0 * PI * 360.0 * t).sin() * 0.12
                + (2.0 * PI * 540.0 * t).sin() * 0.06;
            padded.push(voiced as f32);
        }
        for _ in 0..trail_samples {
            padded.push(next_noise(0.008));
        }

        let trimmed = extract_speech_frames(&padded);
        // Active speech (16,000) + 60 ms hangover on both sides (1,920) = ~17,920 samples
        assert!(
            trimmed.len() >= speech_samples,
            "expected active speech preserved (>= {speech_samples}), got {}",
            trimmed.len()
        );
        assert!(
            trimmed.len() <= speech_samples + 2 * SPEECH_HANGOVER_WINDOWS * SPEECH_WINDOW_SAMPLES + SPEECH_WINDOW_SAMPLES,
            "expected 3s trailing silence trimmed cleanly, got {} samples (input {})",
            trimmed.len(),
            padded.len()
        );

        let rms = |buf: &[f32]| -> f32 {
            let sum_sq: f64 = buf.iter().map(|&s| f64::from(s) * f64::from(s)).sum();
            (sum_sq / (buf.len() as f64)).sqrt() as f32
        };
        assert!(
            rms(&trimmed) > rms(&padded) * 1.5,
            "trimmed speech RMS ({}) should be much higher than padded RMS ({})",
            rms(&trimmed),
            rms(&padded)
        );

        // Near-silent clip falls back to original PCM
        let near_silent = vec![1e-6f32; 16_000];
        assert_eq!(extract_speech_frames(&near_silent).len(), near_silent.len());

        // Very short active burst (< 400 ms including hangover) falls back to original PCM
        let mut tiny_burst = vec![0.0f32; 16_000];
        for sample in &mut tiny_burst[8_000..8_320] {
            *sample = 0.3;
        }
        assert_eq!(extract_speech_frames(&tiny_burst).len(), tiny_burst.len());
    }

    #[test]
    fn score_against_profile_uses_best_of_centroid_and_samples() {
        let samples = vec![vec![1.0, 0.0, 0.0], vec![0.0, 1.0, 0.0]];
        let centroid = average_embeddings(&samples);

        // Probe matching device 1 beats centroid (~0.707) by hitting sample 1 (1.0)
        let s1 = score_against_profile(&[1.0, 0.0, 0.0], &centroid, &samples);
        assert!((s1 - 1.0).abs() < 1e-6, "expected 1.0, got {s1}");

        // Probe matching centroid beats individual samples (~0.707) by hitting centroid (1.0)
        let sc = score_against_profile(&centroid, &centroid, &samples);
        assert!((sc - 1.0).abs() < 1e-6, "expected 1.0, got {sc}");

        // Impostor orthogonal to both samples and centroid still scores 0.0
        let imp = score_against_profile(&[0.0, 0.0, 1.0], &centroid, &samples);
        assert!(imp.abs() < 1e-6, "expected 0.0, got {imp}");

        // Empty sample list falls back cleanly to centroid score
        let empty = score_against_profile(&centroid, &centroid, &[]);
        assert!((empty - 1.0).abs() < 1e-6, "expected 1.0, got {empty}");
    }

    #[test]
    fn effective_speaker_threshold_adapts_short_speech_and_clamps_floor() {
        let assert_close = |actual: f32, expected: f32, label: &str| {
            assert!(
                (actual - expected).abs() < 1e-5,
                "{label}: expected {expected:.4}, got {actual:.4}"
            );
        };

        // Full-length active speech (>= 2000 ms) gets zero relaxation
        assert_close(effective_speaker_threshold(0.52, 2_000), 0.52, "2000ms @ 0.52");
        assert_close(effective_speaker_threshold(0.52, 3_500), 0.52, "3500ms @ 0.52");

        // Mid-short clips linearly ramp between 2000 ms and 600 ms
        assert_close(effective_speaker_threshold(0.52, 1_300), 0.45, "1300ms @ 0.52");
        assert_close(effective_speaker_threshold(0.52, 1_000), 0.42, "1000ms @ 0.52");

        // Very short clips (<= 600 ms) cap at max relaxation (0.14)
        assert_close(effective_speaker_threshold(0.52, 600), 0.38, "600ms @ 0.52");
        assert_close(effective_speaker_threshold(0.52, 400), 0.38, "400ms @ 0.52");
        assert_close(effective_speaker_threshold(0.52, 0), 0.38, "0ms @ 0.52");

        // Floor clamps at 0.36 when base_threshold - relax would dip below 0.36
        assert_close(effective_speaker_threshold(0.45, 600), 0.36, "600ms @ 0.45 floor");
        assert_close(effective_speaker_threshold(0.40, 800), 0.36, "800ms @ 0.40 floor");

        // User-configured threshold already below floor is never raised
        assert_close(effective_speaker_threshold(0.30, 2_000), 0.30, "2000ms @ 0.30");
        assert_close(effective_speaker_threshold(0.30, 1_000), 0.30, "1000ms @ 0.30");
        assert_close(effective_speaker_threshold(0.30, 600), 0.30, "600ms @ 0.30");
    }
}
