package dev.voxloop.android

import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import java.util.concurrent.atomic.AtomicBoolean

data class VoxLoopServiceState(
    val serviceRunning: Boolean = false,
    val connected: Boolean = false,
    val alwaysListening: Boolean = false,
    val manualRecording: Boolean = false,
    val floatingBubbleVisible: Boolean = false,
    val vadPhase: VadPhase = VadPhase.IDLE,
    val micLevel: Float = 0f,
    val transcribing: Boolean = false,
    val isPlayingTts: Boolean = false,
    val isActiveSpeaker: Boolean = false,
    val dndEnabled: Boolean = false,
    val unreadCount: Int = 0,
    val lastTranscript: String = "",
    val lastRouteLabel: String = "",
    val stickyTargetLabel: String? = null,
    val error: String? = null,
) {
    fun statusSummary(): String = when {
        !serviceRunning -> "Service stopped"
        manualRecording -> "Recording push-to-talk…"
        isPlayingTts -> "Speaking agent message…"
        transcribing -> "Transcribing…"
        alwaysListening && vadPhase == VadPhase.SPEAKING -> "Recording speech…"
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
        alwaysListening && vadPhase == VadPhase.SPEAKING -> "Speaking…"
        alwaysListening -> "Always Listening"
        floatingBubbleVisible -> "PTT Bubble Ready"
        else -> "Paused"
    }
}

object VoxLoopStateBus {
    private val _state = MutableStateFlow(VoxLoopServiceState())
    val state: StateFlow<VoxLoopServiceState> = _state.asStateFlow()

    private val _sharedAttachmentPreviewEvents = MutableSharedFlow<String>(extraBufferCapacity = 4)
    val sharedAttachmentPreviewEvents: SharedFlow<String> = _sharedAttachmentPreviewEvents.asSharedFlow()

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
        _state.value = transform(_state.value)
    }

    fun reset() {
        _state.value = VoxLoopServiceState()
    }
}
