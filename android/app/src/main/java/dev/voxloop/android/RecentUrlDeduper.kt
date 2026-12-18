package dev.voxloop.android

/**
 * Sliding-window deduplicator for remote `open_url` events so reconnect replays or
 * duplicate broadcasts never open the same URL twice within 5 seconds.
 */
class RecentUrlDeduper(
    private val windowMs: Long = DEFAULT_WINDOW_MS,
) {
    private val recent = LinkedHashMap<String, Long>()

    @Synchronized
    fun shouldAccept(key: String, nowMs: Long): Boolean {
        val trimmed = key.trim()
        if (trimmed.isEmpty()) return false
        prune(nowMs)
        val previous = recent[trimmed]
        if (previous != null && (nowMs - previous) < windowMs) {
            return false
        }
        recent[trimmed] = nowMs
        return true
    }

    private fun prune(nowMs: Long) {
        val iter = recent.entries.iterator()
        while (iter.hasNext()) {
            val entry = iter.next()
            if ((nowMs - entry.value) >= windowMs) {
                iter.remove()
            }
        }
    }

    companion object {
        const val DEFAULT_WINDOW_MS = 5_000L
    }
}
