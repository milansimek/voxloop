use super::{
    SynthesizeOptions, SynthesizedAudio, TtsError, TtsProvider, normalize_speech_loudness,
    pcm_f32_to_ogg_opus,
};
use crate::ort_env::shared_ort_env;
use async_trait::async_trait;
use ort::session::Session;
use ort::value::Tensor;
use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use tokio::process::Command;
use tokio::sync::Mutex;
use tracing::{debug, info};
use zip::ZipArchive;

const KOKORO_SAMPLE_RATE: u32 = 24_000;
const KOKORO_STYLE_DIM: usize = 256;
const KOKORO_MAX_TOKENS: usize = 510;

pub struct LocalKokoroProvider {
    model_dir: PathBuf,
    loaded: Arc<Mutex<Option<KokoroEngine>>>,
}

struct KokoroEngine {
    session: Session,
    token_input_name: String,
    voices: HashMap<String, Vec<f32>>,
}

impl LocalKokoroProvider {
    pub fn new(model_dir: PathBuf) -> Self {
        Self {
            model_dir,
            loaded: Arc::new(Mutex::new(None)),
        }
    }

    fn model_path(&self) -> PathBuf {
        self.model_dir.join("model_q8.onnx")
    }

    fn voices_path(&self) -> PathBuf {
        self.model_dir.join("voices-v1.0.bin")
    }
}

#[async_trait]
impl TtsProvider for LocalKokoroProvider {
    fn name(&self) -> &'static str {
        "local_kokoro"
    }

    async fn fetch_catalog(&self) -> Option<super::TtsBackendCatalog> {
        Some(super::TtsBackendCatalog {
            voices: super::default_kokoro_presets(),
            active_model: None,
            models: Vec::new(),
        })
    }

    async fn synthesize(
        &self,
        text: &str,
        voice_id: &str,
        lang: &str,
        _options: SynthesizeOptions<'_>,
    ) -> Result<SynthesizedAudio, TtsError> {
        let model_path = self.model_path();
        let voices_path = self.voices_path();
        if !model_path.is_file() || !voices_path.is_file() {
            return Err(TtsError::ModelMissing(format!(
                "Kokoro model files missing in {} (expected model_q8.onnx and voices-v1.0.bin); \
                 run `voxloop-server download-models --models kokoro`",
                self.model_dir.display()
            )));
        }

        let phonemes = phonemize_text(text, voice_id, lang).await;
        let chunks = chunk_phonemes(&phonemes, KOKORO_MAX_TOKENS);
        let voice = voice_id.to_string();
        let loaded = Arc::clone(&self.loaded);

        let pcm = tokio::task::spawn_blocking(move || -> Result<Vec<f32>, TtsError> {
            let mut guard = loaded.blocking_lock();
            if guard.is_none() {
                info!(model = %model_path.display(), "loading Kokoro-82M ONNX model");
                let engine = KokoroEngine::load(&model_path, &voices_path)?;
                *guard = Some(engine);
            }
            let engine = guard.as_mut().expect("engine initialized");

            let mut all_pcm: Vec<f32> = Vec::new();
            for (idx, chunk) in chunks.iter().enumerate() {
                let ids = ipa_to_token_ids(chunk);
                if ids.is_empty() {
                    continue;
                }
                let samples = engine.infer(&ids, &voice, 1.0)?;
                if idx > 0 && !all_pcm.is_empty() {
                    // 80 ms silence pause between sentence chunks
                    all_pcm.resize(all_pcm.len() + (KOKORO_SAMPLE_RATE as usize * 80 / 1000), 0.0);
                }
                all_pcm.extend_from_slice(&samples);
            }
            normalize_speech_loudness(&mut all_pcm, KOKORO_SAMPLE_RATE);
            Ok(all_pcm)
        })
        .await
        .map_err(|e| TtsError::Inference(format!("kokoro worker panicked: {e}")))??;

        if pcm.is_empty() {
            return Err(TtsError::Inference(
                "kokoro produced empty audio output".to_string(),
            ));
        }

        let duration_ms = ((pcm.len() as u64) * 1000) / u64::from(KOKORO_SAMPLE_RATE);
        let ogg_bytes = pcm_f32_to_ogg_opus(&pcm, KOKORO_SAMPLE_RATE).await?;

        Ok(SynthesizedAudio {
            bytes: ogg_bytes,
            content_type: "audio/ogg;codecs=opus".to_string(),
            duration_ms,
        })
    }
}

