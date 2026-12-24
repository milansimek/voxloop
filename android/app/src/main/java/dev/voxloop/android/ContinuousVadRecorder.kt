package dev.voxloop.android

import android.annotation.SuppressLint
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioRecord
import android.media.AudioRecordingConfiguration
import android.media.MediaRecorder
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.Process
import android.os.SystemClock
import android.util.Log
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong
import kotlin.math.max

/**
 * Detects Android mic preemption/silencing or dead HAL feeds where AudioRecord
 * delivers only literal zeros or ±1..2 LSB DSP dither across consecutive frames
 * (real hardware ADCs exceed ±2 LSB in ambient environments).
 */
class DeadMicDetector(
    private val thresholdFrames: Int = DEFAULT_THRESHOLD_FRAMES,
    private val maxDeadAbsSample: Int = MAX_DEAD_MIC_ABS_SAMPLE,
) {
    private var consecutiveDeadFrames = 0

    val consecutiveDead: Int
        get() = consecutiveDeadFrames

    fun reset() {
        consecutiveDeadFrames = 0
    }

    fun recordFrame(
        frame: ShortArray,
        sampleCount: Int = frame.size,
        isTtsPlaying: Boolean = false,
    ): Boolean {
        if (isTtsPlaying) {
            consecutiveDeadFrames = 0
            return false
        }
        val count = sampleCount.coerceIn(0, frame.size)
        if (count == 0) return false
        for (i in 0 until count) {
            val sample = frame[i].toInt()
            if (sample > maxDeadAbsSample || sample < -maxDeadAbsSample) {
                consecutiveDeadFrames = 0
                return false
            }
        }
        consecutiveDeadFrames += 1
        return consecutiveDeadFrames >= thresholdFrames
    }

    companion object {
        const val DEFAULT_THRESHOLD_FRAMES = 250
        const val MAX_DEAD_MIC_ABS_SAMPLE = 2
    }
}

/**
 * Detects stalled non-blocking AudioRecord capture loops where a full frame
 * fails to complete within [stallTimeoutMs] or the recorder leaves RECORDSTATE_RECORDING.
 */
class CaptureStallWatchdog(
    private val stallTimeoutMs: Long = STALL_TIMEOUT_MS,
) {
    fun isStalled(
        frameStartMs: Long,
        nowMs: Long,
        isRecordingState: Boolean,
    ): Boolean {
        if (!isRecordingState) return true
        return (nowMs - frameStartMs) >= stallTimeoutMs
    }

    companion object {
        const val STALL_TIMEOUT_MS = 2_500L
        const val NON_BLOCKING_POLL_MS = 10L
    }
}

/**
 * Tracks API 29+ AudioRecordingConfiguration.isClientSilenced transitions and
 * unexpected session eviction so HAL mic preemption triggers clean recovery
 * instead of silently feeding dead audio.
 */
