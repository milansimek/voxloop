#!/usr/bin/env python3
"""OpenAI-compatible Whisper Large v3 Turbo STT sidecar for VoxLoop.

Exposes:
  - GET  /health
  - GET  /v1/models
  - POST /v1/audio/transcriptions  (multipart/form-data: file, model, prompt, language, response_format)

Optimizations:
  - Fast-path PCM16 16 kHz WAV decoding via stdlib `wave` (skips PyAV overhead for VoxLoop uploads).
  - Single encoder pass for clips <= 29.5 s: encode once, detect language on the same encoder
    output when `language` is omitted, then decode with beam search and prompt conditioning.
  - Repetition-loop fallback guard and silence hallucination suppression.
"""

from __future__ import annotations

import io
import logging
import os
import re
import threading
import time
import wave
from contextlib import asynccontextmanager
from typing import Dict, Optional, Tuple

import anyio
import numpy as np
import uvicorn
from fastapi import FastAPI, File, Form, HTTPException, UploadFile
from fastapi.responses import JSONResponse, PlainTextResponse
from faster_whisper import WhisperModel
from faster_whisper.audio import decode_audio, pad_or_trim
from faster_whisper.tokenizer import _LANGUAGE_CODES, Tokenizer
from faster_whisper.transcribe import get_compression_ratio, get_suppressed_tokens

logging.basicConfig(
    level=logging.INFO,
    format="[voxloop-whisper-stt] %(asctime)s %(levelname)s %(message)s",
)
logger = logging.getLogger("voxloop-whisper-stt")

HOST = os.environ.get("WHISPER_STT_HOST", "127.0.0.1")
PORT = int(os.environ.get("WHISPER_STT_PORT", "8790"))
MODEL_SOURCE = (
    os.environ.get("WHISPER_MODEL")
    or os.environ.get("WHISPER_MODEL_DIR")
    or "Systran/faster-whisper-large-v3-turbo"
)
MODEL_ID = os.environ.get("WHISPER_MODEL_ID", "whisper-large-v3-turbo")
DEVICE = os.environ.get("WHISPER_DEVICE", "cuda")

# `int8_float32` runs ~4x faster than `int8_float16` on Turing / GTX 16-series GPUs
# (sm_75 without FP16 Tensor Cores, where FP16 falls back to slow emulated paths),
# while keeping VRAM around ~1 GiB. On Ampere/Ada/Hopper GPUs (RTX 30/40/50),
# `float16` or `int8_float16` can be used for maximum Tensor Core throughput.
COMPUTE_TYPE = os.environ.get("WHISPER_COMPUTE_TYPE", "int8_float32")
BEAM_SIZE = int(os.environ.get("WHISPER_BEAM_SIZE", "5"))

SAMPLE_RATE = 16000
SINGLE_ENCODE_MAX_SEC = 29.5
MAX_PROMPT_TOKENS = 220

SILENCE_HALLUCINATIONS = frozenset(
    {
        "",
        "thank you",
        "thanks for watching",
        "thank you for watching",
        "thanks for listening",
        "thank you for listening",
        "thanks",
        "you",
        "bye",
        "bye-bye",
        "goodbye",
        "subtitles by the amara.org community",
        "amara.org",
        "sous-titres par la communauté d'amara.org",
    }
)

# Standalone Whisper broadcast / subtitle-credit hallucinations emitted on silent clips.
# Suppressed unconditionally when the entire transcript matches (never on full sentences).
BROADCAST_HALLUCINATIONS = frozenset(
    {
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
    }
)

BROADCAST_HALLUCINATION_PREFIXES = (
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
)

_PUNCT_STRIP_RE = re.compile(
    r"^[\s.,!?;:\-…\"'()\[\]。、！？，．；：「」『』（）【】〜～・♪]+|"
    r"[\s.,!?;:\-…\"'()\[\]。、！？，．；：「」『』（）【】〜～・♪]+$"
)

_model: Optional[WhisperModel] = None
_gpu_lock = threading.Lock()
_tokenizer_cache: Dict[str, Tuple[Tokenizer, Tuple[int, ...]]] = {}


