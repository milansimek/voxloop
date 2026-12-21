"""VoxLoop Gateway platform adapter for Hermes Agent.

Connects Hermes Agent to a VoxLoop voice server using pure ``httpx.AsyncClient``
(zero extra dependencies beyond Hermes core):

- Registers a routable ``hermes`` session and refreshes it on a 60-second heartbeat.
- Long-polls ``GET /api/v1/voice/sessions/{peer}/wait?timeout=30s`` for inbound
  voice dispatches (downloading any attachments into Hermes's media cache).
- Publishes outbound replies via ``POST /api/v1/voice/messages`` with spoken-friendly
  text normalization and clickable ``links`` cards.
- Renders Hermes ``clarify`` and exec-approval prompts as non-blocking VoxLoop
  ``ask`` cards with tappable choices, resolving them asynchronously when answered.
"""

from __future__ import annotations

import asyncio
import logging
import re
import socket
import time
import uuid
from datetime import UTC, datetime
from typing import Any, Callable, Optional
from urllib.parse import quote, urlparse

try:
    import httpx

    HTTPX_AVAILABLE = True
except ImportError:
    HTTPX_AVAILABLE = False
    httpx = None  # type: ignore[assignment]

from gateway.config import Platform, PlatformConfig
from gateway.platforms._shared import (
    apply_yaml_bridge,
    env_is_connected,
    extra_or_secret,
    get_scoped_secret,
    seed_extra_from_env,
    send_error,
)
from gateway.platforms.base import (
    BasePlatformAdapter,
    ExecApprovalPrompt,
    SendResult,
    cache_media_bytes_async,
    describe_proxy_error,
    env_proxy_for_redaction,
    read_httpx_body_with_limit,
)
from gateway.platforms.event import MessageEvent, MessageType
from gateway.platforms.helpers import MessageDeduplicator

logger = logging.getLogger(__name__)

API_PREFIX = "/api/v1/voice"
DEFAULT_TITLE = "Hermes"
POLL_TIMEOUT_SECS = 30
POLL_HTTP_GRACE_SECS = 15.0
HEARTBEAT_INTERVAL_SECS = 60.0
REGISTER_CONNECT_TIMEOUT_SECS = 5.0
REGISTER_READ_TIMEOUT_SECS = 10.0
SEND_TIMEOUT_SECS = 30.0
ATTACHMENT_TIMEOUT_SECS = 60.0
ASK_WAIT_MAX_SECONDS = 900.0
MAX_SPOKEN_CHARS = 1600
MAX_EXTRACTED_LINKS = 4
MAX_LINK_LABEL_CHARS = 80
DEDUP_WINDOW_SECONDS = 300
DEDUP_MAX_SIZE = 1000
RECONNECT_BACKOFF_SECS = (1.0, 2.0, 4.0, 8.0, 15.0)

_THINK_BLOCK_RE = re.compile(r"<think[\s>].*?</think>", re.DOTALL | re.IGNORECASE)
_CODE_FENCE_RE = re.compile(r"```[^\n]*\n.*?```", re.DOTALL)
_MD_LINK_RE = re.compile(r"\[([^\]]+)\]\((https?://[^\s)]+)\)")
_BARE_URL_RE = re.compile(r"https?://[^\s<>\"'`]+")
_TRAILING_URL_PUNCT = ".,;:!?)]}>\"'"
_INLINE_CODE_RE = re.compile(r"`([^`]+)`")
_HEADING_RE = re.compile(r"(?m)^\s{0,3}#{1,6}\s+")
_BULLET_RE = re.compile(r"(?m)^\s*(?:[-*+•]|\d+[.)])\s+")
_BLOCKQUOTE_RE = re.compile(r"(?m)^\s*>\s*")
_HRULE_RE = re.compile(r"(?m)^\s*(?:---+|\*\*\*+|___+)\s*$")
_TABLE_SEP_RE = re.compile(r"(?m)^\s*\|?[\s:-]+\|[\s|:-]*$")
_EMPHASIS_RE = re.compile(r"(\*\*|__|\*|_|~~)")
_MULTI_SPACE_RE = re.compile(r"[ \t]{2,}")
_MULTI_NEWLINE_RE = re.compile(r"\n{2,}")

_YAML_BRIDGE_SPEC = (
    ("server_url", "VOXLOOP_SERVER_URL", "str"),
    ("token", "VOXLOOP_TOKEN", "str"),
    ("peer", "VOXLOOP_PEER", "str"),
    ("voice", "VOXLOOP_VOICE", "str"),
    ("title", "VOXLOOP_TITLE", "str"),
    ("home_channel", "VOXLOOP_HOME_CHANNEL", "str"),
)

_ENV_CONNECTED = env_is_connected("VOXLOOP_SERVER_URL")

