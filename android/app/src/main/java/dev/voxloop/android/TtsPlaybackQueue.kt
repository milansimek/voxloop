package dev.voxloop.android

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import java.util.concurrent.ConcurrentHashMap

/**
 * Pure Kotlin serialized FIFO playback queue with two-stage intro + async body
 * audio support, a thread-safe turn-taking gate that pauses active clips and defers
 * queued playback while the user is speaking or transcribing, and a separate
 * external-media gate that holds agent audio while another app plays video/audio.
 */
class TtsPlaybackQueue(
    private val scope: CoroutineScope,
    private val breathDelayMs: Long = DEFAULT_BREATH_DELAY_MS,
    private val mediaResumeDelayMs: Long = DEFAULT_MEDIA_RESUME_DELAY_MS,
    private val bodyReadyTimeoutMs: Long = DEFAULT_BODY_READY_TIMEOUT_MS,
    private val clockMs: () -> Long = { System.nanoTime() / 1_000_000L },
    private val sleeper: suspend (Long) -> Unit = { delay(it) },
    private val canPlayItem: () -> Boolean = { true },
    private val onPauseActiveClip: () -> Boolean = { false },
    private val onResumeActiveClip: () -> Unit = {},
    private val onStopActiveClip: () -> Unit = {},
    private val onBodyUrlAvailable: (messageId: String, bodyAudioUrl: String) -> Unit = { _, _ -> },
    private val onMessageDropped: (messageId: String) -> Unit = {},
    private val onItemFinished: (messageId: String, cancelled: Boolean) -> Unit = { _, _ -> },
    private val onItemError: (String, Exception) -> Unit = { _, _ -> },
    private val playClip: suspend (
        audioUrl: String,
        isCancelled: () -> Boolean,
        awaitGateOpen: suspend () -> Unit,
    ) -> Unit,
) {
    private data class QueuedItem(
        val messageId: String,
        val introAudioUrl: String?,
        @Volatile var bodyAudioUrl: String?,
        val bodyReady: CompletableDeferred<String?> = CompletableDeferred(),
        @Volatile var cancelled: Boolean = false,
    )

    private val queue = Channel<QueuedItem>(Channel.UNLIMITED)
    private val itemsById = ConcurrentHashMap<String, QueuedItem>()
    @Volatile private var activeMessageId: String? = null

    private val gateLock = Any()
    private var userSpeaking: Boolean = false
    private var breathPending: Boolean = false
    private var releaseAtMs: Long = 0L

    private var externalMediaPlaying: Boolean = false
    private var mediaResumePending: Boolean = false
    private var mediaReleaseAtMs: Long = 0L

    private var activeItem: QueuedItem? = null
    private var inPlayClip: Boolean = false
    private var pausedItem: QueuedItem? = null
    private var resumePausedClipJob: Job? = null

    private var gateSignal: CompletableDeferred<Unit> = CompletableDeferred<Unit>().apply {
        complete(Unit)
    }

    init {
        scope.launch {
            for (item in queue) {
                try {
                    awaitGateOpen()
                    if (!item.cancelled) {
                        playItem(item)
                    } else {
                        itemsById.remove(item.messageId, item)
                        onItemFinished(item.messageId, true)
                    }
                } catch (err: CancellationException) {
                    throw err
                } catch (err: Exception) {
                    onItemError(item.messageId, err)
                } finally {
                    itemsById.remove(item.messageId, item)
                    onMessageDropped(item.messageId)
                }
            }
        }
    }

    fun currentMessageId(): String? = activeMessageId

    fun hasActiveOrQueuedItems(): Boolean = activeMessageId != null || itemsById.isNotEmpty()

    fun isMessageActiveOrQueued(messageId: String): Boolean {
        return activeMessageId == messageId || itemsById.containsKey(messageId)
    }

    /**
     * Thread-safe turn-taking gate control.
     *
     * On the `false -> true` transition, any actively playing clip is paused via
     * [onPauseActiveClip] and queued clips remain held. On the `true -> false`
     * transition, a paused clip resumes via [onResumeActiveClip] (or queued clips
     * continue in FIFO order) after [breathDelayMs], unless the user starts speaking
     * again, external media is active, or the paused item was cancelled.
     * Redundant calls with the current state are no-ops.
     */
    fun setUserSpeaking(speaking: Boolean) {
        if (speaking) {
            val itemToPause: QueuedItem? = synchronized(gateLock) {
                if (userSpeaking) return
                userSpeaking = true
                breathPending = false
                resumePausedClipJob?.cancel()
                resumePausedClipJob = null
                if (gateSignal.isCompleted) {
                    gateSignal = CompletableDeferred()
                }
                val current = activeItem
                if (inPlayClip && current != null && !current.cancelled && pausedItem !== current) {
                    current
                } else {
                    null
                }
            }
            if (itemToPause != null) {
                val didPause = onPauseActiveClip()
                if (didPause) {
                    var cancelledDuringPause = false
                    synchronized(gateLock) {
                        if (activeItem === itemToPause && inPlayClip && !itemToPause.cancelled) {
                            pausedItem = itemToPause
                            if (!userSpeaking) {
                                scheduleResumePausedClipLocked(itemToPause)
                            }
                        } else if (itemToPause.cancelled) {
                            cancelledDuringPause = true
                        }
                    }
                    if (cancelledDuringPause) {
                        onStopActiveClip()
                    }
                }
            }
            return
        }

        val signalToComplete: CompletableDeferred<Unit>? = synchronized(gateLock) {
            if (!userSpeaking) return
            userSpeaking = false
            if (breathDelayMs > 0L) {
                breathPending = true
                releaseAtMs = clockMs() + breathDelayMs
            } else {
                breathPending = false
            }
            val itemToResume = pausedItem
            if (itemToResume != null &&
                activeItem === itemToResume &&
                inPlayClip &&
                !itemToResume.cancelled
            ) {
                scheduleResumePausedClipLocked(itemToResume)
            } else if (itemToResume != null) {
                pausedItem = null
                resumePausedClipJob?.cancel()
                resumePausedClipJob = null
            }
            if (!externalMediaPlaying) gateSignal else null
        }
        signalToComplete?.complete(Unit)
    }

    private fun scheduleResumePausedClipLocked(expectedItem: QueuedItem) {
        resumePausedClipJob?.cancel()
        resumePausedClipJob = scope.launch {
            while (true) {
                awaitGateOpen()
                val shouldResume = synchronized(gateLock) {
                    if (pausedItem !== expectedItem ||
                        activeItem !== expectedItem ||
                        !inPlayClip ||
                        expectedItem.cancelled
                    ) {
                        if (pausedItem === expectedItem) {
                            pausedItem = null
                        }
                        return@launch
                    }
                    if (userSpeaking || externalMediaPlaying) {
                        false
                    } else {
                        val now = clockMs()
                        val breathStillWaiting = breathPending && now < releaseAtMs
                        val mediaStillWaiting = mediaResumePending && now < mediaReleaseAtMs
                        if (breathStillWaiting || mediaStillWaiting) {
                            false
                        } else {
                            pausedItem = null
                            true
                        }
                    }
                }
                if (shouldResume) {
                    onResumeActiveClip()
                    return@launch
                }
            }
        }
    }

    fun isActiveClipPaused(): Boolean = synchronized(gateLock) { pausedItem != null }

    /**
     * Separate external-media gate control (independent of [setUserSpeaking]).
     *
     * While [playing] is `true`, queued clips remain held and no new clip starts.
     * On `true -> false`, playback resumes in FIFO order after [mediaResumeDelayMs]
     * (or immediately when [immediate] is `true`, e.g. when the user disables the toggle).
     */
    fun setExternalMediaPlaying(playing: Boolean, immediate: Boolean = false) {
        val signalToComplete: CompletableDeferred<Unit>? = synchronized(gateLock) {
            if (playing) {
                if (externalMediaPlaying) return
                externalMediaPlaying = true
                mediaResumePending = false
                if (gateSignal.isCompleted) {
                    gateSignal = CompletableDeferred()
                }
                null
            } else {
                if (!externalMediaPlaying && !mediaResumePending) return
                val wasPlaying = externalMediaPlaying
                externalMediaPlaying = false
                if (immediate || mediaResumeDelayMs <= 0L) {
                    mediaResumePending = false
                    mediaReleaseAtMs = 0L
                } else if (wasPlaying) {
                    mediaResumePending = true
                    mediaReleaseAtMs = clockMs() + mediaResumeDelayMs
                }
                if (!userSpeaking) gateSignal else null
            }
        }
        signalToComplete?.complete(Unit)
    }

    fun isUserSpeaking(): Boolean = synchronized(gateLock) { userSpeaking }

    fun isExternalMediaPlaying(): Boolean = synchronized(gateLock) { externalMediaPlaying }

    fun isPlaybackHeld(): Boolean = synchronized(gateLock) {
        val now = clockMs()
        userSpeaking ||
            externalMediaPlaying ||
            (breathPending && now < releaseAtMs) ||
            (mediaResumePending && now < mediaReleaseAtMs)
    }

    suspend fun awaitGateOpen() {
        while (true) {
            var waitSignal: CompletableDeferred<Unit>? = null
            var sleepMs = 0L
            synchronized(gateLock) {
                if (userSpeaking || externalMediaPlaying) {
                    if (gateSignal.isCompleted) {
                        gateSignal = CompletableDeferred()
                    }
                    waitSignal = gateSignal
                } else {
                    val now = clockMs()
                    var maxRemaining = 0L
                    if (breathPending) {
                        val rem = releaseAtMs - now
                        if (rem > 0L) {
                            maxRemaining = maxOf(maxRemaining, rem)
                        } else {
                            breathPending = false
                        }
                    }
                    if (mediaResumePending) {
                        val rem = mediaReleaseAtMs - now
                        if (rem > 0L) {
                            maxRemaining = maxOf(maxRemaining, rem)
                        } else {
                            mediaResumePending = false
                        }
                    }
                    if (maxRemaining > 0L) {
                        sleepMs = maxRemaining
                    } else {
                        return
                    }
                }
            }
            val signal = waitSignal
            if (signal != null) {
                signal.await()
            } else if (sleepMs > 0L) {
                sleeper(sleepMs)
            }
        }
    }

    fun enqueueMessage(
        messageId: String,
        introAudioUrl: String?,
        bodyAudioUrl: String?,
    ) {
        if (itemsById.containsKey(messageId)) return
        val cleanBody = bodyAudioUrl?.trim()?.ifEmpty { null }
        val item = QueuedItem(
            messageId = messageId,
            introAudioUrl = introAudioUrl?.trim()?.ifEmpty { null },
            bodyAudioUrl = cleanBody,
        )
        if (cleanBody != null) {
            item.bodyReady.complete(cleanBody)
        }
        itemsById[messageId] = item
        if (cleanBody != null) {
            onBodyUrlAvailable(messageId, cleanBody)
        }
        queue.trySend(item)
    }

    fun onMessageAudioReady(messageId: String, audioUrl: String?, error: String?) {
        val cleanUrl = audioUrl?.trim()?.ifEmpty { null }
        val existing = itemsById[messageId]
        if (existing != null) {
            val resolvedUrl = if (error.isNullOrBlank()) cleanUrl else null
            existing.bodyAudioUrl = resolvedUrl
            if (resolvedUrl != null && !existing.cancelled) {
                onBodyUrlAvailable(messageId, resolvedUrl)
            }
            existing.bodyReady.complete(resolvedUrl)
        } else if (cleanUrl != null && error.isNullOrBlank()) {
            // Body arrived without an active queued entry (e.g. audio was synthesized quickly).
            enqueueMessage(messageId, introAudioUrl = null, bodyAudioUrl = cleanUrl)
        }
    }

    fun cancelMessage(messageId: String) {
        val item = itemsById.remove(messageId)
        if (item != null) {
            item.cancelled = true
            item.bodyReady.complete(null)
        }
        val shouldStopActive = synchronized(gateLock) {
            if (pausedItem?.messageId == messageId) {
                pausedItem = null
                resumePausedClipJob?.cancel()
                resumePausedClipJob = null
            }
            activeMessageId == messageId || activeItem?.messageId == messageId
        }
        onMessageDropped(messageId)
        if (shouldStopActive) {
            onStopActiveClip()
        }
    }

    fun clearAll() {
        val snapshot = ArrayList<Pair<String, QueuedItem>>()
        for (entry in itemsById.entries) {
            snapshot.add(entry.key to entry.value)
        }
        for ((_, item) in snapshot) {
            item.cancelled = true
            item.bodyReady.complete(null)
        }
        itemsById.clear()
        synchronized(gateLock) {
            pausedItem = null
            resumePausedClipJob?.cancel()
            resumePausedClipJob = null
        }
        for ((id, _) in snapshot) {
            onMessageDropped(id)
        }
        onStopActiveClip()
    }

    fun release() {
        clearAll()
        queue.close()
    }

    private suspend fun playItem(item: QueuedItem) {
        if (!canPlayItem()) {
            itemsById.remove(item.messageId, item)
            onItemFinished(item.messageId, item.cancelled)
            return
        }

        activeMessageId = item.messageId
        synchronized(gateLock) {
            activeItem = item
            inPlayClip = false
        }
        try {
            if (!item.introAudioUrl.isNullOrBlank() && !item.cancelled) {
                awaitGateOpen()
                if (!item.cancelled) {
                    runClip(item, item.introAudioUrl)
                }
            }

            if (item.cancelled) return

            val bodyUrl = item.bodyAudioUrl ?: withTimeoutOrNull(bodyReadyTimeoutMs) {
                item.bodyReady.await()
            }

            if (!bodyUrl.isNullOrBlank() && !item.cancelled) {
                awaitGateOpen()
                if (!item.cancelled) {
                    runClip(item, bodyUrl)
                }
            }
        } finally {
            synchronized(gateLock) {
                inPlayClip = false
                if (activeItem === item) {
                    activeItem = null
                }
                if (pausedItem === item) {
                    pausedItem = null
                    resumePausedClipJob?.cancel()
                    resumePausedClipJob = null
                }
            }
            if (activeMessageId == item.messageId) {
                activeMessageId = null
            }
            itemsById.remove(item.messageId, item)
            onItemFinished(item.messageId, item.cancelled)
        }
    }

    private suspend fun runClip(item: QueuedItem, audioUrl: String) {
        synchronized(gateLock) {
            inPlayClip = true
        }
        try {
            playClip(audioUrl, { item.cancelled }, ::awaitGateOpen)
        } finally {
            synchronized(gateLock) {
                inPlayClip = false
                if (pausedItem === item) {
                    pausedItem = null
                    resumePausedClipJob?.cancel()
                    resumePausedClipJob = null
                }
            }
        }
    }

    companion object {
        const val DEFAULT_BREATH_DELAY_MS = 250L
        const val DEFAULT_MEDIA_RESUME_DELAY_MS = 600L
        const val DEFAULT_BODY_READY_TIMEOUT_MS = 20_000L
    }
}