def _get_tokenizer(model: WhisperModel, lang: str) -> Tuple[Tokenizer, Tuple[int, ...]]:
    cached = _tokenizer_cache.get(lang)
    if cached is not None:
        return cached
    tokenizer = Tokenizer(
        model.hf_tokenizer,
        model.model.is_multilingual,
        task="transcribe",
        language=lang,
    )
    suppressed = tuple(get_suppressed_tokens(tokenizer, (-1,)) or ())
    _tokenizer_cache[lang] = (tokenizer, suppressed)
    return tokenizer, suppressed


def _normalize_language(language: Optional[str]) -> Optional[str]:
    if not language:
        return None
    code = language.strip().lower()
    if not code or code == "auto":
        return None
    if code in _LANGUAGE_CODES:
        return code
    base = code.split("-")[0].split("_")[0]
    if base in _LANGUAGE_CODES:
        return base
    return None


def _decode_audio_bytes(raw_bytes: bytes) -> np.ndarray:
    """Fast path for 16 kHz PCM16 WAV (avoids PyAV overhead), fallback to PyAV for other formats."""
    if len(raw_bytes) >= 44 and raw_bytes[:4] == b"RIFF" and raw_bytes[8:12] == b"WAVE":
        try:
            with wave.open(io.BytesIO(raw_bytes), "rb") as wf:
                channels = wf.getnchannels()
                sampwidth = wf.getsampwidth()
                framerate = wf.getframerate()
                comptype = wf.getcomptype()
                if (
                    comptype == "NONE"
                    and sampwidth == 2
                    and framerate == SAMPLE_RATE
                    and channels in (1, 2)
                ):
                    frames = wf.readframes(wf.getnframes())
                    pcm = np.frombuffer(frames, dtype=np.int16)
                    if channels == 2:
                        pcm = pcm.reshape(-1, 2).mean(axis=1)
                    return pcm.astype(np.float32) / 32768.0
        except Exception:
            pass

    return decode_audio(io.BytesIO(raw_bytes), sampling_rate=SAMPLE_RATE)


_WORD_TOKEN_RE = re.compile(r"[^\W_]+")
_CHAR_REPEAT_LOOP_RE = re.compile(r"([a-z])\1{3,}")
_NON_SPEECH_VOCALIZATION_RE = re.compile(
    r"hm+|m{2,}|uh+|um+|er+m+|ah{2,}|a{2,}h+|eh{2,}|e{2,}h+|sh{2,}"
)
_SINGLE_KANA_VOCALIZATIONS = frozenset({"ん", "あ", "え", "う", "お", "っ", "ー"})


def _is_non_speech_vocalization_token(token: str) -> bool:
    """Detect a single non-speech hum/hesitation or >=4-char ASCII repetition token."""
    if not token:
        return False
    lower = token.lower()
    return bool(
        _CHAR_REPEAT_LOOP_RE.search(lower)
        or _NON_SPEECH_VOCALIZATION_RE.fullmatch(lower)
    )


def _is_non_speech_vocalization_hallucination(tokens: list[str]) -> bool:
    """Suppress only when every token is a non-speech vocalization or char-repeat loop,
    or when the entire transcript is a single standalone Japanese kana breath hallucination."""
    if not tokens:
        return False
    if len(tokens) == 1 and tokens[0] in _SINGLE_KANA_VOCALIZATIONS:
        return True
    return all(_is_non_speech_vocalization_token(tok) for tok in tokens)


