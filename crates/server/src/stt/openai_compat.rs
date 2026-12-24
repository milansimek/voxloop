use super::{STT_SAMPLE_RATE, SttError};
use crate::dictionary::builtin_dev_dictionary_entries;
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};
use tracing::warn;
use voxloop_core::{DictionaryConfig, TranscribeResponse};

/// Maximum character length for the Whisper `initial_prompt` (~160 tokens, safely under 224).
pub const MAX_STT_PROMPT_CHARS: usize = 650;

const MIN_SESSION_TERM_CHARS: usize = 2;
const MAX_SESSION_TERM_CHARS: usize = 48;

const KNOWN_HARNESS_PREFIXES: &[&str] = &[
    "agy", "claude", "opencode", "hermes", "codex", "agent", "cursor", "windsurf",
];

/// Normalize a base URL (e.g. `http://127.0.0.1:8790` or `https://api.openai.com/v1`)
/// into a full OpenAI-compatible `/v1/audio/transcriptions` endpoint URL without
/// duplicating `/v1` or trailing slashes.
pub fn normalize_transcriptions_url(base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.ends_with("/v1/audio/transcriptions") || trimmed.ends_with("/audio/transcriptions") {
        trimmed.to_string()
    } else if trimmed.ends_with("/v1") {
        format!("{trimmed}/audio/transcriptions")
    } else {
        format!("{trimmed}/v1/audio/transcriptions")
    }
}

/// Pure-Rust encoder producing a standard 44-byte RIFF/WAVE header + 16 kHz, mono,
/// 16-bit signed little-endian PCM payload with zero external subprocesses.
pub fn encode_pcm16k_mono_wav(pcm: &[f32]) -> Vec<u8> {
    let channels: u16 = 1;
    let bits_per_sample: u16 = 16;
    let sample_rate: u32 = STT_SAMPLE_RATE;
    let block_align: u16 = channels * (bits_per_sample / 8);
    let byte_rate: u32 = sample_rate * u32::from(block_align);

    let max_samples = (u32::MAX as usize - 36) / 2;
    let sample_count = pcm.len().min(max_samples);
    let data_size = (sample_count * 2) as u32;
    let riff_size = 36u32 + data_size;

    let mut out = Vec::with_capacity(44 + sample_count * 2);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM linear quantization
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&bits_per_sample.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_size.to_le_bytes());

    for &sample in &pcm[..sample_count] {
        let clamped = if sample.is_finite() {
            (sample * 32_768.0).round().clamp(-32_768.0, 32_767.0) as i16
        } else {
            0i16
        };
        out.extend_from_slice(&clamped.to_le_bytes());
    }

    out
}

/// Detect machine-generated session identifiers (e.g. `agy-demo-c658`, UUIDs) that add noise
/// rather than natural vocabulary to a Whisper `initial_prompt`.
fn is_bare_session_id(term: &str) -> bool {
    if term.chars().any(char::is_whitespace) {
        return false;
    }

    // Pure hex / UUID-like token (e.g. 8+ hex/hyphen chars with at least one digit)
    if term.len() >= 8
        && term.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
        && term.chars().any(|c| c.is_ascii_digit())
    {
        return true;
    }

    let parts: Vec<&str> = term
        .split(['-', '_'])
        .filter(|segment| !segment.is_empty())
        .collect();
    if parts.len() < 2 {
        return false;
    }

    let last = parts[parts.len() - 1];
    let last_is_hex_id = last.len() >= 4 && last.chars().all(|c| c.is_ascii_hexdigit());
    if !last_is_hex_id {
        return false;
    }

    let first_lower = parts[0].to_ascii_lowercase();
    if KNOWN_HARNESS_PREFIXES.contains(&first_lower.as_str()) {
        return true;
    }

    // Multi-segment slug with trailing hex-with-digits suffix (e.g. `foo-bar-c658`)
    parts.len() >= 3 && last.chars().any(|c| c.is_ascii_digit())
}

const PROMPT_PREFIX: &str = "Glossary: ";
const PROMPT_SUFFIX: &str = ".";

