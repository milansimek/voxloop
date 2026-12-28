use super::{SttError, clip_duration_ms, decode_audio_to_pcm16k, passes_speech_gate, rms_energy};
use crate::ort_env::shared_ort_env;
use ort::session::Session;
use ort::value::{Tensor, ValueType};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::Mutex;
use tracing::info;
use voxloop_core::TranscribeResponse;

const TDT_DURATIONS: [usize; 5] = [0, 1, 2, 3, 4];
const MAX_SYMS_PER_FRAME: usize = 10;

const RETRY_FRAME_SAMPLES: usize = 320; // 20ms at 16 kHz
const RETRY_PAD_FRAMES: usize = 4; // 80ms padding on each side
const RETRY_MIN_SAVINGS_SAMPLES: usize = 4 * RETRY_FRAME_SAMPLES; // 80ms
const RETRY_MIN_TRIMMED_SAMPLES: usize = 16 * RETRY_FRAME_SAMPLES; // 320ms
const RETRY_MIN_ACTIVE_RMS: f32 = 0.015;
const RETRY_THRESHOLD_RATIO: f32 = 0.15;
const RETRY_THRESHOLD_FLOOR: f32 = 0.008;
const RETRY_HOT_PEAK: f32 = 0.95;
const RETRY_HOT_SCALE: f32 = 0.7;

pub struct ParakeetOrtEngine {
    model_dir: PathBuf,
    loaded: Arc<Mutex<Option<LoadedParakeet>>>,
    mock_transcript: Option<String>,
}

struct LoadedParakeet {
    preprocessor: Session,
    encoder: Session,
    decoder_joint: Session,
    vocab: Vec<String>,
    blank_id: usize,
    lstm_layers: usize,
    lstm_hidden: usize,
}

impl ParakeetOrtEngine {
    pub fn new(model_dir: PathBuf) -> Self {
        Self {
            model_dir,
            loaded: Arc::new(Mutex::new(None)),
            mock_transcript: None,
        }
    }

    pub fn with_mock_transcript(text: impl Into<String>) -> Self {
        Self {
            model_dir: PathBuf::new(),
            loaded: Arc::new(Mutex::new(None)),
            mock_transcript: Some(text.into()),
        }
    }

    pub fn engine_name(&self) -> &'static str {
        "parakeet-tdt-0.6b-v3-onnx"
    }

    pub async fn transcribe_audio(&self, audio_bytes: &[u8]) -> Result<TranscribeResponse, SttError> {
        let pcm = decode_audio_to_pcm16k(audio_bytes).await?;
        let duration_ms = clip_duration_ms(pcm.len());

        if !passes_speech_gate(&pcm) {
            return Ok(TranscribeResponse {
                text: String::new(),
                raw_text: None,
                language: None,
                duration_ms,
                inference_ms: 0,
                speaker_verified: None,
                speaker_score: None,
                speaker_rejected: None,
            });
        }

        self.transcribe_pcm16k(Arc::new(pcm), duration_ms).await
    }

    pub async fn transcribe_pcm16k(
        &self,
        pcm: Arc<Vec<f32>>,
        duration_ms: u64,
    ) -> Result<TranscribeResponse, SttError> {
        if let Some(ref mock_text) = self.mock_transcript {
            return Ok(TranscribeResponse {
                text: mock_text.clone(),
                raw_text: None,
                language: Some("en".to_string()),
                duration_ms,
                inference_ms: 1,
                speaker_verified: None,
                speaker_score: None,
                speaker_rejected: None,
            });
        }

        let pre_path = self.model_dir.join("nemo128.onnx");
        let enc_path = self.model_dir.join("encoder-model.int8.onnx");
        let dec_path = self.model_dir.join("decoder_joint-model.int8.onnx");
        let vocab_path = self.model_dir.join("vocab.txt");

        let missing: Vec<&str> = [
            (&pre_path, "nemo128.onnx"),
            (&enc_path, "encoder-model.int8.onnx"),
            (&dec_path, "decoder_joint-model.int8.onnx"),
            (&vocab_path, "vocab.txt"),
        ]
        .into_iter()
        .filter(|(p, _)| !p.is_file())
        .map(|(_, name)| name)
        .collect();

        if !missing.is_empty() {
            return Err(SttError::ModelMissing(format!(
                "Parakeet STT files missing in {} ({}); \
                 run `voxloop-server download-models --models parakeet`",
                self.model_dir.display(),
                missing.join(", ")
            )));
        }

        let loaded = Arc::clone(&self.loaded);
        let started = Instant::now();

        let text = tokio::task::spawn_blocking(move || -> Result<String, SttError> {
            let mut guard = loaded.blocking_lock();
            if guard.is_none() {
                info!(dir = %pre_path.parent().unwrap_or(Path::new(".")).display(), "loading Parakeet TDT 0.6B v3 ONNX sessions");
                let model = LoadedParakeet::load(&pre_path, &enc_path, &dec_path, &vocab_path)?;
                *guard = Some(model);
            }
            let model = guard.as_mut().expect("parakeet model initialized");
            let mut text = model.infer_pcm(&pcm)?;
            if text.trim().is_empty()
                && rms_energy(&pcm) >= RETRY_MIN_ACTIVE_RMS
                && let Some(retry_pcm) = trim_silence_for_parakeet_retry(&pcm)
            {
                let retry_text = model.infer_pcm(&retry_pcm)?;
                info!(
                    original_samples = pcm.len(),
                    retry_samples = retry_pcm.len(),
                    recovered = !retry_text.trim().is_empty(),
                    "parakeet empty-transcript retry"
                );
                if !retry_text.trim().is_empty() {
                    text = retry_text;
                }
            }
            Ok(text)
        })
        .await
        .map_err(|e| SttError::Inference(format!("parakeet worker panicked: {e}")))??;

        let inference_ms = started.elapsed().as_millis() as u64;
        Ok(TranscribeResponse {
            text,
            raw_text: None,
            language: None,
            duration_ms,
            inference_ms,
            speaker_verified: None,
            speaker_score: None,
            speaker_rejected: None,
        })
    }
}

