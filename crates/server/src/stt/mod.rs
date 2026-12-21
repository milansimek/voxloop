pub mod filler;
pub mod openai_compat;
pub mod parakeet;

use crate::config::ServerConfig;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use voxloop_core::TranscribeResponse;

pub const STT_SAMPLE_RATE: u32 = 16_000;
pub const MIN_CLIP_DURATION_MS: u64 = 350;
pub const SILENCE_RMS_FLOOR: f32 = 0.003;

/// Unified STT service supporting an optional remote OpenAI-compatible endpoint
/// with automatic fallback to the local Parakeet ONNX recognizer.
pub struct SttService {
    remote: Option<openai_compat::OpenAiCompatStt>,
    local: parakeet::ParakeetOrtEngine,
}

impl SttService {
    pub fn new(config: &ServerConfig) -> Self {
        let local = parakeet::ParakeetOrtEngine::new(config.parakeet_dir());
        let remote = config.stt_base_url.as_deref().map(|url| {
            openai_compat::OpenAiCompatStt::new(
                url,
                config.stt_model.clone(),
                config.stt_api_key.clone(),
                Duration::from_secs(config.stt_timeout_secs),
            )
        });
        Self { remote, local }
    }

    pub fn local_only(local: parakeet::ParakeetOrtEngine) -> Self {
        Self {
            remote: None,
            local,
        }
    }

    pub fn with_parts(
        remote: Option<openai_compat::OpenAiCompatStt>,
        local: parakeet::ParakeetOrtEngine,
    ) -> Self {
        Self { remote, local }
    }

    pub fn engine_name(&self) -> String {
        if let Some(ref remote) = self.remote {
            remote.model().to_string()
        } else {
            self.local.engine_name().to_string()
        }
    }

    pub async fn transcribe_pcm16k(
        &self,
        pcm: Arc<Vec<f32>>,
        duration_ms: u64,
        prompt: Option<&str>,
    ) -> Result<TranscribeResponse, SttError> {
        if let Some(ref remote) = self.remote {
            match remote.transcribe_pcm16k(&pcm, duration_ms, prompt).await {
                Ok(resp) => return Ok(resp),
                Err(err) => {
                    tracing::warn!(
                        error = %err,
                        model = %remote.model(),
                        "remote STT failed; falling back to local Parakeet"
                    );
                }
            }
        }
        self.local.transcribe_pcm16k(pcm, duration_ms).await
    }
}

#[derive(Debug, Error)]
pub enum SttError {
    #[error("STT model not ready: {0}")]
    ModelMissing(String),
    #[error("audio decode failed: {0}")]
    Decode(String),
    #[error("STT inference failed: {0}")]
    Inference(String),
}

/// Pure-Rust fast path for valid RIFF WAVE files containing 16 kHz, 16-bit, mono PCM (`audio_format == 1`).
/// Walks chunks safely to handle extra metadata chunks (`LIST`, `JUNK`, `fact`, etc.) and returns
/// `None` for any other format or malformed header so callers seamlessly fall back to `ffmpeg`.
pub fn try_decode_wav_pcm16k_mono_s16(bytes: &[u8]) -> Option<Vec<f32>> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }

    let mut offset = 12usize;
    let mut fmt_ok = false;
    let mut data_slice: Option<&[u8]> = None;

    while offset.checked_add(8).is_some_and(|end| end <= bytes.len()) {
        let chunk_id = &bytes[offset..offset + 4];
        let chunk_size = u32::from_le_bytes([
            bytes[offset + 4],
            bytes[offset + 5],
            bytes[offset + 6],
            bytes[offset + 7],
        ]) as usize;
        let data_start = offset + 8;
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

            if audio_format != 1
                || channels != 1
                || sample_rate != STT_SAMPLE_RATE
                || bits_per_sample != 16
            {
                return None;
            }
            fmt_ok = true;
        } else if chunk_id == b"data" {
            if !chunk_size.is_multiple_of(2) {
                return None;
            }
            data_slice = Some(&bytes[data_start..data_end]);
        }

        if fmt_ok && data_slice.is_some() {
            break;
        }

        // RIFF chunks with odd lengths are padded by one alignment byte.
        let padded = chunk_size.checked_add(chunk_size & 1)?;
        offset = data_start.checked_add(padded)?;
    }

    if !fmt_ok {
        return None;
    }
    let data = data_slice?;
    let mut pcm = Vec::with_capacity(data.len() / 2);
    for chunk in data.chunks_exact(2) {
        let sample = i16::from_le_bytes([chunk[0], chunk[1]]);
        pcm.push(sample as f32 / 32768.0);
    }
    Some(pcm)
}

