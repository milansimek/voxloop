"""Behavioral unit tests for Whisper STT sidecar hallucination filtering.

Runs both inside the Whisper sidecar venv and standalone (installing minimal
runtime stubs when optional GPU/web dependencies are not installed).
"""

from __future__ import annotations

import importlib.util
import sys
import types
import unittest
from pathlib import Path

SIDECAR_DIR = Path(__file__).resolve().parent.parent


def _install_sidecar_stubs_if_needed() -> None:
    """Install minimal module stubs when running outside the sidecar venv."""
    if "anyio" not in sys.modules:
        try:
            import anyio  # noqa: F401
        except ImportError:
            sys.modules["anyio"] = types.ModuleType("anyio")

    if "numpy" not in sys.modules:
        try:
            import numpy  # noqa: F401
        except ImportError:
            np_mod = types.ModuleType("numpy")
            np_mod.ndarray = object  # type: ignore[attr-defined]
            sys.modules["numpy"] = np_mod

    if "uvicorn" not in sys.modules:
        try:
            import uvicorn  # noqa: F401
        except ImportError:
            sys.modules["uvicorn"] = types.ModuleType("uvicorn")

    if "fastapi" not in sys.modules:
        try:
            import fastapi  # noqa: F401
        except ImportError:
            fastapi_mod = types.ModuleType("fastapi")

            class _FastAPI:
                def __init__(self, *args, **kwargs):
                    pass

                def get(self, *args, **kwargs):
                    return lambda fn: fn

                def post(self, *args, **kwargs):
                    return lambda fn: fn

            class _HTTPException(Exception):
                pass

            class _UploadFile:
                pass

            fastapi_mod.FastAPI = _FastAPI  # type: ignore[attr-defined]
            fastapi_mod.File = lambda *args, **kwargs: None  # type: ignore[attr-defined]
            fastapi_mod.Form = lambda *args, **kwargs: None  # type: ignore[attr-defined]
            fastapi_mod.HTTPException = _HTTPException  # type: ignore[attr-defined]
            fastapi_mod.UploadFile = _UploadFile  # type: ignore[attr-defined]
            sys.modules["fastapi"] = fastapi_mod

            resp_mod = types.ModuleType("fastapi.responses")
            resp_mod.JSONResponse = object  # type: ignore[attr-defined]
            resp_mod.PlainTextResponse = object  # type: ignore[attr-defined]
            sys.modules["fastapi.responses"] = resp_mod

    if "faster_whisper" not in sys.modules:
        try:
            import faster_whisper  # noqa: F401
        except ImportError:
            fw_mod = types.ModuleType("faster_whisper")
            fw_mod.WhisperModel = object  # type: ignore[attr-defined]
            sys.modules["faster_whisper"] = fw_mod

            fw_audio = types.ModuleType("faster_whisper.audio")
            fw_audio.decode_audio = lambda *args, **kwargs: None  # type: ignore[attr-defined]
            fw_audio.pad_or_trim = lambda *args, **kwargs: None  # type: ignore[attr-defined]
            sys.modules["faster_whisper.audio"] = fw_audio

            fw_tok = types.ModuleType("faster_whisper.tokenizer")
            fw_tok._LANGUAGE_CODES = ("en", "nl")  # type: ignore[attr-defined]
            fw_tok.Tokenizer = object  # type: ignore[attr-defined]
            sys.modules["faster_whisper.tokenizer"] = fw_tok

            fw_tr = types.ModuleType("faster_whisper.transcribe")
            fw_tr.get_compression_ratio = lambda *args, **kwargs: 1.0  # type: ignore[attr-defined]
            fw_tr.get_suppressed_tokens = lambda *args, **kwargs: ()  # type: ignore[attr-defined]
            sys.modules["faster_whisper.transcribe"] = fw_tr


def _load_server_module():
    _install_sidecar_stubs_if_needed()
    spec = importlib.util.spec_from_file_location(
        "voxloop_whisper_stt_server",
        SIDECAR_DIR / "server.py",
    )
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


server = _load_server_module()