_APPROVAL_SPOKEN_ALIASES = {
    "once": "once",
    "yes": "once",
    "approve": "once",
    "allow": "once",
    "allow once": "once",
    "approve once": "once",
    "run": "once",
    "ok": "once",
    "okay": "once",
    "session": "session",
    "this session": "session",
    "allow session": "session",
    "approve session": "session",
    "always": "always",
    "allow always": "always",
    "always allow": "always",
    "permanent": "always",
    "deny": "deny",
    "no": "deny",
    "cancel": "deny",
    "reject": "deny",
    "stop": "deny",
    "block": "deny",
}


class _FatalPollError(Exception):
    """Unrecoverable server error (e.g. 401/403 authentication failure)."""


def default_peer_name() -> str:
    """Default VoxLoop peer identifier for this host (``hermes-<hostname>``)."""
    raw_host = (socket.gethostname() or "agent").strip().lower()
    cleaned = re.sub(r"[^a-z0-9._-]+", "-", raw_host).strip("-") or "agent"
    return f"hermes-{cleaned}"


def _normalize_server_url(raw: str) -> str:
    return (raw or "").strip().rstrip("/")


def _auth_headers(token: str) -> dict[str, str]:
    tok = (token or "").strip()
    if not tok:
        return {}
    return {"Authorization": f"Bearer {tok}"}


def _clamp_label(text: str) -> str:
    clean = re.sub(r"\s+", " ", (text or "").strip())
    if len(clean) <= MAX_LINK_LABEL_CHARS:
        return clean
    return clean[: MAX_LINK_LABEL_CHARS - 1].rstrip() + "…"


def _derive_url_label(url: str) -> str:
    parsed = urlparse(url)
    host = (parsed.hostname or "").removeprefix("www.")
    path = parsed.path.strip("/")
    if host and path:
        first_seg = path.split("/", 1)[0]
        if len(first_seg) <= 32:
            return _clamp_label(f"{host}/{first_seg}")
    return _clamp_label(host or url)


def extract_links(content: str, *, max_links: int = MAX_EXTRACTED_LINKS) -> tuple[str, list[dict[str, str]]]:
    """Extract up to *max_links* HTTP(S) URLs into VoxLoop link dicts and strip URLs from text."""
    if not content:
        return "", []

    links: list[dict[str, str]] = []
    seen_urls: set[str] = set()

    def _add_link(label: str, url: str) -> None:
        clean_url = url.strip()
        if not clean_url or clean_url in seen_urls or len(links) >= max_links:
            return
        seen_urls.add(clean_url)
        final_label = _clamp_label(label) or _derive_url_label(clean_url)
        links.append({"label": final_label, "url": clean_url})

    def _replace_md_link(match: re.Match) -> str:
        label = match.group(1).strip()
        url = match.group(2).rstrip(_TRAILING_URL_PUNCT)
        _add_link(label, url)
        return label

    text = _MD_LINK_RE.sub(_replace_md_link, content)

    def _replace_bare_url(match: re.Match) -> str:
        raw = match.group(0)
        url = raw.rstrip(_TRAILING_URL_PUNCT)
        trailing = raw[len(url):]
        if url:
            _add_link("", url)
        return trailing

    text = _BARE_URL_RE.sub(_replace_bare_url, text)
    return text, links


def _strip_markdown_fallback(text: str) -> str:
    """Lightweight regex markdown stripper used when Hermes's TTS normalizer is unavailable."""
    cleaned = _THINK_BLOCK_RE.sub(" ", text)
    cleaned = _CODE_FENCE_RE.sub(" ", cleaned)
    cleaned = _HRULE_RE.sub(" ", cleaned)
    cleaned = _TABLE_SEP_RE.sub(" ", cleaned)
    cleaned = _HEADING_RE.sub("", cleaned)
    cleaned = _BULLET_RE.sub("", cleaned)
    cleaned = _BLOCKQUOTE_RE.sub("", cleaned)
    cleaned = _INLINE_CODE_RE.sub(r"\1", cleaned)
    cleaned = _EMPHASIS_RE.sub("", cleaned)
    cleaned = cleaned.replace("|", ", ")
    cleaned = _MULTI_NEWLINE_RE.sub(". ", cleaned)
    cleaned = cleaned.replace("\n", " ")
    cleaned = _MULTI_SPACE_RE.sub(" ", cleaned)
    return cleaned.strip(" ,;")


def truncate_spoken_text(text: str, max_chars: int = MAX_SPOKEN_CHARS) -> str:
    """Trim *text* to at most *max_chars* on a clean sentence or word boundary."""
    if len(text) <= max_chars:
        return text
    budget = max(1, max_chars - 3)
    candidate = text[:budget].rstrip()
    # Prefer ending on a sentence boundary in the back half of the budget.
    sentence_cut = max(candidate.rfind(". "), candidate.rfind("! "), candidate.rfind("? "))
    if sentence_cut >= budget // 2:
        return candidate[: sentence_cut + 1].rstrip()
    word_cut = candidate.rfind(" ")
    if word_cut >= budget // 2:
        candidate = candidate[:word_cut].rstrip(" ,;:-")
    return candidate + "..."


