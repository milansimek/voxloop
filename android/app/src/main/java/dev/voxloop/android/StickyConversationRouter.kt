package dev.voxloop.android

internal data class TrackedWaitingMessage(
    val id: String,
    val mode: String, // "ask" | "notify"
    val agentPeer: String,
    val displayLabel: String,
    val createdAtMs: Long,
    val receivedAtElapsedMs: Long = createdAtMs,
)

internal data class StickyTarget(
    val peer: String,
    val source: String?,
    val label: String,
    val addressedAtMs: Long,
)

internal sealed class TranscriptRouteDecision {
    data class ReplyMessage(
        val message: TrackedWaitingMessage,
        val text: String,
        val source: String?,
        val label: String,
    ) : TranscriptRouteDecision()

    data class SendDispatch(
        val peer: String,
        val source: String?,
        val label: String,
        val text: String,
        val viaSticky: Boolean,
    ) : TranscriptRouteDecision()

    data object Unmatched : TranscriptRouteDecision()
}

/**
 * Pure Kotlin sticky 60-second conversation lock and transcript routing resolver.
 *
 * Tracks the last addressed agent (`lastAddressedPeer/Source/Label/AtMs`) and keeps
 * follow-up hands-free utterances locked to that agent for [STICKY_TARGET_TTL_MS] unless:
 * - the user explicitly names an agent (`explicitAddress == true`), or
 * - an active waiting `ask` message needs a reply.
 */