/// Build a deduplicated, length-capped Whisper `initial_prompt` from active session vocabulary,
/// user dictionary target terms, and optional built-in developer terms.
///
/// Formatted as a capitalized, period-terminated sentence (`"Glossary: Term1, Term2."`) so
/// Whisper is nudged to emit consistent capitalization, commas, and sentence-ending periods.
pub fn build_stt_prompt(dict: &DictionaryConfig, session_terms: &[String]) -> Option<String> {
    let max_terms_chars =
        MAX_STT_PROMPT_CHARS.saturating_sub(PROMPT_PREFIX.len() + PROMPT_SUFFIX.len());
    let mut seen: HashSet<String> = HashSet::new();
    let mut terms: Vec<String> = Vec::new();
    let mut total_chars: usize = 0;

    let mut try_push = |raw: &str, enforce_session_bounds: bool| {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
            return;
        }
        let char_len = trimmed.chars().count();
        if enforce_session_bounds {
            if !(MIN_SESSION_TERM_CHARS..=MAX_SESSION_TERM_CHARS).contains(&char_len) {
                return;
            }
            if is_bare_session_id(trimmed) {
                return;
            }
        }
        let key = trimmed.to_lowercase();
        if seen.contains(&key) {
            return;
        }
        let sep_len = if terms.is_empty() { 0 } else { 2 };
        if total_chars + sep_len + char_len > max_terms_chars {
            return;
        }
        seen.insert(key);
        total_chars += sep_len + char_len;
        terms.push(trimmed.to_string());
    };

    // 1. Highest priority: active session nicknames, titles, and project names.
    for term in session_terms {
        try_push(term, true);
    }

    // 2. User-configured dictionary target terms (when enabled).
    if dict.enabled {
        for entry in &dict.entries {
            if entry.enabled {
                try_push(&entry.to, false);
            }
        }

        // 3. Built-in developer vocabulary (when enabled).
        if dict.use_builtin_dev_terms {
            for entry in builtin_dev_dictionary_entries() {
                if entry.enabled {
                    try_push(&entry.to, false);
                }
            }
        }
    }

    if terms.is_empty() {
        None
    } else {
        Some(format!("{PROMPT_PREFIX}{}{PROMPT_SUFFIX}", terms.join(", ")))
    }
}

/// Detect classic Whisper decoder hallucinations (punctuation-only noise, standalone
/// non-speech hums / character-repetition loops like `"HMMMMMMM"` or `"Hmm..."`, consecutive
/// word/phrase repetition loops like `"KWin, kWin, kWin, kWin, kWin, kWin"` or
/// `"A.java-v4, gps, gps, gps, gps, gps,"`, or verbatim `Glossary:` prompt echoes)
/// without suppressing legitimate short commands or bare session switches (`"VoxLoop."`,
/// `"Yes"`, `"OK"`, `"Yes, yes, yes."`).
pub fn is_stt_hallucination(text: &str, prompt: Option<&str>) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return false;
    }

    // 1. Pure punctuation / symbols (e.g. ". . . . . .", "---").
    if !trimmed.chars().any(char::is_alphanumeric) {
        return true;
    }

    // 2. Literal prompt-prefix echo ("Glossary: ...").
    let lower = trimmed.to_ascii_lowercase();
    if prompt.is_some_and(|p| p.trim_start().starts_with(PROMPT_PREFIX))
        && lower.starts_with("glossary:")
    {
        return true;
    }

    // 2b. Classic Whisper broadcast / subtitle-credit hallucinations emitted on silent clips
    //     (e.g. "Closed Captioning.com", "Subtitles by the Amara.org community", "Captioned by ...").
    if is_broadcast_caption_hallucination(trimmed) {
        return true;
    }

    // Extract lowercase alphanumeric word tokens.
    let mut tokens: Vec<String> = Vec::new();
    let mut cur = String::new();
    for ch in trimmed.chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                cur.push(lc);
            }
        } else if !cur.is_empty() {
            tokens.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    if tokens.is_empty() {
        return true;
    }

    // 2c. Standalone non-speech stretched vocalizations / character-repetition loops
    //     (e.g. "HMMMMMMM", "Hmm...", "Hmm. Hmm.", "Uhhhhh", "Mmmmmm", "OOOOOH").
    if is_non_speech_vocalization_hallucination(&tokens) {
        return true;
    }

    let total = tokens.len();
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for tok in &tokens {
        *counts.entry(tok.as_str()).or_insert(0) += 1;
    }
    let unique_count = counts.len();

    // 3. Consecutive single-word repetition loop (>= 4 in a row covering >= 60% of transcript
    //    or <= 2 unique words overall, e.g. "KWin, kWin, kWin, kWin, kWin, kWin" or
    //    "A.java-v4, gps, gps, gps, gps, gps,").
    let mut max_run = 1usize;
    let mut run = 1usize;
    for i in 1..total {
        if tokens[i] == tokens[i - 1] {
            run += 1;
            if run > max_run {
                max_run = run;
            }
        } else {
            run = 1;
        }
    }
    if max_run >= 4 && (max_run * 5 >= total * 3 || unique_count <= 2) {
        return true;
    }

    // 4. Low-entropy single-word dominance on 6+ tokens (>= 75% identical token).
    if total >= 6 {
        let max_freq = counts.values().copied().max().unwrap_or(0);
        if max_freq * 4 >= total * 3 {
            return true;
        }
    }

    // 5. Consecutive 2- or 3-word phrase loop (>= 3 repeats covering >= 75% of transcript).
    for width in [2usize, 3] {
        if total >= width * 3 {
            let mut best_covered = 0usize;
            let mut i = 0usize;
            while i + width <= total {
                let mut reps = 1usize;
                while i + (reps + 1) * width <= total
                    && tokens[i..i + width] == tokens[i + reps * width..i + (reps + 1) * width]
                {
                    reps += 1;
                }
                if reps >= 3 {
                    best_covered = best_covered.max(reps * width);
                    i += reps * width;
                } else {
                    i += 1;
                }
            }
            if best_covered * 4 >= total * 3 {
                return true;
            }
        }
    }

    // 6. Prompt-glossary echo with repeated terms across ANY punctuation or whitespace
    //    (e.g. "KWin. KWin. KWin.", "KWin, kWin, kWin", "KWin KWin", "Three.js. Three.js.").
    if let Some(raw_prompt) = prompt {
        let glossary_body = raw_prompt
            .trim()
            .strip_prefix(PROMPT_PREFIX)
            .unwrap_or(raw_prompt.trim())
            .trim_end_matches('.');
        let glossary_terms: HashSet<String> = glossary_body
            .split(',')
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        if !glossary_terms.is_empty() {
            // Split clauses on ',', ';', '!', '?', '\n', or '.' followed by whitespace/end
            // so terms with internal dots like "Three.js" stay intact.
            let mut items: Vec<String> = Vec::new();
            let mut current = String::new();
            let mut chars = trimmed.chars().peekable();
            while let Some(ch) = chars.next() {
                let is_sep = matches!(ch, ',' | ';' | '!' | '?' | '\n' | '\r')
                    || (ch == '.' && chars.peek().is_none_or(|next| next.is_whitespace()));
                if is_sep {
                    let cleaned = current
                        .trim()
                        .trim_matches(|c: char| !c.is_alphanumeric())
                        .to_ascii_lowercase();
                    if !cleaned.is_empty() {
                        items.push(cleaned);
                    }
                    current.clear();
                } else {
                    current.push(ch);
                }
            }
            let tail = current
                .trim()
                .trim_matches(|c: char| !c.is_alphanumeric())
                .to_ascii_lowercase();
            if !tail.is_empty() {
                items.push(tail);
            }
            if items.len() >= 2 && items.iter().all(|item| glossary_terms.contains(item)) {
                let unique_items: HashSet<&str> = items.iter().map(String::as_str).collect();
                if unique_items.len() < items.len() {
                    return true;
                }
            }
            // Also catch whitespace-separated repeated single-token glossary echoes ("KWin KWin").
            if total >= 2
                && unique_count < total
                && tokens.iter().all(|tok| glossary_terms.contains(tok))
            {
                return true;
            }
        }
    }

    false
}