def prepare_outbound_payload(
    content: str,
    *,
    normalizer: Optional[Callable[[str], str]] = None,
    max_chars: int = MAX_SPOKEN_CHARS,
) -> tuple[str, list[dict[str, str]]]:
    """Turn raw agent markdown into ``(spoken_text, links)`` suitable for VoxLoop TTS."""
    raw = content or ""
    had_code_fence = bool(_CODE_FENCE_RE.search(raw))
    text_no_links, links = extract_links(raw, max_links=MAX_EXTRACTED_LINKS)
    text_no_fences = _CODE_FENCE_RE.sub(" ", _THINK_BLOCK_RE.sub(" ", text_no_links))

    spoken = ""
    if normalizer is not None:
        try:
            spoken = (normalizer(text_no_fences) or "").strip()
        except Exception:
            spoken = ""
    if not spoken:
        spoken = _strip_markdown_fallback(text_no_fences)

    spoken = _MULTI_SPACE_RE.sub(" ", spoken.replace("\n", " ")).strip()
    if not spoken:
        if links:
            spoken = "I sent you a link." if len(links) == 1 else f"I sent you {len(links)} links."
        elif had_code_fence:
            spoken = "Done. I shared a code snippet."
        else:
            spoken = "Done."

    return truncate_spoken_text(spoken, max_chars=max_chars), links


def _resolve_approval_choice(reply_text: str, label_map: dict[str, str], allowed: set[str]) -> str:
    """Map a tapped choice label or spoken reply to an allowed Hermes approval action."""
    norm = re.sub(r"[^a-z0-9 ]+", " ", (reply_text or "").strip().lower())
    norm = _MULTI_SPACE_RE.sub(" ", norm).strip()
    if norm in label_map and label_map[norm] in allowed:
        return label_map[norm]
    if norm in _APPROVAL_SPOKEN_ALIASES and _APPROVAL_SPOKEN_ALIASES[norm] in allowed:
        return _APPROVAL_SPOKEN_ALIASES[norm]
    # Check whole-word matches in spoken sentences (e.g. "yeah allow once please").
    for phrase, action in sorted(_APPROVAL_SPOKEN_ALIASES.items(), key=lambda kv: -len(kv[0])):
        if action in allowed and re.search(rf"\b{re.escape(phrase)}\b", norm):
            return action
    return "deny"


def _parse_iso_timestamp(raw: Any) -> datetime:
    if isinstance(raw, str) and raw.strip():
        try:
            return datetime.fromisoformat(raw.strip().replace("Z", "+00:00"))
        except ValueError:
            pass
    return datetime.now(tz=UTC)


def _message_id_from_response(resp: Any) -> str:
    try:
        data = resp.json()
        if isinstance(data, dict):
            msg = data.get("message")
            if isinstance(msg, dict) and msg.get("id"):
                return str(msg["id"])
            if data.get("id"):
                return str(data["id"])
    except Exception:
        pass
    return uuid.uuid4().hex[:12]


def _resolve_server_url(extra: dict[str, Any]) -> str:
    return _normalize_server_url(extra_or_secret(extra, "server_url", "VOXLOOP_SERVER_URL"))


# -- Plugin registration callbacks -------------------------------------------


def check_requirements() -> bool:
    """Passive dependency probe: True when ``httpx`` is importable."""
    return HTTPX_AVAILABLE


def validate_config(config: Any) -> bool:
    """True when a VoxLoop server URL is configured via YAML ``extra`` or env."""
    extra = getattr(config, "extra", {}) or {}
    return bool(_resolve_server_url(extra))


def config_connected(config: Any) -> bool:
    """Connected check from merged ``PlatformConfig`` alone (no env fallback)."""
    extra = getattr(config, "extra", {}) or {}
    return bool(_normalize_server_url(str(extra.get("server_url") or "")))


def is_connected(config: Any) -> bool:
    """Connected check for setup/status UIs (merged config or profile-scoped env)."""
    if config_connected(config):
        return True
    return _ENV_CONNECTED(config)


def apply_yaml_config(_yaml_cfg: dict, platform_cfg: dict) -> Optional[dict]:
    """Bridge ``platforms.voxloop.*`` YAML keys into profile-safe env and ``extra``."""
    return apply_yaml_bridge(platform_cfg, _YAML_BRIDGE_SPEC)


