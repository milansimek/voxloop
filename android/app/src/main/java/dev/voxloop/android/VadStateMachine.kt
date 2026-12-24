package dev.voxloop.android

import kotlin.math.max
import kotlin.math.min
import kotlin.math.sqrt

enum class VadPhase {
    IDLE,
    LISTENING,
    SPEAKING,
    ECHO_GATED,
}

data class VadFrameResult(
    val phase: VadPhase,
    val micLevel: Float,
    val completedUtterancePcm: ShortArray? = null,
    val earlyProbePcm: ShortArray? = null,
)

/**
 * Pure Kotlin continuous Voice Activity Detection state machine operating on 20 ms
 * frames of 16 kHz mono 16-bit PCM audio.
 *
 * Features:
 * - 400 ms circular pre-roll buffer so initial consonants are never clipped.
 * - Adaptive ambient noise floor + configurable sensitivity threshold & onset duration.
 * - Speech-vs-click onset classifier (crest factor, zero-crossing rate, 4-subframe steadiness)
 *   to reject typing, mouse clicks, desk thumps, and high-frequency hiss without clipping active speech.
 * - Configurable trailing silence timeout (default 3000 ms) + 180 s (3 min) max utterance cap.
 * - Self-playback echo gate (active during TTS playback + 450 ms post-playback cooldown).
 */
