package dev.voxloop.android

import android.annotation.SuppressLint
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaRecorder
import android.media.audiofx.AcousticEchoCanceler
import android.media.audiofx.NoiseSuppressor
import android.os.Process
import android.os.SystemClock
import android.util.Log
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.math.max

/**
 * Detects Android mic preemption/silencing where AudioRecord feeds literal digital
 * all-zeros across every sample in consecutive frames (real hardware ADCs always
 * have a non-zero noise floor).
 */
class DigitalSilenceDetector(
    private val thresholdFrames: Int = DEFAULT_THRESHOLD_FRAMES,
) {
    private var consecutiveZeroFrames = 0

    val consecutiveZeros: Int
        get() = consecutiveZeroFrames

    fun reset() {
        consecutiveZeroFrames = 0
    }

    fun recordFrame(frame: ShortArray, sampleCount: Int = frame.size): Boolean {
        val count = sampleCount.coerceIn(0, frame.size)
        if (count == 0) return false
        for (i in 0 until count) {
            if (frame[i].toInt() != 0) {
                consecutiveZeroFrames = 0
                return false
            }
        }
        consecutiveZeroFrames += 1
        return consecutiveZeroFrames >= thresholdFrames
    }

    companion object {
        const val DEFAULT_THRESHOLD_FRAMES = 200
    }
}

/**
 * Continuous 16 kHz mono PCM AudioRecord engine backed by [VadStateMachine].
 * Uses [MediaRecorder.AudioSource.VOICE_COMMUNICATION] for hardware acoustic echo cancellation.
 */
