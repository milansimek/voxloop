package dev.voxloop.android

import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONObject
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong

data class QuickPickSession(
    val peer: String,
    val label: String,
    val source: String?,
)

data class CachedSessionInfo(
    val peer: String,
    val source: String? = null,
    val nickname: String? = null,
    val title: String? = null,
    val project: String? = null,
    val listening: Boolean = true,
    val lastSeenAtMs: Long = 0L,
    val lastInteractionAtMs: Long = 0L,
)

private val QUICK_PICK_WHITESPACE_REGEX = Regex("""\s+""")

fun formatQuickPickLabel(raw: String, maxChars: Int = 16): String {
    val clean = raw.trim().replace(QUICK_PICK_WHITESPACE_REGEX, " ")
    if (clean.length <= maxChars) return clean
    return clean.take((maxChars - 1).coerceAtLeast(1)).trimEnd() + "…"
}

fun resolveQuickPickLabel(session: CachedSessionInfo): String {
    val raw = session.nickname?.trim()?.takeIf { it.isNotEmpty() }
        ?: session.title?.trim()?.takeIf { it.isNotEmpty() }
        ?: session.project?.trim()?.takeIf { it.isNotEmpty() }
        ?: session.peer.trim()
    return formatQuickPickLabel(raw)
}

/**
 * Selects up to [limit] quick-pick target sessions deduplicated by peer, ordered by most recent
 * communication ([CachedSessionInfo.lastInteractionAtMs] DESC, then listening DESC, lastSeenAtMs
 * DESC, peer ASC). If [activePeer] is already in the top [limit], its position is preserved so
 * chips stay stable; otherwise it is inserted at index 0 and the list is trimmed to [limit].
 */
fun computeQuickPickSessions(
    sessions: List<CachedSessionInfo>,
    activePeer: String?,
    limit: Int = 3,
    activeLabel: String? = null,
    activeSource: String? = null,
): List<QuickPickSession> {
    if (limit <= 0) return emptyList()
    val byPeer = LinkedHashMap<String, CachedSessionInfo>()
    for (session in sessions) {
        val peer = session.peer.trim()
        if (peer.isEmpty()) continue
        val prev = byPeer[peer]
        if (prev == null) {
            byPeer[peer] = session.copy(peer = peer)
        } else {
            val mergedInteractionAtMs = maxOf(prev.lastInteractionAtMs, session.lastInteractionAtMs)
            val useIncomingMeta = (session.listening && !prev.listening) ||
                (session.listening == prev.listening && session.lastSeenAtMs > prev.lastSeenAtMs)
            val base = if (useIncomingMeta) session else prev
            byPeer[peer] = base.copy(
                peer = peer,
                lastInteractionAtMs = mergedInteractionAtMs,
            )
        }
    }

    val sorted = byPeer.values.sortedWith(
        compareByDescending<CachedSessionInfo> { it.lastInteractionAtMs }
            .thenByDescending { it.listening }
            .thenByDescending { it.lastSeenAtMs }
            .thenBy { it.peer },
    )

    val result = sorted.take(limit).mapTo(ArrayList(limit + 1)) { session ->
        QuickPickSession(
            peer = session.peer,
            label = resolveQuickPickLabel(session),
            source = session.source?.trim()?.takeIf { it.isNotEmpty() },
        )
    }

    val trimmedActivePeer = activePeer?.trim()?.takeIf { it.isNotEmpty() }
    if (trimmedActivePeer != null && result.none { it.peer == trimmedActivePeer }) {
        val activeInfo = byPeer[trimmedActivePeer]
        val resolvedLabel = activeInfo?.let(::resolveQuickPickLabel)
            ?: activeLabel?.trim()?.takeIf { it.isNotEmpty() }?.let { formatQuickPickLabel(it) }
            ?: formatQuickPickLabel(trimmedActivePeer)
        val resolvedSource = activeInfo?.source?.trim()?.takeIf { it.isNotEmpty() }
            ?: activeSource?.trim()?.takeIf { it.isNotEmpty() }
        result.add(
            0,
            QuickPickSession(
                peer = trimmedActivePeer,
                label = resolvedLabel,
                source = resolvedSource,
            ),
        )
        if (result.size > limit) {
            return result.subList(0, limit).toList()
        }
    }

    return result
}