def _is_repetition_loop(text: str, prompt: Optional[str] = None) -> bool:
    """Detect Whisper decoder repetition loops, standalone non-speech vocalizations, and verbatim Glossary prompt echoes."""
    trimmed = (text or "").strip()
    if not trimmed:
        return False
    if not any(ch.isalnum() for ch in trimmed):
        return True
    if prompt and prompt.lstrip().startswith("Glossary:") and trimmed.lower().startswith("glossary:"):
        return True

    tokens = [m.group(0).lower() for m in _WORD_TOKEN_RE.finditer(trimmed)]
    if not tokens:
        return True

    if _is_non_speech_vocalization_hallucination(tokens):
        return True

    total = len(tokens)
    counts: Dict[str, int] = {}
    for tok in tokens:
        counts[tok] = counts.get(tok, 0) + 1
    unique_count = len(counts)

    # Consecutive single-word loop (>= 4 repeats covering >= 60% or <= 2 unique words).
    max_run = 1
    run = 1
    for i in range(1, total):
        if tokens[i] == tokens[i - 1]:
            run += 1
            if run > max_run:
                max_run = run
        else:
            run = 1
    if max_run >= 4 and (max_run * 5 >= total * 3 or unique_count <= 2):
        return True

    # Low-entropy single-word dominance on 6+ tokens (>= 75% identical token).
    if total >= 6 and max(counts.values()) * 4 >= total * 3:
        return True

    # Consecutive 2- or 3-word phrase loop (>= 3 repeats covering >= 75%).
    for width in (2, 3):
        if total >= width * 3:
            best_covered = 0
            i = 0
            while i + width <= total:
                reps = 1
                while (
                    i + (reps + 1) * width <= total
                    and tokens[i : i + width]
                    == tokens[i + reps * width : i + (reps + 1) * width]
                ):
                    reps += 1
                if reps >= 3:
                    best_covered = max(best_covered, reps * width)
                    i += reps * width
                else:
                    i += 1
            if best_covered * 4 >= total * 3:
                return True

    # Prompt-glossary echo with repeated terms across ANY punctuation or whitespace
    # (e.g. "KWin. KWin. KWin.", "KWin, kWin, kWin", "KWin KWin", "Three.js. Three.js.").
    if prompt:
        body = prompt.strip()
        if body.startswith("Glossary:"):
            body = body[len("Glossary:") :]
        glossary_terms = {
            s.strip().rstrip(".").lower()
            for s in body.split(",")
            if s.strip().rstrip(".")
        }
        if glossary_terms:
            clause_parts = re.split(r"[,;!?\r\n]+|\.(?=\s|$)", trimmed)
            items = [
                part.strip().strip(".,;:!?\"'()[]{}-–—").lower()
                for part in clause_parts
            ]
            items = [item for item in items if item]
            if len(items) >= 2 and all(item in glossary_terms for item in items) and len(set(items)) < len(items):
                return True
            if total >= 2 and unique_count < total and all(tok in glossary_terms for tok in tokens):
                return True

    return False


def _is_broadcast_caption_hallucination(text: str) -> bool:
    stripped = _PUNCT_STRIP_RE.sub("", (text or "").strip()).lower()
    if not stripped:
        return False
    normalized = " ".join(stripped.split())
    compact = "".join(normalized.split())
    if normalized in BROADCAST_HALLUCINATIONS or compact in (
        "closedcaptioning.com",
        "www.closedcaptioning.com",
        "amara.org",
        "www.amara.org",
    ):
        return True
    if len(normalized.split()) <= 14 and normalized.startswith(BROADCAST_HALLUCINATION_PREFIXES):
        return True
    return False


def _is_silence_hallucination(
    text: str,
    no_speech_prob: float,
    rms: float,
    prompt: Optional[str] = None,
) -> bool:
    if not text or not any(ch.isalnum() for ch in text):
        return True
    if _is_broadcast_caption_hallucination(text):
        return True
    if _is_repetition_loop(text, prompt):
        return True
    if no_speech_prob > 0.85 and rms < 0.015:
        return True
    normalized = _PUNCT_STRIP_RE.sub("", text).strip().lower()
    if normalized in SILENCE_HALLUCINATIONS:
        if rms < 0.004 or (no_speech_prob > 0.70 and rms < 0.025):
            return True
    return False