impl KokoroEngine {
    fn load(model_path: &Path, voices_path: &Path) -> Result<Self, TtsError> {
        let env = shared_ort_env().map_err(TtsError::Inference)?;
        let threads = std::thread::available_parallelism()
            .map(|n| n.get().min(4))
            .unwrap_or(2);
        let session = Session::builder(env)
            .map_err(|e| TtsError::Inference(format!("ort session builder failed: {e}")))?
            .with_intra_threads(threads)
            .map_err(|e| TtsError::Inference(format!("ort threads config failed: {e}")))?
            .commit_from_file(model_path)
            .map_err(|e| TtsError::Inference(format!("failed loading {}: {e}", model_path.display())))?;

        let token_input_name = session
            .inputs()
            .iter()
            .map(|o| o.name().to_string())
            .find(|n| n == "input_ids" || n == "tokens")
            .unwrap_or_else(|| "input_ids".to_string());

        let voices = load_voices_npz(voices_path)?;
        if voices.is_empty() {
            return Err(TtsError::Inference(format!(
                "no voice embeddings found in {}",
                voices_path.display()
            )));
        }

        Ok(Self {
            session,
            token_input_name,
            voices,
        })
    }

    fn style_for(&self, voice_id: &str, token_count: usize) -> &[f32] {
        let bank = self
            .voices
            .get(voice_id)
            .or_else(|| self.voices.get("af_heart"))
            .or_else(|| self.voices.values().next())
            .expect("voices map is non-empty");

        let num_rows = bank.len() / KOKORO_STYLE_DIM;
        let row_idx = token_count.min(num_rows.saturating_sub(1));
        let start = row_idx * KOKORO_STYLE_DIM;
        &bank[start..start + KOKORO_STYLE_DIM]
    }

    fn infer(&mut self, token_ids: &[i64], voice_id: &str, speed: f32) -> Result<Vec<f32>, TtsError> {
        // Kokoro expects leading and trailing 0 (BOS/EOS pad)
        let mut padded = Vec::with_capacity(token_ids.len() + 2);
        padded.push(0i64);
        padded.extend_from_slice(token_ids);
        padded.push(0i64);

        let style = self.style_for(voice_id, token_ids.len()).to_vec();
        let seq_len = padded.len();

        let tokens_tensor = Tensor::from_array(([1usize, seq_len], padded))
            .map_err(|e| TtsError::Inference(format!("tokens tensor error: {e}")))?;
        let style_tensor = Tensor::from_array(([1usize, KOKORO_STYLE_DIM], style))
            .map_err(|e| TtsError::Inference(format!("style tensor error: {e}")))?;
        let speed_tensor = Tensor::from_array(([1usize], vec![speed]))
            .map_err(|e| TtsError::Inference(format!("speed tensor error: {e}")))?;

        let outputs = self
            .session
            .run(ort::inputs![
                self.token_input_name.as_str() => tokens_tensor,
                "style" => style_tensor,
                "speed" => speed_tensor,
            ])
            .map_err(|e| TtsError::Inference(format!("kokoro ORT run failed: {e}")))?;

        let (_shape, audio) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| TtsError::Inference(format!("extract kokoro audio tensor failed: {e}")))?;

        Ok(audio.to_vec())
    }
}

/// Loads NumPy `.npz` voice archive (`voices-v1.0.bin`) containing `<voice>.npy` float32 embeddings.
fn load_voices_npz(path: &Path) -> Result<HashMap<String, Vec<f32>>, TtsError> {
    let file = File::open(path)
        .map_err(|e| TtsError::Inference(format!("failed opening {}: {e}", path.display())))?;
    let mut archive = ZipArchive::new(file)
        .map_err(|e| TtsError::Inference(format!("invalid voices npz archive: {e}")))?;

    let mut voices = HashMap::new();
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| TtsError::Inference(format!("zip entry error: {e}")))?;
        let name = entry.name().to_string();
        let Some(voice_name) = name.strip_suffix(".npy") else {
            continue;
        };
        let mut raw = Vec::new();
        entry
            .read_to_end(&mut raw)
            .map_err(|e| TtsError::Inference(format!("failed reading {name}: {e}")))?;
        let floats = parse_npy_f32(&raw)?;
        if floats.len() >= KOKORO_STYLE_DIM {
            voices.insert(voice_name.to_string(), floats);
        }
    }
    Ok(voices)
}