data class NativeBridgeStateSnapshot(
    val isAlwaysListening: Boolean,
    val vadPhase: String,
    val transcribing: Boolean,
    val manualRecording: Boolean,
    val isTtsPlaying: Boolean,
    val playingMessageId: String?,
    val liveTargetPeer: String? = null,
    val liveTargetLabel: String? = null,
    val liveTargetLocked: Boolean = false,
) {
    fun toJsonString(): String {
        return JSONObject()
            .put("isAlwaysListening", isAlwaysListening)
            .put("vadPhase", vadPhase)
            .put("transcribing", transcribing)
            .put("manualRecording", manualRecording)
            .put("isTtsPlaying", isTtsPlaying)
            .put("playingMessageId", playingMessageId ?: JSONObject.NULL)
            .put("liveTargetPeer", liveTargetPeer ?: JSONObject.NULL)
            .put("liveTargetLabel", liveTargetLabel ?: JSONObject.NULL)
            .put("liveTargetLocked", liveTargetLocked)
            .toString()
    }
}

data class ChatSwitchRequest(
    val seq: Long,
    val peer: String,
    val label: String,
)

data class VoxLoopServiceState(
    val serviceRunning: Boolean = false,
    val connected: Boolean = false,
    val alwaysListening: Boolean = false,
    val manualRecording: Boolean = false,
    val webMicActive: Boolean = false,
    val micForegroundBlocked: Boolean = false,
    val floatingBubbleVisible: Boolean = false,
    val vadPhase: VadPhase = VadPhase.IDLE,
    val micLevel: Float = 0f,
    val transcribing: Boolean = false,
    val isPlayingTts: Boolean = false,
    val playingMessageId: String? = null,
    val isActiveSpeaker: Boolean = false,
    val dndEnabled: Boolean = false,
    val unreadCount: Int = 0,
    val lastTranscript: String = "",
    val lastRouteLabel: String = "",
    val stickyTargetLabel: String? = null,
    val liveTargetPeer: String? = null,
    val liveTargetLabel: String? = null,
    val liveTargetLocked: Boolean = false,
    val quickPickSessions: List<QuickPickSession> = emptyList(),
    val error: String? = null,
) {
    fun toNativeBridgeSnapshot(): NativeBridgeStateSnapshot {
        val wireVadPhase = if (alwaysListening && webMicActive) {
            "PAUSED"
        } else {
            vadPhase.name
        }
        val normalizedLivePeer = liveTargetPeer?.takeIf { it.isNotBlank() }
        val normalizedLiveLabel = liveTargetLabel?.takeIf { it.isNotBlank() }
        return NativeBridgeStateSnapshot(
            isAlwaysListening = alwaysListening,
            vadPhase = wireVadPhase,
            transcribing = transcribing,
            manualRecording = manualRecording,
            isTtsPlaying = isPlayingTts,
            playingMessageId = if (isPlayingTts) playingMessageId else null,
            liveTargetPeer = normalizedLivePeer,
            liveTargetLabel = normalizedLiveLabel,
            liveTargetLocked = liveTargetLocked && normalizedLivePeer != null,
        )
    }

    fun statusSummary(): String = when {
        !serviceRunning -> "Service stopped"
        manualRecording -> "Recording push-to-talk…"
        isPlayingTts -> "Speaking agent message…"
        transcribing -> "Transcribing…"
        webMicActive -> "Web mic active · Hands-free paused"
        micForegroundBlocked -> "Open VoxLoop to restore background mic"
        alwaysListening && vadPhase == VadPhase.SPEAKING -> "Recording speech…"
        alwaysListening && vadPhase == VadPhase.IDLE -> "Reconnecting microphone…"
        alwaysListening && connected -> {
            val target = stickyTargetLabel?.takeIf { it.isNotBlank() }
            if (target != null) {
                "Listening · Talking to $target"
            } else {
                "Listening continuously · Tap to open"
            }
        }
        alwaysListening -> "Listening · Reconnecting…"
        connected && floatingBubbleVisible -> "Connected · Floating PTT ready"
        connected -> "Connected · Mic paused"
        else -> "Connecting to server…"
    }

    fun compactBarLabel(): String = when {
        manualRecording -> "Recording PTT…"
        isPlayingTts -> "Agent Speaking"
        transcribing -> "Sending…"
        webMicActive -> "Web mic active"
        micForegroundBlocked -> "Tap to restore mic"
        alwaysListening && vadPhase == VadPhase.SPEAKING -> "Speaking…"
        alwaysListening && vadPhase == VadPhase.IDLE -> "Reconnecting mic…"
        alwaysListening -> "Always Listening"
        floatingBubbleVisible -> "PTT Bubble Ready"
        else -> "Paused"
    }

    fun compactBarSubtitle(isConfigured: Boolean, silenceTimeoutMs: Long): String = when {
        !isConfigured -> "Tap settings to connect your server"
        micForegroundBlocked -> error?.takeIf { it.isNotBlank() } ?: MIC_FOREGROUND_BLOCKED_ERROR
        !error.isNullOrBlank() -> error
        manualRecording -> {
            val target = stickyTargetLabel?.takeIf { it.isNotBlank() }
            if (target != null) {
                "Talking to $target · Tap bar or bubble to send · Tap × to cancel"
            } else {
                "Tap bar or bubble to send · Tap × to cancel"
            }
        }
        webMicActive -> "Hands-free paused while web microphone is active"
        alwaysListening && connected &&
            !stickyTargetLabel.isNullOrBlank() &&
            vadPhase == VadPhase.SPEAKING -> {
            "Talking to $stickyTargetLabel…"
        }
        !transcribing && vadPhase != VadPhase.SPEAKING &&
            (lastTranscript.isNotBlank() || lastRouteLabel.isNotBlank()) -> {
            when {
                lastTranscript.isNotBlank() && lastRouteLabel.isNotBlank() ->
                    "$lastRouteLabel: \"$lastTranscript\""
                lastTranscript.isNotBlank() ->
                    "\"$lastTranscript\""
                else ->
                    lastRouteLabel
            }
        }
        alwaysListening && vadPhase == VadPhase.IDLE -> {
            "Reconnecting hands-free microphone…"
        }
        alwaysListening && connected -> {
            val target = stickyTargetLabel?.takeIf { it.isNotBlank() }
            if (target != null) {
                "Talking to $target · ${silenceTimeoutMs / 1000.0}s silence"
            } else {
                "Hands-free VAD active (${silenceTimeoutMs / 1000.0}s silence)"
            }
        }
        connected && floatingBubbleVisible -> {
            "Always Listening off · Tap floating bubble to talk · Drag to move"
        }
        connected -> "Connected · Tap to start hands-free mic"
        else -> "Connecting to server…"
    }

    companion object {
        const val MIC_FOREGROUND_BLOCKED_ERROR = "Open VoxLoop once to restore background mic"
    }
}