fn is_non_speech_vocalization_token(token: &str) -> bool {
    if token.is_empty() {
        return false;
    }

    // Rule A: character-repetition loop (>= 4 consecutive identical ASCII letters).
    let mut prev: Option<u8> = None;
    let mut run = 0usize;
    for b in token.bytes() {
        if b.is_ascii_alphabetic() {
            let lc = b.to_ascii_lowercase();
            if prev == Some(lc) {
                run += 1;
            } else {
                prev = Some(lc);
                run = 1;
            }
            if run >= 4 {
                return true;
            }
        } else {
            prev = None;
            run = 0;
        }
    }

    // Rule B: standalone non-speech hesitation / hum whole-token patterns.
    if !token.is_ascii() {
        return false;
    }
    let mut runs = [(0u8, 0usize); 3];
    let mut run_len = 0usize;
    for b in token.bytes() {
        if !b.is_ascii_alphabetic() {
            return false;
        }
        let lc = b.to_ascii_lowercase();
        if run_len > 0 && runs[run_len - 1].0 == lc {
            runs[run_len - 1].1 += 1;
        } else if run_len < runs.len() {
            runs[run_len] = (lc, 1);
            run_len += 1;
        } else {
            return false;
        }
    }

    match &runs[..run_len] {
        [(b'm', m)] => *m >= 2,
        [(b'h', 1), (b'm', _)]
        | [(b'u', 1), (b'h', _)]
        | [(b'u', 1), (b'm', _)]
        | [(b'e', 1), (b'r', _), (b'm', _)] => true,
        [(b'a', v), (b'h', h)] | [(b'e', v), (b'h', h)] => v + h >= 3,
        [(b's', 1), (b'h', h)] => *h >= 2,
        _ => false,
    }
}

const SINGLE_KANA_VOCALIZATIONS: &[&str] = &["ん", "あ", "え", "う", "お", "っ", "ー"];

fn is_non_speech_vocalization_hallucination(tokens: &[String]) -> bool {
    if tokens.is_empty() {
        return false;
    }
    if tokens.len() == 1 && SINGLE_KANA_VOCALIZATIONS.contains(&tokens[0].as_str()) {
        return true;
    }
    tokens.iter().all(|tok| is_non_speech_vocalization_token(tok))
}