def _single_encode_transcribe(
    model: WhisperModel,
    audio: np.ndarray,
    language: Optional[str],
    prompt: Optional[str],
) -> Tuple[str, str, float]:
    """Single encoder pass: encode -> detect_language (if needed) -> generate."""
    features = model.feature_extractor(audio)
    segment = pad_or_trim(features, model.feature_extractor.nb_max_frames)
    encoder_output = model.encode(segment)

    lang = language
    if lang is None:
        if model.model.is_multilingual:
            lang_results = model.model.detect_language(encoder_output)
            top_token = lang_results[0][0][0]
            if top_token.startswith("<|") and top_token.endswith("|>"):
                detected = top_token[2:-2]
                lang = detected if detected in _LANGUAGE_CODES else "en"
            else:
                lang = "en"
        else:
            lang = "en"

    tokenizer, suppressed_tokens = _get_tokenizer(model, lang)

    base_prompt_ids = list(tokenizer.sot_sequence)
    base_prompt_ids.append(tokenizer.no_timestamps)

    prompt_ids = []
    if prompt and prompt.strip():
        encoded = tokenizer.encode(" " + prompt.strip())
        if len(encoded) > MAX_PROMPT_TOKENS:
            encoded = encoded[:MAX_PROMPT_TOKENS]
        if encoded:
            prompt_ids.append(tokenizer.sot_prev)
            prompt_ids.extend(encoded)

    prompt_ids.extend(base_prompt_ids)

    result = model.model.generate(
        encoder_output,
        [prompt_ids],
        beam_size=BEAM_SIZE,
        patience=1.0,
        length_penalty=1.0,
        repetition_penalty=1.0,
        no_repeat_ngram_size=0,
        max_length=model.max_length,
        return_scores=True,
        return_no_speech_prob=True,
        suppress_blank=True,
        suppress_tokens=suppressed_tokens,
    )[0]

    text = tokenizer.decode(result.sequences_ids[0]).strip()
    no_speech_prob = float(result.no_speech_prob)

    # Guard against greedy/beam repetition loops and prompt-echo loops (zlib compression
    # ratio alone misses short <50-byte loops like "KWin, kWin, kWin, kWin, kWin, kWin").
    # Retry without the glossary prompt prefix so real speech recovers cleanly while pure
    # noise/breath collapses to empty.
    is_loop = bool(text) and (get_compression_ratio(text) > 2.4 or _is_repetition_loop(text, prompt))
    if is_loop:
        fallback = model.model.generate(
            encoder_output,
            [base_prompt_ids],
            beam_size=1,
            num_hypotheses=1,
            sampling_topk=0,
            sampling_temperature=0.2,
            length_penalty=1.0,
            repetition_penalty=1.1,
            no_repeat_ngram_size=0,
            max_length=model.max_length,
            return_scores=True,
            return_no_speech_prob=True,
            suppress_blank=True,
            suppress_tokens=suppressed_tokens,
        )[0]
        fb_text = tokenizer.decode(fallback.sequences_ids[0]).strip()
        if not fb_text or _is_repetition_loop(fb_text, prompt):
            text = ""
            no_speech_prob = float(fallback.no_speech_prob)
        elif get_compression_ratio(fb_text) < get_compression_ratio(text) or _is_repetition_loop(text, prompt):
            text = fb_text
            no_speech_prob = float(fallback.no_speech_prob)

    return text, lang, no_speech_prob


def _long_audio_transcribe(
    model: WhisperModel,
    audio: np.ndarray,
    language: Optional[str],
    prompt: Optional[str],
) -> Tuple[str, str, float]:
    """Fallback for clips > 29.5 seconds using faster-whisper VAD-chunked transcribe."""
    prompt_arg = None
    if prompt and prompt.strip():
        tokenizer, _ = _get_tokenizer(model, language or "en")
        encoded = tokenizer.encode(" " + prompt.strip())
        if len(encoded) > MAX_PROMPT_TOKENS:
            encoded = encoded[:MAX_PROMPT_TOKENS]
        prompt_arg = tokenizer.decode(encoded).strip() or None

    segments, info = model.transcribe(
        audio,
        language=language,
        beam_size=BEAM_SIZE,
        without_timestamps=False,
        condition_on_previous_text=False,
        initial_prompt=prompt_arg,
        vad_filter=True,
        vad_parameters={"min_silence_duration_ms": 500, "speech_pad_ms": 250},
        compression_ratio_threshold=2.2,
        log_prob_threshold=-0.8,
        no_speech_threshold=0.6,
        repetition_penalty=1.05,
        hallucination_silence_threshold=1.5,
    )
    kept_segments = []
    for seg in segments:
        seg_text = seg.text.strip()
        if not seg_text:
            continue
        if _is_broadcast_caption_hallucination(seg_text) or _is_repetition_loop(
            seg_text, prompt
        ):
            logger.info(
                "Dropped hallucinated long-audio segment: text=%r no_speech_prob=%.3f",
                seg_text,
                float(getattr(seg, "no_speech_prob", 0.0)),
            )
            continue
        kept_segments.append(seg)

    text = " ".join(s.text.strip() for s in kept_segments).strip()
    avg_no_speech = (
        float(sum(s.no_speech_prob for s in kept_segments) / len(kept_segments))
        if kept_segments
        else 1.0
    )
    return text, info.language or (language or "en"), avg_no_speech