impl LoadedParakeet {
    fn load(
        pre_path: &Path,
        enc_path: &Path,
        dec_path: &Path,
        vocab_path: &Path,
    ) -> Result<Self, SttError> {
        let env = shared_ort_env().map_err(SttError::Inference)?;
        let threads = std::thread::available_parallelism()
            .map(|n| n.get().min(8))
            .unwrap_or(2);

        let build_session = |path: &Path| -> Result<Session, SttError> {
            Session::builder(env)
                .map_err(|e| SttError::Inference(format!("ort session builder: {e}")))?
                .with_intra_threads(threads)
                .map_err(|e| SttError::Inference(format!("ort threads: {e}")))?
                .with_config_entry("session.x64quantprecision", "1")
                .map_err(|e| SttError::Inference(format!("ort config entry: {e}")))?
                .commit_from_file(path)
                .map_err(|e| SttError::Inference(format!("load {}: {e}", path.display())))
        };

        let preprocessor = build_session(pre_path)?;
        let encoder = build_session(enc_path)?;
        let decoder_joint = build_session(dec_path)?;

        let (vocab, blank_id) = load_vocab(vocab_path)?;
        let (lstm_layers, lstm_hidden) = detect_lstm_dims(&decoder_joint);

        Ok(Self {
            preprocessor,
            encoder,
            decoder_joint,
            vocab,
            blank_id,
            lstm_layers,
            lstm_hidden,
        })
    }