class WhisperHallucinationFilterTests(unittest.TestCase):
    PROMPT = "Glossary: VoxLoop, Tailscale, KWin, Three.js."

    def test_suppresses_non_speech_vocalizations_and_char_repeat_loops(self) -> None:
        cases = [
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
        ]
        for text in cases:
            with self.subTest(text=text):
                self.assertTrue(
                    server._is_repetition_loop(text, self.PROMPT),
                    f"expected _is_repetition_loop to suppress {text!r}",
                )
                self.assertTrue(
                    server._is_repetition_loop(text, None),
                    f"expected _is_repetition_loop (no prompt) to suppress {text!r}",
                )
                self.assertTrue(
                    server._is_silence_hallucination(
                        text, no_speech_prob=0.10, rms=0.08, prompt=self.PROMPT
                    ),
                    f"expected _is_silence_hallucination to suppress {text!r} even with speech-like RMS/nsp",
                )

    def test_keeps_legitimate_short_commands_and_sentences(self) -> None:
        cases = [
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
            "Hmm, één",
            "VoxLoop.",
            "Yes, yes, yes.",
        ]
        for text in cases:
            with self.subTest(text=text):
                self.assertFalse(
                    server._is_repetition_loop(text, self.PROMPT),
                    f"must NOT suppress legitimate speech {text!r}",
                )
                self.assertFalse(
                    server._is_silence_hallucination(
                        text, no_speech_prob=0.10, rms=0.08, prompt=self.PROMPT
                    ),
                    f"must NOT suppress legitimate speech {text!r} in _is_silence_hallucination",
                )

    def test_existing_repetition_and_broadcast_hallucinations_still_suppressed(self) -> None:
        for text in [
            "KWin. KWin. KWin.",
            "KWin, kWin, kWin, kWin, kWin, kWin",
            "Closed Captioning.com",
            "Subtitles by the Amara.org community",
            ". . . . . .",
        ]:
            with self.subTest(text=text):
                self.assertTrue(
                    server._is_silence_hallucination(
                        text, no_speech_prob=0.10, rms=0.08, prompt=self.PROMPT
                    ),
                    f"expected suppression for {text!r}",
                )

    def test_suppresses_cjk_youtube_outros_and_single_kana_hallucinations(self) -> None:
        suppressed = [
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
        ]
        for text in suppressed:
            with self.subTest(text=text):
                self.assertTrue(
                    server._is_silence_hallucination(
                        text, no_speech_prob=0.10, rms=0.08, prompt=self.PROMPT
                    ),
                    f"expected CJK/kana suppression for {text!r}",
                )
                self.assertTrue(
                    server._is_silence_hallucination(
                        text, no_speech_prob=0.10, rms=0.08, prompt=None
                    ),
                    f"expected CJK/kana suppression without prompt for {text!r}",
                )

        preserved = [
            "Please check the build logs and restart the service.",
            "Goedemorgen, laten we de instellingen controleren.",
            "あ、ありがとう",
            "えーと",
            "ん テスト",
        ]
        for text in preserved:
            with self.subTest(text=text):
                self.assertFalse(
                    server._is_silence_hallucination(
                        text, no_speech_prob=0.10, rms=0.08, prompt=self.PROMPT
                    ),
                    f"must NOT suppress legitimate speech {text!r}",
                )

    def test_long_audio_transcribe_uses_anti_degeneration_options_and_filters_segments(
        self,
    ) -> None:
        from unittest import mock

        captured: dict[str, object] = {}

        class _FakeSegment:
            def __init__(self, text: str, no_speech_prob: float):
                self.text = text
                self.no_speech_prob = no_speech_prob

        class _FakeInfo:
            language = "en"

        class _FakeTokenizer:
            def encode(self, text: str) -> list[str]:
                return text.split()

            def decode(self, tokens: list[str]) -> str:
                return " ".join(tokens)

        class _FakeModel:
            def transcribe(self, audio, **kwargs):
                captured["audio"] = audio
                captured["kwargs"] = kwargs
                segments = [
                    _FakeSegment(" First clean sentence.", 0.08),
                    _FakeSegment(" ご視聴ありがとうございました。", 0.92),
                    _FakeSegment(" KWin. KWin. KWin.", 0.85),
                    _FakeSegment(" ん。", 0.80),
                    _FakeSegment(" Second clean sentence.", 0.12),
                ]
                return iter(segments), _FakeInfo()

        fake_audio = object()
        with mock.patch.object(
            server, "_get_tokenizer", return_value=(_FakeTokenizer(), ())
        ):
            text, lang, avg_nsp = server._long_audio_transcribe(
                _FakeModel(), fake_audio, language=None, prompt=self.PROMPT
            )

        self.assertIs(captured["audio"], fake_audio)
        kwargs = captured["kwargs"]
        self.assertFalse(kwargs["condition_on_previous_text"])
        self.assertTrue(kwargs["vad_filter"])
        self.assertEqual(
            kwargs["vad_parameters"],
            {"min_silence_duration_ms": 500, "speech_pad_ms": 250},
        )
        self.assertFalse(kwargs["without_timestamps"])
        self.assertEqual(kwargs["repetition_penalty"], 1.05)
        self.assertEqual(kwargs["compression_ratio_threshold"], 2.2)
        self.assertEqual(kwargs["log_prob_threshold"], -0.8)
        self.assertEqual(kwargs["no_speech_threshold"], 0.6)
        self.assertEqual(kwargs["hallucination_silence_threshold"], 1.5)
        self.assertEqual(kwargs["beam_size"], server.BEAM_SIZE)
        self.assertIsNone(kwargs["language"])
        self.assertEqual(kwargs["initial_prompt"], self.PROMPT)

        self.assertEqual(text, "First clean sentence. Second clean sentence.")
        self.assertEqual(lang, "en")
        self.assertAlmostEqual(avg_nsp, 0.10, places=6)


if __name__ == "__main__":
    unittest.main()