def _transcribe_sync(
    raw_bytes: bytes,
    language: Optional[str],
    prompt: Optional[str],
) -> Dict[str, object]:
    if _model is None:
        raise RuntimeError("Whisper model is not loaded")

    t0 = time.perf_counter()
    audio = _decode_audio_bytes(raw_bytes)
    if audio.size == 0:
        return {
            "text": "",
            "language": _normalize_language(language) or "en",
            "duration": 0.0,
            "inference_ms": 0,
        }

    duration = float(audio.shape[0]) / SAMPLE_RATE
    rms = float(np.sqrt(np.mean(np.square(audio))))
    norm_lang = _normalize_language(language)

    with _gpu_lock:
        if duration <= SINGLE_ENCODE_MAX_SEC:
            text, detected_lang, no_speech_prob = _single_encode_transcribe(
                _model, audio, norm_lang, prompt
            )
        else:
            text, detected_lang, no_speech_prob = _long_audio_transcribe(
                _model, audio, norm_lang, prompt
            )

    if _is_silence_hallucination(text, no_speech_prob, rms, prompt):
        logger.info(
            "Suppressed hallucination: text=%r no_speech_prob=%.3f rms=%.5f",
            text,
            no_speech_prob,
            rms,
        )
        text = ""

    inference_ms = int(round((time.perf_counter() - t0) * 1000.0))
    logger.info(
        "transcribed dur=%.2fs lang=%s rms=%.4f nsp=%.2f ms=%d chars=%d",
        duration,
        detected_lang,
        rms,
        no_speech_prob,
        inference_ms,
        len(text),
    )
    return {
        "text": text,
        "language": detected_lang,
        "duration": round(duration, 2),
        "inference_ms": inference_ms,
    }


@asynccontextmanager
async def lifespan(_app: FastAPI):
    global _model
    t0 = time.perf_counter()
    logger.info(
        "Loading WhisperModel from %s (device=%s, compute_type=%s, beam_size=%d)",
        MODEL_SOURCE,
        DEVICE,
        COMPUTE_TYPE,
        BEAM_SIZE,
    )
    _model = WhisperModel(MODEL_SOURCE, device=DEVICE, compute_type=COMPUTE_TYPE)
    load_ms = (time.perf_counter() - t0) * 1000.0

    # Warm up CUDA/cuBLAS/cuDNN kernels with a 0.5s silence clip via single-encode path.
    tw = time.perf_counter()
    warmup_audio = np.zeros(int(SAMPLE_RATE * 0.5), dtype=np.float32)
    with _gpu_lock:
        _single_encode_transcribe(_model, warmup_audio, None, None)
    warmup_ms = (time.perf_counter() - tw) * 1000.0
    logger.info(
        "WhisperModel ready (load=%.1fms, warmup=%.1fms) listening on %s:%d",
        load_ms,
        warmup_ms,
        HOST,
        PORT,
    )
    yield
    _model = None


app = FastAPI(title="VoxLoop Whisper STT", lifespan=lifespan)


@app.get("/health")
async def health():
    return {
        "ok": _model is not None,
        "model": MODEL_ID,
        "compute_type": COMPUTE_TYPE,
        "device": DEVICE,
    }


@app.get("/v1/models")
async def list_models():
    return {
        "object": "list",
        "data": [
            {
                "id": MODEL_ID,
                "object": "model",
                "created": 1700000000,
                "owned_by": "voxloop",
            }
        ],
    }


@app.post("/v1/audio/transcriptions")
async def create_transcription(
    file: UploadFile = File(...),
    model: Optional[str] = Form(default=None),
    prompt: Optional[str] = Form(default=None),
    language: Optional[str] = Form(default=None),
    response_format: Optional[str] = Form(default="json"),
):
    del model  # Accepted for OpenAI client compatibility; always served by loaded model.
    raw_bytes = await file.read()
    if not raw_bytes:
        raise HTTPException(status_code=400, detail="Empty audio file")

    try:
        result = await anyio.to_thread.run_sync(
            _transcribe_sync, raw_bytes, language, prompt
        )
    except Exception as exc:
        logger.exception("Transcription failed")
        raise HTTPException(status_code=500, detail=f"Transcription failed: {exc}") from exc

    if response_format == "text":
        return PlainTextResponse(str(result["text"]))
    return JSONResponse(result)


if __name__ == "__main__":
    uvicorn.run(app, host=HOST, port=PORT, log_level="info")