object VoxLoopStateBus {
    private val _state = MutableStateFlow(VoxLoopServiceState())
    val state: StateFlow<VoxLoopServiceState> = _state.asStateFlow()

    private val _sharedAttachmentPreviewEvents = MutableSharedFlow<String>(extraBufferCapacity = 4)
    val sharedAttachmentPreviewEvents: SharedFlow<String> = _sharedAttachmentPreviewEvents.asSharedFlow()

    private val chatSwitchSeq = AtomicLong(0L)
    private val _chatSwitchRequests = MutableStateFlow<ChatSwitchRequest?>(null)
    val chatSwitchRequests: StateFlow<ChatSwitchRequest?> = _chatSwitchRequests.asStateFlow()

    private val _playbackRate = MutableStateFlow<Float?>(null)
    val playbackRate: StateFlow<Float?> = _playbackRate.asStateFlow()

    private val foregroundFlag = AtomicBoolean(false)
    private val sharedAttachmentLock = Any()
    private val pendingSharedAttachments = ArrayList<StagedAttachment>()

    private const val SHARED_ATTACHMENT_TTL_MS = 10 * 60 * 1000L

    private data class StagedAttachment(
        val id: String,
        val stagedAtMs: Long,
    )

    var isAppInForeground: Boolean
        get() = foregroundFlag.get()
        set(value) {
            foregroundFlag.set(value)
        }