pub async fn decode_audio_to_pcm16k(bytes: &[u8]) -> Result<Vec<f32>, SttError> {
    if bytes.is_empty() {
        return Ok(Vec::new());
    }

    if let Some(pcm) = try_decode_wav_pcm16k_mono_s16(bytes) {
        return Ok(pcm);
    }

    let mut child = Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-i",
            "pipe:0",
            "-ar",
            "16000",
            "-ac",
            "1",
            "-f",
            "f32le",
            "pipe:1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| SttError::Decode(format!("failed to spawn ffmpeg: {e}")))?;

    let input_bytes = bytes.to_vec();
    let writer = child.stdin.take().map(|mut stdin| {
        tokio::spawn(async move {
            // Write concurrently with wait_with_output() so large WAV uploads never deadlock
            // on the OS pipe buffer; ignore BrokenPipe if ffmpeg exits early.
            let _ = stdin.write_all(&input_bytes).await;
            let _ = stdin.shutdown().await;
        })
    });

    let output = child
        .wait_with_output()
        .await
        .map_err(|e| SttError::Decode(format!("ffmpeg wait error: {e}")))?;

    if let Some(handle) = writer {
        let _ = handle.await;
    }

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(SttError::Decode(format!(
            "ffmpeg exited with {}: {}",
            output.status,
            stderr.trim()
        )));
    }

    let raw = output.stdout;
    let mut pcm = Vec::with_capacity(raw.len() / 4);
    for chunk in raw.chunks_exact(4) {
        pcm.push(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
    }
    Ok(pcm)
}

pub fn clip_duration_ms(pcm_len: usize) -> u64 {
    ((pcm_len as u64) * 1000) / u64::from(STT_SAMPLE_RATE)
}

pub fn rms_energy(pcm: &[f32]) -> f32 {
    if pcm.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = pcm.iter().map(|&s| f64::from(s) * f64::from(s)).sum();
    ((sum_sq / pcm.len() as f64).sqrt()) as f32
}