    fn infer_pcm(&mut self, pcm: &[f32]) -> Result<String, SttError> {
        // 1. Preprocessor: waveforms [1, T] + waveforms_lens [1] -> features [1, 128, F], features_lens [1]
        let wav_len = pcm.len();
        let waveforms_t = Tensor::from_array(([1usize, wav_len], pcm.to_vec()))
            .map_err(|e| SttError::Inference(format!("waveforms tensor: {e}")))?;
        let waveforms_lens_t = Tensor::from_array(([1usize], vec![wav_len as i64]))
            .map_err(|e| SttError::Inference(format!("waveforms_lens tensor: {e}")))?;

        let pre_out = self
            .preprocessor
            .run(ort::inputs![
                "waveforms" => waveforms_t,
                "waveforms_lens" => waveforms_lens_t,
            ])
            .map_err(|e| SttError::Inference(format!("preprocessor run: {e}")))?;

        let (feat_shape, feat_data) = pre_out[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| SttError::Inference(format!("extract features: {e}")))?;
        let (_, feat_lens) = pre_out[1]
            .try_extract_tensor::<i64>()
            .map_err(|e| SttError::Inference(format!("extract features_lens: {e}")))?;

        let feat_dims: Vec<usize> = feat_shape.iter().map(|&d| d.max(0) as usize).collect();
        if feat_dims.len() != 3 {
            return Err(SttError::Inference(format!(
                "unexpected preprocessor output shape: {feat_dims:?}"
            )));
        }
        let feat_len = feat_lens.first().copied().unwrap_or(feat_dims[2] as i64);
        let feat_vec = feat_data.to_vec();
        drop(pre_out);

        // 2. Encoder: audio_signal [1, 128, F] + length [1] -> outputs [1, D, T_enc], encoded_lengths [1]
        let audio_signal_t = Tensor::from_array((
            [feat_dims[0], feat_dims[1], feat_dims[2]],
            feat_vec,
        ))
        .map_err(|e| SttError::Inference(format!("audio_signal tensor: {e}")))?;
        let length_t = Tensor::from_array(([1usize], vec![feat_len]))
            .map_err(|e| SttError::Inference(format!("length tensor: {e}")))?;

        let enc_out = self
            .encoder
            .run(ort::inputs![
                "audio_signal" => audio_signal_t,
                "length" => length_t,
            ])
            .map_err(|e| SttError::Inference(format!("encoder run: {e}")))?;

        let (enc_shape, enc_data) = enc_out[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| SttError::Inference(format!("extract encoder outputs: {e}")))?;
        let (_, enc_lens) = enc_out[1]
            .try_extract_tensor::<i64>()
            .map_err(|e| SttError::Inference(format!("extract encoded_lengths: {e}")))?;

        let enc_dims: Vec<usize> = enc_shape.iter().map(|&d| d.max(0) as usize).collect();
        if enc_dims.len() != 3 {
            return Err(SttError::Inference(format!(
                "unexpected encoder output shape: {enc_dims:?}"
            )));
        }
        let enc_dim = enc_dims[1];
        let enc_time_total = enc_dims[2];
        let enc_valid_len = (enc_lens.first().copied().unwrap_or(enc_time_total as i64) as usize)
            .min(enc_time_total);
        let enc_vec = enc_data.to_vec();
        drop(enc_out);

        // 3. TDT greedy duration-skip decoding loop
        let state_len = self.lstm_layers * self.lstm_hidden;
        let mut state_1 = vec![0.0f32; state_len];
        let mut state_2 = vec![0.0f32; state_len];
        let mut last_token = self.blank_id as i32;
        let mut emitted: Vec<usize> = Vec::new();
        let vocab_size = self.vocab.len();

        let mut t = 0usize;
        let mut syms_on_frame = 0usize;
        let mut frame_buf = vec![0.0f32; enc_dim];

        while t < enc_valid_len {
            // Slice encoder_outputs[0, :, t] into [1, enc_dim, 1]
            for d in 0..enc_dim {
                frame_buf[d] = enc_vec[d * enc_time_total + t];
            }

            let enc_frame_t = Tensor::from_array(([1usize, enc_dim, 1usize], frame_buf.clone()))
                .map_err(|e| SttError::Inference(format!("enc frame tensor: {e}")))?;
            let targets_t = Tensor::from_array(([1usize, 1usize], vec![last_token]))
                .map_err(|e| SttError::Inference(format!("targets tensor: {e}")))?;
            let target_len_t = Tensor::from_array(([1usize], vec![1i32]))
                .map_err(|e| SttError::Inference(format!("target_length tensor: {e}")))?;
            let s1_t = Tensor::from_array((
                [self.lstm_layers, 1usize, self.lstm_hidden],
                state_1.clone(),
            ))
            .map_err(|e| SttError::Inference(format!("state_1 tensor: {e}")))?;
            let s2_t = Tensor::from_array((
                [self.lstm_layers, 1usize, self.lstm_hidden],
                state_2.clone(),
            ))
            .map_err(|e| SttError::Inference(format!("state_2 tensor: {e}")))?;

            let dec_out = self
                .decoder_joint
                .run(ort::inputs![
                    "encoder_outputs" => enc_frame_t,
                    "targets" => targets_t,
                    "target_length" => target_len_t,
                    "input_states_1" => s1_t,
                    "input_states_2" => s2_t,
                ])
                .map_err(|e| SttError::Inference(format!("decoder_joint run: {e}")))?;

            let (_, logits) = dec_out[0]
                .try_extract_tensor::<f32>()
                .map_err(|e| SttError::Inference(format!("extract decoder logits: {e}")))?;

            if logits.len() < vocab_size {
                return Err(SttError::Inference(format!(
                    "decoder logits length {} < vocab size {}",
                    logits.len(),
                    vocab_size
                )));
            }

            let token_logits = &logits[..vocab_size];
            let dur_logits = &logits[vocab_size..];

            let token_id = argmax(token_logits);
            let dur_idx = if dur_logits.is_empty() {
                1
            } else {
                argmax(dur_logits).min(TDT_DURATIONS.len() - 1)
            };
            let skip = TDT_DURATIONS[dur_idx];

            if token_id != self.blank_id {
                emitted.push(token_id);
                last_token = token_id as i32;
                syms_on_frame += 1;

                // Output states are at indices 2 and 3 (outputs, prednet_lengths, output_states_1, output_states_2)
                if dec_out.len() >= 4 {
                    if let Ok((_, ns1)) = dec_out[2].try_extract_tensor::<f32>()
                        && ns1.len() == state_len
                    {
                        state_1.copy_from_slice(ns1);
                    }
                    if let Ok((_, ns2)) = dec_out[3].try_extract_tensor::<f32>()
                        && ns2.len() == state_len
                    {
                        state_2.copy_from_slice(ns2);
                    }
                }
            }

            if skip > 0 {
                t += skip;
                syms_on_frame = 0;
            } else if token_id == self.blank_id || syms_on_frame >= MAX_SYMS_PER_FRAME {
                t += 1;
                syms_on_frame = 0;
            }
        }

        Ok(detokenize_sentencepiece(&self.vocab, &emitted))
    }
}