internal class StickyConversationRouter(
    val ttlMs: Long = STICKY_TARGET_TTL_MS,
) {
    private val lock = Any()

    var lastAddressedPeer: String? = null
        private set
    var lastAddressedSource: String? = null
        private set
    var lastAddressedLabel: String? = null
        private set
    var lastAddressedAtMs: Long = 0L
        private set

    fun activeTarget(nowMs: Long): StickyTarget? = synchronized(lock) {
        val peer = lastAddressedPeer ?: return null
        val elapsed = nowMs - lastAddressedAtMs
        if (elapsed < 0L || elapsed >= ttlMs) {
            return null
        }
        StickyTarget(
            peer = peer,
            source = lastAddressedSource,
            label = lastAddressedLabel?.takeIf { it.isNotBlank() } ?: peer,
            addressedAtMs = lastAddressedAtMs,
        )
    }

    fun recordRoutedTarget(
        peer: String,
        source: String?,
        label: String,
        nowMs: Long,
    ): StickyTarget = synchronized(lock) {
        val trimmedPeer = peer.trim()
        val resolvedSource = source?.trim()?.takeIf { it.isNotEmpty() }
            ?: if (lastAddressedPeer == trimmedPeer) lastAddressedSource else null
        val resolvedLabel = label.trim().ifEmpty { trimmedPeer }
        lastAddressedPeer = trimmedPeer
        lastAddressedSource = resolvedSource
        lastAddressedLabel = resolvedLabel
        lastAddressedAtMs = nowMs
        StickyTarget(
            peer = trimmedPeer,
            source = resolvedSource,
            label = resolvedLabel,
            addressedAtMs = nowMs,
        )
    }

    fun clearIfExpired(nowMs: Long): Boolean = synchronized(lock) {
        val peer = lastAddressedPeer ?: return false
        val elapsed = nowMs - lastAddressedAtMs
        if (elapsed < 0L || elapsed >= ttlMs) {
            lastAddressedPeer = null
            lastAddressedSource = null
            lastAddressedLabel = null
            lastAddressedAtMs = 0L
            return true
        }
        return false
    }

    fun clear() = synchronized(lock) {
        lastAddressedPeer = null
        lastAddressedSource = null
        lastAddressedLabel = null
        lastAddressedAtMs = 0L
    }

    fun resolve(
        transcript: String,
        match: DispatchMatchResult?,
        latestAsk: TrackedWaitingMessage?,
        latestNotify: TrackedWaitingMessage?,
        nowMs: Long,
    ): TranscriptRouteDecision {
        val sticky = activeTarget(nowMs)

        // 1. Explicit agent address always takes immediate priority.
        if (match != null && match.explicitAddress) {
            val cleaned = match.cleanedBody.trim().ifEmpty { transcript }
            if (latestAsk != null && match.peer == latestAsk.agentPeer) {
                return TranscriptRouteDecision.ReplyMessage(
                    message = latestAsk,
                    text = cleaned,
                    source = match.source,
                    label = match.displayName,
                )
            }
            if (latestAsk == null && latestNotify != null && match.peer == latestNotify.agentPeer) {
                return TranscriptRouteDecision.ReplyMessage(
                    message = latestNotify,
                    text = cleaned,
                    source = match.source,
                    label = match.displayName,
                )
            }
            return TranscriptRouteDecision.SendDispatch(
                peer = match.peer,
                source = match.source,
                label = match.displayName,
                text = cleaned,
                viaSticky = false,
            )
        }

        // 2. Non-explicit utterance: an active waiting `ask` always needs its reply.
        if (latestAsk != null) {
            val matchedSource = if (match?.peer == latestAsk.agentPeer) match.source else null
            return TranscriptRouteDecision.ReplyMessage(
                message = latestAsk,
                text = transcript,
                source = matchedSource,
                label = latestAsk.displayLabel,
            )
        }

        // 3. Active 60-second sticky lock keeps multi-sentence follow-ups on the same agent
        // instead of falling back to the default catch-all target.
        if (sticky != null) {
            val resolvedSource = sticky.source
                ?: if (match?.peer == sticky.peer) match.source else null
            if (latestNotify != null && latestNotify.agentPeer == sticky.peer) {
                return TranscriptRouteDecision.ReplyMessage(
                    message = latestNotify,
                    text = transcript,
                    source = resolvedSource,
                    label = sticky.label,
                )
            }
            return TranscriptRouteDecision.SendDispatch(
                peer = sticky.peer,
                source = resolvedSource,
                label = sticky.label,
                text = transcript,
                viaSticky = true,
            )
        }

        // 4. Waiting notification reply when no sticky conversation is active.
        if (latestNotify != null) {
            val matchedSource = if (match?.peer == latestNotify.agentPeer) match.source else null
            return TranscriptRouteDecision.ReplyMessage(
                message = latestNotify,
                text = transcript,
                source = matchedSource,
                label = latestNotify.displayLabel,
            )
        }

        // 5. Non-explicit dispatch match (LLM router or configured default catch-all agent).
        if (match != null) {
            val cleaned = match.cleanedBody.trim().ifEmpty { transcript }
            return TranscriptRouteDecision.SendDispatch(
                peer = match.peer,
                source = match.source,
                label = match.displayName,
                text = cleaned,
                viaSticky = false,
            )
        }

        return TranscriptRouteDecision.Unmatched
    }

    companion object {
        const val STICKY_TARGET_TTL_MS = 60_000L

        /**
         * Selects the latest waiting `ask` and `notify` messages that arrived locally strictly
         * before [recordingStartedElapsedMs] (when positive) using monotonic timestamps so
         * server/device wall-clock skew never drops eligible messages and a brand-new message
         * arriving while the user is already recording is never auto-replied or silenced before
         * the user hears it.
         */
        fun selectEligibleWaitingMessages(
            waitingMessages: Collection<TrackedWaitingMessage>,
            recordingStartedElapsedMs: Long,
        ): Pair<TrackedWaitingMessage?, TrackedWaitingMessage?> {
            val eligible = if (recordingStartedElapsedMs > 0L) {
                waitingMessages.filter { it.receivedAtElapsedMs < recordingStartedElapsedMs }
            } else {
                waitingMessages
            }
            val latestAsk = eligible
                .filter { it.mode == "ask" }
                .maxByOrNull { it.createdAtMs }
            val latestNotify = eligible
                .filter { it.mode == "notify" }
                .maxByOrNull { it.createdAtMs }
            return latestAsk to latestNotify
        }
    }
}
