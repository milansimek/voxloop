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
 * Pure Kotlin sticky 5-minute conversation lock and transcript routing resolver.
 *
 * Tracks the last addressed agent (`lastAddressedPeer/Source/Label/AtMs`) and keeps
 * follow-up hands-free utterances locked to that agent for [STICKY_TARGET_TTL_MS] unless:
 * - the user explicitly names an agent (`explicitAddress == true`),
 * - an active waiting `ask` message needs a reply, or
 * - a brand-new fresh `notify` (within [FRESH_NOTIFY_WINDOW_MS]) arrived from another agent
 *   after the last sticky interaction.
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

    fun activeTarget(atElapsedMs: Long): StickyTarget? = synchronized(lock) {
        val peer = lastAddressedPeer ?: return null
        val elapsed = atElapsedMs - lastAddressedAtMs
        // Negative elapsed means the sticky target was refreshed after speech onset by an in-flight reply/dispatch or SSE event, so it is strictly active.
        if (elapsed >= ttlMs) {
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
        if (elapsed >= ttlMs) {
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
        atElapsedMs: Long,
        atWallMs: Long,
        freshNotifyWindowMs: Long = FRESH_NOTIFY_WINDOW_MS,
        hardPinned: StickyTarget? = null,
    ): TranscriptRouteDecision {
        // 0. Hard-pinned session has highest priority: never auto-switch or strip raw speech.
        if (hardPinned != null && hardPinned.peer.isNotBlank()) {
            val pinnedSource = hardPinned.source?.trim()?.takeIf { it.isNotEmpty() }
                ?: if (match?.peer == hardPinned.peer) match.source else null
            val pinnedLabel = hardPinned.label.trim().ifEmpty { hardPinned.peer }
            if (latestAsk != null && latestAsk.agentPeer == hardPinned.peer) {
                return TranscriptRouteDecision.ReplyMessage(
                    message = latestAsk,
                    text = transcript,
                    source = pinnedSource,
                    label = pinnedLabel,
                )
            }
            if (latestNotify != null && latestNotify.agentPeer == hardPinned.peer) {
                return TranscriptRouteDecision.ReplyMessage(
                    message = latestNotify,
                    text = transcript,
                    source = pinnedSource,
                    label = pinnedLabel,
                )
            }
            return TranscriptRouteDecision.SendDispatch(
                peer = hardPinned.peer,
                source = pinnedSource,
                label = pinnedLabel,
                text = transcript,
                viaSticky = false,
            )
        }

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

        // 3. Brand-new fresh notify vs active sticky conversation lock (evaluated at speech start).
        val sticky = activeTarget(atElapsedMs)
        val notifyIsFresh = latestNotify != null &&
            isNotifyFresh(latestNotify, atElapsedMs, atWallMs, freshNotifyWindowMs)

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
            if (notifyIsFresh && latestNotify!!.receivedAtElapsedMs > sticky.addressedAtMs) {
                val matchedSource = if (match?.peer == latestNotify.agentPeer) match.source else null
                return TranscriptRouteDecision.ReplyMessage(
                    message = latestNotify,
                    text = transcript,
                    source = matchedSource,
                    label = latestNotify.displayLabel,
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

        if (notifyIsFresh) {
            val matchedSource = if (match?.peer == latestNotify!!.agentPeer) match.source else null
            return TranscriptRouteDecision.ReplyMessage(
                message = latestNotify,
                text = transcript,
                source = matchedSource,
                label = latestNotify.displayLabel,
            )
        }

        // 4. Non-explicit dispatch match (LLM router, configured default_target, or sole listening session).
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

        // 5. Unmatched.
        return TranscriptRouteDecision.Unmatched
    }

    companion object {
        const val STICKY_TARGET_TTL_MS = 300_000L
        const val FRESH_NOTIFY_WINDOW_MS = 60_000L

        private val DEFAULT_TARGET_SPLIT_REGEX = Regex("""[^a-z0-9]+""")

        /**
         * Returns true only when [notify] arrived recently on the local monotonic clock AND,
         * when its server wall-clock creation time is known, was also created within
         * [freshWindowMs]. Checking both prevents stale cards replayed in an SSE reconnect
         * snapshot from looking freshly received.
         */
        fun isNotifyFresh(
            notify: TrackedWaitingMessage,
            atElapsedMs: Long,
            atWallMs: Long,
            freshWindowMs: Long = FRESH_NOTIFY_WINDOW_MS,
        ): Boolean {
            val elapsedAge = atElapsedMs - notify.receivedAtElapsedMs
            if (elapsedAge < 0L || elapsedAge > freshWindowMs) {
                return false
            }
            if (notify.createdAtMs > 0L && atWallMs > 0L) {
                val wallAge = atWallMs - notify.createdAtMs
                if (wallAge > freshWindowMs) {
                    return false
                }
            }
            return true
        }

        fun effectiveNotifyAgeSecs(
            notify: TrackedWaitingMessage,
            atElapsedMs: Long,
            atWallMs: Long,
        ): Long {
            val elapsedAgeMs = (atElapsedMs - notify.receivedAtElapsedMs).coerceAtLeast(0L)
            val wallAgeMs = if (notify.createdAtMs > 0L && atWallMs > 0L) {
                (atWallMs - notify.createdAtMs).coerceAtLeast(0L)
            } else {
                0L
            }
            return maxOf(elapsedAgeMs, wallAgeMs) / 1_000L
        }

        /**
         * Returns [latestNotify] when it should be forwarded as `active_notify_peer` to
         * `/dispatch/match`: no pending `ask`, [latestNotify] is fresh at speech start, and
         * it is not beaten by an active sticky conversation for another peer.
         */
        fun eligibleFreshNotifyForMatcher(
            latestAsk: TrackedWaitingMessage?,
            latestNotify: TrackedWaitingMessage?,
            sticky: StickyTarget?,
            atElapsedMs: Long,
            atWallMs: Long,
            freshWindowMs: Long = FRESH_NOTIFY_WINDOW_MS,
        ): TrackedWaitingMessage? {
            if (latestAsk != null || latestNotify == null) return null
            if (!isNotifyFresh(latestNotify, atElapsedMs, atWallMs, freshWindowMs)) return null
            if (sticky != null &&
                latestNotify.agentPeer != sticky.peer &&
                latestNotify.receivedAtElapsedMs <= sticky.addressedAtMs
            ) {
                return null
            }
            return latestNotify
        }

        /**
         * Resolves the server's configured `default_target` string against cached sessions,
         * mirroring the server's unambiguous matching rules (exact peer, unique exact label,
         * or unique full-token coverage).
         */
        fun resolveDefaultTargetSession(
            defaultTarget: String?,
            sessions: List<CachedSessionInfo>,
        ): CachedSessionInfo? {
            val raw = defaultTarget?.trim()?.takeIf { it.isNotEmpty() } ?: return null
            if (sessions.isEmpty()) return null

            sessions.firstOrNull { it.peer.trim().equals(raw, ignoreCase = true) }?.let { return it }

            val exactLabelMatches = sessions.filter { session ->
                session.nickname?.trim()?.equals(raw, ignoreCase = true) == true ||
                    session.title?.trim()?.equals(raw, ignoreCase = true) == true ||
                    session.project?.trim()?.equals(raw, ignoreCase = true) == true
            }
            if (exactLabelMatches.size == 1) {
                return exactLabelMatches[0]
            }

            val targetTokens = tokenizeTarget(raw)
            if (targetTokens.isEmpty()) return null
            val tokenMatches = sessions.filter { session ->
                val sessionTokens = buildSet {
                    addAll(tokenizeTarget(session.peer))
                    session.nickname?.let { addAll(tokenizeTarget(it)) }
                    session.title?.let { addAll(tokenizeTarget(it)) }
                    session.project?.let { addAll(tokenizeTarget(it)) }
                }
                targetTokens.all { it in sessionTokens }
            }
            return if (tokenMatches.size == 1) tokenMatches[0] else null
        }

        /**
         * Predicts the unaddressed baseline target for live recording UI using the exact same
         * precedence as [resolve]:
         * 1. Active waiting `ask`
         * 2. Active `sticky` (unless a brand-new fresh `notify` from another peer arrived after sticky)
         * 3. Fresh waiting `notify` (within [freshWindowMs])
         * 4. Configured `defaultTargetSession`
         * 5. Sole listening session when exactly one session is available
         * 6. `null` (ambiguous / no default target)
         */
        fun resolveBaselineTarget(
            latestAsk: TrackedWaitingMessage?,
            latestNotify: TrackedWaitingMessage?,
            sticky: StickyTarget?,
            defaultTargetSession: CachedSessionInfo?,
            atElapsedMs: Long,
            atWallMs: Long,
            sessions: List<CachedSessionInfo> = emptyList(),
            freshWindowMs: Long = FRESH_NOTIFY_WINDOW_MS,
            hardPinned: StickyTarget? = null,
        ): QuickPickSession? {
            if (hardPinned != null && hardPinned.peer.isNotBlank()) {
                return QuickPickSession(
                    peer = hardPinned.peer,
                    label = formatQuickPickLabel(hardPinned.label.ifBlank { hardPinned.peer }),
                    source = hardPinned.source?.trim()?.takeIf { it.isNotEmpty() }
                        ?: sessions.firstOrNull { it.peer == hardPinned.peer }?.source?.trim()?.takeIf { it.isNotEmpty() },
                )
            }

            if (latestAsk != null && latestAsk.agentPeer.isNotBlank()) {
                return QuickPickSession(
                    peer = latestAsk.agentPeer,
                    label = formatQuickPickLabel(latestAsk.displayLabel.ifBlank { latestAsk.agentPeer }),
                    source = sessions.firstOrNull { it.peer == latestAsk.agentPeer }?.source,
                )
            }

            val notifyFresh = latestNotify != null &&
                latestNotify.agentPeer.isNotBlank() &&
                isNotifyFresh(latestNotify, atElapsedMs, atWallMs, freshWindowMs)

            if (sticky != null && sticky.peer.isNotBlank()) {
                if (latestNotify != null && latestNotify.agentPeer == sticky.peer) {
                    return QuickPickSession(
                        peer = sticky.peer,
                        label = formatQuickPickLabel(sticky.label.ifBlank { sticky.peer }),
                        source = sticky.source ?: sessions.firstOrNull { it.peer == sticky.peer }?.source,
                    )
                }
                if (notifyFresh && latestNotify!!.receivedAtElapsedMs > sticky.addressedAtMs) {
                    return QuickPickSession(
                        peer = latestNotify.agentPeer,
                        label = formatQuickPickLabel(
                            latestNotify.displayLabel.ifBlank { latestNotify.agentPeer },
                        ),
                        source = sessions.firstOrNull { it.peer == latestNotify.agentPeer }?.source,
                    )
                }
                return QuickPickSession(
                    peer = sticky.peer,
                    label = formatQuickPickLabel(sticky.label.ifBlank { sticky.peer }),
                    source = sticky.source ?: sessions.firstOrNull { it.peer == sticky.peer }?.source,
                )
            }

            if (notifyFresh) {
                return QuickPickSession(
                    peer = latestNotify!!.agentPeer,
                    label = formatQuickPickLabel(
                        latestNotify.displayLabel.ifBlank { latestNotify.agentPeer },
                    ),
                    source = sessions.firstOrNull { it.peer == latestNotify.agentPeer }?.source,
                )
            }

            if (defaultTargetSession != null && defaultTargetSession.peer.isNotBlank()) {
                return QuickPickSession(
                    peer = defaultTargetSession.peer,
                    label = resolveQuickPickLabel(defaultTargetSession),
                    source = defaultTargetSession.source?.trim()?.takeIf { it.isNotEmpty() },
                )
            }

            if (sessions.size == 1 && sessions[0].listening && sessions[0].peer.isNotBlank()) {
                val sole = sessions[0]
                return QuickPickSession(
                    peer = sole.peer,
                    label = resolveQuickPickLabel(sole),
                    source = sole.source?.trim()?.takeIf { it.isNotEmpty() },
                )
            }

            return null
        }

        private fun tokenizeTarget(raw: String): List<String> {
            return raw.lowercase()
                .split(DEFAULT_TARGET_SPLIT_REGEX)
                .filter { it.isNotEmpty() }
                .distinct()
        }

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