class ContinuousVadRecorder(
    private val onStateUpdate: (phase: VadPhase, micLevel: Float) -> Unit,
    private val onUtteranceCaptured: (wavBytes: ByteArray) -> Unit,
    private val onError: (String) -> Unit,
    private val onInterrupted: (reason: String) -> Unit = {},
    private val onAudioActive: () -> Unit = {},
) {
    private val vad = VadStateMachine()
    private val running = AtomicBoolean(false)

    @Volatile private var workerThread: Thread? = null
    @Volatile private var activeRecord: AudioRecord? = null

    fun configure(silenceTimeoutMs: Long, sensitivity: VadSensitivity) {
        vad.silenceTimeoutMs = silenceTimeoutMs
        vad.sensitivity = sensitivity
    }

    fun setTtsPlaying(playing: Boolean) {
        vad.setTtsPlaying(playing, SystemClock.elapsedRealtime())
    }

    fun isRunning(): Boolean = running.get()

    @SuppressLint("MissingPermission")
    fun start(silenceTimeoutMs: Long, sensitivity: VadSensitivity): Boolean {
        configure(silenceTimeoutMs, sensitivity)
        if (!running.compareAndSet(false, true)) {
            return true
        }

        val minBufBytes = AudioRecord.getMinBufferSize(
            VadStateMachine.SAMPLE_RATE_HZ,
            AudioFormat.CHANNEL_IN_MONO,
            AudioFormat.ENCODING_PCM_16BIT,
        )
        if (minBufBytes <= 0) {
            running.set(false)
            onError("AudioRecord unavailable on this device.")
            return false
        }

        val bufferBytes = max(minBufBytes * 2, VadStateMachine.FRAME_SAMPLES * 2 * 16)
        val record = try {
            AudioRecord(
                MediaRecorder.AudioSource.VOICE_COMMUNICATION,
                VadStateMachine.SAMPLE_RATE_HZ,
                AudioFormat.CHANNEL_IN_MONO,
                AudioFormat.ENCODING_PCM_16BIT,
                bufferBytes,
            )
        } catch (err: Exception) {
            running.set(false)
            onError("Microphone init failed: ${err.message ?: "permission denied"}")
            return false
        }

        if (record.state != AudioRecord.STATE_INITIALIZED) {
            record.release()
            running.set(false)
            onError("Microphone could not initialize.")
            return false
        }

        activeRecord = record
        val aec = attachAec(record.audioSessionId)
        val ns = attachNoiseSuppressor(record.audioSessionId)

        val thread = Thread(
            {
                Process.setThreadPriority(Process.THREAD_PRIORITY_AUDIO)
                vad.reset()
                val digitalSilenceDetector = DigitalSilenceDetector()
                var notifiedAudioActive = false
                var interruptionReason: String? = null
                var lastUiEmitMs = 0L
                var lastPhase = VadPhase.IDLE

                try {
                    record.startRecording()
                    val frame = ShortArray(VadStateMachine.FRAME_SAMPLES)
                    while (running.get()) {
                        val read = readFullFrame(record, frame)
                        if (read < 0) {
                            if (running.get()) {
                                Log.w(TAG, "Microphone stream interrupted (code $read)")
                                interruptionReason = "Microphone interrupted; reconnecting…"
                            }
                            break
                        }
                        if (read == 0) continue

                        if (digitalSilenceDetector.recordFrame(frame, read)) {
                            if (running.get()) {
                                Log.w(
                                    TAG,
                                    "AudioRecord fed ${DigitalSilenceDetector.DEFAULT_THRESHOLD_FRAMES} consecutive digital-zero frames; requesting recovery",
                                )
                                interruptionReason = "Microphone interrupted; reconnecting…"
                            }
                            break
                        }
                        if (!notifiedAudioActive && digitalSilenceDetector.consecutiveZeros == 0) {
                            notifiedAudioActive = true
                            onAudioActive()
                        }

                        val nowMs = SystemClock.elapsedRealtime()
                        val result = vad.processFrame(frame, nowMs)

                        if (result.phase != lastPhase || (nowMs - lastUiEmitMs) >= UI_UPDATE_INTERVAL_MS) {
                            lastPhase = result.phase
                            lastUiEmitMs = nowMs
                            onStateUpdate(result.phase, result.micLevel)
                        }

                        val utterance = result.completedUtterancePcm
                        if (utterance != null && utterance.isNotEmpty()) {
                            val wav = WavEncoder.encodePcm16MonoWav(
                                utterance,
                                VadStateMachine.SAMPLE_RATE_HZ,
                            )
                            onUtteranceCaptured(wav)
                        }
                    }
                } catch (err: Exception) {
                    if (running.get()) {
                        Log.w(TAG, "Audio capture loop failed", err)
                        interruptionReason = "Microphone interrupted; reconnecting…"
                    }
                } finally {
                    running.set(false)
                    runCatching { record.stop() }
                    runCatching { aec?.release() }
                    runCatching { ns?.release() }
                    runCatching { record.release() }
                    if (activeRecord === record) {
                        activeRecord = null
                    }
                    onStateUpdate(VadPhase.IDLE, 0f)
                }

                val interrupted = interruptionReason
                if (interrupted != null) {
                    onInterrupted(interrupted)
                }
            },
            "voxloop-vad-recorder",
        )
        workerThread = thread
        thread.start()
        return true
    }

    fun stop() {
        running.set(false)
        runCatching { activeRecord?.stop() }
        val thread = workerThread
        workerThread = null
        if (thread != null && thread !== Thread.currentThread()) {
            runCatching { thread.join(600) }
        }
    }

    private fun readFullFrame(record: AudioRecord, out: ShortArray): Int {
        var offset = 0
        while (offset < out.size && running.get()) {
            val n = record.read(out, offset, out.size - offset, AudioRecord.READ_BLOCKING)
            if (n < 0) return n
            if (n == 0) return offset
            offset += n
        }
        return offset
    }

    private fun attachAec(audioSessionId: Int): AcousticEchoCanceler? {
        return try {
            if (AcousticEchoCanceler.isAvailable()) {
                AcousticEchoCanceler.create(audioSessionId)?.apply { enabled = true }
            } else {
                null
            }
        } catch (_: Exception) {
            null
        }
    }

    private fun attachNoiseSuppressor(audioSessionId: Int): NoiseSuppressor? {
        return try {
            if (NoiseSuppressor.isAvailable()) {
                NoiseSuppressor.create(audioSessionId)?.apply { enabled = true }
            } else {
                null
            }
        } catch (_: Exception) {
            null
        }
    }

    companion object {
        private const val TAG = "ContinuousVadRecorder"
        private const val UI_UPDATE_INTERVAL_MS = 65L
    }
}

