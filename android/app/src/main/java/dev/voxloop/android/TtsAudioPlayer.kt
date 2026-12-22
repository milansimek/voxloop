package dev.voxloop.android

import android.content.Context
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.media.MediaPlayer
import android.media.PlaybackParams
import android.util.Log
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineExceptionHandler
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.cancel
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import java.io.File
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference
import kotlin.coroutines.resume

/**
 * Serialized background TTS audio queue backed by [MediaPlayer] with speech
 * [AudioAttributes], transient ducking audio focus, two-stage intro + async body
 * audio support (`message_created` + `message_audio_ready`), parallel body audio
 * prefetching, turn-taking deferral while the user speaks, and external-media deferral.
 */
class TtsAudioPlayer(
    private val context: Context,
    private val apiClient: VoxLoopApiClient,
    private val getServerUrl: () -> String,
    private val getToken: () -> String,
    private val onPlayingChanged: (playing: Boolean, messageId: String?) -> Unit,
    private val onMessageFinished: (messageId: String, cancelled: Boolean) -> Unit = { _, _ -> },
    initialPlaybackRate: Float = VoxLoopPrefs.DEFAULT_PLAYBACK_RATE,
) {
    private data class PrefetchEntry(
        val audioUrl: String,
        val deferred: Deferred<File?>,
        val fileRef: AtomicReference<File?> = AtomicReference(null),
    )

    private val coroutineErrorHandler = CoroutineExceptionHandler { _, err ->
        Log.e(TAG, "Uncaught coroutine error in TtsAudioPlayer", err)
    }
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO + coroutineErrorHandler)
    private val activeClipStopper = AtomicReference<(() -> Unit)?>(null)
    private val activePlayerLock = Any()
    private var activePlayer: MediaPlayer? = null
    @Volatile private var playbackRate: Float = VoxLoopPrefs.sanitizePlaybackRate(initialPlaybackRate)
    private val prefetchedByMessage = ConcurrentHashMap<String, PrefetchEntry>()

    private val audioManager = context.getSystemService(Context.AUDIO_SERVICE) as AudioManager
    private val speechAttributes = AudioAttributes.Builder()
        .setUsage(AudioAttributes.USAGE_MEDIA)
        .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
        .build()

    private val focusRequest: AudioFocusRequest = AudioFocusRequest.Builder(
        AudioManager.AUDIOFOCUS_GAIN_TRANSIENT_MAY_DUCK,
    )
        .setAudioAttributes(speechAttributes)
        .setAcceptsDelayedFocusGain(false)
        .build()

    private val playbackQueue: TtsPlaybackQueue = TtsPlaybackQueue(
        scope = scope,
        breathDelayMs = TtsPlaybackQueue.DEFAULT_BREATH_DELAY_MS,
        mediaResumeDelayMs = TtsPlaybackQueue.DEFAULT_MEDIA_RESUME_DELAY_MS,
        bodyReadyTimeoutMs = BODY_READY_TIMEOUT_MS,
        canPlayItem = { UrlValidator.isSafeHttpUrl(getServerUrl()) },
        onStopActiveClip = { stopActiveMediaPlayer() },
        onBodyUrlAvailable = { messageId, bodyAudioUrl ->
            prefetchBodyAudio(messageId, bodyAudioUrl)
        },
        onMessageDropped = { messageId ->
            cleanupPrefetch(messageId)
        },
        onItemFinished = { messageId, cancelled ->
            abandonAudioFocus()
            onMessageFinished(messageId, cancelled)
        },
        onItemError = { messageId, err ->
            Log.w(TAG, "TTS playback item failed for $messageId", err)
        },
        playClip = { audioUrl, isCancelled, awaitGateOpen ->
            val serverUrl = getServerUrl()
            val token = getToken()
            if (UrlValidator.isSafeHttpUrl(serverUrl)) {
                downloadAndPlay(
                    messageId = playbackQueue.currentMessageId(),
                    serverUrl = serverUrl,
                    token = token,
                    audioUrl = audioUrl,
                    isCancelled = isCancelled,
                    awaitGateOpen = awaitGateOpen,
                )
            }
        },
    )

    fun currentMessageId(): String? = playbackQueue.currentMessageId()

    fun hasActiveOrQueuedItems(): Boolean = playbackQueue.hasActiveOrQueuedItems()

    fun isMessageActiveOrQueued(messageId: String): Boolean = playbackQueue.isMessageActiveOrQueued(messageId)

    fun setUserSpeaking(speaking: Boolean) {
        playbackQueue.setUserSpeaking(speaking)
    }

    fun setExternalMediaPlaying(playing: Boolean, immediate: Boolean = false) {
        playbackQueue.setExternalMediaPlaying(playing, immediate = immediate)
    }

    fun getPlaybackRate(): Float = playbackRate

    fun setPlaybackRate(rate: Float) {
        val sanitized = VoxLoopPrefs.sanitizePlaybackRate(rate)
        val previous = playbackRate
        playbackRate = sanitized
        if (previous != sanitized) {
            Log.d(TAG, "TTS playback rate updated: ${previous}x -> ${sanitized}x")
        }
        synchronized(activePlayerLock) {
            val player = activePlayer ?: return
            applyPlaybackRateIfPlayingLocked(player, sanitized)
        }
    }

    fun enqueueMessage(
        messageId: String,
        introAudioUrl: String?,
        bodyAudioUrl: String?,
    ) {
        Log.d(
            TAG,
            "Enqueue TTS messageId=$messageId hasIntro=${!introAudioUrl.isNullOrBlank()} hasBody=${!bodyAudioUrl.isNullOrBlank()}",
        )
        playbackQueue.enqueueMessage(messageId, introAudioUrl, bodyAudioUrl)
    }

    fun onMessageAudioReady(messageId: String, audioUrl: String?, error: String?) {
        Log.d(
            TAG,
            "TTS audio ready messageId=$messageId hasUrl=${!audioUrl.isNullOrBlank()} hasError=${!error.isNullOrBlank()}",
        )
        playbackQueue.onMessageAudioReady(messageId, audioUrl, error)
    }

    fun cancelMessage(messageId: String) {
        Log.d(TAG, "Cancel TTS messageId=$messageId")
        playbackQueue.cancelMessage(messageId)
    }

    fun clearAll() {
        Log.d(TAG, "Clear all queued TTS playback")
        playbackQueue.clearAll()
        cleanupAllPrefetches()
    }

    fun release() {
        playbackQueue.release()
        cleanupAllPrefetches()
        scope.cancel()
        abandonAudioFocus()
    }

    private fun prefetchBodyAudio(messageId: String, audioUrl: String) {
        val serverUrl = getServerUrl()
        if (!UrlValidator.isSafeHttpUrl(serverUrl)) return
        val token = getToken()

        val existing = prefetchedByMessage[messageId]
        if (existing != null && existing.audioUrl == audioUrl) return
        if (existing != null) {
            cleanupPrefetch(messageId)
        }

        val fileRef = AtomicReference<File?>(null)
        val deferred = scope.async(Dispatchers.IO) {
            downloadClipToTempFile(serverUrl, token, audioUrl, fileRef)
        }
        val entry = PrefetchEntry(audioUrl = audioUrl, deferred = deferred, fileRef = fileRef)
        val prev = prefetchedByMessage.put(messageId, entry)
        if (prev != null && prev !== entry) {
            disposePrefetchEntry(prev)
        }
    }

    private fun cleanupPrefetch(messageId: String) {
        val entry = prefetchedByMessage.remove(messageId) ?: return
        disposePrefetchEntry(entry)
    }

    private fun cleanupAllPrefetches() {
        val entries = prefetchedByMessage.values.toList()
        prefetchedByMessage.clear()
        for (entry in entries) {
            disposePrefetchEntry(entry)
        }
    }

    private fun disposePrefetchEntry(entry: PrefetchEntry) {
        entry.deferred.cancel()
        entry.fileRef.getAndSet(null)?.let { file ->
            runCatching { file.delete() }
        }
    }

    private suspend fun takePrefetchedFile(messageId: String?, audioUrl: String): File? {
        if (messageId == null) return null
        val entry = prefetchedByMessage[messageId] ?: return null
        if (entry.audioUrl != audioUrl) return null
        if (!prefetchedByMessage.remove(messageId, entry)) return null
        return try {
            val file = entry.deferred.await()
            entry.fileRef.set(null)
            if (file != null && file.exists() && file.length() > 0L) file else {
                file?.let { runCatching { it.delete() } }
                null
            }
        } catch (err: CancellationException) {
            entry.fileRef.getAndSet(null)?.let { runCatching { it.delete() } }
            throw err
        } catch (_: Exception) {
            entry.fileRef.getAndSet(null)?.let { runCatching { it.delete() } }
            null
        }
    }

    private suspend fun downloadClipToTempFile(
        serverUrl: String,
        token: String,
        audioUrl: String,
        fileRef: AtomicReference<File?>? = null,
    ): File? {
        val initialExt = guessExtension(audioUrl, contentType = null)
        val cacheDir = File(context.cacheDir, "voxloop_tts").apply { mkdirs() }
        val tempFile = File.createTempFile("clip_", initialExt, cacheDir)
        fileRef?.set(tempFile)
        var finalFile = tempFile
        return try {
            Log.d(TAG, "Downloading TTS clip url=$audioUrl")
            val contentType = withContext(Dispatchers.IO) {
                apiClient.downloadAudioToFile(serverUrl, token, audioUrl, tempFile)
            }
            if (!tempFile.exists() || tempFile.length() == 0L) {
                Log.w(TAG, "Downloaded empty TTS clip url=$audioUrl")
                runCatching { tempFile.delete() }
                fileRef?.compareAndSet(tempFile, null)
                return null
            }
            val resolvedExt = guessExtension(audioUrl, contentType)
            if (!tempFile.name.endsWith(resolvedExt)) {
                val renamed = File(cacheDir, "${tempFile.nameWithoutExtension}$resolvedExt")
                if (tempFile.renameTo(renamed)) {
                    finalFile = renamed
                    fileRef?.set(renamed)
                }
            }
            finalFile
        } catch (err: CancellationException) {
            runCatching { finalFile.delete() }
            if (finalFile !== tempFile) runCatching { tempFile.delete() }
            fileRef?.set(null)
            throw err
        } catch (err: Exception) {
            Log.w(TAG, "Failed downloading TTS clip $audioUrl", err)
            runCatching { finalFile.delete() }
            if (finalFile !== tempFile) runCatching { tempFile.delete() }
            fileRef?.set(null)
            null
        }
    }

    private suspend fun downloadAndPlay(
        messageId: String?,
        serverUrl: String,
        token: String,
        audioUrl: String,
        isCancelled: () -> Boolean,
        awaitGateOpen: suspend () -> Unit,
    ) {
        var playFile: File? = null
        try {
            playFile = takePrefetchedFile(messageId, audioUrl)
                ?: downloadClipToTempFile(serverUrl, token, audioUrl)

            if (playFile == null) return
            if (isCancelled()) {
                Log.d(TAG, "TTS clip cancelled after download url=$audioUrl")
                return
            }

            // Re-check turn-taking and external-media gates right before starting playback.
            awaitGateOpen()
            if (isCancelled()) {
                Log.d(TAG, "TTS clip cancelled while waiting on playback gate url=$audioUrl")
                return
            }

            val clipTimeoutMs = effectiveMaxClipPlayMs(playbackRate)
            Log.d(
                TAG,
                "Playing TTS clip url=$audioUrl bytes=${playFile.length()} rate=${playbackRate}x",
            )
            requestAudioFocus()
            onPlayingChanged(true, messageId)
            try {
                val completed = withTimeoutOrNull(clipTimeoutMs) {
                    playFileBlocking(playFile)
                    true
                }
                if (completed == null) {
                    Log.w(TAG, "TTS clip playback timed out after ${clipTimeoutMs}ms: $audioUrl")
                    activeClipStopper.getAndSet(null)?.invoke()
                }
            } finally {
                onPlayingChanged(false, messageId)
            }
        } catch (err: CancellationException) {
            throw err
        } catch (err: Exception) {
            Log.w(TAG, "Failed downloading/playing audio clip $audioUrl", err)
        } finally {
            playFile?.let { runCatching { it.delete() } }
        }
    }

    private suspend fun playFileBlocking(file: File) = suspendCancellableCoroutine<Unit> { cont ->
        val player = MediaPlayer()
        val finished = AtomicBoolean(false)
        lateinit var stopper: () -> Unit

        fun finish(stopFirst: Boolean) {
            if (!finished.compareAndSet(false, true)) return
            activeClipStopper.compareAndSet(stopper, null)
            synchronized(activePlayerLock) {
                if (activePlayer === player) {
                    activePlayer = null
                }
                if (stopFirst) {
                    runCatching {
                        if (player.isPlaying) player.stop()
                    }
                }
                runCatching { player.release() }
            }
            if (cont.isActive) {
                cont.resume(Unit)
            }
        }

        stopper = { finish(stopFirst = true) }
        activeClipStopper.set(stopper)

        try {
            player.setAudioAttributes(speechAttributes)
            player.setDataSource(file.absolutePath)
            player.setOnCompletionListener { finish(stopFirst = false) }
            player.setOnErrorListener { _, what, extra ->
                Log.w(TAG, "MediaPlayer error what=$what extra=$extra")
                finish(stopFirst = false)
                true
            }
            player.setOnPreparedListener { mp ->
                if (finished.get() || !cont.isActive) {
                    finish(stopFirst = false)
                    return@setOnPreparedListener
                }
                val started = synchronized(activePlayerLock) {
                    if (finished.get() || !cont.isActive) {
                        false
                    } else {
                        try {
                            mp.start()
                            activePlayer = mp
                            val rate = playbackRate
                            if (rate != VoxLoopPrefs.DEFAULT_PLAYBACK_RATE) {
                                applyPlaybackRateLocked(mp, rate)
                            }
                            true
                        } catch (err: Exception) {
                            Log.w(TAG, "MediaPlayer start failed", err)
                            false
                        }
                    }
                }
                if (!started) {
                    finish(stopFirst = false)
                }
            }
            cont.invokeOnCancellation {
                finish(stopFirst = true)
            }
            player.prepareAsync()
        } catch (err: Exception) {
            Log.w(TAG, "MediaPlayer setup failed", err)
            finish(stopFirst = false)
        }
    }

    private fun applyPlaybackRateIfPlayingLocked(player: MediaPlayer, rate: Float) {
        try {
            if (player.isPlaying) {
                applyPlaybackRateLocked(player, rate)
            }
        } catch (err: Exception) {
            Log.w(TAG, "Failed updating live MediaPlayer playback rate to ${rate}x", err)
        }
    }

    private fun applyPlaybackRateLocked(player: MediaPlayer, rate: Float) {
        try {
            val params = runCatching { player.playbackParams }.getOrElse { PlaybackParams() }
            params.speed = rate
            params.pitch = 1.0f
            player.playbackParams = params
        } catch (err: Exception) {
            Log.w(TAG, "Failed applying MediaPlayer playback rate ${rate}x; continuing at default speed", err)
        }
    }

    private fun stopActiveMediaPlayer() {
        val stopper = activeClipStopper.getAndSet(null) ?: return
        Log.d(TAG, "Stopping active MediaPlayer clip")
        stopper.invoke()
    }

    private fun requestAudioFocus() {
        runCatching { audioManager.requestAudioFocus(focusRequest) }
    }

    private fun abandonAudioFocus() {
        runCatching { audioManager.abandonAudioFocusRequest(focusRequest) }
    }

    private fun guessExtension(url: String, contentType: String? = null): String {
        val mime = contentType?.substringBefore(';')?.trim()?.lowercase(Locale.ROOT).orEmpty()
        when (mime) {
            "audio/mpeg", "audio/mp3" -> return ".mp3"
            "audio/wav", "audio/x-wav", "audio/wave" -> return ".wav"
            "audio/ogg", "audio/opus", "application/ogg" -> return ".ogg"
            "audio/mp4", "audio/aac", "audio/m4a" -> return ".m4a"
        }
        val clean = url.substringBefore('?').substringBefore('#').lowercase(Locale.ROOT)
        return when {
            clean.endsWith(".mp3") -> ".mp3"
            clean.endsWith(".wav") -> ".wav"
            clean.endsWith(".ogg") || clean.endsWith(".opus") -> ".ogg"
            clean.endsWith(".m4a") || clean.endsWith(".aac") -> ".m4a"
            else -> ".ogg"
        }
    }

    companion object {
        private const val TAG = "TtsAudioPlayer"
        private const val BODY_READY_TIMEOUT_MS = 20_000L
        internal const val MAX_CLIP_PLAY_MS = 180_000L

        internal fun effectiveMaxClipPlayMs(rate: Float): Long {
            val sanitized = VoxLoopPrefs.sanitizePlaybackRate(rate)
            return if (sanitized < VoxLoopPrefs.DEFAULT_PLAYBACK_RATE) {
                (MAX_CLIP_PLAY_MS / sanitized).toLong()
            } else {
                MAX_CLIP_PLAY_MS
            }
        }
    }
}