fn parse_npy_f32(data: &[u8]) -> Result<Vec<f32>, TtsError> {
    if data.len() < 10 || &data[0..6] != b"\x93NUMPY" {
        return Err(TtsError::Inference("invalid .npy magic header".to_string()));
    }
    let major = data[6];
    let (header_len, body_start) = match major {
        1 => {
            let len = u16::from_le_bytes([data[8], data[9]]) as usize;
            (len, 10 + len)
        }
        2 | 3 => {
            if data.len() < 12 {
                return Err(TtsError::Inference("truncated .npy v2 header".to_string()));
            }
            let len = u32::from_le_bytes([data[8], data[9], data[10], data[11]]) as usize;
            (len, 12 + len)
        }
        other => {
            return Err(TtsError::Inference(format!(
                "unsupported .npy version {other}"
            )));
        }
    };
    let _ = header_len;
    if body_start > data.len() {
        return Err(TtsError::Inference("truncated .npy payload".to_string()));
    }
    let body = &data[body_start..];
    if !body.len().is_multiple_of(4) {
        return Err(TtsError::Inference(
            "unexpected .npy float32 payload alignment".to_string(),
        ));
    }
    let mut out = Vec::with_capacity(body.len() / 4);
    for chunk in body.chunks_exact(4) {
        out.push(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Phonemizer: espeak-ng when available, pure-Rust English G2P IPA fallback
// ---------------------------------------------------------------------------

pub async fn phonemize_text(text: &str, voice_id: &str, lang: &str) -> String {
    let espeak_voice = if voice_id.starts_with("bf_") || voice_id.starts_with("bm_") {
        "en-gb"
    } else if lang.eq_ignore_ascii_case("en-gb") {
        "en-gb"
    } else {
        "en-us"
    };

    if let Some(ipa) = try_espeak_ng(text, espeak_voice).await {
        debug!(backend = "espeak-ng", "phonemized text");
        return normalize_ipa_for_kokoro(&ipa);
    }

    debug!(backend = "rust-g2p-fallback", "phonemized text");
    normalize_ipa_for_kokoro(&english_g2p_fallback(text))
}

async fn try_espeak_ng(text: &str, voice: &str) -> Option<String> {
    let output = Command::new("espeak-ng")
        .args(["-q", "--ipa=3", "-v", voice, text])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .await
        .ok()?;

    if !output.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if s.is_empty() { None } else { Some(s) }
}

fn normalize_ipa_for_kokoro(ipa: &str) -> String {
    let mut out = String::with_capacity(ipa.len());
    for ch in ipa.chars() {
        match ch {
            // espeak tie bars & zero-width joiners
            '\u{0361}' | '\u{035c}' | '\u{200d}' | '_' => {}
            // ASCII g -> IPA ɡ (U+0261)
            'g' => out.push('ɡ'),
            // newline -> space
            '\n' | '\r' | '\t' => out.push(' '),
            other => {
                if kokoro_vocab_id(other).is_some() {
                    out.push(other);
                }
            }
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn chunk_phonemes(ipa: &str, max_tokens: usize) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut current = String::new();
    let mut current_len = 0usize;

    for word in ipa.split_whitespace() {
        let word_len = word.chars().count();
        if current_len + word_len + 1 > max_tokens && !current.is_empty() {
            chunks.push(std::mem::take(&mut current));
            current_len = 0;
        }
        if !current.is_empty() {
            current.push(' ');
            current_len += 1;
        }
        current.push_str(word);
        current_len += word_len;
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

/// Official Kokoro-82M v1.0 114-symbol IPA vocabulary (excluding `$` pad token 0).
pub fn kokoro_vocab_id(ch: char) -> Option<i64> {
    let id = match ch {
        ';' => 1,
        ':' => 2,
        ',' => 3,
        '.' => 4,
        '!' => 5,
        '?' => 6,
        '—' => 9,
        '…' => 10,
        '"' => 11,
        '(' => 12,
        ')' => 13,
        '“' => 14,
        '”' => 15,
        ' ' => 16,
        '\u{0303}' => 17,
        'ʣ' => 18,
        'ʥ' => 19,
        'ʦ' => 20,
        'ʨ' => 21,
        'ᵝ' => 22,
        'ꭧ' => 23,
        'A' => 24,
        'I' => 25,
        'O' => 31,
        'Q' => 33,
        'S' => 35,
        'T' => 36,
        'W' => 39,
        'Y' => 41,
        'ᵊ' => 42,
        'a' => 43,
        'b' => 44,
        'c' => 45,
        'd' => 46,
        'e' => 47,
        'f' => 48,
        'h' => 50,
        'i' => 51,
        'j' => 52,
        'k' => 53,
        'l' => 54,
        'm' => 55,
        'n' => 56,
        'o' => 57,
        'p' => 58,
        'q' => 59,
        'r' => 60,
        's' => 61,
        't' => 62,
        'u' => 63,
        'v' => 64,
        'w' => 65,
        'x' => 66,
        'y' => 67,
        'z' => 68,
        'ɑ' => 69,
        'ɐ' => 70,
        'ɒ' => 71,
        'æ' => 72,
        'β' => 75,
        'ɔ' => 76,
        'ɕ' => 77,
        'ç' => 78,
        'ɖ' => 80,
        'ð' => 81,
        'ʤ' => 82,
        'ə' => 83,
        'ɚ' => 85,
        'ɛ' => 86,
        'ɜ' => 87,
        'ɟ' => 90,
        'ɡ' => 92,
        'ɥ' => 99,
        'ɨ' => 101,
        'ɪ' => 102,
        'ʝ' => 103,
        'ɯ' => 110,
        'ɰ' => 111,
        'ŋ' => 112,
        'ɳ' => 113,
        'ɲ' => 114,
        'ɴ' => 115,
        'ø' => 116,
        'ɸ' => 118,
        'θ' => 119,
        'œ' => 120,
        'ɹ' => 123,
        'ɾ' => 125,
        'ɻ' => 126,
        'ʁ' => 128,
        'ɽ' => 129,
        'ʂ' => 130,
        'ʃ' => 131,
        'ʈ' => 132,
        'ʧ' => 133,
        'ʊ' => 135,
        'ʋ' => 136,
        'ʌ' => 138,
        'ɣ' => 139,
        'ɤ' => 140,
        'χ' => 142,
        'ʎ' => 143,
        'ʒ' => 147,
        'ʔ' => 148,
        'ˈ' => 156,
        'ˌ' => 157,
        'ː' => 158,
        'ʰ' => 162,
        'ʲ' => 164,
        '↓' => 169,
        '→' => 171,
        '↗' => 172,
        '↘' => 173,
        'ᵻ' => 177,
        _ => return None,
    };
    Some(id)
}

pub fn ipa_to_token_ids(ipa: &str) -> Vec<i64> {
    ipa.chars()
        .filter_map(kokoro_vocab_id)
        .take(KOKORO_MAX_TOKENS)
        .collect()
}

/// Pure-Rust English grapheme-to-IPA fallback so Kokoro synthesizes intelligible
/// speech even when `espeak-ng` is not installed on the host.
pub fn english_g2p_fallback(text: &str) -> String {
    let mut result = String::with_capacity(text.len() * 2);
    let mut current_word = String::new();

    for ch in text.chars() {
        if ch.is_ascii_alphabetic() || ch == '\'' {
            current_word.push(ch);
        } else {
            if !current_word.is_empty() {
                result.push_str(&word_to_ipa(&current_word));
                current_word.clear();
            }
            if ch.is_ascii_digit() {
                result.push_str(digit_to_ipa(ch));
                result.push(' ');
            } else if matches!(ch, '.' | ',' | '!' | '?' | ';' | ':' | ' ') {
                result.push(ch);
            } else if ch == '-' || ch == '/' || ch == '_' {
                result.push(' ');
            }
        }
    }
    if !current_word.is_empty() {
        result.push_str(&word_to_ipa(&current_word));
    }

    result.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn digit_to_ipa(ch: char) -> &'static str {
    match ch {
        '0' => "zˈiɹoʊ",
        '1' => "wˈʌn",
        '2' => "tˈuː",
        '3' => "θɹˈiː",
        '4' => "fˈɔɹ",
        '5' => "fˈaɪv",
        '6' => "sˈɪks",
        '7' => "sˈɛvən",
        '8' => "ˈeɪt",
        '9' => "nˈaɪn",
        _ => "",
    }
}

fn lexicon_lookup(lower: &str) -> Option<&'static str> {
    let ipa = match lower {
        "the" => "ðə",
        "a" => "ə",
        "an" => "æn",
        "and" => "ænd",
        "or" => "ɔɹ",
        "to" => "tuː",
        "of" => "ʌv",
        "in" => "ɪn",
        "on" => "ɑn",
        "at" => "æt",
        "for" => "fɔɹ",
        "from" => "fɹʌm",
        "with" => "wɪð",
        "by" => "baɪ",
        "is" => "ɪz",
        "are" => "ɑɹ",
        "was" => "wʌz",
        "were" => "wɜɹ",
        "be" => "biː",
        "been" => "bɪn",
        "have" => "hæv",
        "has" => "hæz",
        "had" => "hæd",
        "do" => "duː",
        "does" => "dʌz",
        "did" => "dɪd",
        "done" => "dˈʌn",
        "can" => "kæn",
        "could" => "kʊd",
        "should" => "ʃˈʊd",
        "would" => "wˈʊd",
        "will" => "wɪl",
        "may" => "meɪ",
        "might" => "maɪt",
        "must" => "mʌst",
        "i" => "aɪ",
        "you" => "juː",
        "your" => "jɔɹ",
        "we" => "wiː",
        "they" => "ðeɪ",
        "it" => "ɪt",
        "this" => "ðɪs",
        "that" => "ðæt",
        "these" => "ðiːz",
        "those" => "ðoʊz",
        "what" => "wʌt",
        "which" => "wɪʧ",
        "who" => "huː",
        "where" => "wɛɹ",
        "when" => "wɛn",
        "why" => "waɪ",
        "how" => "haʊ",
        "yes" => "jˈɛs",
        "no" => "nˈoʊ",
        "not" => "nɑt",
        "now" => "naʊ",
        "all" => "ɔl",
        "one" => "wˈʌn",
        "two" => "tˈuː",
        "three" => "θɹˈiː",
        "ready" => "ɹˈɛdi",
        "deploy" => "dɪplˈɔɪ",
        "production" => "pɹədˈʌkʃən",
        "staging" => "stˈeɪʤɪŋ",
        "tests" => "tˈɛsts",
        "test" => "tˈɛst",
        "passed" => "pˈæst",
        "failed" => "fˈeɪld",
        "build" => "bˈɪld",
        "merge" => "mˈɜɹʤ",
        "push" => "pˈʊʃ",
        "commit" => "kəmˈɪt",
        "branch" => "bɹˈænʧ",
        "server" => "sˈɜɹvɚ",
        "client" => "klˈaɪənt",
        "agent" => "ˈeɪʤənt",
        "voice" => "vˈɔɪs",
        "inbox" => "ˈɪnbɑks",
        "please" => "plˈiːz",
        "continue" => "kəntˈɪnjuː",
        "proceed" => "pɹəsˈiːd",
        "cancel" => "kˈænsəl",
        "approve" => "əpɹˈuːv",
        "error" => "ˈɛɹɚ",
        "warning" => "wˈɔɹnɪŋ",
        "finished" => "fˈɪnɪʃt",
        "complete" => "kəmplˈiːt",
        "waiting" => "wˈeɪtɪŋ",
        "question" => "kwˈɛsʧən",
        "answer" => "ˈænsɚ",
        "reply" => "ɹɪplˈaɪ",
        "check" => "ʧˈɛk",
        "review" => "ɹɪvjˈuː",
        "hello" => "həlˈoʊ",
        "okay" | "ok" => "oʊkˈeɪ",
        _ => return None,
    };
    Some(ipa)
}

fn word_to_ipa(word: &str) -> String {
    let lower = word.to_ascii_lowercase();
    let clean = lower.trim_matches('\'');
    if clean.is_empty() {
        return String::new();
    }
    if let Some(exact) = lexicon_lookup(clean) {
        return exact.to_string();
    }

    let bytes = clean.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len * 2);
    let mut i = 0;

    while i < len {
        let rest = &clean[i..];

        // Trigraphs / suffixes
        if rest.starts_with("tion") {
            out.push_str("ʃən");
            i += 4;
            continue;
        }
        if rest.starts_with("sion") {
            out.push_str("ʒən");
            i += 4;
            continue;
        }
        if rest.starts_with("igh") {
            out.push_str("aɪ");
            i += 3;
            continue;
        }
        if rest.starts_with("tch") {
            out.push('ʧ');
            i += 3;
            continue;
        }
        if rest.starts_with("dge") {
            out.push('ʤ');
            i += 3;
            continue;
        }
        if rest.starts_with("ing") && i + 3 == len {
            out.push_str("ɪŋ");
            i += 3;
            continue;
        }

        // Digraphs
        if rest.starts_with("sh") {
            out.push('ʃ');
            i += 2;
            continue;
        }
        if rest.starts_with("ch") {
            out.push('ʧ');
            i += 2;
            continue;
        }
        if rest.starts_with("th") {
            out.push('θ');
            i += 2;
            continue;
        }
        if rest.starts_with("ph") {
            out.push('f');
            i += 2;
            continue;
        }
        if rest.starts_with("wh") {
            out.push('w');
            i += 2;
            continue;
        }
        if rest.starts_with("ng") {
            out.push('ŋ');
            i += 2;
            continue;
        }
        if rest.starts_with("ck") {
            out.push('k');
            i += 2;
            continue;
        }
        if rest.starts_with("qu") {
            out.push_str("kw");
            i += 2;
            continue;
        }
        if rest.starts_with("ee") || rest.starts_with("ea") {
            out.push_str("iː");
            i += 2;
            continue;
        }
        if rest.starts_with("oo") {
            out.push_str("uː");
            i += 2;
            continue;
        }
        if rest.starts_with("ai") || rest.starts_with("ay") {
            out.push_str("eɪ");
            i += 2;
            continue;
        }
        if rest.starts_with("oa") || rest.starts_with("ow") {
            out.push_str("oʊ");
            i += 2;
            continue;
        }
        if rest.starts_with("ou") {
            out.push_str("aʊ");
            i += 2;
            continue;
        }
        if rest.starts_with("oi") || rest.starts_with("oy") {
            out.push_str("ɔɪ");
            i += 2;
            continue;
        }
        if rest.starts_with("ar") {
            out.push_str("ɑɹ");
            i += 2;
            continue;
        }
        if rest.starts_with("er") || rest.starts_with("ir") || rest.starts_with("ur") {
            out.push('ɚ');
            i += 2;
            continue;
        }
        if rest.starts_with("or") {
            out.push_str("ɔɹ");
            i += 2;
            continue;
        }

        // Single letters
        let ch = bytes[i] as char;
        // Skip duplicate consonants
        if i + 1 < len && bytes[i] == bytes[i + 1] && !matches!(ch, 'a' | 'e' | 'i' | 'o' | 'u') {
            i += 1;
            continue;
        }
        // Silent trailing 'e' on multi-letter words
        if ch == 'e' && i + 1 == len && len > 2 {
            i += 1;
            continue;
        }

        let next = if i + 1 < len {
            Some(bytes[i + 1] as char)
        } else {
            None
        };

        match ch {
            'a' => out.push('æ'),
            'b' => out.push('b'),
            'c' => {
                if matches!(next, Some('e' | 'i' | 'y')) {
                    out.push('s');
                } else {
                    out.push('k');
                }
            }
            'd' => out.push('d'),
            'e' => out.push('ɛ'),
            'f' => out.push('f'),
            'g' => {
                if matches!(next, Some('e' | 'i' | 'y')) {
                    out.push('ʤ');
                } else {
                    out.push('ɡ');
                }
            }
            'h' => out.push('h'),
            'i' => out.push('ɪ'),
            'j' => out.push('ʤ'),
            'k' => out.push('k'),
            'l' => out.push('l'),
            'm' => out.push('m'),
            'n' => out.push('n'),
            'o' => out.push('ɑ'),
            'p' => out.push('p'),
            'q' => out.push('k'),
            'r' => out.push('ɹ'),
            's' => out.push('s'),
            't' => out.push('t'),
            'u' => out.push('ʌ'),
            'v' => out.push('v'),
            'w' => out.push('w'),
            'x' => out.push_str("ks"),
            'y' => {
                if i == 0 {
                    out.push('j');
                } else {
                    out.push('i');
                }
            }
            'z' => out.push('z'),
            _ => {}
        }
        i += 1;
    }

    out
}