    fun stageSharedAttachment(attachmentId: String, nowMs: Long = System.currentTimeMillis()) {
        val trimmed = attachmentId.trim()
        if (trimmed.isEmpty()) return
        synchronized(sharedAttachmentLock) {
            pruneExpiredSharedAttachmentsLocked(nowMs)
            if (pendingSharedAttachments.none { it.id == trimmed }) {
                pendingSharedAttachments.add(StagedAttachment(trimmed, nowMs))
            }
        }
    }

    fun hasSharedAttachments(nowMs: Long = System.currentTimeMillis()): Boolean {
        synchronized(sharedAttachmentLock) {
            pruneExpiredSharedAttachmentsLocked(nowMs)
            return pendingSharedAttachments.isNotEmpty()
        }
    }

    fun drainSharedAttachments(nowMs: Long = System.currentTimeMillis()): List<String> {
        synchronized(sharedAttachmentLock) {
            pruneExpiredSharedAttachmentsLocked(nowMs)
            if (pendingSharedAttachments.isEmpty()) return emptyList()
            val ids = pendingSharedAttachments.map { it.id }
            pendingSharedAttachments.clear()
            return ids
        }
    }

    fun clearSharedAttachments() {
        synchronized(sharedAttachmentLock) {
            pendingSharedAttachments.clear()
        }
    }

    fun emitSharedAttachmentPreview(rawJson: String) {
        if (rawJson.isNotBlank()) {
            _sharedAttachmentPreviewEvents.tryEmit(rawJson)
        }
    }

    fun emitChatSwitch(peer: String, label: String): ChatSwitchRequest? {
        val trimmedPeer = peer.trim()
        if (trimmedPeer.isEmpty()) return null
        val resolvedLabel = label.trim().ifEmpty { trimmedPeer }
        val request = ChatSwitchRequest(
            seq = chatSwitchSeq.incrementAndGet(),
            peer = trimmedPeer,
            label = resolvedLabel,
        )
        _chatSwitchRequests.value = request
        return request
    }

    fun consumeChatSwitch(seq: Long) {
        _chatSwitchRequests.update { current ->
            if (current != null && current.seq == seq) null else current
        }
    }

    fun setPlaybackRate(rate: Float): Float {
        val sanitized = VoxLoopPrefs.sanitizePlaybackRate(rate)
        _playbackRate.value = sanitized
        return sanitized
    }

    private fun pruneExpiredSharedAttachmentsLocked(nowMs: Long) {
        val iterator = pendingSharedAttachments.iterator()
        while (iterator.hasNext()) {
            val item = iterator.next()
            if (nowMs - item.stagedAtMs > SHARED_ATTACHMENT_TTL_MS) {
                iterator.remove()
            }
        }
    }

    fun update(transform: (VoxLoopServiceState) -> VoxLoopServiceState) {
        _state.update(transform)
    }

    fun reset() {
        _state.value = VoxLoopServiceState()
        _chatSwitchRequests.value = null
        _playbackRate.value = null
    }
}
