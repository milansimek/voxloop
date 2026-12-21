"""Behavioral unit tests for the VoxLoop Hermes Gateway platform plugin.

Runs both inside a full Hermes Agent environment and standalone (stubbing only
the minimal Hermes gateway base interfaces when ``gateway`` is not installed).
"""

from __future__ import annotations

import asyncio
import importlib.util
import json
import os
import sys
import tempfile
import types
import unittest
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Optional

import httpx

PLUGIN_DIR = Path(__file__).resolve().parent.parent


def _install_hermes_stubs_if_needed() -> dict[str, Any]:
    """Install minimal Hermes core stubs when running outside a Hermes venv."""
    state: dict[str, Any] = {
        "pending_clarifies": {},
        "resolved_clarifies": [],
        "awaiting_text": [],
        "resolved_approvals": [],
        "cached_files": [],
    }
    if "gateway.platforms.base" in sys.modules:
        return state
    try:
        import gateway.platforms.base  # noqa: F401
        return state
    except ImportError:
        pass

    # Package hierarchy
    for mod_name in (
        "gateway",
        "gateway.platforms",
        "tools",
    ):
        pkg = types.ModuleType(mod_name)
        pkg.__path__ = []  # type: ignore[attr-defined]
        sys.modules[mod_name] = pkg

    # gateway.config
    cfg_mod = types.ModuleType("gateway.config")

    class Platform(str):
        def __new__(cls, value: str):
            return super().__new__(cls, value)

    @dataclass
    class PlatformConfig:
        enabled: bool = False
        token: Optional[str] = None
        api_key: Optional[str] = None
        extra: dict[str, Any] = field(default_factory=dict)

    cfg_mod.Platform = Platform  # type: ignore[attr-defined]
    cfg_mod.PlatformConfig = PlatformConfig  # type: ignore[attr-defined]
    sys.modules["gateway.config"] = cfg_mod

    # gateway.platforms._shared
    shared_mod = types.ModuleType("gateway.platforms._shared")

    def get_scoped_secret(name: str, default: Any = None) -> Any:
        val = os.getenv(name)
        return default if val is None else val

    def extra_or_secret(extra: dict[str, Any], key: str, env_var: str, default: str = "") -> str:
        raw = extra.get(key)
        if raw is not None and str(raw).strip():
            return str(raw).strip()
        env_val = get_scoped_secret(env_var, "")
        return str(env_val).strip() if str(env_val).strip() else default

    def seed_extra_from_env(spec, *, home_env: Optional[str] = None, home_default: str = "") -> dict:
        seed: dict[str, Any] = {}
        for env_name, key, conv in spec:
            raw = str(get_scoped_secret(env_name, "") or "").strip()
            if not raw:
                continue
            seed[key] = conv(raw) if conv else raw
        if home_env:
            home = str(get_scoped_secret(home_env, "") or "").strip() or home_default
            if home:
                seed["home_channel"] = {
                    "chat_id": home,
                    "name": get_scoped_secret(f"{home_env}_NAME", "Home"),
                }
        return seed

    def apply_yaml_bridge(cfg: dict, spec) -> Optional[dict]:
        seeded: dict[str, Any] = {}
        for key, env_name, _kind in spec:
            if cfg.get(key) not in (None, ""):
                seeded[key] = cfg[key]
                os.environ.setdefault(env_name, str(cfg[key]))
        return seeded or None

    def env_is_connected(*names: str):
        def _check(_config: Any) -> bool:
            return all((os.getenv(name) or "").strip() for name in names)

        return _check

    def send_error(message: str) -> dict[str, Any]:
        return {"success": False, "error": message}

    shared_mod.get_scoped_secret = get_scoped_secret  # type: ignore[attr-defined]
    shared_mod.extra_or_secret = extra_or_secret  # type: ignore[attr-defined]
    shared_mod.seed_extra_from_env = seed_extra_from_env  # type: ignore[attr-defined]
    shared_mod.apply_yaml_bridge = apply_yaml_bridge  # type: ignore[attr-defined]
    shared_mod.env_is_connected = env_is_connected  # type: ignore[attr-defined]
    shared_mod.send_error = send_error  # type: ignore[attr-defined]
    sys.modules["gateway.platforms._shared"] = shared_mod

    # gateway.platforms.event
    event_mod = types.ModuleType("gateway.platforms.event")

    class MessageType:
        TEXT = "text"
        PHOTO = "photo"
        AUDIO = "audio"
        VIDEO = "video"
        DOCUMENT = "document"

    @dataclass
    class MessageEvent:
        text: str
        message_type: Any = MessageType.TEXT
        source: Any = None
        raw_message: Any = None
        message_id: Optional[str] = None
        timestamp: Any = None
        media_urls: list[str] = field(default_factory=list)
        media_types: list[str] = field(default_factory=list)
        media_filenames: list[str] = field(default_factory=list)

    event_mod.MessageEvent = MessageEvent  # type: ignore[attr-defined]
    event_mod.MessageType = MessageType  # type: ignore[attr-defined]
    sys.modules["gateway.platforms.event"] = event_mod

    # gateway.platforms.helpers
    helpers_mod = types.ModuleType("gateway.platforms.helpers")

    class MessageDeduplicator:
        def __init__(self, max_size: int = 1000, ttl_seconds: int = 300):
            self._seen: set[str] = set()

        def is_duplicate(self, msg_id: str) -> bool:
            if msg_id in self._seen:
                return True
            self._seen.add(msg_id)
            return False

        def clear(self) -> None:
            self._seen.clear()

    helpers_mod.MessageDeduplicator = MessageDeduplicator  # type: ignore[attr-defined]
    sys.modules["gateway.platforms.helpers"] = helpers_mod

    # gateway.platforms.base
    base_mod = types.ModuleType("gateway.platforms.base")

    @dataclass
    class SendResult:
        success: bool
        message_id: Optional[str] = None
        error: Optional[str] = None

    @dataclass
    class ExecApprovalPrompt:
        chat_id: str
        session_key: str
        text: str
        actions: list[tuple[str, str, str]]
        command: str
        description: str
        smart_denied: bool
        metadata: Optional[dict[str, Any]] = None
        request_id: Optional[str] = None

    @dataclass
    class CachedMedia:
        path: str
        mime_type: str
        kind: str
        display_name: str

    async def read_httpx_body_with_limit(response, *, media_type: str, body=None) -> bytes:
        chunks = []
        async for chunk in response.aiter_bytes():
            chunks.append(chunk)
        return b"".join(chunks)

    async def cache_media_bytes_async(
        data: bytes, *, filename: str = "", mime_type: str = "", default_kind: Optional[str] = None
    ) -> CachedMedia:
        suffix = Path(filename).suffix if filename else ".bin"
        fd, path = tempfile.mkstemp(prefix="voxloop-test-", suffix=suffix)
        with os.fdopen(fd, "wb") as handle:
            handle.write(data)
        state["cached_files"].append(path)
        kind = "image" if mime_type.startswith("image/") else "document"
        return CachedMedia(path=path, mime_type=mime_type or "application/octet-stream", kind=kind, display_name=filename or "file")

    class BasePlatformAdapter:
        def __init__(self, config: PlatformConfig, platform: Any):
            self.config = config
            self.platform = platform
            self.name = str(platform)
            self._running = False
            self.connected = False
            self.fatal_error: Optional[tuple[str, str, bool]] = None
            self.handled_events: list[Any] = []

        def _mark_connected(self) -> None:
            self.connected = True

        def _mark_disconnected(self) -> None:
            self.connected = False

        def _wire_plugin_handlers(self, _native: Any = None) -> None:
            pass

        def _set_fatal_error(self, code: str, detail: str, *, retryable: bool = False) -> None:
            self.fatal_error = (code, detail, retryable)

        def prepare_tts_text(self, text: str) -> str:
            return ""  # Exercise adapter's built-in fallback normalizer

        def build_source(self, **kwargs) -> dict[str, Any]:
            return {"platform": self.platform, **kwargs}

        async def handle_message(self, event: Any) -> None:
            self.handled_events.append(event)

    base_mod.BasePlatformAdapter = BasePlatformAdapter  # type: ignore[attr-defined]
    base_mod.ExecApprovalPrompt = ExecApprovalPrompt  # type: ignore[attr-defined]
    base_mod.SendResult = SendResult  # type: ignore[attr-defined]
    base_mod.cache_media_bytes_async = cache_media_bytes_async  # type: ignore[attr-defined]
    base_mod.read_httpx_body_with_limit = read_httpx_body_with_limit  # type: ignore[attr-defined]
    base_mod.describe_proxy_error = lambda _e, _p: None  # type: ignore[attr-defined]
    base_mod.env_proxy_for_redaction = lambda _u: None  # type: ignore[attr-defined]
    sys.modules["gateway.platforms.base"] = base_mod

    # tools.clarify_gateway
    clarify_mod = types.ModuleType("tools.clarify_gateway")
    clarify_mod.get_pending = lambda cid: state["pending_clarifies"].get(cid)  # type: ignore[attr-defined]
    clarify_mod.mark_awaiting_text = lambda cid: state["awaiting_text"].append(cid)  # type: ignore[attr-defined]

    def _resolve_clarify(cid: str, reply: str) -> bool:
        state["pending_clarifies"].pop(cid, None)
        state["resolved_clarifies"].append((cid, reply))
        return True

    clarify_mod.resolve_gateway_clarify = _resolve_clarify  # type: ignore[attr-defined]
    sys.modules["tools.clarify_gateway"] = clarify_mod

    # tools.approval
    approval_mod = types.ModuleType("tools.approval")

    def _resolve_approval(session_key: str, choice: str, request_id: Optional[str]) -> int:
        state["resolved_approvals"].append((session_key, choice, request_id))
        return 1

    approval_mod.resolve_gateway_approval_card = _resolve_approval  # type: ignore[attr-defined]
    sys.modules["tools.approval"] = approval_mod

    return state


