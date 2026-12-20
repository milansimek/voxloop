package dev.voxloop.android

import android.annotation.SuppressLint
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioRecord
import android.media.AudioRecordingConfiguration
import android.media.MediaRecorder
import android.media.audiofx.AcousticEchoCanceler
import android.media.audiofx.NoiseSuppressor
import android.os.Build
import android.os.Handler
import android.os.Looper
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
 * Detects stalled AudioRecord capture loops where `read()` repeatedly returns 0
 * or the recorder silently drops out of RECORDSTATE_RECORDING.
 */
class ZeroReadWatchdog(
    private val maxConsecutiveZeroReads: Int = DEFAULT_MAX_CONSECUTIVE_ZERO_READS,
) {
    private var consecutiveZeroReads = 0

    val consecutiveZeros: Int
        get() = consecutiveZeroReads

    fun reset() {
        consecutiveZeroReads = 0
    }

    fun recordRead(samplesRead: Int, isRecordingState: Boolean = true): Boolean {
        if (!isRecordingState) {
            return true
        }
        if (samplesRead > 0) {
            consecutiveZeroReads = 0
            return false
        }
        if (samplesRead == 0) {
            consecutiveZeroReads += 1
            return consecutiveZeroReads >= maxConsecutiveZeroReads
        }
        return true
    }

    companion object {
        const val DEFAULT_MAX_CONSECUTIVE_ZERO_READS = 10
        const val ZERO_READ_BACKOFF_MS = 20L
    }
}

/**
 * Tracks API 29+ AudioRecordingConfiguration.isClientSilenced transitions so HAL
 * mic preemption triggers clean recovery instead of silently feeding DSP noise.
 */
class ClientSilenceMonitor(
    private val silenceThresholdMs: Long = DEFAULT_SILENCE_THRESHOLD_MS,
) {
    private val lock = Any()
    private var currentlySilenced = false
    private var silencedSinceMs = 0L
    private var pendingPostPreemptionRecovery = false

    fun isCurrentlySilenced(): Boolean = synchronized(lock) { currentlySilenced }

    fun reset() {
        synchronized(lock) {
            currentlySilenced = false
            silencedSinceMs = 0L
            pendingPostPreemptionRecovery = false
        }
    }

    fun onSilenceStateChanged(silenced: Boolean, nowMs: Long) {
        synchronized(lock) {
            if (silenced) {
                if (!currentlySilenced) {
                    currentlySilenced = true
                    silencedSinceMs = nowMs
                }
            } else {
                if (currentlySilenced) {
                    pendingPostPreemptionRecovery = true
                }
                currentlySilenced = false
                silencedSinceMs = 0L
            }
        }
    }

    fun shouldTriggerRecovery(nowMs: Long, isTtsPlaying: Boolean): Boolean {
        synchronized(lock) {
            if (pendingPostPreemptionRecovery) {
                pendingPostPreemptionRecovery = false
                return true
            }
            if (!currentlySilenced) {
                return false
            }
            if (isTtsPlaying) {
                silencedSinceMs = nowMs
                return false
            }
            return (nowMs - silencedSinceMs) >= silenceThresholdMs
        }
    }

    companion object {
        const val DEFAULT_SILENCE_THRESHOLD_MS = 1_500L
    }
}

data class VadSessionFinishResult(
    val ownedCurrentSession: Boolean,
    val wasStoppedByCaller: Boolean,
)

/**
 * Synchronized session-token guard ensuring a slow-exiting older capture thread
 * can never clear running state, clear active handles, or emit IDLE over a newer session.
 */
class VadSessionGuard {
    private val lock = Any()
    private var activeSessionId = 0L
    private var running = false
    private var stoppedByCaller = false

    fun tryBeginSession(): Long? = synchronized(lock) {
        if (running) return null
        running = true
        stoppedByCaller = false
        activeSessionId += 1L
        activeSessionId
    }

    fun isRunning(): Boolean = synchronized(lock) { running }

    fun isSessionActive(sessionId: Long): Boolean = synchronized(lock) {
        running && activeSessionId == sessionId
    }

    fun requestStop() {
        synchronized(lock) {
            running = false
            stoppedByCaller = true
        }
    }