fn is_broadcast_caption_hallucination(trimmed: &str) -> bool {
    let stripped = trimmed
        .trim_matches(|c: char| {
            c.is_whitespace()
                || matches!(
                    c,
                    '.' | ','
                        | '!'
                        | '?'
                        | ';'
                        | ':'
                        | '-'
                        | '…'
                        | '"'
                        | '\''
                        | '('
                        | ')'
                        | '['
                        | ']'
                        | '。'
                        | '、'
                        | '！'
                        | '？'
                        | '，'
                        | '．'
                        | '；'
                        | '：'
                        | '「'
                        | '」'
                        | '『'
                        | '』'
                        | '（'
                        | '）'
                        | '【'
                        | '】'
                        | '〜'
                        | '～'
                        | '・'
                        | '♪'
                )
        })
        .to_lowercase();
    if stripped.is_empty() {
        return false;
    }
    let normalized: String = stripped.split_whitespace().collect::<Vec<_>>().join(" ");
    let compact: String = normalized.chars().filter(|c| !c.is_whitespace()).collect();

    const EXACT: &[&str] = &[
        "closed captioning.com",
        "closedcaptioning.com",
        "www.closedcaptioning.com",
        "closed captioning",
        "closed captions",
        "amara.org",
        "www.amara.org",
        "subtitles by the amara.org community",
        "sous-titres par la communauté d'amara.org",
        "sous-titres réalisés par la communauté d'amara.org",
        "sous-titres réalisés para la communauté d'amara.org",
        "mooji.org",
        "www.mooji.org",
        "thanks for watching",
        "thank you for watching",
        "please subscribe",
        "like and subscribe",
        "don't forget to subscribe",
        "시청해 주셔서 감사합니다",
        "ご視聴ありがとうございました",
        "ご視聴いただきありがとうございます",
        "ご視聴ありがとう",
        "ありがとうございました",
        "お疲れ様でした",
        "チャンネル登録お願いします",
        "チャンネル登録よろしくお願いします",
        "字幕作成",
        "시청해주셔서 감사합니다",
        "구독과 좋아요",
        "구독과 좋아요 부탁드립니다",
        "谢谢观看",
        "感谢观看",
        "感谢收看",
        "请不吝点赞 订阅 转发 打赏支持明镜与点点栏目",
    ];
    if EXACT.contains(&normalized.as_str())
        || matches!(
            compact.as_str(),
            "closedcaptioning.com" | "www.closedcaptioning.com" | "amara.org" | "www.amara.org"
        )
    {
        return true;
    }

    let word_count = normalized.split_whitespace().count();
    if word_count <= 14 {
        const PREFIXES: &[&str] = &[
            "closed captioning by ",
            "closed captioning provided by ",
            "closed captioning brought to you by ",
            "closed captioning funded by ",
            "closed captioning made possible by ",
            "closed captioning service",
            "captioning by ",
            "captioning provided by ",
            "captioned by ",
            "captions by ",
            "subtitles by ",
            "subtitled by ",
            "subtitling by ",
            "transcribed by ",
            "sous-titres par ",
            "sous-titres réalisés ",
            "ondertiteling door ",
            "ondertiteld door ",
            "untertitel von ",
            "untertitelung ",
            "mbc 뉴스 ",
        ];
        if PREFIXES.iter().any(|p| normalized.starts_with(p)) {
            return true;
        }
    }

    false
}

/// Pluggable OpenAI-compatible `/v1/audio/transcriptions` STT client.
pub struct OpenAiCompatStt {
    client: reqwest::Client,
    endpoint_url: String,
    model: String,
    api_key: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OpenAiTranscriptionJson {
    #[serde(default)]
    text: String,
    #[serde(default)]
    language: Option<String>,
    #[serde(default)]
    inference_ms: Option<u64>,
}

impl OpenAiCompatStt {
    pub fn new(
        base_url: impl AsRef<str>,
        model: impl Into<String>,
        api_key: Option<String>,
        timeout: Duration,
    ) -> Self {
        let client = reqwest::Client::builder()
            .timeout(timeout)
            .build()
            .expect("failed to build reqwest HTTP client for STT");
        let api_key = api_key
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty());
        Self {
            client,
            endpoint_url: normalize_transcriptions_url(base_url.as_ref()),
            model: model.into(),
            api_key,
        }
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    pub fn endpoint_url(&self) -> &str {
        &self.endpoint_url
    }