STUB_STATE = _install_hermes_stubs_if_needed()


def _load_plugin_package():
    spec = importlib.util.spec_from_file_location(
        "voxloop_hermes_plugin",
        str(PLUGIN_DIR / "__init__.py"),
        submodule_search_locations=[str(PLUGIN_DIR)],
    )
    assert spec is not None and spec.loader is not None
    pkg = importlib.util.module_from_spec(spec)
    pkg.__path__ = [str(PLUGIN_DIR)]
    sys.modules[spec.name] = pkg
    spec.loader.exec_module(pkg)
    return pkg


PLUGIN = _load_plugin_package()
ADAPTER_MOD = sys.modules["voxloop_hermes_plugin.adapter"]
PlatformConfig = sys.modules["gateway.config"].PlatformConfig
ExecApprovalPrompt = sys.modules["gateway.platforms.base"].ExecApprovalPrompt


class _TestableVoxLoopAdapter(ADAPTER_MOD.VoxLoopAdapter):
    def __init__(self, config, transport: httpx.AsyncBaseTransport):
        super().__init__(config)
        self._test_transport = transport

    def _build_http_client(self) -> httpx.AsyncClient:
        return httpx.AsyncClient(transport=self._test_transport, timeout=None)


class VoxLoopFormattingTests(unittest.TestCase):
    def test_markdown_stripping_and_link_extraction(self) -> None:
        raw = (
            "<think>internal reasoning</think>\n"
            "## Deployment Complete\n"
            "- Deployed **api-v2** cleanly.\n"
            "- See [Release Notes](https://example.com/releases/v2) and "
            "https://status.example.com/live.\n"
            "```bash\nkubectl get pods\n```\n"
            "More links: https://a.example.com/1 https://b.example.com/2 "
            "https://c.example.com/3 https://status.example.com/live"
        )
        spoken, links = ADAPTER_MOD.prepare_outbound_payload(raw)

        self.assertNotIn("internal reasoning", spoken)
        self.assertNotIn("kubectl get pods", spoken)
        self.assertNotIn("##", spoken)
        self.assertNotIn("**", spoken)
        self.assertNotIn("https://", spoken)
        self.assertIn("Release Notes", spoken)
        self.assertEqual(len(links), 4)
        self.assertEqual(links[0], {"label": "Release Notes", "url": "https://example.com/releases/v2"})
        self.assertEqual(links[1]["url"], "https://status.example.com/live")

    def test_url_only_message_keeps_nonempty_spoken_text(self) -> None:
        spoken, links = ADAPTER_MOD.prepare_outbound_payload("https://docs.example.com/guide")
        self.assertEqual(len(links), 1)
        self.assertTrue(spoken.strip())
        self.assertNotIn("https://", spoken)

    def test_truncation_respects_sentence_boundary(self) -> None:
        text = "First sentence is short. " + ("Second sentence keeps going " * 40)
        trimmed = ADAPTER_MOD.truncate_spoken_text(text, max_chars=80)
        self.assertLessEqual(len(trimmed), 80)
        self.assertTrue(trimmed.endswith("...") or trimmed.endswith("."))