def env_enablement() -> Optional[dict]:
    """Seed ``PlatformConfig.extra`` from profile-scoped env when ``VOXLOOP_SERVER_URL`` is set."""
    server_url = _normalize_server_url(str(get_scoped_secret("VOXLOOP_SERVER_URL", "") or ""))
    if not server_url:
        return None
    peer = str(get_scoped_secret("VOXLOOP_PEER", "") or "").strip() or default_peer_name()
    seed = seed_extra_from_env(
        (
            ("VOXLOOP_SERVER_URL", "server_url", _normalize_server_url),
            ("VOXLOOP_TOKEN", "token", None),
            ("VOXLOOP_PEER", "peer", None),
            ("VOXLOOP_VOICE", "voice", None),
            ("VOXLOOP_TITLE", "title", None),
        ),
        home_env="VOXLOOP_HOME_CHANNEL",
        home_default=peer,
    )
    return {"server_url": server_url, "peer": peer, **seed}


# -- Adapter implementation --------------------------------------------------


class VoxLoopAdapter(BasePlatformAdapter):
    """Hermes Gateway platform adapter for VoxLoop voice servers."""

    MAX_MESSAGE_LENGTH = MAX_SPOKEN_CHARS
    serial_receive_loop = True

    def __init__(self, config: PlatformConfig):
        super().__init__(config=config, platform=Platform("voxloop"))
        extra = config.extra or {}
        self._server_url: str = _resolve_server_url(extra)
        self._token: str = extra_or_secret(extra, "token", "VOXLOOP_TOKEN")
        self._peer: str = extra_or_secret(extra, "peer", "VOXLOOP_PEER") or default_peer_name()
        self._voice: str = extra_or_secret(extra, "voice", "VOXLOOP_VOICE")
        self._title: str = extra_or_secret(extra, "title", "VOXLOOP_TITLE") or DEFAULT_TITLE
        self._host: str = socket.gethostname() or "localhost"
        self._chat_id: str = self._peer

        self._http_client: Optional[httpx.AsyncClient] = None
        self._poll_task: Optional[asyncio.Task] = None
        self._heartbeat_task: Optional[asyncio.Task] = None
        self._ask_tasks: dict[str, asyncio.Task] = {}
        self._clarify_msg_ids: dict[str, str] = {}
        self._dedup = MessageDeduplicator(max_size=DEDUP_MAX_SIZE, ttl_seconds=DEDUP_WINDOW_SECONDS)

    def _endpoint(self, suffix: str) -> str:
        return f"{self._server_url}{API_PREFIX}{suffix}"

    def _build_http_client(self) -> httpx.AsyncClient:
        """Create the shared ``httpx.AsyncClient`` (overridable in tests)."""
        return httpx.AsyncClient(timeout=None)

    def _headers(self) -> dict[str, str]:
        return _auth_headers(self._token)

    def _session_payload(self, *, listening: bool = True) -> dict[str, Any]:
        return {
            "peer": self._peer,
            "harness": "hermes",
            "host": self._host,
            "project": "hermes",
            "title": self._title,
            "listening": listening,
        }

    # -- Connection lifecycle ------------------------------------------------

    async def connect(self, *, is_reconnect: bool = False) -> bool:
        """Register this Hermes session on VoxLoop and start dispatch + heartbeat loops."""
        if not HTTPX_AVAILABLE:
            logger.warning("[%s] httpx not installed. Run: pip install httpx", self.name)
            return False
        if not self._server_url:
            logger.warning("[%s] VOXLOOP_SERVER_URL not configured", self.name)
            return False

        try:
            self._http_client = self._build_http_client()
            registered = await self._register_session()
            if registered is not True:
                await self._http_client.aclose()
                self._http_client = None
                return False

            self._running = True
            self._poll_task = asyncio.create_task(self._poll_loop(), name=f"voxloop-poll-{self._peer}")
            self._heartbeat_task = asyncio.create_task(
                self._heartbeat_loop(), name=f"voxloop-heartbeat-{self._peer}"
            )
            self._mark_connected()
            logger.info(
                "[%s] Connected to %s as peer '%s' (%s)",
                self.name,
                self._server_url,
                self._peer,
                self._title,
            )
            self._wire_plugin_handlers(None)
            return True
        except Exception as exc:
            logger.error("[%s] Failed to connect: %s", self.name, exc)
            if self._http_client is not None:
                await self._http_client.aclose()
                self._http_client = None
            return False

    async def _register_session(self) -> Optional[bool]:
        """POST ``/sessions/register``.

        Returns ``True`` on 2xx, ``False`` on fatal auth error (401/403), or
        ``None`` on transient transport/5xx error (allowing startup to proceed
        and retry on the heartbeat/poll loops).
        """
        if self._http_client is None:
            return False
        url = self._endpoint("/sessions/register")
        reg_timeout = httpx.Timeout(
            connect=REGISTER_CONNECT_TIMEOUT_SECS,
            read=REGISTER_READ_TIMEOUT_SECS,
            write=REGISTER_READ_TIMEOUT_SECS,
            pool=REGISTER_CONNECT_TIMEOUT_SECS,
        )
        try:
            resp = await self._http_client.post(
                url,
                json=self._session_payload(listening=True),
                headers=self._headers(),
                timeout=reg_timeout,
            )
            if resp.status_code in (401, 403):
                detail = f"VoxLoop server rejected auth ({resp.status_code}). Check VOXLOOP_TOKEN."
                logger.error("[%s] %s", self.name, detail)
                self._set_fatal_error("voxloop_unauthorized", detail, retryable=False)
                return False
            if resp.status_code >= 300:
                logger.warning(
                    "[%s] Session registration returned HTTP %d: %s",
                    self.name,
                    resp.status_code,
                    resp.text[:200],
                )
                return None
            return True
        except Exception as exc:
            logger.warning("[%s] Session registration error (will retry): %s", self.name, exc)
            return None

    async def _heartbeat_loop(self) -> None:
        """Refresh the VoxLoop session registration every 60 seconds."""
        while self._running:
            try:
                await asyncio.sleep(HEARTBEAT_INTERVAL_SECS)
            except asyncio.CancelledError:
                return
            if not self._running:
                return
            result = await self._register_session()
            if result is False:
                self._running = False
                return

    async def _poll_loop(self) -> None:
        """Long-poll ``/sessions/{peer}/wait`` for inbound dispatches."""
        backoff_idx = 0
        encoded_peer = quote(self._peer, safe="")
        url = self._endpoint(f"/sessions/{encoded_peer}/wait")

        while self._running:
            started = time.monotonic()
            try:
                had_dispatches = await self._poll_once(url)
                backoff_idx = 0
                # Guard against busy-spinning if the server/proxy returns empty immediately.
                if not had_dispatches and (time.monotonic() - started) < 0.05:
                    await asyncio.sleep(0.05)
            except asyncio.CancelledError:
                return
            except _FatalPollError:
                self._running = False
                return
            except Exception as exc:
                if not self._running:
                    return
                delay = RECONNECT_BACKOFF_SECS[min(backoff_idx, len(RECONNECT_BACKOFF_SECS) - 1)]
                logger.warning("[%s] Dispatch poll error (%s); retrying in %.0fs", self.name, exc, delay)
                try:
                    await asyncio.sleep(delay)
                except asyncio.CancelledError:
                    return
                backoff_idx += 1

    async def _poll_once(self, url: str) -> bool:
        if self._http_client is None:
            raise RuntimeError("HTTP client not initialized")
        timeout = httpx.Timeout(
            connect=15.0,
            read=POLL_TIMEOUT_SECS + POLL_HTTP_GRACE_SECS,
            write=15.0,
            pool=15.0,
        )
        resp = await self._http_client.get(
            url,
            params={"timeout": f"{POLL_TIMEOUT_SECS}s"},
            headers=self._headers(),
            timeout=timeout,
        )
        if resp.status_code in (401, 403):
            detail = f"VoxLoop server rejected auth ({resp.status_code}). Check VOXLOOP_TOKEN."
            logger.error("[%s] %s — stopping poll loop.", self.name, detail)
            self._set_fatal_error("voxloop_unauthorized", detail, retryable=False)
            raise _FatalPollError(detail)
        resp.raise_for_status()
        payload = resp.json()
        dispatches = payload.get("dispatches") if isinstance(payload, dict) else None
        if not dispatches:
            return False
        for disp in dispatches:
            if not self._running:
                return True
            if isinstance(disp, dict):
                await self._on_dispatch(disp)
        return True

    async def disconnect(self) -> None:
        """Stop polling, heartbeat, and pending ask-watcher tasks and close HTTP resources."""
        self._running = False
        self._mark_disconnected()

        tasks: list[asyncio.Task] = []
        for attr in ("_poll_task", "_heartbeat_task"):
            task = getattr(self, attr, None)
            if task is not None:
                tasks.append(task)
                setattr(self, attr, None)
        tasks.extend(self._ask_tasks.values())
        self._ask_tasks.clear()
        self._clarify_msg_ids.clear()

        for task in tasks:
            task.cancel()
        for task in tasks:
            try:
                await task
            except asyncio.CancelledError:
                pass
            except Exception:
                pass

        if self._http_client is not None:
            await self._http_client.aclose()
            self._http_client = None

        self._dedup.clear()
        logger.info("[%s] Disconnected", self.name)

    # -- Inbound dispatch processing -----------------------------------------

    def _safe_attachment_url(self, att: dict[str, Any]) -> Optional[str]:
        """Resolve an attachment path on the configured VoxLoop server (never leak auth cross-origin)."""
        raw_url = str(att.get("url") or "").strip()
        att_id = str(att.get("id") or "").strip()
        if raw_url.startswith("/"):
            return f"{self._server_url}{raw_url}"
        if raw_url.startswith(("http://", "https://")):
            base = urlparse(self._server_url)
            target = urlparse(raw_url)
            if (target.scheme, target.netloc) == (base.scheme, base.netloc):
                return raw_url
        if att_id:
            return self._endpoint(f"/attachments/{quote(att_id, safe='')}")
        return None

    async def _download_attachments(
        self, attachments: list[Any]
    ) -> tuple[list[str], list[str], list[str], Optional[str]]:
        """Download VoxLoop attachments into Hermes's media cache."""
        media_urls: list[str] = []
        media_types: list[str] = []
        media_filenames: list[str] = []
        first_kind: Optional[str] = None

        if not attachments or self._http_client is None:
            return media_urls, media_types, media_filenames, first_kind

        for att in attachments:
            if not isinstance(att, dict):
                continue
            url = self._safe_attachment_url(att)
            if not url:
                continue
            mime = str(att.get("mime") or "").strip()
            filename = str(att.get("filename") or "").strip()
            try:
                async with self._http_client.stream(
                    "GET", url, headers=self._headers(), timeout=ATTACHMENT_TIMEOUT_SECS
                ) as resp:
                    resp.raise_for_status()
                    data = await read_httpx_body_with_limit(resp, media_type=mime or "attachment")
                    if not mime:
                        mime = (resp.headers.get("content-type") or "").split(";", 1)[0].strip()
                cached = await cache_media_bytes_async(data, filename=filename, mime_type=mime)
                if cached is None:
                    logger.warning("[%s] Skipping invalid attachment %s", self.name, att.get("id"))
                    continue
                media_urls.append(cached.path)
                media_types.append(cached.mime_type)
                media_filenames.append(filename or cached.display_name)
                if first_kind is None:
                    first_kind = cached.kind
            except Exception as exc:
                logger.warning("[%s] Failed to download attachment %s: %s", self.name, att.get("id"), exc)

        return media_urls, media_types, media_filenames, first_kind

    async def _on_dispatch(self, dispatch: dict[str, Any]) -> None:
        """Normalize an inbound VoxLoop dispatch into a Hermes ``MessageEvent``."""
        disp_id = str(dispatch.get("id") or uuid.uuid4().hex)
        if self._dedup.is_duplicate(disp_id):
            logger.debug("[%s] Duplicate dispatch %s, skipping", self.name, disp_id)
            return

        text = str(dispatch.get("text") or "").strip()
        raw_attachments = dispatch.get("attachments") or []
        media_urls, media_types, media_filenames, first_kind = await self._download_attachments(
            raw_attachments if isinstance(raw_attachments, list) else []
        )
        if not text and not media_urls:
            logger.debug("[%s] Empty dispatch %s, skipping", self.name, disp_id)
            return

        msg_type = {
            "image": MessageType.PHOTO,
            "audio": MessageType.AUDIO,
            "video": MessageType.VIDEO,
            "document": MessageType.DOCUMENT,
        }.get(first_kind or "", MessageType.TEXT)

        source = self.build_source(
            chat_id=self._chat_id,
            chat_name=self._title,
            chat_type="dm",
            user_id="owner",
            user_name="Owner",
            message_id=disp_id,
        )
        event = MessageEvent(
            text=text,
            message_type=msg_type,
            source=source,
            message_id=disp_id,
            raw_message=dispatch,
            timestamp=_parse_iso_timestamp(dispatch.get("created_at")),
            media_urls=media_urls,
            media_types=media_types,
            media_filenames=media_filenames,
        )
        logger.debug("[%s] Inbound dispatch %s: %s", self.name, disp_id, text[:80])
        await self.handle_message(event)

    # -- Outbound messaging --------------------------------------------------

    def format_message(self, content: str) -> str:
        """Convert agent markdown into clean spoken text for VoxLoop TTS."""
        spoken, _ = prepare_outbound_payload(content, normalizer=self.prepare_tts_text)
        return spoken

    async def _post_voice_message(
        self,
        *,
        mode: str,
        spoken_text: str,
        links: Optional[list[dict[str, str]]] = None,
        choices: Optional[list[str]] = None,
        peer_override: Optional[str] = None,
    ) -> SendResult:
        if self._http_client is None:
            return SendResult(success=False, error="HTTP client not initialized")

        payload: dict[str, Any] = {
            "mode": mode,
            "agent_peer": (peer_override or self._peer).strip() or self._peer,
            "harness": "hermes",
            "host": self._host,
            "project": "hermes",
            "session_title": self._title,
            "spoken_text": spoken_text,
        }
        if self._voice:
            payload["voice_id"] = self._voice
        if choices:
            payload["choices"] = choices
        if links:
            payload["links"] = links

        try:
            resp = await self._http_client.post(
                self._endpoint("/messages"),
                json=payload,
                headers=self._headers(),
                timeout=SEND_TIMEOUT_SECS,
            )
            if resp.status_code < 300:
                return SendResult(success=True, message_id=_message_id_from_response(resp))
            body = resp.text[:200]
            logger.warning("[%s] Send failed HTTP %d: %s", self.name, resp.status_code, body)
            return SendResult(success=False, error=f"HTTP {resp.status_code}: {body}")
        except httpx.TimeoutException:
            return SendResult(success=False, error="Timeout sending message to VoxLoop")
        except Exception as exc:
            logger.error("[%s] Send error: %s", self.name, exc)
            return SendResult(success=False, error=str(exc))

    async def send(
        self,
        chat_id: str,
        content: str,
        reply_to: Optional[str] = None,
        metadata: Optional[dict[str, Any]] = None,
    ) -> SendResult:
        """Send a spoken reply (``mode: "notify"``) to VoxLoop with extracted link cards."""
        if isinstance(metadata, dict) and metadata.get("_interim_send"):
            logger.debug("[%s] Suppressing interim/background status message", self.name)
            return SendResult(success=True, message_id="suppressed-interim")
        spoken, links = prepare_outbound_payload(content, normalizer=self.prepare_tts_text)
        target_peer = (chat_id or "").strip() or self._peer
        return await self._post_voice_message(
            mode="notify",
            spoken_text=spoken,
            links=links,
            peer_override=target_peer,
        )

    # -- Interactive Ask cards (clarify + exec approval) ---------------------

    async def _dismiss_message(self, msg_id: str) -> None:
        if self._http_client is None or not msg_id:
            return
        try:
            await self._http_client.post(
                self._endpoint(f"/messages/{quote(msg_id, safe='')}/dismiss"),
                headers=self._headers(),
                timeout=10.0,
            )
        except Exception:
            pass

    async def _wait_for_message_reply(
        self,
        msg_id: str,
        *,
        still_pending: Optional[Callable[[], bool]] = None,
    ) -> Optional[str]:
        """Long-poll ``/messages/{id}/wait`` until replied, dismissed/expired, or no longer pending."""
        if self._http_client is None:
            return None
        url = self._endpoint(f"/messages/{quote(msg_id, safe='')}/wait")
        elapsed = 0.0
        backoff = 1.0

        while self._running and elapsed < ASK_WAIT_MAX_SECONDS:
            if still_pending is not None and not still_pending():
                await self._dismiss_message(msg_id)
                return None
            started = time.monotonic()
            try:
                timeout = httpx.Timeout(
                    connect=15.0,
                    read=POLL_TIMEOUT_SECS + POLL_HTTP_GRACE_SECS,
                    write=15.0,
                    pool=15.0,
                )
                resp = await self._http_client.get(
                    url,
                    params={"timeout": f"{POLL_TIMEOUT_SECS}s"},
                    headers=self._headers(),
                    timeout=timeout,
                )
                if resp.status_code in (401, 403, 404):
                    return None
                resp.raise_for_status()
                data = resp.json()
                backoff = 1.0
                status = str(data.get("status") or "").lower()
                if status == "replied":
                    return str(data.get("reply") or "").strip()
                if status in ("dismissed", "expired"):
                    return None
                if (time.monotonic() - started) < 0.05:
                    await asyncio.sleep(0.05)
                elapsed += POLL_TIMEOUT_SECS
            except asyncio.CancelledError:
                raise
            except Exception as exc:
                logger.warning("[%s] Ask wait error for %s: %s", self.name, msg_id, exc)
                await asyncio.sleep(backoff)
                elapsed += backoff
                backoff = min(backoff * 2.0, 15.0)
        return None

    async def send_clarify(
        self,
        chat_id: str,
        question: str,
        choices: Optional[list],
        clarify_id: str,
        session_key: str,
        metadata: Optional[dict[str, Any]] = None,
    ) -> SendResult:
        """Send a non-blocking VoxLoop ``ask`` card for a Hermes ``clarify`` prompt."""
        spoken, links = prepare_outbound_payload(question, normalizer=self.prepare_tts_text)
        choice_labels = [str(c).strip() for c in (choices or []) if str(c).strip()]
        if not choice_labels:
            from tools.clarify_gateway import mark_awaiting_text

            mark_awaiting_text(clarify_id)

        result = await self._post_voice_message(
            mode="ask",
            spoken_text=spoken,
            links=links,
            choices=choice_labels,
            peer_override=(chat_id or "").strip() or self._peer,
        )
        if result.success and result.message_id:
            self._clarify_msg_ids[clarify_id] = result.message_id
            task = asyncio.create_task(
                self._watch_clarify_ask(result.message_id, clarify_id),
                name=f"voxloop-clarify-{clarify_id}",
            )
            self._ask_tasks[clarify_id] = task
        return result

    async def _watch_clarify_ask(self, msg_id: str, clarify_id: str) -> None:
        from tools.clarify_gateway import get_pending, resolve_gateway_clarify

        try:
            reply = await self._wait_for_message_reply(
                msg_id, still_pending=lambda: get_pending(clarify_id) is not None
            )
            if reply is not None:
                resolve_gateway_clarify(clarify_id, reply)
        except asyncio.CancelledError:
            return
        finally:
            self._ask_tasks.pop(clarify_id, None)
            self._clarify_msg_ids.pop(clarify_id, None)

    async def retire_clarify_card(self, clarify_id: str, notice: str = "") -> None:
        """Dismiss the VoxLoop Ask card when clarify ends without a card reply."""
        task = self._ask_tasks.pop(clarify_id, None)
        if task is not None and not task.done():
            task.cancel()
        msg_id = self._clarify_msg_ids.pop(clarify_id, None)
        if msg_id:
            await self._dismiss_message(msg_id)

    async def _send_exec_approval_prompt(self, prompt: ExecApprovalPrompt) -> SendResult:
        """Render a Hermes exec-approval request as a non-blocking VoxLoop ``ask`` card."""
        spoken, links = prepare_outbound_payload(prompt.text, normalizer=self.prepare_tts_text)
        choice_labels = [label for label, _, _ in prompt.actions]
        label_map = {
            re.sub(r"[^a-z0-9 ]+", " ", label.strip().lower()).strip(): choice
            for label, choice, _ in prompt.actions
        }
        allowed = {choice for _, choice, _ in prompt.actions}

        result = await self._post_voice_message(
            mode="ask",
            spoken_text=spoken,
            links=links,
            choices=choice_labels,
            peer_override=(prompt.chat_id or "").strip() or self._peer,
        )
        if result.success and result.message_id:
            task_key = f"approval:{prompt.request_id or result.message_id}"
            task = asyncio.create_task(
                self._watch_approval_ask(result.message_id, prompt, label_map, allowed, task_key),
                name=f"voxloop-{task_key}",
            )
            self._ask_tasks[task_key] = task
        return result

    async def _watch_approval_ask(
        self,
        msg_id: str,
        prompt: ExecApprovalPrompt,
        label_map: dict[str, str],
        allowed: set[str],
        task_key: str,
    ) -> None:
        from tools.approval import resolve_gateway_approval_card

        try:
            reply = await self._wait_for_message_reply(msg_id)
            if reply is not None:
                choice = _resolve_approval_choice(reply, label_map, allowed)
                resolve_gateway_approval_card(prompt.session_key, choice, prompt.request_id)
        except asyncio.CancelledError:
            return
        finally:
            self._ask_tasks.pop(task_key, None)

    async def get_chat_info(self, chat_id: str) -> dict[str, Any]:
        return {"name": self._title, "type": "dm"}