    pub async fn transcribe_pcm16k(
        &self,
        pcm: &[f32],
        duration_ms: u64,
        prompt: Option<&str>,
    ) -> Result<TranscribeResponse, SttError> {
        let started = Instant::now();
        let wav_bytes = encode_pcm16k_mono_wav(pcm);

        let file_part = reqwest::multipart::Part::bytes(wav_bytes)
            .file_name("audio.wav")
            .mime_str("audio/wav")
            .map_err(|e| SttError::Inference(format!("invalid WAV mime type: {e}")))?;

        let mut form = reqwest::multipart::Form::new()
            .part("file", file_part)
            .text("model", self.model.clone())
            .text("response_format", "json");

        if let Some(p) = prompt.map(str::trim).filter(|p| !p.is_empty()) {
            form = form.text("prompt", p.to_string());
        }

        let mut req = self.client.post(&self.endpoint_url).multipart(form);
        if let Some(ref key) = self.api_key {
            req = req.bearer_auth(key);
        }

        let resp = req
            .send()
            .await
            .map_err(|e| SttError::Inference(format!("remote STT request failed: {e}")))?;

        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            let snippet: String = body.trim().chars().take(240).collect();
            return Err(SttError::Inference(format!(
                "remote STT returned HTTP {status}: {snippet}"
            )));
        }

        let parsed: OpenAiTranscriptionJson = resp
            .json()
            .await
            .map_err(|e| SttError::Inference(format!("failed parsing remote STT JSON: {e}")))?;

        let elapsed_ms = started.elapsed().as_millis() as u64;
        let inference_ms = parsed.inference_ms.unwrap_or(elapsed_ms);
        let language = parsed
            .language
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let mut text = parsed.text.trim().to_string();
        if is_stt_hallucination(&text, prompt) {
            warn!(
                model = %self.model,
                duration_ms,
                language = ?language,
                hallucinated = %text,
                "suppressed remote STT hallucination"
            );
            text.clear();
        }

