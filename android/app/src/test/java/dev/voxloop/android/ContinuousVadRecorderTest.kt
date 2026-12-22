package dev.voxloop.android

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.math.PI
import kotlin.math.sin

class ContinuousVadRecorderTest {

    private fun silenceFrame(): ShortArray = ShortArray(VadStateMachine.FRAME_SAMPLES)

    private fun speechFrame(amplitude: Double = 0.25): ShortArray {
        return ShortArray(VadStateMachine.FRAME_SAMPLES) { idx ->
            val angle = 2.0 * PI * 440.0 * idx / VadStateMachine.SAMPLE_RATE_HZ
            (sin(angle) * amplitude * Short.MAX_VALUE).toInt().toShort()
        }
    }

    @Test
    fun wavEncoderProducesValid44ByteRiffPcmHeaderAndPayload() {
        val samples = shortArrayOf(0, 1000, -1000, Short.MAX_VALUE, Short.MIN_VALUE)
        val wav = WavEncoder.encodePcm16MonoWav(samples, sampleRate = 16_000)

        assertEquals(44 + samples.size * 2, wav.size)
        assertEquals("RIFF", String(wav, 0, 4))
        assertEquals("WAVE", String(wav, 8, 4))
        assertEquals("fmt ", String(wav, 12, 4))
        assertEquals("data", String(wav, 36, 4))

        val bb = ByteBuffer.wrap(wav).order(ByteOrder.LITTLE_ENDIAN)
        assertEquals(36 + samples.size * 2, bb.getInt(4))
        assertEquals(16, bb.getInt(16)) // fmt chunk size
        assertEquals(1.toShort(), bb.getShort(20)) // PCM format
        assertEquals(1.toShort(), bb.getShort(22)) // mono
        assertEquals(16_000, bb.getInt(24)) // sample rate
        assertEquals(32_000, bb.getInt(28)) // byte rate
        assertEquals(2.toShort(), bb.getShort(32)) // block align
        assertEquals(16.toShort(), bb.getShort(34)) // bits per sample
        assertEquals(samples.size * 2, bb.getInt(40)) // data size

        for (i in samples.indices) {
            assertEquals(samples[i], bb.getShort(44 + i * 2))
        }
    }

    @Test
    fun vadIgnoresBriefTapShorterThan180msOnset() {
        val vad = VadStateMachine(silenceTimeoutMs = 1500L, sensitivity = VadSensitivity.MEDIUM)
        var now = 1_000L

        // 25 frames of silence (500ms) to populate pre-roll
        repeat(25) {
            val res = vad.processFrame(silenceFrame(), now)
            assertEquals(VadPhase.LISTENING, res.phase)
            assertNull(res.completedUtterancePcm)
            now += 20L
        }

        // Brief 80ms tap (4 frames < 9 onset confirmation frames)
        repeat(4) {
            val res = vad.processFrame(speechFrame(0.30), now)
            assertEquals(VadPhase.LISTENING, res.phase)
            assertNull(res.completedUtterancePcm)
            now += 20L
        }

        // Followed by silence — must never trigger speaking or emit utterance
        repeat(100) {
            val res = vad.processFrame(silenceFrame(), now)
            assertEquals(VadPhase.LISTENING, res.phase)
            assertNull(res.completedUtterancePcm)
            now += 20L
        }
    }

    @Test
    fun vadCapturesPreRollAndEmitsUtteranceAfterSilenceTimeout() {
        val vad = VadStateMachine(silenceTimeoutMs = 2000L, sensitivity = VadSensitivity.MEDIUM)
        var now = 1_000L

        // Prime 400ms pre-roll (20 frames)
        repeat(20) {
            vad.processFrame(silenceFrame(), now)
            now += 20L
        }

        // Feed 1 second of speech (50 frames)
        var enteredSpeaking = false
        repeat(50) {
            val res = vad.processFrame(speechFrame(0.25), now)
            if (res.phase == VadPhase.SPEAKING) enteredSpeaking = true
            assertNull(res.completedUtterancePcm)
            now += 20L
        }
        assertTrue("Expected VAD to enter SPEAKING phase", enteredSpeaking)

        // Feed 2000ms of trailing silence (100 frames) -> utterance emitted on 100th silent frame
        var emitted: ShortArray? = null
        repeat(100) {
            val res = vad.processFrame(silenceFrame(), now)
            if (res.completedUtterancePcm != null) {
                emitted = res.completedUtterancePcm
            }
            now += 20L
        }

        assertNotNull("Expected utterance PCM to be emitted after silence timeout", emitted)
        // Must include 400ms pre-roll (20 frames) + 1000ms speech (50 frames) + ~240ms kept tail (12 frames)
        val expectedMinSamples = (20 + 50 + 10) * VadStateMachine.FRAME_SAMPLES
        assertTrue(
            "Expected pre-roll + speech samples (>= $expectedMinSamples), got ${emitted!!.size}",
            emitted!!.size >= expectedMinSamples,
        )
    }

