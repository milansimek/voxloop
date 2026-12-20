package dev.voxloop.android

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import java.util.concurrent.ConcurrentHashMap

/**
 * Pure Kotlin serialized FIFO playback queue with two-stage intro + async body
 * audio support, a thread-safe turn-taking gate that defers agent playback while
 * the user is speaking or transcribing, and a separate external-media gate that
 * holds agent audio while another app plays video/audio.
 */
class TtsPlaybackQueue(
    private val scope: CoroutineScope,
    private val breathDelayMs: Long = DEFAULT_BREATH_DELAY_MS,
    private val mediaResumeDelayMs: Long = DEFAULT_MEDIA_RESUME_DELAY_MS,
    private val bodyReadyTimeoutMs: Long = DEFAULT_BODY_READY_TIMEOUT_MS,
    private val clockMs: () -> Long = { System.nanoTime() / 1_000_000L },
    private val sleeper: suspend (Long) -> Unit = { delay(it) },
    private val canPlayItem: () -> Boolean = { true },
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
     * While [speaking] is `true`, queued clips remain held and no new clip starts.
     * On the `true -> false` transition, playback resumes in FIFO order after
     * [breathDelayMs] unless the user starts speaking again (or external media is active).
     * Redundant calls with the current state are no-ops.
     */
    fun setUserSpeaking(speaking: Boolean) {
        val signalToComplete: CompletableDeferred<Unit>? = synchronized(gateLock) {
            if (speaking) {
                if (userSpeaking) return
                userSpeaking = true
                breathPending = false
                if (gateSignal.isCompleted) {
                    gateSignal = CompletableDeferred()
                }
                null
            } else {
                if (!userSpeaking) return
                userSpeaking = false
                if (breathDelayMs > 0L) {
                    breathPending = true
                    releaseAtMs = clockMs() + breathDelayMs
                } else {
                    breathPending = false
                }
                if (!externalMediaPlaying) gateSignal else null
            }
        }
        signalToComplete?.complete(Unit)
    }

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
        onMessageDropped(messageId)
        if (activeMessageId == messageId) {
            onStopActiveClip()
        }
    }

    fun clearAll() {
        val ids = itemsById.keys.toList()
        for (item in itemsById.values) {
            item.cancelled = true
            item.bodyReady.complete(null)
        }
        itemsById.clear()
        for (id in ids) {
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
        try {
            if (!item.introAudioUrl.isNullOrBlank() && !item.cancelled) {
                awaitGateOpen()
                if (!item.cancelled) {
                    playClip(item.introAudioUrl, { item.cancelled }, ::awaitGateOpen)
                }
            }

            if (item.cancelled) return

            val bodyUrl = item.bodyAudioUrl ?: withTimeoutOrNull(bodyReadyTimeoutMs) {
                item.bodyReady.await()
            }

            if (!bodyUrl.isNullOrBlank() && !item.cancelled) {
                awaitGateOpen()
                if (!item.cancelled) {
                    playClip(bodyUrl, { item.cancelled }, ::awaitGateOpen)
                }
            }
        } finally {
            if (activeMessageId == item.messageId) {
                activeMessageId = null
            }
            itemsById.remove(item.messageId, item)
            onItemFinished(item.messageId, item.cancelled)
        }
    }

    companion object {
        const val DEFAULT_BREATH_DELAY_MS = 250L
        const val DEFAULT_MEDIA_RESUME_DELAY_MS = 600L
        const val DEFAULT_BODY_READY_TIMEOUT_MS = 20_000L
    }
}