fn detect_lstm_dims(session: &Session) -> (usize, usize) {
    for input in session.inputs() {
        if input.name() == "input_states_1"
            && let ValueType::Tensor { shape, .. } = input.dtype()
            && shape.len() == 3
        {
            let layers = if shape[0] > 0 { shape[0] as usize } else { 2 };
            let hidden = if shape[2] > 0 { shape[2] as usize } else { 640 };
            return (layers, hidden);
        }
    }
    (2, 640)
}

pub fn load_vocab(path: &Path) -> Result<(Vec<String>, usize), SttError> {
    let raw = fs::read_to_string(path)
        .map_err(|e| SttError::Inference(format!("failed reading {}: {e}", path.display())))?;

    let mut pairs: Vec<(usize, String)> = Vec::new();
    let mut blank_id: Option<usize> = None;

    for (line_idx, line) in raw.lines().enumerate() {
        let trimmed = line.trim_end_matches(&['\r', '\n'][..]);
        if trimmed.is_empty() {
            continue;
        }
        // Format: "<token> <id>" (using rsplit_once so tokens containing spaces stay intact)
        let (token, id) = if let Some((tok, id_str)) = trimmed.rsplit_once(' ') {
            if let Ok(parsed_id) = id_str.parse::<usize>() {
                (tok.to_string(), parsed_id)
            } else {
                (trimmed.to_string(), line_idx)
            }
        } else {
            (trimmed.to_string(), line_idx)
        };

        if token == "<blk>" || token == "<blank>" {
            blank_id = Some(id);
        }
        pairs.push((id, token));
    }

    if pairs.is_empty() {
        return Err(SttError::Inference("vocab.txt is empty".to_string()));
    }

    let max_id = pairs.iter().map(|(id, _)| *id).max().unwrap_or(0);
    let mut vocab = vec![String::new(); max_id + 1];
    for (id, tok) in pairs {
        vocab[id] = tok;
    }

    let resolved_blank = blank_id.unwrap_or(max_id);
    Ok((vocab, resolved_blank))
}