    fun finishSession(sessionId: Long): VadSessionFinishResult = synchronized(lock) {
        if (activeSessionId != sessionId) {
            return VadSessionFinishResult(
                ownedCurrentSession = false,
                wasStoppedByCaller = true,
            )
        }
        val callerStopped = stoppedByCaller
        running = false
        VadSessionFinishResult(
            ownedCurrentSession = true,
            wasStoppedByCaller = callerStopped,
        )
    }
}

/**
 * Continuous 16 kHz mono PCM AudioRecord engine backed by [VadStateMachine].
 * Uses [MediaRecorder.AudioSource.VOICE_COMMUNICATION] for hardware acoustic echo cancellation.
 */
class ContinuousVadRecorder(
    private val audioManager: AudioManager? = null,
    private val onStateUpdate: (phase: VadPhase, micLevel: Float) -> Unit,
    private val onUtteranceCaptured: (wavBytes: ByteArray) -> Unit,
    private val onError: (String) -> Unit,
    private val onInterrupted: (reason: String) -> Unit = {},
    private val onAudioActive: () -> Unit = {},
) {
    private val vad = VadStateMachine()
    private val sessionGuard = VadSessionGuard()
    private val ttsPlaying = AtomicBoolean(false)

    @Volatile private var workerThread: Thread? = null
    @Volatile private var activeRecord: AudioRecord? = null

    fun configure(silenceTimeoutMs: Long, sensitivity: VadSensitivity) {
        vad.silenceTimeoutMs = silenceTimeoutMs
        vad.sensitivity = sensitivity
    }

    fun setTtsPlaying(playing: Boolean) {
        ttsPlaying.set(playing)
        vad.setTtsPlaying(playing, SystemClock.elapsedRealtime())
    }

    fun isRunning(): Boolean = sessionGuard.isRunning()

    @SuppressLint("MissingPermission")
    fun start(silenceTimeoutMs: Long, sensitivity: VadSensitivity): Boolean {
        configure(silenceTimeoutMs, sensitivity)
        val mySessionId = sessionGuard.tryBeginSession() ?: return true

        val minBufBytes = AudioRecord.getMinBufferSize(
            VadStateMachine.SAMPLE_RATE_HZ,
            AudioFormat.CHANNEL_IN_MONO,
            AudioFormat.ENCODING_PCM_16BIT,
        )
        if (minBufBytes <= 0) {
            sessionGuard.finishSession(mySessionId)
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
            sessionGuard.finishSession(mySessionId)
            onError("Microphone init failed: ${err.message ?: "permission denied"}")
            return false
        }

        if (record.state != AudioRecord.STATE_INITIALIZED) {
            record.release()
            sessionGuard.finishSession(mySessionId)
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
                val zeroReadWatchdog = ZeroReadWatchdog()
                val clientSilenceMonitor = ClientSilenceMonitor()
                val audioSessionId = record.audioSessionId
                val recordingCallback: AudioManager.AudioRecordingCallback? =
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q && audioManager != null) {
                        object : AudioManager.AudioRecordingCallback() {
                            override fun onRecordingConfigChanged(
                                configs: List<AudioRecordingConfiguration>?,
                            ) {
                                if (!sessionGuard.isSessionActive(mySessionId)) return
                                val matching = configs?.firstOrNull {
                                    it.clientAudioSessionId == audioSessionId
                                } ?: return
                                clientSilenceMonitor.onSilenceStateChanged(
                                    silenced = matching.isClientSilenced,
                                    nowMs = SystemClock.elapsedRealtime(),
                                )
                            }
                        }
                    } else {
                        null
                    }

                var notifiedAudioActive = false
                var interruptionReason: String? = null
                var shouldNotifyInterrupted = false
                var lastUiEmitMs = 0L
                var lastPhase = VadPhase.IDLE

                try {
                    if (recordingCallback != null) {
                        runCatching {
                            audioManager?.registerAudioRecordingCallback(
                                recordingCallback,
                                Handler(Looper.getMainLooper()),
                            )
                        }
                    }
                    record.startRecording()
                    val frame = ShortArray(VadStateMachine.FRAME_SAMPLES)
                    while (sessionGuard.isSessionActive(mySessionId)) {
                        val read = readFullFrame(record, frame, mySessionId)
                        if (!sessionGuard.isSessionActive(mySessionId)) {
                            break
                        }
                        if (read < 0) {
                            Log.w(TAG, "Microphone stream interrupted (code $read)")
                            interruptionReason = INTERRUPTED_REASON
                            break
                        }

                        val nowMs = SystemClock.elapsedRealtime()
                        if (clientSilenceMonitor.shouldTriggerRecovery(nowMs, ttsPlaying.get())) {
                            Log.w(
                                TAG,
                                "AudioRecord client silenced/preempted by Android HAL; requesting recovery",
                            )
                            interruptionReason = INTERRUPTED_REASON
                            break
                        }

                        val isRecording = record.recordingState == AudioRecord.RECORDSTATE_RECORDING
                        if (zeroReadWatchdog.recordRead(read, isRecording)) {
                            Log.w(
                                TAG,
                                "Microphone capture stalled (read=$read, consecutiveZeroReads=${zeroReadWatchdog.consecutiveZeros}, recordingState=${record.recordingState})",
                            )
                            interruptionReason = INTERRUPTED_REASON
                            break
                        }
                        if (read == 0) {
                            try {
                                Thread.sleep(ZeroReadWatchdog.ZERO_READ_BACKOFF_MS)
                            } catch (_: InterruptedException) {
                                if (!sessionGuard.isSessionActive(mySessionId)) break
                            }
                            continue
                        }

                        if (digitalSilenceDetector.recordFrame(frame, read)) {
                            if (sessionGuard.isSessionActive(mySessionId)) {
                                Log.w(
                                    TAG,
                                    "AudioRecord fed ${DigitalSilenceDetector.DEFAULT_THRESHOLD_FRAMES} consecutive digital-zero frames; requesting recovery",
                                )
                                interruptionReason = INTERRUPTED_REASON
                            }
                            break
                        }
                        if (!notifiedAudioActive &&
                            digitalSilenceDetector.consecutiveZeros == 0 &&
                            !clientSilenceMonitor.isCurrentlySilenced()
                        ) {
                            notifiedAudioActive = true
                            onAudioActive()
                        }

                        val result = vad.processFrame(frame, nowMs)

                        if (result.phase != lastPhase || (nowMs - lastUiEmitMs) >= UI_UPDATE_INTERVAL_MS) {
                            lastPhase = result.phase
                            lastUiEmitMs = nowMs
                            if (sessionGuard.isSessionActive(mySessionId)) {
                                onStateUpdate(result.phase, result.micLevel)
                            }
                        }

                        val utterance = result.completedUtterancePcm
                        if (utterance != null &&
                            utterance.isNotEmpty() &&
                            sessionGuard.isSessionActive(mySessionId)
                        ) {
                            val wav = WavEncoder.encodePcm16MonoWav(
                                utterance,
                                VadStateMachine.SAMPLE_RATE_HZ,
                            )
                            onUtteranceCaptured(wav)
                        }
                    }
                } catch (err: Exception) {
                    if (sessionGuard.isSessionActive(mySessionId)) {
                        Log.w(TAG, "Audio capture loop failed", err)
                        interruptionReason = INTERRUPTED_REASON
                    }
                } finally {
                    if (recordingCallback != null) {
                        runCatching {
                            audioManager?.unregisterAudioRecordingCallback(recordingCallback)
                        }
                    }
                    runCatching { record.stop() }
                    runCatching { aec?.release() }
                    runCatching { ns?.release() }
                    runCatching { record.release() }
                    val finishResult = sessionGuard.finishSession(mySessionId)
                    if (finishResult.ownedCurrentSession) {
                        if (activeRecord === record) {
                            activeRecord = null
                        }
                        if (workerThread === Thread.currentThread()) {
                            workerThread = null
                        }
                        onStateUpdate(VadPhase.IDLE, 0f)
                    }
                    shouldNotifyInterrupted = finishResult.ownedCurrentSession &&
                        !finishResult.wasStoppedByCaller &&
                        interruptionReason != null
                }

                val interrupted = interruptionReason
                if (shouldNotifyInterrupted && interrupted != null) {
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
        sessionGuard.requestStop()
        runCatching { activeRecord?.stop() }
        val thread = workerThread
        if (thread != null && thread !== Thread.currentThread()) {
            runCatching { thread.join(600) }
        }
    }

    private fun readFullFrame(record: AudioRecord, out: ShortArray, sessionId: Long): Int {
        var offset = 0
        while (offset < out.size && sessionGuard.isSessionActive(sessionId)) {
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
        const val INTERRUPTED_REASON = "Microphone interrupted; reconnecting…"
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