class VoxLoopConfigAndRegistrationTests(unittest.TestCase):
    def setUp(self) -> None:
        self._saved_env = {
            k: os.environ.get(k)
            for k in (
                "VOXLOOP_SERVER_URL",
                "VOXLOOP_TOKEN",
                "VOXLOOP_PEER",
                "VOXLOOP_VOICE",
                "VOXLOOP_TITLE",
                "VOXLOOP_HOME_CHANNEL",
            )
        }
        for k in self._saved_env:
            os.environ.pop(k, None)

    def tearDown(self) -> None:
        for k, v in self._saved_env.items():
            if v is None:
                os.environ.pop(k, None)
            else:
                os.environ[k] = v

    def test_validate_and_connected_checks(self) -> None:
        empty = PlatformConfig(extra={})
        self.assertFalse(ADAPTER_MOD.validate_config(empty))
        self.assertFalse(ADAPTER_MOD.config_connected(empty))
        self.assertFalse(ADAPTER_MOD.is_connected(empty))

        token_only = PlatformConfig(token="secret", extra={})
        self.assertFalse(ADAPTER_MOD.config_connected(token_only))

        configured = PlatformConfig(extra={"server_url": "https://voice.example.ts.net/"})
        self.assertTrue(ADAPTER_MOD.validate_config(configured))
        self.assertTrue(ADAPTER_MOD.config_connected(configured))
        self.assertTrue(ADAPTER_MOD.is_connected(configured))

        os.environ["VOXLOOP_SERVER_URL"] = "https://voice.example.ts.net"
        self.assertTrue(ADAPTER_MOD.validate_config(empty))
        self.assertFalse(ADAPTER_MOD.config_connected(empty))
        self.assertTrue(ADAPTER_MOD.is_connected(empty))

    def test_env_enablement_and_yaml_bridge(self) -> None:
        self.assertIsNone(ADAPTER_MOD.env_enablement())

        os.environ["VOXLOOP_SERVER_URL"] = "https://voice.example.ts.net/"
        os.environ["VOXLOOP_PEER"] = "hermes-dev"
        os.environ["VOXLOOP_TOKEN"] = "tok-123"
        seeded = ADAPTER_MOD.env_enablement()
        assert seeded is not None
        self.assertEqual(seeded["server_url"], "https://voice.example.ts.net")
        self.assertEqual(seeded["peer"], "hermes-dev")
        self.assertEqual(seeded["token"], "tok-123")
        self.assertEqual(seeded["home_channel"]["chat_id"], "hermes-dev")

        os.environ.pop("VOXLOOP_TITLE", None)
        yaml_seeded = ADAPTER_MOD.apply_yaml_config({}, {"title": "Voice Hermes"})
        self.assertEqual(yaml_seeded, {"title": "Voice Hermes"})
        self.assertEqual(os.environ.get("VOXLOOP_TITLE"), "Voice Hermes")

    def test_register_exposes_platform_entry(self) -> None:
        captured: list[dict[str, Any]] = []

        class _Ctx:
            def register_platform(self, **kwargs: Any) -> None:
                captured.append(kwargs)

        PLUGIN.register(_Ctx())
        self.assertEqual(len(captured), 1)
        entry = captured[0]
        self.assertEqual(entry["name"], "voxloop")
        self.assertTrue(entry["trusted_inbound"])
        self.assertEqual(entry["display_tier"], "minimal")
        self.assertEqual(
            entry["display_overrides"],
            {
                "busy_steer_ack_enabled": False,
                "suppress_warning_notifications": True,
            },
        )
        self.assertEqual(entry["cron_deliver_env_var"], "VOXLOOP_HOME_CHANNEL")
        self.assertTrue(entry["check_fn"]())