pub fn detokenize_sentencepiece(vocab: &[String], token_ids: &[usize]) -> String {
    let mut raw = String::new();
    for &id in token_ids {
        if let Some(piece) = vocab.get(id) {
            if piece == "<blk>" || piece == "<blank>" || piece == "<unk>" {
                continue;
            }
            raw.push_str(piece);
        }
    }
    raw.replace('\u{2581}', " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn trim_silence_for_parakeet_retry(pcm: &[f32]) -> Option<Vec<f32>> {
    if pcm.is_empty() {
        return None;
    }

    let frame_rms: Vec<f32> = pcm.chunks(RETRY_FRAME_SAMPLES).map(rms_energy).collect();
    let max_frame_rms = frame_rms.iter().copied().fold(0.0f32, f32::max);
    if max_frame_rms < RETRY_MIN_ACTIVE_RMS {
        return None;
    }

    let threshold = (max_frame_rms * RETRY_THRESHOLD_RATIO).max(RETRY_THRESHOLD_FLOOR);
    let first_active = frame_rms.iter().position(|&r| r >= threshold)?;
    let last_active = frame_rms.iter().rposition(|&r| r >= threshold)?;

    let start_sample = (first_active.saturating_sub(RETRY_PAD_FRAMES) * RETRY_FRAME_SAMPLES)
        .min(pcm.len());
    let end_sample = ((last_active + 1 + RETRY_PAD_FRAMES) * RETRY_FRAME_SAMPLES).min(pcm.len());

    let trimmed = &pcm[start_sample..end_sample];
    let trimmed_meaningfully = pcm.len().saturating_sub(trimmed.len()) >= RETRY_MIN_SAVINGS_SAMPLES
        && trimmed.len() >= RETRY_MIN_TRIMMED_SAMPLES;

    let peak_abs = pcm.iter().map(|s| s.abs()).fold(0.0f32, f32::max);
    let is_hot = peak_abs > RETRY_HOT_PEAK;

    let selected = if trimmed_meaningfully {
        trimmed
    } else if is_hot {
        pcm
    } else {
        return None;
    };

    if is_hot {
        Some(selected.iter().map(|&s| s * RETRY_HOT_SCALE).collect())
    } else {
        Some(selected.to_vec())
    }
}

fn argmax(values: &[f32]) -> usize {
    let mut best_idx = 0usize;
    let mut best_val = f32::NEG_INFINITY;
    for (idx, &val) in values.iter().enumerate() {
        if val > best_val {
            best_val = val;
            best_idx = idx;
        }
    }
    best_idx
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine_samples(len: usize, amplitude: f32) -> Vec<f32> {
        (0..len)
            .map(|i| {
                let t = i as f32 / 16_000.0;
                (2.0 * std::f32::consts::PI * 440.0 * t).sin() * amplitude
            })
            .collect()
    }

    #[test]
    fn parakeet_retry_trims_leading_and_trailing_silence_with_padding() {
        // 25 silence frames (500ms) + 50 active frames (1000ms) + 25 silence frames (500ms)
        let mut pcm = vec![0.0f32; 25 * RETRY_FRAME_SAMPLES];
        pcm.extend(sine_samples(50 * RETRY_FRAME_SAMPLES, 0.2));
        pcm.extend(vec![0.0f32; 25 * RETRY_FRAME_SAMPLES]);

        let trimmed =
            trim_silence_for_parakeet_retry(&pcm).expect("should trim leading/trailing silence");
        // Expect 50 active frames + 4 leading pad frames + 4 trailing pad frames = 58 frames
        assert_eq!(trimmed.len(), 58 * RETRY_FRAME_SAMPLES);
        // Leading/trailing 4 frames are preserved silence, active interior is unscaled
        assert!(trimmed[..RETRY_PAD_FRAMES * RETRY_FRAME_SAMPLES]
            .iter()
            .all(|&s| s == 0.0));
        let peak = trimmed.iter().map(|s| s.abs()).fold(0.0f32, f32::max);
        assert!((peak - 0.2).abs() < 0.01);
    }

    #[test]
    fn parakeet_retry_returns_none_on_pure_silence() {
        let zeros = vec![0.0f32; 16_000];
        assert!(trim_silence_for_parakeet_retry(&zeros).is_none());

        let quiet = sine_samples(16_000, 0.005);
        assert!(trim_silence_for_parakeet_retry(&quiet).is_none());
    }

    #[test]
    fn parakeet_retry_scales_hot_clipped_audio() {
        // Hot audio across the entire clip (no silence to trim), peak ~0.99
        let hot = sine_samples(16_000, 0.99);
        let retried =
            trim_silence_for_parakeet_retry(&hot).expect("hot audio should get a scaled retry");
        assert_eq!(retried.len(), hot.len());
        let peak = retried.iter().map(|s| s.abs()).fold(0.0f32, f32::max);
        assert!(
            (peak - 0.99 * RETRY_HOT_SCALE).abs() < 0.01,
            "expected peak ~{}, got {}",
            0.99 * RETRY_HOT_SCALE,
            peak
        );

        // Hot audio with leading/trailing silence should both trim and scale
        let mut padded_hot = vec![0.0f32; 20 * RETRY_FRAME_SAMPLES];
        padded_hot.extend(sine_samples(40 * RETRY_FRAME_SAMPLES, 1.0));
        padded_hot.extend(vec![0.0f32; 20 * RETRY_FRAME_SAMPLES]);
        let retried_padded = trim_silence_for_parakeet_retry(&padded_hot)
            .expect("padded hot audio should trim and scale");
        assert_eq!(retried_padded.len(), 48 * RETRY_FRAME_SAMPLES);
        let padded_peak = retried_padded.iter().map(|s| s.abs()).fold(0.0f32, f32::max);
        assert!(
            (padded_peak - RETRY_HOT_SCALE).abs() < 0.01,
            "expected peak ~{}, got {}",
            RETRY_HOT_SCALE,
            padded_peak
        );
    }
}