object ManualPttAudioPolicy {
    const val MIN_DURATION_MS = 250L
    const val MAX_DURATION_MS = 180_000L

    fun minSamples(sampleRateHz: Int = VadStateMachine.SAMPLE_RATE_HZ): Int =
        ((sampleRateHz.toLong() * MIN_DURATION_MS) / 1000L).toInt()

    fun maxSamples(sampleRateHz: Int = VadStateMachine.SAMPLE_RATE_HZ): Int =
        ((sampleRateHz.toLong() * MAX_DURATION_MS) / 1000L).toInt()

    fun shouldSendCapturedPcm(
        sampleCount: Int,
        sampleRateHz: Int = VadStateMachine.SAMPLE_RATE_HZ,
    ): Boolean = sampleCount >= minSamples(sampleRateHz)
}

/**
 * On-demand 16 kHz mono PCM AudioRecord engine for manual Push-to-Talk capture.
 * Operates completely independently of Always-Listening VAD.
 */
class ManualPttRecorder(
    private val onLevelUpdate: (micLevel: Float) -> Unit,
    private val onMaxDurationReached: (pcm: ShortArray) -> Unit,
    private val onError: (String) -> Unit,
) {
    private val running = AtomicBoolean(false)
    private val chunksLock = Any()
    private val capturedChunks = ArrayList<ShortArray>(128)
    private var capturedSampleCount = 0

    @Volatile private var workerThread: Thread? = null
    @Volatile private var activeRecord: AudioRecord? = null

    fun isRunning(): Boolean = running.get()

    @SuppressLint("MissingPermission")
    fun start(): Boolean {
        if (!running.compareAndSet(false, true)) {
            return true
        }

        synchronized(chunksLock) {
            capturedChunks.clear()
            capturedSampleCount = 0
        }

        val minBufBytes = AudioRecord.getMinBufferSize(
            VadStateMachine.SAMPLE_RATE_HZ,
            AudioFormat.CHANNEL_IN_MONO,
            AudioFormat.ENCODING_PCM_16BIT,
        )
        if (minBufBytes <= 0) {
            running.set(false)
            onError("AudioRecord unavailable on this device.")
            return false
        }

        val bufferBytes = max(minBufBytes * 2, VadStateMachine.FRAME_SAMPLES * 2 * 16)
        val record = try {
            AudioRecord(
                MediaRecorder.AudioSource.VOICE_COMMUNICATION,
                VadStateMachine.SAMPLE_RATE_HZ,
                AudioFormat.CHANNEL_IN_MONO,
                AudioFormat.ENCODING_PCM_16BIT,
                bufferBytes,
            )
        } catch (err: Exception) {
            running.set(false)
            onError("Microphone init failed: ${err.message ?: "permission denied"}")
            return false
        }

        if (record.state != AudioRecord.STATE_INITIALIZED) {
            record.release()
            running.set(false)
            onError("Microphone could not initialize.")
            return false
        }

        activeRecord = record
        val aec = attachAec(record.audioSessionId)
        val ns = attachNoiseSuppressor(record.audioSessionId)
        val maxSamples = ManualPttAudioPolicy.maxSamples(VadStateMachine.SAMPLE_RATE_HZ)

        val thread = Thread(
            {
                Process.setThreadPriority(Process.THREAD_PRIORITY_AUDIO)
                var lastUiEmitMs = 0L
                var reachedCap = false

                try {
                    record.startRecording()
                    val frame = ShortArray(VadStateMachine.FRAME_SAMPLES)
                    while (running.get()) {
                        val read = readFullFrame(record, frame)
                        if (read < 0) {
                            if (running.get()) {
                                onError("Microphone stream interrupted (code $read).")
                            }
                            break
                        }
                        if (read == 0) continue

                        val chunk = if (read == frame.size) frame.copyOf() else frame.copyOf(read)
                        val totalSamples = synchronized(chunksLock) {
                            capturedChunks.add(chunk)
                            capturedSampleCount += chunk.size
                            capturedSampleCount
                        }

                        val nowMs = SystemClock.elapsedRealtime()
                        if ((nowMs - lastUiEmitMs) >= UI_UPDATE_INTERVAL_MS) {
                            lastUiEmitMs = nowMs
                            val rms = VadStateMachine.computeRms(chunk)
                            val level = (rms / 0.16f).coerceIn(0f, 1f)
                            onLevelUpdate(level)
                        }

                        if (totalSamples >= maxSamples) {
                            reachedCap = true
                            running.set(false)
                            break
                        }
                    }
                } catch (err: Exception) {
                    if (running.get()) {
                        Log.w(TAG, "Manual PTT capture loop failed", err)
                        onError("Microphone error: ${err.message ?: "capture failed"}")
                    }
                } finally {
                    running.set(false)
                    runCatching { record.stop() }
                    runCatching { aec?.release() }
                    runCatching { ns?.release() }
                    runCatching { record.release() }
                    if (activeRecord === record) {
                        activeRecord = null
                    }
                    onLevelUpdate(0f)
                }

                if (reachedCap) {
                    val pcm = drainCapturedPcm()
                    if (pcm.isNotEmpty()) {
                        onMaxDurationReached(pcm)
                    }
                }
            },
            "voxloop-manual-ptt",
        )
        workerThread = thread
        thread.start()
        return true
    }

    fun stopAndCollectPcm(tailMs: Long = DEFAULT_RELEASE_TAIL_MS): ShortArray {
        if (tailMs > 0L && running.get()) {
            val deadlineNs = System.nanoTime() + tailMs * 1_000_000L
            while (running.get()) {
                val remainingMs = (deadlineNs - System.nanoTime()) / 1_000_000L
                if (remainingMs <= 0L) break
                try {
                    Thread.sleep(remainingMs.coerceAtMost(25L))
                } catch (_: InterruptedException) {
                    break
                }
            }
        }
        stopInternal()
        return drainCapturedPcm()
    }

    fun cancel() {
        stopInternal()
        synchronized(chunksLock) {
            capturedChunks.clear()
            capturedSampleCount = 0
        }
    }

    private fun stopInternal() {
        running.set(false)
        runCatching { activeRecord?.stop() }
        val thread = workerThread
        workerThread = null
        if (thread != null && thread !== Thread.currentThread()) {
            runCatching { thread.join(600) }
        }
    }

    private fun drainCapturedPcm(): ShortArray {
        return synchronized(chunksLock) {
            if (capturedSampleCount <= 0) {
                capturedChunks.clear()
                capturedSampleCount = 0
                return@synchronized ShortArray(0)
            }
            val out = ShortArray(capturedSampleCount)
            var offset = 0
            for (chunk in capturedChunks) {
                chunk.copyInto(out, offset)
                offset += chunk.size
            }
            capturedChunks.clear()
            capturedSampleCount = 0
            out
        }
    }

    private fun readFullFrame(record: AudioRecord, out: ShortArray): Int {
        var offset = 0
        while (offset < out.size && running.get()) {
            val n = record.read(out, offset, out.size - offset, AudioRecord.READ_BLOCKING)
            if (n < 0) return n
            if (n == 0) return offset
            offset += n
        }
        return offset
    }

    private fun attachAec(audioSessionId: Int): AcousticEchoCanceler? {
        return try {
            if (AcousticEchoCanceler.isAvailable()) {
                AcousticEchoCanceler.create(audioSessionId)?.apply { enabled = true }
            } else {
                null
            }
        } catch (_: Exception) {
            null
        }
    }

    private fun attachNoiseSuppressor(audioSessionId: Int): NoiseSuppressor? {
        return try {
            if (NoiseSuppressor.isAvailable()) {
                NoiseSuppressor.create(audioSessionId)?.apply { enabled = true }
            } else {
                null
            }
        } catch (_: Exception) {
            null
        }
    }

    companion object {
        private const val TAG = "ManualPttRecorder"
        private const val UI_UPDATE_INTERVAL_MS = 55L
        const val DEFAULT_RELEASE_TAIL_MS = 220L
    }
}
