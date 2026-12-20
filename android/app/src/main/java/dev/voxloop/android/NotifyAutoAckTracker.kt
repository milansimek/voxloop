package dev.voxloop.android

/**
 * Pure Kotlin tracker for safe post-playback auto-acknowledge (mark as read) of
 * superseded `notify` messages.
 *
 * Safety invariants:
 * - Only messages whose TTS playback completed without cancellation (`!cancelled`)
 *   are recorded as heard.
 * - Blocking `ask` messages are never auto-dismissed.
 * - Messages currently active or queued in TTS playback are never auto-dismissed.
 * - No message is auto-dismissed while the user is actively recording or transcribing
 *   a reply, or when this device is not the active speaker.
 * - The newest waiting message is always preserved so the user can reply to it.
 */
internal class NotifyAutoAckTracker(
    private val maxHeardIds: Int = DEFAULT_MAX_HEARD_IDS,
) {
    init {
        require(maxHeardIds > 0) { "maxHeardIds must be positive" }
    }

    private val lock = Any()
    private val heardIds = LinkedHashSet<String>()

    fun isHeard(messageId: String): Boolean = synchronized(lock) {
        heardIds.contains(messageId)
    }

    fun heardCount(): Int = synchronized(lock) {
        heardIds.size
    }

    fun forget(messageId: String) {
        if (messageId.isBlank()) return
        synchronized(lock) {
            heardIds.remove(messageId)
        }
    }

    fun clear() {
        synchronized(lock) {
            heardIds.clear()
        }
    }

    /**
     * Records playback completion for [messageId] and returns [messageId] if it is a
     * waiting `notify` that has already been superseded by a newer waiting message
     * (`createdAtMs >= finished.createdAtMs`, `id != messageId`) and is safe to dismiss.
     */
    fun onPlaybackFinished(
        messageId: String,
        cancelled: Boolean,
        waitingMessages: Collection<TrackedWaitingMessage>,
        isActiveSpeaker: Boolean,
        isRecordingActive: Boolean,
        isMessageActiveOrQueued: (String) -> Boolean,
    ): String? {
        if (cancelled || messageId.isBlank()) return null

        synchronized(lock) {
            recordHeardLocked(messageId)
        }

        if (!isActiveSpeaker || isRecordingActive) return null
        if (isMessageActiveOrQueued(messageId)) return null

        val finished = waitingMessages.firstOrNull { it.id == messageId } ?: return null
        if (finished.mode != MODE_NOTIFY) return null

        val hasNewerWaiting = waitingMessages.any {
            it.id != messageId && it.createdAtMs >= finished.createdAtMs
        }
        return if (hasNewerWaiting) messageId else null
    }

    /**
     * Evaluates older waiting `notify` messages when a new waiting message [newestId]
     * arrives, returning IDs of older `notify` messages that have already finished
     * playing and are safe to auto-dismiss.
     */
    fun findSupersededHeardNotifies(
        newestId: String,
        waitingMessages: Collection<TrackedWaitingMessage>,
        isActiveSpeaker: Boolean,
        isRecordingActive: Boolean,
        isMessageActiveOrQueued: (String) -> Boolean,
    ): List<String> {
        if (!isActiveSpeaker || isRecordingActive || newestId.isBlank()) {
            return emptyList()
        }

        val candidates = ArrayList<TrackedWaitingMessage>()
        synchronized(lock) {
            for (msg in waitingMessages) {
                if (msg.id == newestId) continue
                if (msg.mode != MODE_NOTIFY) continue
                if (!heardIds.contains(msg.id)) continue
                candidates.add(msg)
            }
        }

        if (candidates.isEmpty()) return emptyList()

        return candidates
            .sortedBy { it.createdAtMs }
            .mapNotNull { msg ->
                if (isMessageActiveOrQueued(msg.id)) null else msg.id
            }
    }

    private fun recordHeardLocked(messageId: String) {
        heardIds.remove(messageId)
        heardIds.add(messageId)
        while (heardIds.size > maxHeardIds) {
            val oldest = heardIds.iterator().next()
            heardIds.remove(oldest)
        }
    }

    companion object {
        const val DEFAULT_MAX_HEARD_IDS = 128
        private const val MODE_NOTIFY = "notify"
    }
}