/// Returns true if the audio clip is long enough (>= 350 ms) and loud enough (RMS >= 0.003)
/// to be passed to the speech recognizer.
pub fn passes_speech_gate(pcm: &[f32]) -> bool {
    clip_duration_ms(pcm.len()) >= MIN_CLIP_DURATION_MS && rms_energy(pcm) >= SILENCE_RMS_FLOOR
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_wav(
        audio_format: u16,
        channels: u16,
        sample_rate: u32,
        bits_per_sample: u16,
        samples: &[i16],
        extra_chunks_before_fmt: &[(&[u8; 4], &[u8])],
        extra_chunks_before_data: &[(&[u8; 4], &[u8])],
    ) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(b"WAVE");

        let push_chunk = |buf: &mut Vec<u8>, id: &[u8; 4], payload: &[u8]| {
            buf.extend_from_slice(id);
            buf.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            buf.extend_from_slice(payload);
            if payload.len() % 2 == 1 {
                buf.push(0);
            }
        };

        for &(id, payload) in extra_chunks_before_fmt {
            push_chunk(&mut body, id, payload);
        }

        let byte_rate = sample_rate * u32::from(channels) * u32::from(bits_per_sample / 8);
        let block_align = channels * (bits_per_sample / 8);
        let mut fmt_payload = Vec::with_capacity(16);
        fmt_payload.extend_from_slice(&audio_format.to_le_bytes());
        fmt_payload.extend_from_slice(&channels.to_le_bytes());
        fmt_payload.extend_from_slice(&sample_rate.to_le_bytes());
        fmt_payload.extend_from_slice(&byte_rate.to_le_bytes());
        fmt_payload.extend_from_slice(&block_align.to_le_bytes());
        fmt_payload.extend_from_slice(&bits_per_sample.to_le_bytes());
        push_chunk(&mut body, b"fmt ", &fmt_payload);

        for &(id, payload) in extra_chunks_before_data {
            push_chunk(&mut body, id, payload);
        }

        let mut data_payload = Vec::with_capacity(samples.len() * 2);
        for &s in samples {
            data_payload.extend_from_slice(&s.to_le_bytes());
        }
        push_chunk(&mut body, b"data", &data_payload);

        let mut out = Vec::with_capacity(8 + body.len());
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&body);
        out
    }

    #[test]
    fn wav_fast_path_decodes_standard_44_byte_header_pcm16k() {
        let samples = [-32768i16, -16384, 0, 16384, 32767];
        let wav = build_wav(1, 1, 16_000, 16, &samples, &[], &[]);
        assert_eq!(wav.len(), 44 + samples.len() * 2);

        let pcm = try_decode_wav_pcm16k_mono_s16(&wav).expect("standard 16k WAV should match");
        assert_eq!(pcm.len(), samples.len());
        assert!((pcm[0] + 1.0).abs() < 1e-6);
        assert!((pcm[1] + 0.5).abs() < 1e-6);
        assert_eq!(pcm[2], 0.0);
        assert!((pcm[3] - 0.5).abs() < 1e-6);
        assert!((pcm[4] - (32767.0 / 32768.0)).abs() < 1e-6);
    }

    #[test]
    fn wav_fast_path_handles_extra_metadata_chunks_and_odd_padding() {
        let samples = [1024i16, -2048, 4096, -8192];
        let junk_odd = b"abc"; // odd length -> requires 1-byte RIFF pad
        let list_meta = b"INFOINAM\x04\x00\x00\x00test";
        let fact_payload = 4u32.to_le_bytes();
        let wav = build_wav(
            1,
            1,
            16_000,
            16,
            &samples,
            &[(b"JUNK", junk_odd), (b"LIST", list_meta)],
            &[(b"fact", &fact_payload)],
        );

        let pcm = try_decode_wav_pcm16k_mono_s16(&wav).expect("WAV with extra chunks should match");
        assert_eq!(pcm.len(), samples.len());
        for (got, &orig) in pcm.iter().zip(samples.iter()) {
            assert!((*got - (orig as f32 / 32768.0)).abs() < 1e-6);
        }
    }

    #[tokio::test]
    async fn wav_fast_path_rejects_non_16k_or_malformed_and_falls_back_to_ffmpeg() {
        // 48 kHz mono WAV -> rejected by fast path, seamlessly resampled by ffmpeg fallback
        let samples_48k: Vec<i16> = (0..4_800)
            .map(|i| {
                let t = i as f64 / 48_000.0;
                ((2.0 * std::f64::consts::PI * 440.0 * t).sin() * 12_000.0) as i16
            })
            .collect();
        let wav_48k = build_wav(1, 1, 48_000, 16, &samples_48k, &[], &[]);
        assert!(try_decode_wav_pcm16k_mono_s16(&wav_48k).is_none());

        let decoded = decode_audio_to_pcm16k(&wav_48k)
            .await
            .expect("ffmpeg fallback should resample 48k WAV to 16k");
        // 4,800 samples at 48 kHz == 100 ms == ~1,600 samples at 16 kHz
        assert!(
            (1_500..=1_700).contains(&decoded.len()),
            "expected ~1600 resampled samples, got {}",
            decoded.len()
        );

        // Stereo 16 kHz, float WAV, and truncated header all return None
        let stereo_wav = build_wav(1, 2, 16_000, 16, &[0, 0, 0, 0], &[], &[]);
        assert!(try_decode_wav_pcm16k_mono_s16(&stereo_wav).is_none());

        let float_wav = build_wav(3, 1, 16_000, 32, &[0, 0], &[], &[]);
        assert!(try_decode_wav_pcm16k_mono_s16(&float_wav).is_none());

        let truncated = &wav_48k[..20];
        assert!(try_decode_wav_pcm16k_mono_s16(truncated).is_none());
    }
}