class VadStateMachine(
    @Volatile var silenceTimeoutMs: Long = VoxLoopPrefs.DEFAULT_SILENCE_TIMEOUT_MS,
    @Volatile var sensitivity: VadSensitivity = VadSensitivity.MEDIUM,
) {
    private val stateLock = Any()
    private val preRollFrames = ArrayDeque<ShortArray>(PRE_ROLL_FRAME_COUNT + 2)
    private val onsetFrames = ArrayList<ShortArray>(
        max(VadSensitivity.entries.maxOf { it.onsetFrames }, BARGE_IN_ONSET_FRAMES) + MAX_ONSET_DIP_FRAMES + 2,
    )
    private val utteranceFrames = ArrayList<ShortArray>(256)

    @Volatile private var noiseFloorRms = INITIAL_NOISE_FLOOR
    @Volatile private var lastOnsetThreshold = max(sensitivity.minRms, INITIAL_NOISE_FLOOR * sensitivity.noiseMultiplier)
    @Volatile private var lastFrameRms = 0f
    @Volatile private var lastPhase = VadPhase.IDLE
    @Volatile private var speaking = false
    private var onsetActiveFrames = 0
    private var onsetDipFrames = 0
    private var trailingSilenceMs = 0L
    private var utteranceDurationMs = 0L
    private var speechDurationMs = 0L
    private var earlyProbeEmitted = false

    @Volatile private var ttsPlaying = false
    @Volatile private var ttsEndedAtMs = 0L
    @Volatile private var cancelCooldownUntilMs = 0L
    @Volatile private var bargeInActive = false
    @Volatile private var bargeInStrictSpeaker = false

    val currentNoiseFloorRms: Float
        get() = noiseFloorRms

    val currentOnsetThreshold: Float
        get() = lastOnsetThreshold

    val currentLastFrameRms: Float
        get() = lastFrameRms

    val currentPhase: VadPhase
        get() = lastPhase

    fun setTtsPlaying(playing: Boolean, nowMs: Long) {
        synchronized(stateLock) {
            if (playing) {
                ttsPlaying = true
            } else if (ttsPlaying) {
                // Record cooldown timestamp before clearing ttsPlaying so concurrent readers
                // never observe an un-gated gap immediately after playback ends.
                ttsEndedAtMs = if (bargeInActive) 0L else nowMs
                ttsPlaying = false
            }
        }
    }

    fun setBargeInConfig(active: Boolean, strictSpeaker: Boolean) {
        synchronized(stateLock) {
            bargeInActive = active
            bargeInStrictSpeaker = active && strictSpeaker
        }
    }

    fun isEchoGated(nowMs: Long): Boolean = synchronized(stateLock) {
        isEchoGatedLocked(nowMs)
    }

    private fun isEchoGatedLocked(nowMs: Long): Boolean {
        if (bargeInActive) return false
        if (ttsPlaying) return true
        return ttsEndedAtMs > 0L && (nowMs - ttsEndedAtMs) < TTS_ECHO_COOLDOWN_MS
    }

    fun isSpeaking(): Boolean = synchronized(stateLock) { speaking }

    fun reset() {
        synchronized(stateLock) {
            cancelCooldownUntilMs = 0L
            resetLocked(resetNoiseFloor = true)
        }
    }

    /**
     * Immediately discards any in-progress speech, onset, or pre-roll audio while preserving the
     * learned ambient [noiseFloorRms], transitions back to LISTENING (or ECHO_GATED if TTS is
     * active), and starts a brief post-cancel cooldown so trailing words don't immediately
     * re-trigger a new utterance.
     *
     * Returns `true` if there was active speech, onset, or buffered utterance audio to discard.
     */
    fun discardCurrentUtterance(
        nowMs: Long = 0L,
        cooldownMs: Long = DEFAULT_CANCEL_COOLDOWN_MS,
    ): Boolean = synchronized(stateLock) {
        val hadActive = speaking ||
            onsetActiveFrames > 0 ||
            onsetFrames.isNotEmpty() ||
            utteranceFrames.isNotEmpty()
        resetLocked(resetNoiseFloor = false)
        lastPhase = if (isEchoGatedLocked(nowMs)) VadPhase.ECHO_GATED else VadPhase.LISTENING
        cancelCooldownUntilMs = if (cooldownMs > 0L && nowMs > 0L) nowMs + cooldownMs else 0L
        hadActive
    }

    private fun resetLocked(resetNoiseFloor: Boolean = true) {
        preRollFrames.clear()
        onsetFrames.clear()
        utteranceFrames.clear()
        if (resetNoiseFloor) {
            noiseFloorRms = INITIAL_NOISE_FLOOR
        }
        val sens = sensitivity
        lastOnsetThreshold = max(sens.minRms, noiseFloorRms * sens.noiseMultiplier)
        lastFrameRms = 0f
        lastPhase = VadPhase.IDLE
        speaking = false
        onsetActiveFrames = 0
        onsetDipFrames = 0
        trailingSilenceMs = 0L
        utteranceDurationMs = 0L
        speechDurationMs = 0L
        earlyProbeEmitted = false
    }

    /**
     * Finalizes and returns any in-progress utterance with at least [MIN_UTTERANCE_MS] of
     * captured speech, then resets the VAD state machine. Returns null when not speaking or
     * when the captured speech is shorter than [MIN_UTTERANCE_MS].
     */
    fun flushPendingUtterance(): ShortArray? = synchronized(stateLock) {
        flushPendingUtteranceLocked()
    }

    private fun flushPendingUtteranceLocked(): ShortArray? {
        if (!speaking || utteranceFrames.isEmpty()) {
            return null
        }
        val shouldEmit = utteranceDurationMs >= MIN_UTTERANCE_MS && speechDurationMs >= MIN_UTTERANCE_MS
        val completed = if (shouldEmit) {
            finalizeUtteranceLocked(trimTrailingSilence = true)
        } else {
            null
        }
        resetLocked(resetNoiseFloor = false)
        return completed
    }

    fun processFrame(frame: ShortArray, nowMs: Long): VadFrameResult = synchronized(stateLock) {
        if (cancelCooldownUntilMs > 0L && nowMs >= cancelCooldownUntilMs) {
            cancelCooldownUntilMs = 0L
        }

        if (isEchoGatedLocked(nowMs)) {
            val flushed = if (speaking) flushPendingUtteranceLocked() else null
            if (flushed == null && (speaking || onsetFrames.isNotEmpty() || preRollFrames.isNotEmpty())) {
                resetLocked(resetNoiseFloor = false)
            }
            lastFrameRms = 0f
            lastPhase = VadPhase.ECHO_GATED
            return@synchronized VadFrameResult(
                phase = VadPhase.ECHO_GATED,
                micLevel = 0f,
                completedUtterancePcm = flushed,
            )
        }

        if (cancelCooldownUntilMs > 0L && nowMs < cancelCooldownUntilMs) {
            lastFrameRms = 0f
            lastPhase = VadPhase.LISTENING
            return@synchronized VadFrameResult(
                phase = VadPhase.LISTENING,
                micLevel = 0f,
            )
        }

        val rms = computeRms(frame)
        val sens = sensitivity
        val inBargeInWindow = ttsPlaying && bargeInActive
        val strictBargeIn = inBargeInWindow && bargeInStrictSpeaker
        val baseOnsetThreshold = max(sens.minRms, noiseFloorRms * sens.noiseMultiplier)
        val onsetThreshold = if (strictBargeIn) {
            baseOnsetThreshold * BARGE_IN_STRICT_SPEAKER_MULTIPLIER
        } else {
            baseOnsetThreshold
        }
        val requiredOnsetFrames = if (inBargeInWindow) {
            max(sens.onsetFrames, BARGE_IN_ONSET_FRAMES)
        } else {
            sens.onsetFrames
        }
        lastFrameRms = rms
        lastOnsetThreshold = onsetThreshold
        val sustainThreshold = baseOnsetThreshold * SUSTAIN_HYSTERESIS_RATIO
        val normalizedLevel = normalizeMicLevel(rms, onsetThreshold)
        val frameCopy = frame.copyOf()

        if (!speaking) {
            val isSpeechEnergy = isSpeechLikeOnsetFrame(frame, rms, onsetThreshold)
            if (isSpeechEnergy) {
                onsetActiveFrames += 1
                onsetFrames.add(frameCopy)

                if (onsetActiveFrames >= requiredOnsetFrames) {
                    // Speech confirmed: stitch pre-roll + onset frames into active utterance.
                    speaking = true
                    earlyProbeEmitted = false
                    trailingSilenceMs = 0L
                    speechDurationMs = onsetActiveFrames * FRAME_DURATION_MS
                    utteranceFrames.clear()
                    val preRollKeepCount = if (strictBargeIn) {
                        min(preRollFrames.size, BARGE_IN_STRICT_PRE_ROLL_FRAMES)
                    } else {
                        preRollFrames.size
                    }
                    val preRollStartIdx = preRollFrames.size - preRollKeepCount
                    for (idx in preRollStartIdx until preRollFrames.size) {
                        utteranceFrames.add(preRollFrames[idx])
                    }
                    preRollFrames.clear()
                    utteranceFrames.addAll(onsetFrames)
                    onsetFrames.clear()
                    onsetActiveFrames = 0
                    onsetDipFrames = 0
                    utteranceDurationMs = utteranceFrames.size * FRAME_DURATION_MS
                    lastPhase = VadPhase.SPEAKING
                    return@synchronized VadFrameResult(phase = VadPhase.SPEAKING, micLevel = normalizedLevel)
                }
            } else if (onsetActiveFrames > 0 && onsetDipFrames < MAX_ONSET_DIP_FRAMES) {
                // Tolerate a single brief 20 ms consonant dip during onset confirmation.
                onsetDipFrames += 1
                onsetFrames.add(frameCopy)
            } else {
                // Brief click/tap failed onset confirmation — fold frames into pre-roll & update noise floor.
                if (onsetFrames.isNotEmpty()) {
                    for (stale in onsetFrames) {
                        pushPreRollLocked(stale)
                    }
                    onsetFrames.clear()
                    onsetActiveFrames = 0
                    onsetDipFrames = 0
                }
                pushPreRollLocked(frameCopy)
                // Adapt ambient noise floor only on sub-threshold background frames while TTS is idle,
                // so rejected impulsive clicks/thumps/hiss and TTS bleed cannot inflate the threshold.
                if (!inBargeInWindow && rms < baseOnsetThreshold) {
                    updateNoiseFloorLocked(rms)
                }
            }
            lastPhase = VadPhase.LISTENING
            return@synchronized VadFrameResult(phase = VadPhase.LISTENING, micLevel = normalizedLevel)
        }

        // Currently capturing active speech.
        utteranceFrames.add(frameCopy)
        utteranceDurationMs += FRAME_DURATION_MS

        if (rms >= sustainThreshold) {
            trailingSilenceMs = 0L
            speechDurationMs += FRAME_DURATION_MS
        } else {
            trailingSilenceMs += FRAME_DURATION_MS
        }

        val hitSilenceEnd = trailingSilenceMs >= silenceTimeoutMs
        val hitMaxDuration = utteranceDurationMs >= MAX_UTTERANCE_MS

        if (hitSilenceEnd || hitMaxDuration) {
            val completed = finalizeUtteranceLocked(trimTrailingSilence = hitSilenceEnd)
            resetLocked(resetNoiseFloor = false)
            lastPhase = VadPhase.LISTENING
            return@synchronized VadFrameResult(
                phase = VadPhase.LISTENING,
                micLevel = normalizedLevel,
                completedUtterancePcm = completed,
            )
        }

        val earlyProbe = if (!earlyProbeEmitted && speechDurationMs >= EARLY_PROBE_SPEECH_MS) {
            earlyProbeEmitted = true
            snapshotUtteranceLocked()
        } else {
            null
        }

        lastPhase = VadPhase.SPEAKING
        VadFrameResult(
            phase = VadPhase.SPEAKING,
            micLevel = normalizedLevel,
            earlyProbePcm = earlyProbe,
        )
    }

    private fun snapshotUtteranceLocked(): ShortArray {
        val totalFrames = utteranceFrames.size
        if (totalFrames == 0) return ShortArray(0)
        var totalSamples = 0
        for (i in 0 until totalFrames) {
            totalSamples += utteranceFrames[i].size
        }
        val out = ShortArray(totalSamples)
        var offset = 0
        for (i in 0 until totalFrames) {
            val chunk = utteranceFrames[i]
            chunk.copyInto(out, offset)
            offset += chunk.size
        }
        return out
    }

    private fun pushPreRollLocked(frame: ShortArray) {
        if (preRollFrames.size >= PRE_ROLL_FRAME_COUNT) {
            preRollFrames.removeFirst()
        }
        preRollFrames.addLast(frame)
    }

    private fun updateNoiseFloorLocked(rms: Float) {
        if (!rms.isFinite()) return
        val alpha = if (rms < noiseFloorRms) NOISE_ALPHA_DOWN else NOISE_ALPHA_UP
        val next = noiseFloorRms + alpha * (rms - noiseFloorRms)
        noiseFloorRms = next.coerceIn(MIN_NOISE_FLOOR, MAX_NOISE_FLOOR)
    }

    private fun finalizeUtteranceLocked(trimTrailingSilence: Boolean): ShortArray {
        val totalFrames = utteranceFrames.size
        if (totalFrames == 0) return ShortArray(0)
        var keepFrames = totalFrames
        if (trimTrailingSilence && trailingSilenceMs > TAIL_KEEP_MS) {
            val excessFrames = ((trailingSilenceMs - TAIL_KEEP_MS) / FRAME_DURATION_MS).toInt()
            val minKeepFrames = min(totalFrames, sensitivity.onsetFrames)
            keepFrames = max(minKeepFrames, totalFrames - excessFrames)
        }
        keepFrames = keepFrames.coerceIn(0, totalFrames)
        var totalSamples = 0
        for (i in 0 until keepFrames) {
            totalSamples += utteranceFrames[i].size
        }
        val out = ShortArray(totalSamples)
        var offset = 0
        for (i in 0 until keepFrames) {
            val chunk = utteranceFrames[i]
            chunk.copyInto(out, offset)
            offset += chunk.size
        }
        return out
    }

    companion object {
        const val SAMPLE_RATE_HZ = 16_000
        const val FRAME_DURATION_MS = 20L
        const val FRAME_SAMPLES = 320 // 20 ms @ 16 kHz
        const val PRE_ROLL_MS = 400L
        const val PRE_ROLL_FRAME_COUNT = (PRE_ROLL_MS / FRAME_DURATION_MS).toInt() // 20 frames
        const val BARGE_IN_ONSET_FRAMES = 9 // ~180 ms minimum confirmation during TTS playback
        const val BARGE_IN_STRICT_SPEAKER_MULTIPLIER = 1.5f
        const val BARGE_IN_STRICT_PRE_ROLL_MS = 140L
        const val BARGE_IN_STRICT_PRE_ROLL_FRAMES = (BARGE_IN_STRICT_PRE_ROLL_MS / FRAME_DURATION_MS).toInt() // 7 frames
        const val MIN_UTTERANCE_MS = 320L
        const val EARLY_PROBE_SPEECH_MS = 1_600L
        const val MAX_UTTERANCE_MS = 180_000L
        const val TTS_ECHO_COOLDOWN_MS = 450L
        const val DEFAULT_CANCEL_COOLDOWN_MS = 550L

        const val ONSET_MAX_CREST_FACTOR = 6.5f
        const val ONSET_MIN_ZCR = 0.012f
        const val ONSET_MAX_ZCR = 0.38f
        const val ONSET_SUBFRAME_COUNT = 4
        const val ONSET_SUBFRAME_MIN_ACTIVE = 2
        const val ONSET_SUBFRAME_RATIO = 0.45f

        private const val TAIL_KEEP_MS = 240L
        private const val MAX_ONSET_DIP_FRAMES = 1
        private const val SUSTAIN_HYSTERESIS_RATIO = 0.72f
        private const val INITIAL_NOISE_FLOOR = 0.002f
        private const val MIN_NOISE_FLOOR = 0.0008f
        private const val MAX_NOISE_FLOOR = 0.060f
        private const val NOISE_ALPHA_UP = 0.03f
        private const val NOISE_ALPHA_DOWN = 0.12f

        /**
         * Pure onset classifier separating sustained speech frames from sharp impulsive
         * transients (keyboard clacks, mouse clicks, desk taps), ultra-low desk thumps,
         * and high-frequency clicks/hiss. Applied only during onset (!speaking) so soft
         * consonants and fricatives inside active speech are never clipped.
         */
        fun isSpeechLikeOnsetFrame(
            frame: ShortArray,
            rms: Float,
            onsetThreshold: Float,
        ): Boolean {
            if (
                frame.size < ONSET_SUBFRAME_COUNT ||
                !rms.isFinite() ||
                rms <= 0f ||
                !onsetThreshold.isFinite() ||
                rms < onsetThreshold
            ) {
                return false
            }

            // 1. Crest factor (peak / rms) + 2. Normalized zero-crossing rate
            var peakRaw = 0
            var crossings = 0
            val firstSample = frame[0].toInt()
            peakRaw = if (firstSample < 0) -firstSample else firstSample
            var prevNonNeg = firstSample >= 0
            for (i in 1 until frame.size) {
                val s = frame[i].toInt()
                val absS = if (s < 0) -s else s
                if (absS > peakRaw) {
                    peakRaw = absS
                }
                val curNonNeg = s >= 0
                if (curNonNeg != prevNonNeg) {
                    crossings += 1
                    prevNonNeg = curNonNeg
                }
            }

            val peak = peakRaw / 32768.0f
            if (peak / rms > ONSET_MAX_CREST_FACTOR) {
                return false
            }

            val zcr = crossings.toFloat() / (frame.size - 1)
            if (zcr < ONSET_MIN_ZCR || zcr > ONSET_MAX_ZCR) {
                return false
            }

            // 3. 4-subframe steadiness: isolated 3-5 ms keystrokes spike only 1 subframe
            val subLen = frame.size / ONSET_SUBFRAME_COUNT
            val subThreshold = onsetThreshold * ONSET_SUBFRAME_RATIO
            var activeSubFrames = 0
            for (s in 0 until ONSET_SUBFRAME_COUNT) {
                val start = s * subLen
                val end = start + subLen
                var sumSq = 0.0
                for (i in start until end) {
                    val normalized = frame[i] / 32768.0
                    sumSq += normalized * normalized
                }
                val subRms = sqrt(sumSq / subLen).toFloat()
                if (subRms >= subThreshold) {
                    activeSubFrames += 1
                }
            }
            return activeSubFrames >= ONSET_SUBFRAME_MIN_ACTIVE
        }

        fun computeRms(frame: ShortArray): Float {
            if (frame.isEmpty()) return 0f
            var sumSq = 0.0
            for (sample in frame) {
                val normalized = sample / 32768.0
                sumSq += normalized * normalized
            }
            val rms = sqrt(sumSq / frame.size).toFloat()
            return if (rms.isFinite()) rms else 0f
        }

        private fun normalizeMicLevel(rms: Float, threshold: Float): Float {
            if (!rms.isFinite()) return 0f
            val safeThreshold = if (threshold.isFinite()) threshold else 0f
            val ceiling = max(safeThreshold * 4.5f, 0.06f)
            return min(1f, max(0f, rms / ceiling))
        }
    }
}