    @Test
    fun vadSelfPlaybackEchoGateSuppressesSpeechDuringTtsAnd450msCooldown() {
        val vad = VadStateMachine(silenceTimeoutMs = 1500L, sensitivity = VadSensitivity.HIGH)
        var now = 10_000L

        vad.setTtsPlaying(true, now)
        repeat(20) {
            val res = vad.processFrame(speechFrame(0.50), now)
            assertEquals(VadPhase.ECHO_GATED, res.phase)
            assertEquals(0f, res.micLevel, 0.0001f)
            assertNull(res.completedUtterancePcm)
            now += 20L
        }

        // TTS finishes at `now`: next 440ms (22 frames) MUST remain echo-gated!
        vad.setTtsPlaying(false, now)
        repeat(22) {
            val res = vad.processFrame(speechFrame(0.50), now)
            assertEquals(VadPhase.ECHO_GATED, res.phase)
            assertNull(res.completedUtterancePcm)
            now += 20L
        }

        // Advance past 450ms cooldown — now speech triggers normally
        now += 20L
        var triggeredSpeaking = false
        repeat(15) {
            val res = vad.processFrame(speechFrame(0.35), now)
            if (res.phase == VadPhase.SPEAKING) triggeredSpeaking = true
            now += 20L
        }
        assertTrue("Expected VAD to resume after 450ms echo cooldown", triggeredSpeaking)
    }

    @Test
    fun vadEnforcesMaxUtteranceCapAt180Seconds() {
        val vad = VadStateMachine(silenceTimeoutMs = 2000L, sensitivity = VadSensitivity.MEDIUM)
        val frame = speechFrame(0.25)
        var now = 1_000L
        var emitted: ShortArray? = null

        // Continuous speech for 181 seconds (9050 frames @ 20ms)
        for (i in 0 until 9_050) {
            val res = vad.processFrame(frame, now)
            if (res.completedUtterancePcm != null) {
                emitted = res.completedUtterancePcm
                break
            }
            now += 20L
        }

        assertNotNull("Expected max 180s utterance cap to flush automatically", emitted)
        assertEquals(
            (VadStateMachine.MAX_UTTERANCE_MS / VadStateMachine.FRAME_DURATION_MS).toInt() *
                VadStateMachine.FRAME_SAMPLES,
            emitted!!.size,
        )
    }

    @Test
    fun deadMicDetectorTriggersAfter250ConsecutiveLiteralZeroFrames() {
        val detector = DeadMicDetector()
        val zeroFrame = silenceFrame()

        repeat(DeadMicDetector.DEFAULT_THRESHOLD_FRAMES - 1) { idx ->
            assertFalse("Must not trigger on zero frame ${idx + 1}", detector.recordFrame(zeroFrame))
        }
        assertTrue(
            "Expected detector to trigger on 250th consecutive literal-zero frame",
            detector.recordFrame(zeroFrame),
        )
    }

    @Test
    fun deadMicDetectorCatchesNearZeroDitherWithinTwoLsb() {
        val detector = DeadMicDetector()
        val ditherPattern = shortArrayOf(-2, -1, 0, 1, 2)
        val ditherFrame = ShortArray(VadStateMachine.FRAME_SAMPLES) { idx ->
            ditherPattern[idx % ditherPattern.size]
        }

        // Verify RMS is in the ~1e-5..5e-5 DSP dither range
        val rms = VadStateMachine.computeRms(ditherFrame)
        assertTrue("Expected near-zero dither RMS, got $rms", rms > 0f && rms < 0.0001f)

        repeat(DeadMicDetector.DEFAULT_THRESHOLD_FRAMES - 1) { idx ->
            assertFalse("Must not trigger on dither frame ${idx + 1}", detector.recordFrame(ditherFrame))
        }
        assertTrue(
            "Expected detector to trigger on 250th consecutive ±1..2 LSB dither frame",
            detector.recordFrame(ditherFrame),
        )
    }