        Ok(TranscribeResponse {
            text,
            raw_text: None,
            language,
            duration_ms,
            inference_ms,
            speaker_verified: None,
            speaker_score: None,
            speaker_rejected: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stt::parakeet::ParakeetOrtEngine;
    use crate::stt::{SttService, try_decode_wav_pcm16k_mono_s16};
    use axum::extract::Multipart;
    use axum::http::{HeaderMap, StatusCode};
    use axum::routing::post;
    use axum::{Json, Router};
    use std::sync::{Arc, Mutex};
    use tokio::net::TcpListener;
    use voxloop_core::DictionaryEntry;

    #[test]
    fn normalizes_openai_transcriptions_endpoint_urls() {
        assert_eq!(
            normalize_transcriptions_url("http://127.0.0.1:8790"),
            "http://127.0.0.1:8790/v1/audio/transcriptions"
        );
        assert_eq!(
            normalize_transcriptions_url("http://127.0.0.1:8790/"),
            "http://127.0.0.1:8790/v1/audio/transcriptions"
        );
        assert_eq!(
            normalize_transcriptions_url("http://127.0.0.1:8790/v1"),
            "http://127.0.0.1:8790/v1/audio/transcriptions"
        );
        assert_eq!(
            normalize_transcriptions_url("http://127.0.0.1:8790/v1/"),
            "http://127.0.0.1:8790/v1/audio/transcriptions"
        );
        assert_eq!(
            normalize_transcriptions_url("https://api.openai.com/v1"),
            "https://api.openai.com/v1/audio/transcriptions"
        );
        assert_eq!(
            normalize_transcriptions_url("https://api.openai.com/v1/audio/transcriptions"),
            "https://api.openai.com/v1/audio/transcriptions"
        );
    }

    #[test]
    fn encode_pcm16k_mono_wav_round_trips_through_fast_wav_decoder() {
        let input = vec![
            -1.0_f32,
            -0.5,
            -0.25,
            0.0,
            0.25,
            0.5,
            32_767.0 / 32_768.0,
            1.5,  // clamped
            -1.5, // clamped
            f32::NAN,
        ];
        let wav = encode_pcm16k_mono_wav(&input);
        assert_eq!(wav.len(), 44 + input.len() * 2);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");

        let decoded = try_decode_wav_pcm16k_mono_s16(&wav)
            .expect("encoded WAV should decode cleanly via fast path");
        assert_eq!(decoded.len(), input.len());
        assert!((decoded[0] + 1.0).abs() < 1e-6);
        assert!((decoded[1] + 0.5).abs() < 1e-6);
        assert!((decoded[2] + 0.25).abs() < 1e-6);
        assert_eq!(decoded[3], 0.0);
        assert!((decoded[4] - 0.25).abs() < 1e-6);
        assert!((decoded[5] - 0.5).abs() < 1e-6);
        assert!((decoded[6] - (32_767.0 / 32_768.0)).abs() < 1e-6);
        assert!((decoded[7] - (32_767.0 / 32_768.0)).abs() < 1e-6);
        assert!((decoded[8] + 1.0).abs() < 1e-6);
        assert_eq!(decoded[9], 0.0);
    }

    #[test]
    fn build_stt_prompt_prioritizes_deduplicates_filters_and_caps_length() {
        let dict = DictionaryConfig {
            enabled: true,
            use_builtin_dev_terms: true,
            entries: vec![
                DictionaryEntry {
                    from: "atlas".to_string(),
                    to: "Atlas".to_string(),
                    enabled: true,
                },
                DictionaryEntry {
                    from: "nebula".to_string(),
                    to: "NebulaDB".to_string(),
                    enabled: true,
                },
                DictionaryEntry {
                    from: "disabled".to_string(),
                    to: "DisabledTerm".to_string(),
                    enabled: false,
                },
            ],
        };

        let session_terms = vec![
            "  ".to_string(),
            "x".to_string(),                  // too short (< 2)
            "agy-demo-c658".to_string(),      // bare harness session ID
            "claude-repo-12ab".to_string(),   // bare harness session ID
            "550e8400-e29b-41d4".to_string(), // UUID-like bare ID
            "a".repeat(60),                   // too long (> 48)
            "Atlas".to_string(),              // valid nickname (deduped against dict)
            "atlas".to_string(),              // case-insensitive dup
            "Release Coordinator".to_string(),
        ];

        let prompt = build_stt_prompt(&dict, &session_terms).expect("prompt should be Some");
        assert!(prompt.starts_with("Glossary: "));
        assert!(prompt.ends_with('.'));
        assert!(prompt.chars().count() <= MAX_STT_PROMPT_CHARS);

        let body = prompt
            .strip_prefix("Glossary: ")
            .unwrap()
            .strip_suffix('.')
            .unwrap();
        let parts: Vec<&str> = body.split(", ").collect();
        // Priority order: session terms first, then user dict, then built-ins.
        assert_eq!(parts[0], "Atlas");
        assert_eq!(parts[1], "Release Coordinator");
        assert_eq!(parts[2], "NebulaDB");

        // Excluded items must not appear.
        assert!(!prompt.contains("agy-demo-c658"));
        assert!(!prompt.contains("claude-repo-12ab"));
        assert!(!prompt.contains("550e8400"));
        assert!(!prompt.contains("DisabledTerm"));

        // Built-in dev terms are included and deduplicated.
        assert!(parts.contains(&"Antigravity"));
        assert!(parts.contains(&"Tailscale"));
        assert_eq!(
            parts.iter().filter(|&&t| t.eq_ignore_ascii_case("Atlas")).count(),
            1
        );
        assert_eq!(
            parts
                .iter()
                .filter(|&&t| t.eq_ignore_ascii_case("Antigravity"))
                .count(),
            1
        );

        // Respects use_builtin_dev_terms = false.
        let dict_no_builtin = DictionaryConfig {
            enabled: true,
            use_builtin_dev_terms: false,
            entries: vec![DictionaryEntry {
                from: "nebula".to_string(),
                to: "NebulaDB".to_string(),
                enabled: true,
            }],
        };
        let without_builtins =
            build_stt_prompt(&dict_no_builtin, &["Atlas".to_string()]).expect("prompt");
        assert_eq!(without_builtins, "Glossary: Atlas, NebulaDB.");

        // Returns None when completely empty.
        let empty_dict = DictionaryConfig {
            enabled: true,
            use_builtin_dev_terms: false,
            entries: Vec::new(),
        };
        assert_eq!(build_stt_prompt(&empty_dict, &[]), None);

        // Enforces hard 650-char cap even with many custom entries.
        let many_entries: Vec<DictionaryEntry> = (0..100)
            .map(|i| DictionaryEntry {
                from: format!("phrase {i}"),
                to: format!("CustomVocabularyTerm{i:03}"),
                enabled: true,
            })
            .collect();
        let big_dict = DictionaryConfig {
            enabled: true,
            use_builtin_dev_terms: true,
            entries: many_entries,
        };
        let capped = build_stt_prompt(&big_dict, &[]).expect("capped prompt");
        assert!(capped.starts_with("Glossary: "));
        assert!(capped.ends_with('.'));
        assert!(capped.chars().count() <= MAX_STT_PROMPT_CHARS);
        assert!(capped.chars().count() > 600);
    }

    #[derive(Debug, Default)]
    struct CapturedRequest {
        auth_header: Option<String>,
        model: Option<String>,
        response_format: Option<String>,
        prompt: Option<String>,
        file_name: Option<String>,
        file_bytes: Vec<u8>,
    }

    #[tokio::test]
    async fn openai_compat_stt_posts_multipart_wav_prompt_and_bearer_and_parses_response() {
        let captured = Arc::new(Mutex::new(CapturedRequest::default()));
        let captured_clone = Arc::clone(&captured);

        let app = Router::new().route(
            "/v1/audio/transcriptions",
            post(move |headers: HeaderMap, mut multipart: Multipart| {
                let captured = Arc::clone(&captured_clone);
                async move {
                    let mut rec = CapturedRequest {
                        auth_header: headers
                            .get(axum::http::header::AUTHORIZATION)
                            .and_then(|v| v.to_str().ok())
                            .map(str::to_string),
                        ..Default::default()
                    };

                    while let Ok(Some(field)) = multipart.next_field().await {
                        let name = field.name().unwrap_or_default().to_string();
                        if name == "file" {
                            rec.file_name = field.file_name().map(str::to_string);
                            rec.file_bytes = field.bytes().await.unwrap().to_vec();
                        } else {
                            let val = field.text().await.unwrap_or_default();
                            match name.as_str() {
                                "model" => rec.model = Some(val),
                                "response_format" => rec.response_format = Some(val),
                                "prompt" => rec.prompt = Some(val),
                                _ => {}
                            }
                        }
                    }

                    *captured.lock().unwrap() = rec;
                    Json(serde_json::json!({
                        "text": "  Deploy NebulaDB with Atlas. ",
                        "language": "en",
                        "inference_ms": 87
                    }))
                }
            }),
        );

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let client = OpenAiCompatStt::new(
            format!("http://{addr}/v1/"),
            "whisper-large-v3-turbo",
            Some("test-secret-key".to_string()),
            Duration::from_secs(5),
        );

        let pcm: Vec<f32> = (0..1_600).map(|i| (i as f32 / 100.0).sin() * 0.4).collect();
        let resp = client
            .transcribe_pcm16k(&pcm, 100, Some("Atlas, NebulaDB"))
            .await
            .expect("remote STT call should succeed");

        assert_eq!(resp.text, "Deploy NebulaDB with Atlas.");
        assert_eq!(resp.language.as_deref(), Some("en"));
        assert_eq!(resp.duration_ms, 100);
        assert_eq!(resp.inference_ms, 87);

        let rec = captured.lock().unwrap();
        assert_eq!(rec.auth_header.as_deref(), Some("Bearer test-secret-key"));
        assert_eq!(rec.model.as_deref(), Some("whisper-large-v3-turbo"));
        assert_eq!(rec.response_format.as_deref(), Some("json"));
        assert_eq!(rec.prompt.as_deref(), Some("Atlas, NebulaDB"));
        assert_eq!(rec.file_name.as_deref(), Some("audio.wav"));
        let decoded = try_decode_wav_pcm16k_mono_s16(&rec.file_bytes)
            .expect("uploaded bytes must be valid 16k mono WAV");
        assert_eq!(decoded.len(), pcm.len());
    }

    #[tokio::test]
    async fn stt_service_falls_back_to_local_parakeet_on_503_and_connection_refused() {
        let pcm = Arc::new(vec![0.1_f32; 8_000]);

        // 1. Upstream HTTP 503 -> falls back cleanly to local Parakeet
        let app_503 = Router::new().route(
            "/v1/audio/transcriptions",
            post(|| async { (StatusCode::SERVICE_UNAVAILABLE, "backend overloaded") }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app_503).await.unwrap();
        });

        let remote_503 = OpenAiCompatStt::new(
            format!("http://{addr}"),
            "whisper-large-v3-turbo",
            None,
            Duration::from_secs(3),
        );
        let service_503 = SttService::with_parts(
            Some(remote_503),
            ParakeetOrtEngine::with_mock_transcript("local parakeet fallback 503"),
        );
        assert_eq!(service_503.engine_name(), "whisper-large-v3-turbo");

        let out_503 = service_503
            .transcribe_pcm16k(Arc::clone(&pcm), 500, Some("Atlas"))
            .await
            .expect("should fall back to local Parakeet on HTTP 503");
        assert_eq!(out_503.text, "local parakeet fallback 503");

        // 2. Connection refused (unbound closed port) -> falls back cleanly to local Parakeet
        let closed_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let closed_addr = closed_listener.local_addr().unwrap();
        drop(closed_listener);

        let remote_down = OpenAiCompatStt::new(
            format!("http://{closed_addr}"),
            "whisper-large-v3-turbo",
            None,
            Duration::from_secs(2),
        );
        let service_down = SttService::with_parts(
            Some(remote_down),
            ParakeetOrtEngine::with_mock_transcript("local parakeet fallback offline"),
        );
        let out_down = service_down
            .transcribe_pcm16k(pcm, 500, None)
            .await
            .expect("should fall back to local Parakeet on connection refused");
        assert_eq!(out_down.text, "local parakeet fallback offline");
    }

    #[test]
    fn detects_and_suppresses_whisper_repetition_and_prompt_echo_hallucinations() {
        let prompt = Some("Glossary: VoxLoop, Tailscale, KWin, Three.js, Qwen.");

        for hallucination in [
            "KWin, kWin, kWin, kWin, kWin, kWin",
            "KWin, kWin, kWin, kWin, kWin, kWin, kWin",
            "KWin, kWin, kWin",
            "KWin. KWin. KWin.",
            "KWin. KWin.",
            "KWin KWin KWin",
            "Three.js. Three.js.",
            "A.java-v4, gps, gps, gps, gps, gps,",
            ". . . . . .",
            "---",
            "Glossary: VoxLoop, Tailscale, KWin.",
            "Three.js, Three.js, Three.js",
            "Closed Captioning.com",
            "closedcaptioning.com",
            "Closed captioning provided by Media Access Group.",
            "Subtitles by the Amara.org community",
            "Captioned by National Captioning Institute.",
            "Thanks for watching!",
        ] {
            assert!(
                is_stt_hallucination(hallucination, prompt),
                "expected hallucination suppression for {hallucination:?}"
            );
        }

        for legitimate in [
            "VoxLoop.",
            "Scotty.",
            "KWin.",
            "Three.js.",
            "Yes, yes, yes.",
            "Thank you. Thank you.",
            "Okay, that Qwen thing was an issue with the voice to text.",
            "Can you fix the KWin window rules for VoxLoop?",
            "not sure where this closed captioning thing came from.",
            "There was a hallucination and it said closedcaptioning.com.",
        ] {
            assert!(
                !is_stt_hallucination(legitimate, prompt),
                "must NOT suppress legitimate speech {legitimate:?}"
            );
        }
    }

    #[test]
    fn detects_and_suppresses_non_speech_vocalization_and_char_repeat_hallucinations() {
        let prompt = Some("Glossary: VoxLoop, Tailscale, KWin.");

        for hallucination in [
            "HMMMMMMM",
            "HMMMMMMM.",
            "Hm",
            "Hmm",
            "Hmm...",
            "Hmm. Hmm.",
            "Mm",
            "Mmmm",
            "Mmmmmm",
            "Uh",
            "Uhhh",
            "Uhhhhh",
            "Um",
            "Ummm",
            "Erm",
            "Ermm",
            "Errmm",
            "Ahh",
            "Aah",
            "Ahhhh",
            "Ehh",
            "Eeh",
            "Ehhh",
            "Shh",
            "Shhh",
            "Zzzzz",
            "OOOOOH",
            "Hmm, uhh...",
        ] {
            assert!(
                is_stt_hallucination(hallucination, prompt),
                "expected non-speech hallucination suppression for {hallucination:?}"
            );
            assert!(
                is_stt_hallucination(hallucination, None),
                "expected non-speech hallucination suppression without prompt for {hallucination:?}"
            );
        }

        for legitimate in [
            "Yes",
            "No",
            "OK",
            "Okay",
            "Go",
            "Stop",
            "Oh",
            "Ah",
            "Eh",
            "Sh",
            "Er",
            "Yeah",
            "Hmm, let's check the logs",
            "Um, check the status",
            "That's correct",
            "Bookkeeper",
            "Goddessship",
            "Aaa",
            "10000",
            "0000",
            "Goedemorgen, laten we de logs nakijken.",
            "Deploy the updated worker service.",
            "あ、ありがとう",
        ] {
            assert!(
                !is_stt_hallucination(legitimate, prompt),
                "must NOT suppress legitimate speech {legitimate:?}"
            );
        }
    }

    #[test]
    fn detects_and_suppresses_cjk_outro_and_single_kana_hallucinations() {
        let prompt = Some("Glossary: VoxLoop, Tailscale, KWin.");

        for hallucination in [
            "ご視聴ありがとうございました",
            "ご視聴ありがとうございました。",
            "ご視聴いただきありがとうございます",
            "ご視聴ありがとう",
            "ありがとうございました",
            "お疲れ様でした",
            "チャンネル登録お願いします",
            "チャンネル登録よろしくお願いします",
            "字幕作成",
            "시청해주셔서 감사합니다",
            "시청해주셔서 감사합니다.",
            "구독과 좋아요",
            "구독과 좋아요 부탁드립니다",
            "谢谢观看",
            "谢谢观看。",
            "感谢观看",
            "感谢收看",
            "请不吝点赞 订阅 转发 打赏支持明镜与点点栏目",
            "ん",
            "ん。",
            "あ",
            "え",
            "う",
            "お",
            "っ",
            "ー",
            "ー。",
        ] {
            assert!(
                is_stt_hallucination(hallucination, prompt),
                "expected CJK/kana hallucination suppression for {hallucination:?}"
            );
            assert!(
                is_stt_hallucination(hallucination, None),
                "expected CJK/kana hallucination suppression without prompt for {hallucination:?}"
            );
        }

        for legitimate in [
            "Let's check the worker logs.",
            "Goedemorgen, laten we de deployment afronden.",
            "あ、ありがとう",
            "えーと",
            "ん テスト",
        ] {
            assert!(
                !is_stt_hallucination(legitimate, prompt),
                "must NOT suppress legitimate speech {legitimate:?}"
            );
        }
    }
}
