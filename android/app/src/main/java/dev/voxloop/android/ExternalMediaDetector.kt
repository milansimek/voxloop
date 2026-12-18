package dev.voxloop.android

import android.content.Context
import android.media.AudioAttributes
import android.media.AudioManager
import android.media.AudioPlaybackConfiguration
import android.os.Handler
import android.os.Looper
import android.util.Log
import java.util.concurrent.atomic.AtomicBoolean

data class PlaybackSnapshot(
    val usage: Int,
    val contentType: Int,
)

/**
 * Pure Kotlin policy detecting whether another app is actively playing video, music, podcasts,
 * or game audio without self-triggering on VoxLoop's own TTS playback or sticking on paused
 * browser/YouTube AudioTracks.
 */
object ExternalMediaPolicy {

    fun isMediaUsage(usage: Int): Boolean =
        usage == AudioAttributes.USAGE_MEDIA || usage == AudioAttributes.USAGE_GAME

    fun isExternalMediaActive(
        configs: List<PlaybackSnapshot>,
        isMusicActive: Boolean,
        ourTtsPlaying: Boolean,
    ): Boolean {
        if (!ourTtsPlaying) {
            return isMusicActive
        }
        if (!isMusicActive) {
            return false
        }
        val hasNonSpeechMedia = configs.any {
            isMediaUsage(it.usage) && it.contentType != AudioAttributes.CONTENT_TYPE_SPEECH
        }
        if (hasNonSpeechMedia) return true
        return configs.count { isMediaUsage(it.usage) } >= 2
    }
}

/**
 * Observes Android's [AudioManager.AudioPlaybackCallback] to detect active external media
 * playback in real time and notify the TTS queue gate. Uses a lightweight active-only 500ms
 * poll exclusively while external media is active so paused browser/YouTube players release
 * the gate promptly with zero idle battery overhead.
 */
class ExternalMediaDetector(
    context: Context,
    private val isOurTtsPlaying: () -> Boolean,
    private val onExternalMediaChanged: (Boolean) -> Unit,
) {
    private val audioManager = context.getSystemService(Context.AUDIO_SERVICE) as AudioManager
    private val mainHandler = Handler(Looper.getMainLooper())
    private val registered = AtomicBoolean(false)
    @Volatile private var lastExternalMediaActive: Boolean = false

    val isExternalMediaPlaying: Boolean
        get() = lastExternalMediaActive

    private val activePollRunnable = Runnable {
        if (registered.get() && lastExternalMediaActive) {
            refresh()
        }
    }

    private val playbackCallback = object : AudioManager.AudioPlaybackCallback() {
        override fun onPlaybackConfigChanged(configs: MutableList<AudioPlaybackConfiguration>) {
            evaluateConfigs(configs)
        }
    }

    fun start() {
        if (registered.compareAndSet(false, true)) {
            runCatching {
                audioManager.registerAudioPlaybackCallback(playbackCallback, null)
            }.onFailure { err ->
                Log.w(TAG, "Failed registering AudioPlaybackCallback", err)
                registered.set(false)
            }
        }
        refresh(forceNotify = true)
    }

    fun stop() {
        mainHandler.removeCallbacks(activePollRunnable)
        if (registered.compareAndSet(true, false)) {
            runCatching {
                audioManager.unregisterAudioPlaybackCallback(playbackCallback)
            }.onFailure { err ->
                Log.w(TAG, "Failed unregistering AudioPlaybackCallback", err)
            }
        }
        if (lastExternalMediaActive) {
            lastExternalMediaActive = false
            onExternalMediaChanged(false)
        }
    }

    fun refresh(forceNotify: Boolean = false) {
        val configs = runCatching { audioManager.activePlaybackConfigurations }.getOrDefault(emptyList())
        evaluateConfigs(configs, forceNotify = forceNotify)
    }

    private fun evaluateConfigs(
        configs: List<AudioPlaybackConfiguration>,
        forceNotify: Boolean = false,
    ) {
        val snapshots = configs.mapNotNull { cfg ->
            runCatching {
                val attrs = cfg.audioAttributes
                PlaybackSnapshot(usage = attrs.usage, contentType = attrs.contentType)
            }.getOrNull()
        }
        val musicActive = runCatching { audioManager.isMusicActive }.getOrDefault(false)
        val active = ExternalMediaPolicy.isExternalMediaActive(
            configs = snapshots,
            isMusicActive = musicActive,
            ourTtsPlaying = isOurTtsPlaying(),
        )
        val changed = active != lastExternalMediaActive
        lastExternalMediaActive = active
        syncActivePoll(active)
        if (changed || forceNotify) {
            onExternalMediaChanged(active)
        }
    }

    private fun syncActivePoll(active: Boolean) {
        mainHandler.removeCallbacks(activePollRunnable)
        if (active && registered.get()) {
            mainHandler.postDelayed(activePollRunnable, ACTIVE_POLL_INTERVAL_MS)
        }
    }

    companion object {
        private const val TAG = "ExternalMediaDetector"
        private const val ACTIVE_POLL_INTERVAL_MS = 500L
    }
}