    @Test
    fun deadMicDetectorIgnoresRealAudioAboveTwoLsbAndResetsCount() {
        val detector = DeadMicDetector()
        val ditherFrame = ShortArray(VadStateMachine.FRAME_SAMPLES) { idx ->
            if (idx % 2 == 0) 2 else -2
        }

        repeat(DeadMicDetector.DEFAULT_THRESHOLD_FRAMES - 1) {
            assertFalse(detector.recordFrame(ditherFrame))
        }

        val plusThreeFrame = ShortArray(VadStateMachine.FRAME_SAMPLES).apply { this[size - 1] = 3 }
        assertFalse(detector.recordFrame(plusThreeFrame))
        assertEquals(0, detector.consecutiveDead)

        repeat(DeadMicDetector.DEFAULT_THRESHOLD_FRAMES - 1) {
            assertFalse(detector.recordFrame(ditherFrame))
        }

        val minusThreeFrame = ShortArray(VadStateMachine.FRAME_SAMPLES).apply { this[0] = -3 }
        assertFalse(detector.recordFrame(minusThreeFrame))
        assertEquals(0, detector.consecutiveDead)

        // Real speech also resets immediately.
        assertFalse(detector.recordFrame(speechFrame(0.15)))
        assertEquals(0, detector.consecutiveDead)

        // Requires a full 250 consecutive dead frames again after reset.
        repeat(DeadMicDetector.DEFAULT_THRESHOLD_FRAMES - 1) {
            assertFalse(detector.recordFrame(ditherFrame))
        }
        assertTrue(detector.recordFrame(ditherFrame))
    }

    @Test
    fun deadMicDetectorPausesAndResetsDuringTtsPlayback() {
        val detector = DeadMicDetector()
        val zeroFrame = silenceFrame()

        repeat(DeadMicDetector.DEFAULT_THRESHOLD_FRAMES - 1) {
            assertFalse(detector.recordFrame(zeroFrame, isTtsPlaying = false))
        }

        // TTS playback starts: counter resets and never triggers while TTS is active.
        repeat(50) {
            assertFalse(detector.recordFrame(zeroFrame, isTtsPlaying = true))
            assertEquals(0, detector.consecutiveDead)
        }

        // After TTS ends, requires a fresh full run of 250 dead frames.
        repeat(DeadMicDetector.DEFAULT_THRESHOLD_FRAMES - 1) {
            assertFalse(detector.recordFrame(zeroFrame, isTtsPlaying = false))
        }
        assertTrue(detector.recordFrame(zeroFrame, isTtsPlaying = false))
    }

    @Test
    fun captureStallWatchdogTriggersAtStallTimeoutOrNonRecordingState() {
        val watchdog = CaptureStallWatchdog(stallTimeoutMs = 2_500L)

        assertFalse(watchdog.isStalled(frameStartMs = 1_000L, nowMs = 3_499L, isRecordingState = true))
        assertTrue(watchdog.isStalled(frameStartMs = 1_000L, nowMs = 3_500L, isRecordingState = true))
        assertTrue(watchdog.isStalled(frameStartMs = 1_000L, nowMs = 1_010L, isRecordingState = false))
    }

    @Test
    fun clientSilenceMonitorTriggersAfterSustainedSilenceAndDefersDuringTts() {
        val monitor = ClientSilenceMonitor(silenceThresholdMs = 1_500L)

        monitor.onSilenceStateChanged(silenced = true, nowMs = 1_000L)
        assertTrue(monitor.isCurrentlySilenced())
        assertFalse(monitor.shouldTriggerRecovery(nowMs = 2_499L, isTtsPlaying = false))
        assertTrue(monitor.shouldTriggerRecovery(nowMs = 2_500L, isTtsPlaying = false))

        // While TTS is playing, sustained silence must not fire until threshold elapses after TTS ends.
        monitor.reset()
        monitor.onSilenceStateChanged(silenced = true, nowMs = 1_000L)
        assertFalse(monitor.shouldTriggerRecovery(nowMs = 3_000L, isTtsPlaying = true))
        assertFalse(monitor.shouldTriggerRecovery(nowMs = 4_499L, isTtsPlaying = false))
        assertTrue(monitor.shouldTriggerRecovery(nowMs = 4_500L, isTtsPlaying = false))
    }

