package dev.voxloop.android

/**
 * Pure Kotlin tracker for safe post-playback auto-acknowledge (mark as read) of
 * superseded `notify` messages.
 *
 * Safety invariants:
 * - Only messages whose TTS playback completed without cancellation (`!cancelled`),
 *   or strictly superseded snapshot-only `notify` messages on active speaker reconnect,
 *   are recorded as heard.
 * - Blocking `ask` messages are never auto-dismissed.
 * - Messages currently active or queued in TTS playback are never auto-dismissed.
 * - No message is auto-dismissed while the user is actively recording or transcribing
 *   a reply, or when this device is not the active speaker.
 * - The newest seen/waiting message is always preserved so the user can reply to it.
 * - In-flight dismiss requests are deduplicated and retried on failure.
 */
internal class NotifyAutoAckTracker(
    private val maxHeardIds: Int = DEFAULT_MAX_HEARD_IDS,
    initialHeardIds: Collection<String> = emptyList(),
    private val onHeardIdsChanged: ((List<String>) -> Unit)? = null,
) {
    private val lock = Any()
    private val heardIds = LinkedHashSet<String>()
    private val inFlightIds = HashSet<String>()
    private var latestSeenCreatedAtMs: Long = Long.MIN_VALUE
    private var latestSeenId: String? = null

    init {
        require(maxHeardIds > 0) { "maxHeardIds must be positive" }
        for (raw in initialHeardIds) {
            val id = raw.trim()
            if (id.isNotEmpty()) {
                recordHeardInternal(id)
            }
        }
    }

    fun isHeard(messageId: String): Boolean = synchronized(lock) {
        heardIds.contains(messageId)
    }

    fun isInFlight(messageId: String): Boolean = synchronized(lock) {
        inFlightIds.contains(messageId)
    }

    fun heardCount(): Int = synchronized(lock) {
        heardIds.size
    }

    fun heardIdsSnapshot(): List<String> = synchronized(lock) {
        heardIds.toList()
    }

    /**
     * Advances the monotonic superseding watermark when a new message arrives via
     * `message_created` (for both `notify` and `ask` messages).
     */
    fun observeMessage(messageId: String, createdAtMs: Long) {
        if (messageId.isBlank()) return
        synchronized(lock) {
            if (latestSeenId == null ||
                createdAtMs > latestSeenCreatedAtMs ||
                (createdAtMs == latestSeenCreatedAtMs && messageId != latestSeenId)
            ) {
                latestSeenCreatedAtMs = createdAtMs
                latestSeenId = messageId
            }
        }
    }

    /**
     * Reconciles a `queue_snapshot` of waiting messages:
     * 1. Advances the monotonic superseding watermark to the newest waiting message
     *    in the snapshot without regressing a higher watermark already observed.
     * 2. When [isActiveSpeaker] is true, marks snapshot-only `notify` messages that are
     *    superseded by a newer waiting message (and not active/queued in TTS) as heard
     *    so pre-existing zombies auto-ack without dismissing the newest waiting message
     *    or blocking `ask` messages.
     */
    fun onQueueSnapshot(
        waitingMessages: Collection<TrackedWaitingMessage>,
        isActiveSpeaker: Boolean,
        isMessageActiveOrQueued: (String) -> Boolean = { false },
    ) {
        if (waitingMessages.isEmpty()) return

        synchronized(lock) {
            val maxCreatedAtMs = waitingMessages.maxOf { it.createdAtMs }
            val existingNewestAtMax = latestSeenId?.let { seenId ->
                waitingMessages.firstOrNull { it.id == seenId && it.createdAtMs == maxCreatedAtMs }
            }
            val newestInSnapshot = existingNewestAtMax
                ?: waitingMessages.maxWith(compareBy<TrackedWaitingMessage> { it.createdAtMs }.thenBy { it.id })

            if (latestSeenId == null || newestInSnapshot.createdAtMs > latestSeenCreatedAtMs) {
                latestSeenCreatedAtMs = newestInSnapshot.createdAtMs
                latestSeenId = newestInSnapshot.id
            }

            if (!isActiveSpeaker) return

            var changed = false
            for (msg in waitingMessages) {
                if (msg.mode != MODE_NOTIFY) continue
                if (msg.id == newestInSnapshot.id || msg.id == latestSeenId) continue
                if (isMessageActiveOrQueued(msg.id)) continue
                if (recordHeardInternal(msg.id)) {
                    changed = true
                }
            }
            if (changed) {
                onHeardIdsChanged?.invoke(heardIds.toList())
            }
        }
    }

    /**
     * Records completed TTS playback for [messageId]. Cancelled clips are ignored.
     */
    fun recordHeard(messageId: String, cancelled: Boolean = false) {
        if (cancelled || messageId.isBlank()) return
        synchronized(lock) {
            if (recordHeardInternal(messageId)) {
                onHeardIdsChanged?.invoke(heardIds.toList())
            }
        }
    }

    /**
     * Unified sweep that returns all waiting `notify` message IDs that are heard,
     * superseded, not active/queued in TTS, and not already in-flight.
     * Returned IDs are marked in-flight until [forget] or [onDismissFailed] is called.
     */
    fun drainSupersededHeardNotifies(
        waitingMessages: Collection<TrackedWaitingMessage>,
        isActiveSpeaker: Boolean,
        isRecordingActive: Boolean,
        isMessageActiveOrQueued: (String) -> Boolean,
    ): List<String> {
        if (!isActiveSpeaker || isRecordingActive || waitingMessages.isEmpty()) {
            return emptyList()
        }

        val waitingList = waitingMessages.toList()
        val newestWaiting = waitingList.maxWith(
            compareBy<TrackedWaitingMessage> { it.createdAtMs }.thenBy { it.id },
        )

        synchronized(lock) {
            val effectiveLatestId = when {
                latestSeenId == null -> newestWaiting.id
                newestWaiting.createdAtMs > latestSeenCreatedAtMs -> newestWaiting.id
                else -> latestSeenId
            }
            val effectiveLatestCreatedAtMs = maxOf(latestSeenCreatedAtMs, newestWaiting.createdAtMs)

            val candidates = ArrayList<TrackedWaitingMessage>()
            for (msg in waitingList) {
                if (msg.mode != MODE_NOTIFY) continue
                if (!heardIds.contains(msg.id)) continue
                if (inFlightIds.contains(msg.id)) continue
                if (msg.id == effectiveLatestId) continue

                val supersededByWatermark = effectiveLatestId != null &&
                    msg.id != effectiveLatestId &&
                    msg.createdAtMs <= effectiveLatestCreatedAtMs
                val supersededByWaiting = waitingList.any { other ->
                    other.id != msg.id && other.createdAtMs >= msg.createdAtMs
                }
                if (!supersededByWatermark && !supersededByWaiting) continue

                candidates.add(msg)
            }

            if (candidates.isEmpty()) return emptyList()

            candidates.sortBy { it.createdAtMs }
            val toDismiss = ArrayList<String>(candidates.size)
            for (msg in candidates) {
                if (!isMessageActiveOrQueued(msg.id)) {
                    inFlightIds.add(msg.id)
                    toDismiss.add(msg.id)
                }
            }
            return toDismiss
        }
    }

    /**
     * Releases an in-flight auto-dismiss after a transient failure so the next sweep
     * can retry it while keeping [messageId] in [heardIds].
     */
    fun onDismissFailed(messageId: String) {
        if (messageId.isBlank()) return
        synchronized(lock) {
            inFlightIds.remove(messageId)
        }
    }

    /**
     * Removes [messageId] from heard and in-flight tracking once dismissed or replied to.
     */
    fun forget(messageId: String) {
        if (messageId.isBlank()) return
        synchronized(lock) {
            inFlightIds.remove(messageId)
            if (heardIds.remove(messageId)) {
                onHeardIdsChanged?.invoke(heardIds.toList())
            }
        }
    }

    /**
     * Clears all tracked state (used when switching servers or resetting configuration).
     */
    fun clear() {
        synchronized(lock) {
            val hadHeard = heardIds.isNotEmpty()
            heardIds.clear()
            inFlightIds.clear()
            latestSeenCreatedAtMs = Long.MIN_VALUE
            latestSeenId = null
            if (hadHeard) {
                onHeardIdsChanged?.invoke(emptyList())
            }
        }
    }

    private fun recordHeardInternal(messageId: String): Boolean {
        val existed = heardIds.remove(messageId)
        heardIds.add(messageId)
        var evicted = false
        while (heardIds.size > maxHeardIds) {
            val oldest = heardIds.iterator().next()
            heardIds.remove(oldest)
            evicted = true
        }
        return !existed || evicted || heardIds.size > 1
    }

    companion object {
        const val DEFAULT_MAX_HEARD_IDS = VoxLoopPrefs.MAX_PERSISTED_HEARD_NOTIFY_IDS
        private const val MODE_NOTIFY = "notify"
    }
}
