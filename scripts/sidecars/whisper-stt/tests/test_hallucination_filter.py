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


if __name__ == "__main__":
    unittest.main()