    @Test
    fun clientSilenceMonitorTriggersOnPostPreemptionRecoveryTransition() {
        val monitor = ClientSilenceMonitor(silenceThresholdMs = 1_500L)

        // Brief preemption (< 1500ms) followed by unsilence should still trigger clean recovery once.
        monitor.onSilenceStateChanged(silenced = true, nowMs = 1_000L)
        assertFalse(monitor.shouldTriggerRecovery(nowMs = 1_200L, isTtsPlaying = false))
        monitor.onSilenceStateChanged(silenced = false, nowMs = 1_300L)
        assertFalse(monitor.isCurrentlySilenced())
        assertTrue(monitor.shouldTriggerRecovery(nowMs = 1_320L, isTtsPlaying = false))
        assertFalse(monitor.shouldTriggerRecovery(nowMs = 1_340L, isTtsPlaying = false))
    }

    @Test
    fun clientSilenceMonitorDetectsTrackEvictionOnlyAfterSessionWasSeen() {
        val monitor = ClientSilenceMonitor(silenceThresholdMs = 1_500L)

        // Unrelated callback before our session ever appeared must NOT falsely mark evicted.
        monitor.onSessionPresenceUpdated(sessionPresent = false, silenced = false, nowMs = 1_000L)
        assertFalse(monitor.isEvicted())
        assertFalse(monitor.shouldTriggerRecovery(nowMs = 1_010L, isTtsPlaying = false))

        // Session appears unsilenced.
        monitor.onSessionPresenceUpdated(sessionPresent = true, silenced = false, nowMs = 1_100L)
        assertFalse(monitor.isEvicted())
        assertFalse(monitor.shouldTriggerRecovery(nowMs = 1_110L, isTtsPlaying = false))

        // Session vanishes from activeRecordingConfigurations -> evicted immediately.
        monitor.onSessionPresenceUpdated(sessionPresent = false, silenced = false, nowMs = 1_200L)
        assertTrue(monitor.isEvicted())
        assertTrue(monitor.shouldTriggerRecovery(nowMs = 1_205L, isTtsPlaying = false))

        // Explicit markEvicted also triggers recovery cleanly after reset.
        monitor.reset()
        assertFalse(monitor.isEvicted())
        monitor.markEvicted()
        assertTrue(monitor.isEvicted())
        assertTrue(monitor.shouldTriggerRecovery(nowMs = 2_000L, isTtsPlaying = true))
    }

    @Test
    fun foregroundPromotionPolicySkipsStartForegroundWhenMicrophoneTypeAlreadyHeld() {
        assertEquals(
            ForegroundPromotionAction.UPDATE_NOTIFICATION_ONLY,
            ForegroundPromotionPolicy.decide(
                sdkInt = 35,
                includeMicrophone = true,
                hasMicPermission = true,
                hasStartedForeground = true,
                alreadyHasMicrophoneType = true,
            ),
        )

        // First foreground start must still call startForeground with microphone type.
        assertEquals(
            ForegroundPromotionAction.START_WITH_MICROPHONE,
            ForegroundPromotionPolicy.decide(
                sdkInt = 35,
                includeMicrophone = true,
                hasMicPermission = true,
                hasStartedForeground = false,
                alreadyHasMicrophoneType = false,
            ),
        )

        // If microphone FGS type was not yet held (e.g. after START_STICKY MEDIA_PLAYBACK fallback),
        // re-attempt START_WITH_MICROPHONE.
        assertEquals(
            ForegroundPromotionAction.START_WITH_MICROPHONE,
            ForegroundPromotionPolicy.decide(
                sdkInt = 35,
                includeMicrophone = true,
                hasMicPermission = true,
                hasStartedForeground = true,
                alreadyHasMicrophoneType = false,
            ),
        )

        // When microphone is not requested or permission is missing, use mediaPlayback only.
        assertEquals(
            ForegroundPromotionAction.START_MEDIA_PLAYBACK_ONLY,
            ForegroundPromotionPolicy.decide(
                sdkInt = 35,
                includeMicrophone = false,
                hasMicPermission = true,
                hasStartedForeground = true,
                alreadyHasMicrophoneType = true,
            ),
        )
        assertEquals(
            ForegroundPromotionAction.START_MEDIA_PLAYBACK_ONLY,
            ForegroundPromotionPolicy.decide(
                sdkInt = 35,
                includeMicrophone = true,
                hasMicPermission = false,
                hasStartedForeground = true,
                alreadyHasMicrophoneType = true,
            ),
        )
    }