# -- Out-of-process cron / send_message sender -------------------------------


async def standalone_send(
    pconfig: Any,
    chat_id: str,
    message: str,
    *,
    thread_id: Optional[str] = None,
    media_files: Optional[list[str]] = None,
    force_document: bool = False,
) -> dict[str, Any]:
    """Out-of-process VoxLoop voice delivery for cron jobs and ``send_message``."""
    if not HTTPX_AVAILABLE:
        return send_error("voxloop standalone send: httpx not installed")

    extra = getattr(pconfig, "extra", {}) or {}
    server_url = _resolve_server_url(extra)
    if not server_url:
        return send_error("voxloop standalone send: VOXLOOP_SERVER_URL not configured")

    token = extra_or_secret(extra, "token", "VOXLOOP_TOKEN")
    peer = (
        (chat_id or "").strip()
        or extra_or_secret(extra, "peer", "VOXLOOP_PEER")
        or default_peer_name()
    )
    voice = extra_or_secret(extra, "voice", "VOXLOOP_VOICE")
    title = extra_or_secret(extra, "title", "VOXLOOP_TITLE") or DEFAULT_TITLE
    spoken, links = prepare_outbound_payload(message)

    payload: dict[str, Any] = {
        "mode": "notify",
        "agent_peer": peer,
        "harness": "hermes",
        "host": socket.gethostname() or "localhost",
        "project": "hermes",
        "session_title": title,
        "spoken_text": spoken,
    }
    if voice:
        payload["voice_id"] = voice
    if links:
        payload["links"] = links

    try:
        async with httpx.AsyncClient(timeout=SEND_TIMEOUT_SECS) as client:
            resp = await client.post(
                f"{server_url}{API_PREFIX}/messages",
                json=payload,
                headers=_auth_headers(token),
            )
        if resp.status_code >= 300:
            return send_error(f"voxloop HTTP {resp.status_code}: {resp.text[:200]}")
        return {
            "success": True,
            "platform": "voxloop",
            "chat_id": peer,
            "message_id": _message_id_from_response(resp),
        }
    except Exception as exc:
        proxy_err = describe_proxy_error(exc, env_proxy_for_redaction(server_url))
        return send_error(f"voxloop standalone send failed: {proxy_err or exc}")