class VoxLoopAdapterAsyncTests(unittest.IsolatedAsyncioTestCase):
    async def asyncTearDown(self) -> None:
        for path in list(STUB_STATE["cached_files"]):
            try:
                os.unlink(path)
            except OSError:
                pass
            STUB_STATE["cached_files"].remove(path)
        STUB_STATE["pending_clarifies"].clear()
        STUB_STATE["resolved_clarifies"].clear()
        STUB_STATE["awaiting_text"].clear()
        STUB_STATE["resolved_approvals"].clear()

    async def test_connect_registers_and_polls_dispatch_with_attachment(self) -> None:
        seen_requests: list[tuple[str, str, Optional[str], Any]] = []
        poll_count = 0
        delivered = asyncio.Event()

        def handler(request: httpx.Request) -> httpx.Response:
            nonlocal poll_count
            body = json.loads(request.content.decode()) if request.content else None
            seen_requests.append((request.method, request.url.path, request.headers.get("authorization"), body))

            if request.url.path == "/api/v1/voice/sessions/register":
                return httpx.Response(200, json={"id": "sess-1", "peer": "hermes-box", "listening": True})

            if request.url.path == "/api/v1/voice/sessions/hermes-box/wait":
                poll_count += 1
                if poll_count == 1:
                    return httpx.Response(
                        200,
                        json={
                            "peer": "hermes-box",
                            "timed_out": False,
                            "dispatches": [
                                {
                                    "id": "disp-1",
                                    "peer": "hermes-box",
                                    "text": "Check this screenshot",
                                    "created_at": "2026-12-21T12:00:00Z",
                                    "attachments": [
                                        {
                                            "id": "att-1",
                                            "url": "/api/v1/voice/attachments/att-1",
                                            "mime": "image/png",
                                            "bytes": 8,
                                            "filename": "shot.png",
                                        }
                                    ],
                                },
                                {
                                    # Duplicate ID must be deduplicated
                                    "id": "disp-1",
                                    "peer": "hermes-box",
                                    "text": "Check this screenshot",
                                    "created_at": "2026-12-21T12:00:00Z",
                                },
                            ],
                        },
                    )
                delivered.set()
                return httpx.Response(200, json={"peer": "hermes-box", "timed_out": True, "dispatches": []})

            if request.url.path == "/api/v1/voice/attachments/att-1":
                return httpx.Response(200, content=b"\x89PNG\r\n\x1a\n", headers={"content-type": "image/png"})

            return httpx.Response(404)

        cfg = PlatformConfig(
            enabled=True,
            extra={
                "server_url": "https://voice.example.ts.net",
                "token": "test-secret",
                "peer": "hermes-box",
                "title": "Hermes Box",
            },
        )
        adapter = _TestableVoxLoopAdapter(cfg, httpx.MockTransport(handler))
        ok = await adapter.connect()
        self.assertTrue(ok)
        await asyncio.wait_for(delivered.wait(), timeout=2.0)
        await adapter.disconnect()

        # Session registration happened with Bearer auth and harness=hermes
        reg = seen_requests[0]
        self.assertEqual(reg[0], "POST")
        self.assertEqual(reg[1], "/api/v1/voice/sessions/register")
        self.assertEqual(reg[2], "Bearer test-secret")
        self.assertEqual(reg[3]["harness"], "hermes")
        self.assertTrue(reg[3]["listening"])

        # Exactly one MessageEvent dispatched (duplicate skipped) with attachment cached
        self.assertEqual(len(adapter.handled_events), 1)
        event = adapter.handled_events[0]
        self.assertEqual(event.text, "Check this screenshot")
        self.assertEqual(event.message_id, "disp-1")
        self.assertEqual(len(event.media_urls), 1)
        self.assertEqual(event.media_types, ["image/png"])
        self.assertEqual(event.media_filenames, ["shot.png"])
        self.assertTrue(Path(event.media_urls[0]).is_file())

    async def test_send_posts_notify_with_links_and_voice(self) -> None:
        sent_payloads: list[dict[str, Any]] = []

        def handler(request: httpx.Request) -> httpx.Response:
            if request.url.path == "/api/v1/voice/sessions/register":
                return httpx.Response(200, json={"id": "sess-1", "peer": "hermes-box", "listening": True})
            if request.url.path == "/api/v1/voice/sessions/hermes-box/wait":
                return httpx.Response(200, json={"peer": "hermes-box", "timed_out": True, "dispatches": []})
            if request.url.path == "/api/v1/voice/messages":
                sent_payloads.append(json.loads(request.content.decode()))
                return httpx.Response(200, json={"message": {"id": "msg-42"}})
            return httpx.Response(404)

        cfg = PlatformConfig(
            enabled=True,
            extra={
                "server_url": "https://voice.example.ts.net",
                "peer": "hermes-box",
                "voice": "af_heart",
                "title": "Hermes",
            },
        )
        adapter = _TestableVoxLoopAdapter(cfg, httpx.MockTransport(handler))
        await adapter.connect()
        try:
            result = await adapter.send(
                "hermes-box",
                "Build passed! Check [the dashboard](https://ci.example.com/run/9).",
            )
        finally:
            await adapter.disconnect()

        self.assertTrue(result.success)
        self.assertEqual(result.message_id, "msg-42")
        self.assertEqual(len(sent_payloads), 1)
        payload = sent_payloads[0]
        self.assertEqual(payload["mode"], "notify")
        self.assertEqual(payload["agent_peer"], "hermes-box")
        self.assertEqual(payload["harness"], "hermes")
        self.assertEqual(payload["voice_id"], "af_heart")
        self.assertNotIn("https://", payload["spoken_text"])
        self.assertEqual(
            payload["links"],
            [{"label": "the dashboard", "url": "https://ci.example.com/run/9"}],
        )

    async def test_send_suppresses_interim_and_background_review_notices(self) -> None:
        sent_payloads: list[dict[str, Any]] = []

        def handler(request: httpx.Request) -> httpx.Response:
            if request.url.path == "/api/v1/voice/sessions/register":
                return httpx.Response(200, json={"id": "sess-1", "peer": "hermes-box", "listening": True})
            if request.url.path == "/api/v1/voice/sessions/hermes-box/wait":
                return httpx.Response(200, json={"peer": "hermes-box", "timed_out": True, "dispatches": []})
            if request.url.path == "/api/v1/voice/messages":
                sent_payloads.append(json.loads(request.content.decode()))
                return httpx.Response(200, json={"message": {"id": "msg-99"}})
            return httpx.Response(404)

        cfg = PlatformConfig(
            enabled=True,
            extra={"server_url": "https://voice.example.ts.net", "peer": "hermes-box"},
        )
        adapter = _TestableVoxLoopAdapter(cfg, httpx.MockTransport(handler))
        await adapter.connect()
        try:
            suppressed = await adapter.send(
                "hermes-box",
                "Self-improvement review: Skill 'product-price-monitor' patched",
                metadata={"_interim_send": True},
            )
            final = await adapter.send("hermes-box", "Here is the final answer.")
        finally:
            await adapter.disconnect()

        self.assertTrue(suppressed.success)
        self.assertEqual(suppressed.message_id, "suppressed-interim")
        self.assertTrue(final.success)
        self.assertEqual(final.message_id, "msg-99")
        self.assertEqual(len(sent_payloads), 1)
        self.assertEqual(sent_payloads[0]["spoken_text"], "Here is the final answer.")

    async def test_send_clarify_and_exec_approval_resolve_asynchronously(self) -> None:
        posted_asks: list[dict[str, Any]] = []

        def handler(request: httpx.Request) -> httpx.Response:
            if request.url.path == "/api/v1/voice/sessions/register":
                return httpx.Response(200, json={"id": "s1", "peer": "hermes-box", "listening": True})
            if request.url.path == "/api/v1/voice/sessions/hermes-box/wait":
                return httpx.Response(200, json={"peer": "hermes-box", "timed_out": True, "dispatches": []})
            if request.url.path == "/api/v1/voice/messages":
                body = json.loads(request.content.decode())
                posted_asks.append(body)
                msg_id = f"ask-{len(posted_asks)}"
                return httpx.Response(200, json={"message": {"id": msg_id}})
            if request.url.path == "/api/v1/voice/messages/ask-1/wait":
                return httpx.Response(
                    200, json={"id": "ask-1", "status": "replied", "reply": "Staging", "timed_out": False}
                )
            if request.url.path == "/api/v1/voice/messages/ask-2/wait":
                return httpx.Response(
                    200, json={"id": "ask-2", "status": "replied", "reply": "Allow Once", "timed_out": False}
                )
            return httpx.Response(404)

        cfg = PlatformConfig(
            enabled=True,
            extra={"server_url": "https://voice.example.ts.net", "peer": "hermes-box"},
        )
        adapter = _TestableVoxLoopAdapter(cfg, httpx.MockTransport(handler))
        await adapter.connect()
        try:
            STUB_STATE["pending_clarifies"]["cl-1"] = object()
            res1 = await adapter.send_clarify(
                "hermes-box", "Which environment?", ["Staging", "Production"], "cl-1", "sess-key"
            )
            self.assertTrue(res1.success)
            self.assertEqual(res1.message_id, "ask-1")

            prompt = ExecApprovalPrompt(
                chat_id="hermes-box",
                session_key="sess-key",
                text="Run rm -rf /tmp/demo?",
                actions=[("Allow Once", "once", "primary"), ("Deny", "deny", "danger")],
                command="rm -rf /tmp/demo",
                description="Remove temp dir",
                smart_denied=False,
                request_id="req-9",
            )
            res2 = await adapter._send_exec_approval_prompt(prompt)
            self.assertTrue(res2.success)
            self.assertEqual(res2.message_id, "ask-2")

            # Let background wait tasks complete
            for _ in range(20):
                if STUB_STATE["resolved_clarifies"] and STUB_STATE["resolved_approvals"]:
                    break
                await asyncio.sleep(0.02)
        finally:
            await adapter.disconnect()

        self.assertEqual(posted_asks[0]["mode"], "ask")
        self.assertEqual(posted_asks[0]["choices"], ["Staging", "Production"])
        self.assertEqual(STUB_STATE["resolved_clarifies"], [("cl-1", "Staging")])

        self.assertEqual(posted_asks[1]["mode"], "ask")
        self.assertEqual(posted_asks[1]["choices"], ["Allow Once", "Deny"])
        self.assertEqual(STUB_STATE["resolved_approvals"], [("sess-key", "once", "req-9")])

    async def test_standalone_send_delivers_cron_message(self) -> None:
        captured: list[tuple[str, dict[str, Any]]] = []

        def handler(request: httpx.Request) -> httpx.Response:
            captured.append((request.headers.get("authorization", ""), json.loads(request.content.decode())))
            return httpx.Response(200, json={"message": {"id": "cron-7"}})

        orig_client = ADAPTER_MOD.httpx.AsyncClient
        transport = httpx.MockTransport(handler)
        ADAPTER_MOD.httpx.AsyncClient = lambda *a, **kw: orig_client(transport=transport, **kw)
        try:
            cfg = PlatformConfig(
                extra={
                    "server_url": "https://voice.example.ts.net",
                    "token": "cron-tok",
                    "peer": "hermes-cron",
                }
            )
            result = await ADAPTER_MOD.standalone_send(cfg, "", "**Morning briefing**: all systems green.")
        finally:
            ADAPTER_MOD.httpx.AsyncClient = orig_client

        self.assertTrue(result["success"])
        self.assertEqual(result["message_id"], "cron-7")
        self.assertEqual(result["chat_id"], "hermes-cron")
        self.assertEqual(captured[0][0], "Bearer cron-tok")
        self.assertEqual(captured[0][1]["mode"], "notify")
        self.assertNotIn("**", captured[0][1]["spoken_text"])


if __name__ == "__main__":
    unittest.main()