    @Test
    fun sessionGuardPreventsStaleThreadTeardownFromClearingNewerActiveSession() {
        val guard = VadSessionGuard()

        val session1 = guard.tryBeginSession()
        assertNotNull(session1)
        assertTrue(guard.isRunning())
        assertTrue(guard.isSessionActive(session1!!))

        // Caller stops session 1, and starts session 2 before session 1's worker enters finally.
        guard.requestStop()
        assertFalse(guard.isRunning())
        assertFalse(guard.isSessionActive(session1))

        val session2 = guard.tryBeginSession()
        assertNotNull(session2)
        assertTrue(session2!! > session1)
        assertTrue(guard.isRunning())
        assertTrue(guard.isSessionActive(session2))
        assertFalse(guard.isSessionActive(session1))

        // Stale session 1 finally runs: must NOT take ownership or stop session 2.
        val staleFinish = guard.finishSession(session1)
        assertFalse(staleFinish.ownedCurrentSession)
        assertTrue(guard.isRunning())
        assertTrue(guard.isSessionActive(session2))

        // Active session 2 exits due to unexpected interruption (not caller-stopped).
        val activeFinish = guard.finishSession(session2)
        assertTrue(activeFinish.ownedCurrentSession)
        assertFalse(activeFinish.wasStoppedByCaller)
        assertFalse(guard.isRunning())
    }

    @Test
    fun sessionGuardDistinguishesCallerStopFromUnexpectedInterruption() {
        val guard = VadSessionGuard()

        val session = guard.tryBeginSession()!!
        guard.requestStop()
        val finish = guard.finishSession(session)

        assertTrue(finish.ownedCurrentSession)
        assertTrue(finish.wasStoppedByCaller)
        assertFalse(guard.isRunning())
    }

    @Test
    fun telemetrySnapshotExposesSafeDefaultsBeforeStart() {
        val recorder = ContinuousVadRecorder(
            onStateUpdate = { _, _ -> },
            onUtteranceCaptured = {},
            onError = {},
        )
        val snap = recorder.snapshotTelemetry(resetWindow = true)
        assertFalse(snap.isRunning)
        assertEquals(0L, snap.framesRead)
        assertEquals(0, snap.lastReadCode)
        assertEquals(0f, snap.recentPeakRms, 0.0001f)
        assertEquals(0f, snap.recentAvgRms, 0.0001f)
        assertTrue(snap.noiseFloorRms > 0f)
        assertTrue(snap.onsetThreshold > 0f)
        assertEquals(0, snap.deadFrames)
        assertFalse(snap.silenced)
        assertFalse(snap.evicted)
        assertEquals(VadPhase.IDLE, snap.vadPhase)
        assertNull(snap.lastInterruptionDetail)
    }

    @Test
    fun cancelActiveUtteranceEmitsImmediateStateUpdateWithZeroMicLevel() {
        val updates = mutableListOf<Pair<VadPhase, Float>>()
        val recorder = ContinuousVadRecorder(
            onStateUpdate = { phase, level -> updates.add(phase to level) },
            onUtteranceCaptured = {},
            onError = {},
        )

        val discarded = recorder.cancelActiveUtterance()
        assertFalse("Idle recorder should report no active utterance discarded", discarded)
        assertEquals(listOf(VadPhase.IDLE to 0f), updates)
        assertEquals(VadPhase.IDLE, recorder.snapshotTelemetry().vadPhase)
    }
}