class ClientSilenceMonitor(
    private val silenceThresholdMs: Long = DEFAULT_SILENCE_THRESHOLD_MS,
) {
    private val lock = Any()
    private var currentlySilenced = false
    private var silencedSinceMs = 0L
    private var pendingPostPreemptionRecovery = false
    private var sawOurSession = false
    private var trackEvicted = false

    fun isCurrentlySilenced(): Boolean = synchronized(lock) { currentlySilenced }

    fun isEvicted(): Boolean = synchronized(lock) { trackEvicted }

    fun reset() {
        synchronized(lock) {
            currentlySilenced = false
            silencedSinceMs = 0L
            pendingPostPreemptionRecovery = false
            sawOurSession = false
            trackEvicted = false
        }
    }

    fun onSessionPresenceUpdated(
        sessionPresent: Boolean,
        silenced: Boolean,
        nowMs: Long,
    ) {
        synchronized(lock) {
            if (sessionPresent) {
                sawOurSession = true
                updateSilenceStateLocked(silenced, nowMs)
            } else if (sawOurSession) {
                trackEvicted = true
            }
        }
    }

    fun markEvicted() {
        synchronized(lock) {
            trackEvicted = true
        }
    }

    fun onSilenceStateChanged(silenced: Boolean, nowMs: Long) {
        synchronized(lock) {
            sawOurSession = true
            updateSilenceStateLocked(silenced, nowMs)
        }
    }

    private fun updateSilenceStateLocked(silenced: Boolean, nowMs: Long) {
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

    fun shouldTriggerRecovery(nowMs: Long, isTtsPlaying: Boolean): Boolean {
        synchronized(lock) {
            if (trackEvicted) {
                return true
            }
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

internal data class OpenedAudioRecord(
    val record: AudioRecord,
    val audioSource: Int,
)

@SuppressLint("MissingPermission")
internal fun createVoiceAudioRecord(
    sampleRateHz: Int,
    bufferBytes: Int,
    tag: String,
): Result<OpenedAudioRecord> {
    val sources = intArrayOf(
        MediaRecorder.AudioSource.VOICE_RECOGNITION,
        MediaRecorder.AudioSource.MIC,
    )
    var lastError: Exception? = null
    for (source in sources) {
        val record = try {
            AudioRecord(
                source,
                sampleRateHz,
                AudioFormat.CHANNEL_IN_MONO,
                AudioFormat.ENCODING_PCM_16BIT,
                bufferBytes,
            )
        } catch (err: Exception) {
            lastError = err
            Log.w(tag, "AudioRecord init threw for source=$source", err)
            continue
        }
        if (record.state == AudioRecord.STATE_INITIALIZED) {
            if (source != MediaRecorder.AudioSource.VOICE_RECOGNITION) {
                Log.w(tag, "VOICE_RECOGNITION unavailable; fell back to MIC")
            }
            return Result.success(OpenedAudioRecord(record = record, audioSource = source))
        }
        Log.w(tag, "AudioRecord uninitialized for source=$source (state=${record.state})")
        runCatching { record.release() }
    }
    val reason = lastError?.message ?: "could not initialize"
    return Result.failure(IllegalStateException("Microphone init failed: $reason", lastError))
}

data class VadTelemetrySnapshot(
    val isRunning: Boolean,
    val framesRead: Long,
    val lastReadCode: Int,
    val recentPeakRms: Float,
    val recentAvgRms: Float,
    val noiseFloorRms: Float,
    val onsetThreshold: Float,
    val recordingState: Int,
    val audioSourceUsed: Int,
    val audioSessionId: Int,
    val deadFrames: Int,
    val silenced: Boolean,
    val evicted: Boolean,
    val vadPhase: VadPhase,
    val lastInterruptionDetail: String?,
)

/**
 * Continuous 16 kHz mono PCM AudioRecord engine backed by [VadStateMachine].
 * Uses [MediaRecorder.AudioSource.VOICE_RECOGNITION] (falling back to MIC)
 * and non-blocking reads so HAL stalls, evictions, and stop requests never hang.
 */
class ContinuousVadRecorder(
    private val audioManager: AudioManager? = null,
    private val onStateUpdate: (phase: VadPhase, micLevel: Float) -> Unit,
    private val onUtteranceCaptured: (wavBytes: ByteArray) -> Unit,
    private val onError: (String) -> Unit,
    private val onInterrupted: (reason: String) -> Unit = {},
    private val onAudioActive: () -> Unit = {},
    private val onEarlySpeechSample: (wavBytes: ByteArray) -> Unit = {},
) {
    private sealed class FrameReadOutcome {
        data class Samples(val count: Int) : FrameReadOutcome()
        data object Stopped : FrameReadOutcome()
        data class Error(val code: Int) : FrameReadOutcome()
        data class Interrupted(val detail: String) : FrameReadOutcome()
    }

    private val vad = VadStateMachine()
    private val sessionGuard = VadSessionGuard()
    private val ttsPlaying = AtomicBoolean(false)

    private val framesReadCounter = AtomicLong(0L)
    private val rmsWindowLock = Any()
    private var windowPeakRms = 0f
    private var windowRmsSum = 0.0
    private var windowRmsCount = 0L

    @Volatile private var lastReadCode = 0
    @Volatile private var lastRecordingState = AudioRecord.RECORDSTATE_STOPPED
    @Volatile private var audioSourceUsed = -1
    @Volatile private var audioSessionIdUsed = -1
    @Volatile private var lastDeadFrames = 0
    @Volatile private var lastSilenced = false
    @Volatile private var lastEvicted = false
    @Volatile private var lastVadPhase = VadPhase.IDLE
    @Volatile private var lastInterruptionDetail: String? = null

    @Volatile private var workerThread: Thread? = null
    @Volatile private var activeRecord: AudioRecord? = null

    fun configure(silenceTimeoutMs: Long, sensitivity: VadSensitivity) {
        vad.silenceTimeoutMs = silenceTimeoutMs
        vad.sensitivity = sensitivity
    }

    fun setBargeInConfig(active: Boolean, strictSpeaker: Boolean) {
        vad.setBargeInConfig(active = active, strictSpeaker = strictSpeaker)
    }

    fun currentPhase(): VadPhase = vad.currentPhase

    fun setTtsPlaying(playing: Boolean) {
        ttsPlaying.set(playing)
        vad.setTtsPlaying(playing, SystemClock.elapsedRealtime())
    }

    fun cancelActiveUtterance(cooldownMs: Long = VadStateMachine.DEFAULT_CANCEL_COOLDOWN_MS): Boolean {
        val nowMs = SystemClock.elapsedRealtime()
        val discarded = vad.discardCurrentUtterance(nowMs = nowMs, cooldownMs = cooldownMs)
        val nextPhase = if (isRunning()) vad.currentPhase else VadPhase.IDLE
        lastVadPhase = nextPhase
        onStateUpdate(nextPhase, 0f)
        return discarded
    }

    fun isRunning(): Boolean = sessionGuard.isRunning()

    fun snapshotTelemetry(resetWindow: Boolean = false): VadTelemetrySnapshot {
        val (peakRms, avgRms) = synchronized(rmsWindowLock) {
            val peak = windowPeakRms
            val avg = if (windowRmsCount > 0L) (windowRmsSum / windowRmsCount).toFloat() else 0f
            if (resetWindow) {
                windowPeakRms = 0f
                windowRmsSum = 0.0
                windowRmsCount = 0L
            }
            peak to avg
        }
        val recState = runCatching { activeRecord?.recordingState }.getOrNull() ?: lastRecordingState
        return VadTelemetrySnapshot(
            isRunning = isRunning(),
            framesRead = framesReadCounter.get(),
            lastReadCode = lastReadCode,
            recentPeakRms = peakRms,
            recentAvgRms = avgRms,
            noiseFloorRms = vad.currentNoiseFloorRms,
            onsetThreshold = vad.currentOnsetThreshold,
            recordingState = recState,
            audioSourceUsed = audioSourceUsed,
            audioSessionId = audioSessionIdUsed,
            deadFrames = lastDeadFrames,
            silenced = lastSilenced,
            evicted = lastEvicted,
            vadPhase = lastVadPhase,
            lastInterruptionDetail = lastInterruptionDetail,
        )
    }

    private fun recordRmsSample(rms: Float) {
        synchronized(rmsWindowLock) {
            if (rms > windowPeakRms) {
                windowPeakRms = rms
            }
            windowRmsSum += rms.toDouble()
            windowRmsCount += 1L
        }
    }

    private fun resetTelemetryForNewSession(source: Int, sessionId: Int) {
        framesReadCounter.set(0L)
        synchronized(rmsWindowLock) {
            windowPeakRms = 0f
            windowRmsSum = 0.0
            windowRmsCount = 0L
        }
        lastReadCode = 0
        lastRecordingState = AudioRecord.RECORDSTATE_STOPPED
        audioSourceUsed = source
        audioSessionIdUsed = sessionId
        lastDeadFrames = 0
        lastSilenced = false
        lastEvicted = false
        lastVadPhase = VadPhase.IDLE
        lastInterruptionDetail = null
    }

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
        val opened = createVoiceAudioRecord(
            sampleRateHz = VadStateMachine.SAMPLE_RATE_HZ,
            bufferBytes = bufferBytes,
            tag = TAG,
        ).getOrElse { err ->
            sessionGuard.finishSession(mySessionId)
            onError(err.message ?: "Microphone could not initialize.")
            return false
        }
        val record = opened.record

        if (!sessionGuard.isSessionActive(mySessionId)) {
            runCatching { record.release() }
            sessionGuard.finishSession(mySessionId)
            return false
        }

        resetTelemetryForNewSession(
            source = opened.audioSource,
            sessionId = record.audioSessionId,
        )
        activeRecord = record

        val thread = Thread(
            {
                Process.setThreadPriority(Process.THREAD_PRIORITY_AUDIO)
                vad.reset()
                val deadMicDetector = DeadMicDetector()
                val captureStallWatchdog = CaptureStallWatchdog()
                val clientSilenceMonitor = ClientSilenceMonitor()
                val audioSessionId = record.audioSessionId
                val recordingCallback: AudioManager.AudioRecordingCallback? =
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q && audioManager != null) {
                        object : AudioManager.AudioRecordingCallback() {
                            override fun onRecordingConfigChanged(
                                configs: List<AudioRecordingConfiguration>?,
                            ) {
                                runCatching {
                                    if (!sessionGuard.isSessionActive(mySessionId)) return
                                    val matching = configs?.firstOrNull {
                                        it.clientAudioSessionId == audioSessionId
                                    }
                                    clientSilenceMonitor.onSessionPresenceUpdated(
                                        sessionPresent = matching != null,
                                        silenced = matching?.isClientSilenced == true,
                                        nowMs = SystemClock.elapsedRealtime(),
                                    )
                                }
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
                var recordingStartedAtMs = 0L
                var inspectedInitialConfig = false

                fun inspectInitialRecordingConfigIfDue(nowMs: Long) {
                    val am = audioManager ?: return
                    if (inspectedInitialConfig ||
                        Build.VERSION.SDK_INT < Build.VERSION_CODES.Q ||
                        recordingStartedAtMs <= 0L ||
                        (nowMs - recordingStartedAtMs) < INITIAL_CONFIG_INSPECT_DELAY_MS
                    ) {
                        return
                    }
                    inspectedInitialConfig = true
                    runCatching {
                        val matching = am.activeRecordingConfigurations.firstOrNull {
                            it.clientAudioSessionId == audioSessionId
                        }
                        clientSilenceMonitor.onSessionPresenceUpdated(
                            sessionPresent = matching != null,
                            silenced = matching?.isClientSilenced == true,
                            nowMs = nowMs,
                        )
                    }
                }

                try {
                    if (!sessionGuard.isSessionActive(mySessionId)) {
                        return@Thread
                    }
                    if (recordingCallback != null) {
                        runCatching {
                            audioManager?.registerAudioRecordingCallback(
                                recordingCallback,
                                Handler(Looper.getMainLooper()),
                            )
                        }
                    }
                    if (!sessionGuard.isSessionActive(mySessionId)) {
                        return@Thread
                    }
                    record.startRecording()
                    lastRecordingState = record.recordingState
                    recordingStartedAtMs = SystemClock.elapsedRealtime()

                    val frame = ShortArray(VadStateMachine.FRAME_SAMPLES)
                    while (sessionGuard.isSessionActive(mySessionId)) {
                        val outcome = readFullFrame(
                            record = record,
                            out = frame,
                            sessionId = mySessionId,
                            captureStallWatchdog = captureStallWatchdog,
                            clientSilenceMonitor = clientSilenceMonitor,
                            onPollTick = ::inspectInitialRecordingConfigIfDue,
                        )
                        val read = when (outcome) {
                            FrameReadOutcome.Stopped -> break
                            is FrameReadOutcome.Error -> {
                                lastReadCode = outcome.code
                                lastRecordingState = runCatching { record.recordingState }
                                    .getOrDefault(AudioRecord.RECORDSTATE_STOPPED)
                                lastSilenced = clientSilenceMonitor.isCurrentlySilenced()
                                lastEvicted = clientSilenceMonitor.isEvicted()
                                lastInterruptionDetail = "read_error_${outcome.code}"
                                Log.w(TAG, "Microphone stream interrupted (code ${outcome.code})")
                                interruptionReason = INTERRUPTED_REASON
                                break
                            }
                            is FrameReadOutcome.Interrupted -> {
                                lastRecordingState = runCatching { record.recordingState }
                                    .getOrDefault(AudioRecord.RECORDSTATE_STOPPED)
                                lastSilenced = clientSilenceMonitor.isCurrentlySilenced()
                                lastEvicted = clientSilenceMonitor.isEvicted()
                                lastInterruptionDetail = outcome.detail
                                Log.w(TAG, "${outcome.detail}; requesting recovery")
                                interruptionReason = INTERRUPTED_REASON
                                break
                            }
                            is FrameReadOutcome.Samples -> outcome.count
                        }

                        if (!sessionGuard.isSessionActive(mySessionId)) {
                            break
                        }

                        lastReadCode = read
                        framesReadCounter.incrementAndGet()

                        val nowMs = SystemClock.elapsedRealtime()
                        inspectInitialRecordingConfigIfDue(nowMs)

                        val recState = record.recordingState
                        lastRecordingState = recState
                        if (recState != AudioRecord.RECORDSTATE_RECORDING) {
                            lastSilenced = clientSilenceMonitor.isCurrentlySilenced()
                            lastEvicted = clientSilenceMonitor.isEvicted()
                            lastInterruptionDetail = "recording_state_$recState"
                            Log.w(
                                TAG,
                                "AudioRecord left RECORDSTATE_RECORDING (state=$recState); requesting recovery",
                            )
                            interruptionReason = INTERRUPTED_REASON
                            break
                        }

                        val isTtsNow = ttsPlaying.get()
                        lastSilenced = clientSilenceMonitor.isCurrentlySilenced()
                        lastEvicted = clientSilenceMonitor.isEvicted()
                        if (clientSilenceMonitor.shouldTriggerRecovery(nowMs, isTtsNow)) {
                            lastInterruptionDetail = if (clientSilenceMonitor.isEvicted()) {
                                "session_evicted"
                            } else {
                                "client_silenced"
                            }
                            Log.w(
                                TAG,
                                if (clientSilenceMonitor.isEvicted()) {
                                    "AudioRecord session evicted from Android HAL; requesting recovery"
                                } else {
                                    "AudioRecord client silenced/preempted by Android HAL; requesting recovery"
                                },
                            )
                            interruptionReason = INTERRUPTED_REASON
                            break
                        }

                        val isDeadMic = deadMicDetector.recordFrame(frame, read, isTtsPlaying = isTtsNow)
                        lastDeadFrames = deadMicDetector.consecutiveDead
                        if (isDeadMic) {
                            if (sessionGuard.isSessionActive(mySessionId)) {
                                lastInterruptionDetail = "dead_frames_${deadMicDetector.consecutiveDead}"
                                Log.w(
                                    TAG,
                                    "AudioRecord fed ${DeadMicDetector.DEFAULT_THRESHOLD_FRAMES} consecutive dead/near-zero frames; requesting recovery",
                                )
                                interruptionReason = INTERRUPTED_REASON
                            }
                            break
                        }
                        if (!notifiedAudioActive &&
                            !isTtsNow &&
                            deadMicDetector.consecutiveDead == 0 &&
                            !clientSilenceMonitor.isCurrentlySilenced()
                        ) {
                            notifiedAudioActive = true
                            onAudioActive()
                        }

                        val result = vad.processFrame(frame, nowMs)
                        lastVadPhase = result.phase
                        if (result.phase != VadPhase.ECHO_GATED) {
                            recordRmsSample(vad.currentLastFrameRms)
                        }

                        val earlyProbe = result.earlyProbePcm
                        if (earlyProbe != null &&
                            earlyProbe.isNotEmpty() &&
                            sessionGuard.isSessionActive(mySessionId)
                        ) {
                            Thread(
                                {
                                    runCatching {
                                        if (!sessionGuard.isSessionActive(mySessionId)) return@runCatching
                                        val wav = WavEncoder.encodePcm16MonoWav(
                                            earlyProbe,
                                            VadStateMachine.SAMPLE_RATE_HZ,
                                        )
                                        if (sessionGuard.isSessionActive(mySessionId)) {
                                            onEarlySpeechSample(wav)
                                        }
                                    }.onFailure { err ->
                                        Log.d(TAG, "Early speech probe dispatch skipped", err)
                                    }
                                },
                                "voxloop-vad-early-probe",
                            ).apply {
                                isDaemon = true
                                start()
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

                        if (result.phase != lastPhase || (nowMs - lastUiEmitMs) >= UI_UPDATE_INTERVAL_MS) {
                            lastPhase = result.phase
                            lastUiEmitMs = nowMs
                            if (sessionGuard.isSessionActive(mySessionId)) {
                                onStateUpdate(result.phase, result.micLevel)
                            }
                        }
                    }

                    if (interruptionReason != null &&
                        sessionGuard.isSessionActive(mySessionId) &&
                        vad.isSpeaking()
                    ) {
                        val flushed = vad.flushPendingUtterance()
                        if (flushed != null && flushed.isNotEmpty()) {
                            Log.i(
                                TAG,
                                "Flushing pending utterance before HAL recovery (samples=${flushed.size})",
                            )
                            val wav = WavEncoder.encodePcm16MonoWav(
                                flushed,
                                VadStateMachine.SAMPLE_RATE_HZ,
                            )
                            onUtteranceCaptured(wav)
                        }
                    }
                } catch (err: Exception) {
                    if (sessionGuard.isSessionActive(mySessionId)) {
                        lastInterruptionDetail = "exception_${err.javaClass.simpleName}"
                        Log.w(TAG, "Audio capture loop failed", err)
                        interruptionReason = INTERRUPTED_REASON
                    }
                } catch (err: OutOfMemoryError) {
                    vad.reset()
                    if (sessionGuard.isSessionActive(mySessionId)) {
                        lastInterruptionDetail = "oom"
                        Log.w(TAG, "Audio capture loop ran out of memory", err)
                        interruptionReason = INTERRUPTED_REASON
                    }
                } finally {
                    if (recordingCallback != null) {
                        runCatching {
                            audioManager?.unregisterAudioRecordingCallback(recordingCallback)
                        }
                    }
                    runCatching { record.stop() }
                    runCatching { record.release() }
                    val finishResult = sessionGuard.finishSession(mySessionId)
                    if (finishResult.ownedCurrentSession) {
                        if (activeRecord === record) {
                            activeRecord = null
                        }
                        if (workerThread === Thread.currentThread()) {
                            workerThread = null
                        }
                        lastVadPhase = VadPhase.IDLE
                        runCatching { onStateUpdate(VadPhase.IDLE, 0f) }
                            .onFailure { Log.w(TAG, "onStateUpdate failed during VAD teardown", it) }
                    }
                    shouldNotifyInterrupted = finishResult.ownedCurrentSession &&
                        !finishResult.wasStoppedByCaller &&
                        interruptionReason != null
                }

                val interrupted = interruptionReason
                if (shouldNotifyInterrupted && interrupted != null) {
                    runCatching { onInterrupted(interrupted) }
                        .onFailure { Log.w(TAG, "onInterrupted callback failed", it) }
                }
            },
            "voxloop-vad-recorder",
        )
        if (!sessionGuard.isSessionActive(mySessionId)) {
            if (activeRecord === record) {
                activeRecord = null
            }
            runCatching { record.release() }
            sessionGuard.finishSession(mySessionId)
            return false
        }
        workerThread = thread
        thread.start()
        return true
    }

    fun stop() {
        sessionGuard.requestStop()
        runCatching { activeRecord?.stop() }
        val thread = workerThread
        if (thread != null && thread !== Thread.currentThread()) {
            runCatching { thread.interrupt() }
            runCatching { thread.join(600) }
        }
    }

    private fun readFullFrame(
        record: AudioRecord,
        out: ShortArray,
        sessionId: Long,
        captureStallWatchdog: CaptureStallWatchdog,
        clientSilenceMonitor: ClientSilenceMonitor,
        onPollTick: (nowMs: Long) -> Unit,
    ): FrameReadOutcome {
        var offset = 0
        val frameStartMs = SystemClock.elapsedRealtime()
        while (offset < out.size) {
            if (!sessionGuard.isSessionActive(sessionId)) {
                return FrameReadOutcome.Stopped
            }
            val n = record.read(out, offset, out.size - offset, AudioRecord.READ_NON_BLOCKING)
            if (n < 0) {
                return FrameReadOutcome.Error(n)
            }
            if (n > 0) {
                offset += n
                continue
            }

            val nowMs = SystemClock.elapsedRealtime()
            onPollTick(nowMs)
            if (!sessionGuard.isSessionActive(sessionId)) {
                return FrameReadOutcome.Stopped
            }
            val isRecording = record.recordingState == AudioRecord.RECORDSTATE_RECORDING
            if (captureStallWatchdog.isStalled(frameStartMs, nowMs, isRecording)) {
                return FrameReadOutcome.Interrupted(
                    "AudioRecord stalled (elapsed=${nowMs - frameStartMs}ms, offset=$offset, recordingState=${record.recordingState})",
                )
            }
            if (clientSilenceMonitor.shouldTriggerRecovery(nowMs, ttsPlaying.get())) {
                return FrameReadOutcome.Interrupted(
                    if (clientSilenceMonitor.isEvicted()) {
                        "AudioRecord session evicted from activeRecordingConfigurations"
                    } else {
                        "AudioRecord client silenced/preempted by Android HAL"
                    },
                )
            }
            try {
                Thread.sleep(CaptureStallWatchdog.NON_BLOCKING_POLL_MS)
            } catch (_: InterruptedException) {
                if (!sessionGuard.isSessionActive(sessionId)) {
                    return FrameReadOutcome.Stopped
                }
            }
        }
        return FrameReadOutcome.Samples(offset)
    }

    companion object {
        private const val TAG = "ContinuousVadRecorder"
        private const val UI_UPDATE_INTERVAL_MS = 65L
        private const val INITIAL_CONFIG_INSPECT_DELAY_MS = 500L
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
 * Operates independently of Always-Listening VAD using VOICE_RECOGNITION (fallback MIC).
 */
class ManualPttRecorder(
    private val onLevelUpdate: (micLevel: Float) -> Unit,
    private val onMaxDurationReached: (pcm: ShortArray) -> Unit,
    private val onError: (String) -> Unit,
    private val onEarlySpeechSample: (wavBytes: ByteArray) -> Unit = {},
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
        val record = createVoiceAudioRecord(
            sampleRateHz = VadStateMachine.SAMPLE_RATE_HZ,
            bufferBytes = bufferBytes,
            tag = TAG,
        ).getOrElse { err ->
            running.set(false)
            onError(err.message ?: "Microphone could not initialize.")
            return false
        }.record

        if (!running.get()) {
            runCatching { record.release() }
            return false
        }

        activeRecord = record
        val maxSamples = ManualPttAudioPolicy.maxSamples(VadStateMachine.SAMPLE_RATE_HZ)

        val thread = Thread(
            {
                Process.setThreadPriority(Process.THREAD_PRIORITY_AUDIO)
                var lastUiEmitMs = 0L
                var earlyProbeEmitted = false
                var reachedCap = false
                var errorToReport: String? = null

                try {
                    if (!running.get()) {
                        return@Thread
                    }
                    record.startRecording()
                    val frame = ShortArray(VadStateMachine.FRAME_SAMPLES)
                    while (running.get()) {
                        val read = readFullFrame(record, frame)
                        if (read < 0) {
                            if (running.get()) {
                                errorToReport = "Microphone stream interrupted (code $read)."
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

                        if (!earlyProbeEmitted && totalSamples >= EARLY_PROBE_SAMPLES) {
                            earlyProbeEmitted = true
                            val snapshot = snapshotCapturedPcm()
                            if (snapshot.isNotEmpty()) {
                                Thread(
                                    {
                                        runCatching {
                                            if (!running.get()) return@runCatching
                                            val wav = WavEncoder.encodePcm16MonoWav(
                                                snapshot,
                                                VadStateMachine.SAMPLE_RATE_HZ,
                                            )
                                            if (running.get()) {
                                                onEarlySpeechSample(wav)
                                            }
                                        }.onFailure { err ->
                                            Log.d(TAG, "Manual PTT early probe skipped", err)
                                        }
                                    },
                                    "voxloop-ptt-early-probe",
                                ).apply {
                                    isDaemon = true
                                    start()
                                }
                            }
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
                        errorToReport = "Microphone error: ${err.message ?: "capture failed"}"
                    }
                } catch (err: OutOfMemoryError) {
                    synchronized(chunksLock) {
                        capturedChunks.clear()
                        capturedSampleCount = 0
                    }
                    if (running.get()) {
                        Log.w(TAG, "Manual PTT capture ran out of memory", err)
                        errorToReport = "Microphone error: out of memory"
                    }
                } finally {
                    running.set(false)
                    runCatching { record.stop() }
                    runCatching { record.release() }
                    if (activeRecord === record) {
                        activeRecord = null
                    }
                    runCatching { onLevelUpdate(0f) }
                }

                if (errorToReport != null) {
                    runCatching { onError(errorToReport) }
                } else if (reachedCap) {
                    val pcm = drainCapturedPcm()
                    if (pcm.isNotEmpty()) {
                        runCatching { onMaxDurationReached(pcm) }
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
            runCatching { thread.interrupt() }
            runCatching { thread.join(600) }
        }
    }

    private fun snapshotCapturedPcm(): ShortArray {
        return synchronized(chunksLock) {
            if (capturedSampleCount <= 0) return@synchronized ShortArray(0)
            val out = ShortArray(capturedSampleCount)
            var offset = 0
            for (chunk in capturedChunks) {
                chunk.copyInto(out, offset)
                offset += chunk.size
            }
            out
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
        val frameStartMs = SystemClock.elapsedRealtime()
        while (offset < out.size && running.get()) {
            val n = record.read(out, offset, out.size - offset, AudioRecord.READ_NON_BLOCKING)
            if (n < 0) return n
            if (n == 0) {
                val nowMs = SystemClock.elapsedRealtime()
                if (record.recordingState != AudioRecord.RECORDSTATE_RECORDING ||
                    (nowMs - frameStartMs) >= CaptureStallWatchdog.STALL_TIMEOUT_MS
                ) {
                    return AudioRecord.ERROR_INVALID_OPERATION
                }
                try {
                    Thread.sleep(CaptureStallWatchdog.NON_BLOCKING_POLL_MS)
                } catch (_: InterruptedException) {
                    if (!running.get()) return offset
                }
                continue
            }
            offset += n
        }
        return offset
    }

    companion object {
        private const val TAG = "ManualPttRecorder"
        private const val UI_UPDATE_INTERVAL_MS = 55L
        const val DEFAULT_RELEASE_TAIL_MS = 220L
        private const val EARLY_PROBE_SAMPLES =
            ((VadStateMachine.SAMPLE_RATE_HZ.toLong() * VadStateMachine.EARLY_PROBE_SPEECH_MS) / 1000L).toInt()
    }
}
