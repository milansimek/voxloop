package dev.voxloop.android

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import kotlin.math.PI
import kotlin.math.sin

class VadStateMachineTest {

    private fun silenceFrame(): ShortArray = ShortArray(VadStateMachine.FRAME_SAMPLES)

    private fun toneFrame(amplitude: Double): ShortArray {
        return ShortArray(VadStateMachine.FRAME_SAMPLES) { idx ->
            val angle = 2.0 * PI * 440.0 * idx / VadStateMachine.SAMPLE_RATE_HZ
            (sin(angle) * amplitude * Short.MAX_VALUE).toInt().toShort()
        }
    }

    @Test
    fun resetRestoresNoiseFloorBaselineAfterElevatedAmbientNoise() {
        val vad = VadStateMachine(silenceTimeoutMs = 1_500L, sensitivity = VadSensitivity.LOW)
        var now = 1_000L

        // Feed steady sub-threshold ambient noise (RMS ~0.013 < LOW minRms 0.016)
        // so the adaptive noise floor climbs above its initial baseline,
        // raising onsetThreshold well above 0.028 (noiseFloor * 3.8 -> ~0.048).
        val ambientNoise = toneFrame(0.018)
        repeat(150) {
            val res = vad.processFrame(ambientNoise, now)
            assertEquals(VadPhase.LISTENING, res.phase)
            now += VadStateMachine.FRAME_DURATION_MS
        }

        // Moderate speech (RMS ~0.028) is suppressed while the stale elevated noise floor holds.
        val moderateSpeech = toneFrame(0.040)
        var triggeredBeforeReset = false
        repeat(VadStateMachine.ONSET_CONFIRM_FRAMES + 4) {
            val res = vad.processFrame(moderateSpeech, now)
            if (res.phase == VadPhase.SPEAKING) triggeredBeforeReset = true
            now += VadStateMachine.FRAME_DURATION_MS
        }
        assertEquals(
            "Expected elevated noise floor to block moderate speech before reset",
            false,
            triggeredBeforeReset,
        )

        // After reset(), the noise floor returns to baseline so the same moderate speech triggers SPEAKING.
        vad.reset()
        var triggeredAfterReset = false
        repeat(VadStateMachine.ONSET_CONFIRM_FRAMES + 2) {
            val res = vad.processFrame(moderateSpeech, now)
            if (res.phase == VadPhase.SPEAKING) triggeredAfterReset = true
            now += VadStateMachine.FRAME_DURATION_MS
        }
        assertTrue(
            "Expected VadStateMachine.reset() to restore initial noise floor baseline",
            triggeredAfterReset,
        )
    }

    @Test
    fun quietFarFieldVoiceRecognitionSpeechTriggersMediumSensitivity() {
        val vad = VadStateMachine(silenceTimeoutMs = 600L, sensitivity = VadSensitivity.MEDIUM)
        var now = 1_000L

        // Quiet room ambient floor (~0.0014 RMS) stays LISTENING.
        val quietRoom = toneFrame(0.002)
        repeat(40) {
            val res = vad.processFrame(quietRoom, now)
            assertEquals(VadPhase.LISTENING, res.phase)
            now += VadStateMachine.FRAME_DURATION_MS
        }

        // Desk-distance VOICE_RECOGNITION speech (~0.012 RMS) triggers SPEAKING cleanly.
        val deskSpeech = toneFrame(0.017)
        var enteredSpeaking = false
        repeat(25) {
            val res = vad.processFrame(deskSpeech, now)
            if (res.phase == VadPhase.SPEAKING) enteredSpeaking = true
            now += VadStateMachine.FRAME_DURATION_MS
        }
        assertTrue("Expected desk-distance speech (~0.012 RMS) to trigger SPEAKING on MEDIUM", enteredSpeaking)

        var emitted: ShortArray? = null
        repeat(40) {
            val res = vad.processFrame(quietRoom, now)
            if (res.completedUtterancePcm != null) emitted = res.completedUtterancePcm
            now += VadStateMachine.FRAME_DURATION_MS
        }
        assertNotNull("Expected utterance to emit after trailing silence", emitted)

        // Verify WavEncoder boosts quiet desk-distance speech safely without clipping.
        val rawRms = VadStateMachine.computeRms(emitted!!)
        val boosted = WavEncoder.normalizeQuietSpeech(emitted!!)
        val boostedRms = VadStateMachine.computeRms(boosted)
        assertTrue("Expected boosted RMS ($boostedRms) > raw RMS ($rawRms)", boostedRms > rawRms * 2.5f)
        assertTrue("Expected dead silence to remain unboosted", WavEncoder.normalizeQuietSpeech(silenceFrame()).all { it.toInt() == 0 })
    }

    @Test
    fun echoGateMidSentenceFlushesCapturedSpeechAboveMinDurationAndResets() {
        val vad = VadStateMachine(silenceTimeoutMs = 3_000L, sensitivity = VadSensitivity.MEDIUM)
        var now = 1_000L

        // Prime 400ms pre-roll (20 frames)
        repeat(VadStateMachine.PRE_ROLL_FRAME_COUNT) {
            vad.processFrame(silenceFrame(), now)
            now += VadStateMachine.FRAME_DURATION_MS
        }

        // Speak for 400ms (20 frames >= MIN_UTTERANCE_MS 320ms)
        val speech = toneFrame(0.25)
        repeat(20) {
            val res = vad.processFrame(speech, now)
            assertNull(res.completedUtterancePcm)
            now += VadStateMachine.FRAME_DURATION_MS
        }
        assertTrue("Expected VAD to be actively speaking", vad.isSpeaking())

        // TTS playback begins mid-sentence -> echo gate must flush captured speech and reset.
        vad.setTtsPlaying(true, now)
        val gatedRes = vad.processFrame(silenceFrame(), now)
        assertEquals(VadPhase.ECHO_GATED, gatedRes.phase)
        assertEquals(0f, gatedRes.micLevel, 0.0001f)
        assertNotNull("Expected mid-sentence speech to flush when echo gate engages", gatedRes.completedUtterancePcm)
        val expectedSamples = (VadStateMachine.PRE_ROLL_FRAME_COUNT + 20) * VadStateMachine.FRAME_SAMPLES
        assertEquals(expectedSamples, gatedRes.completedUtterancePcm!!.size)
        assertFalse("Expected VAD to reset speaking state after echo-gate flush", vad.isSpeaking())

        // Subsequent echo-gated frames must NOT double-emit.
        now += VadStateMachine.FRAME_DURATION_MS
        val followUpRes = vad.processFrame(silenceFrame(), now)
        assertEquals(VadPhase.ECHO_GATED, followUpRes.phase)
        assertNull(followUpRes.completedUtterancePcm)
    }

    @Test
    fun echoGateDropsTooShortSpeechEvenWhenPreRollIsFull() {
        val vad = VadStateMachine(silenceTimeoutMs = 3_000L, sensitivity = VadSensitivity.MEDIUM)
        var now = 1_000L

        // Prime 400ms pre-roll (20 frames)
        repeat(VadStateMachine.PRE_ROLL_FRAME_COUNT) {
            vad.processFrame(silenceFrame(), now)
            now += VadStateMachine.FRAME_DURATION_MS
        }

        // Only 200ms of speech (10 frames: confirms 180ms onset, but < MIN_UTTERANCE_MS 320ms)
        val speech = toneFrame(0.25)
        repeat(10) {
            vad.processFrame(speech, now)
            now += VadStateMachine.FRAME_DURATION_MS
        }
        assertTrue("Expected VAD to be in SPEAKING phase after onset", vad.isSpeaking())

        // Echo gate engages -> must drop brief clip and reset cleanly.
        vad.setTtsPlaying(true, now)
        val gatedRes = vad.processFrame(silenceFrame(), now)
        assertEquals(VadPhase.ECHO_GATED, gatedRes.phase)
        assertNull("Expected brief speech (< MIN_UTTERANCE_MS) to be dropped on echo gate", gatedRes.completedUtterancePcm)
        assertFalse(vad.isSpeaking())
    }

    @Test
    fun flushPendingUtteranceEmitsMidSentenceSpeechAndTrimsExcessTrailingSilence() {
        val vad = VadStateMachine(silenceTimeoutMs = 3_000L, sensitivity = VadSensitivity.MEDIUM)
        var now = 1_000L

        // Idle flush returns null.
        assertNull(vad.flushPendingUtterance())

        // Prime 400ms pre-roll (20 frames), 500ms speech (25 frames), 1000ms trailing silence (50 frames)
        repeat(VadStateMachine.PRE_ROLL_FRAME_COUNT) {
            vad.processFrame(silenceFrame(), now)
            now += VadStateMachine.FRAME_DURATION_MS
        }
        val speech = toneFrame(0.25)
        repeat(25) {
            vad.processFrame(speech, now)
            now += VadStateMachine.FRAME_DURATION_MS
        }
        repeat(50) {
            val res = vad.processFrame(silenceFrame(), now)
            assertEquals(VadPhase.SPEAKING, res.phase)
            assertNull(res.completedUtterancePcm)
            now += VadStateMachine.FRAME_DURATION_MS
        }
        assertTrue(vad.isSpeaking())

        // Simulate HAL recovery break flushing pending utterance before restart.
        val flushed = vad.flushPendingUtterance()
        assertNotNull("Expected flushPendingUtterance to emit captured mid-sentence speech", flushed)
        val fullUntrimmedSamples = (VadStateMachine.PRE_ROLL_FRAME_COUNT + 25 + 50) * VadStateMachine.FRAME_SAMPLES
        val minExpectedSamples = (VadStateMachine.PRE_ROLL_FRAME_COUNT + 25) * VadStateMachine.FRAME_SAMPLES
        assertTrue(
            "Expected flushed PCM ($minExpectedSamples..<$fullUntrimmedSamples), got ${flushed!!.size}",
            flushed.size in minExpectedSamples until fullUntrimmedSamples,
        )
        assertFalse(vad.isSpeaking())
        assertNull("Second flush after reset must return null", vad.flushPendingUtterance())
    }

    @Test
    fun diagnosticGettersTrackNoiseFloorOnsetThresholdAndPhase() {
        val vad = VadStateMachine(silenceTimeoutMs = 1_500L, sensitivity = VadSensitivity.MEDIUM)
        var now = 1_000L

        assertEquals(VadPhase.IDLE, vad.currentPhase)
        assertTrue(vad.currentNoiseFloorRms > 0f)
        assertTrue(vad.currentOnsetThreshold >= VadSensitivity.MEDIUM.minRms)

        vad.processFrame(silenceFrame(), now)
        assertEquals(VadPhase.LISTENING, vad.currentPhase)
        assertEquals(0f, vad.currentLastFrameRms, 0.0001f)
        now += VadStateMachine.FRAME_DURATION_MS

        val speech = toneFrame(0.25)
        repeat(VadStateMachine.ONSET_CONFIRM_FRAMES) {
            vad.processFrame(speech, now)
            now += VadStateMachine.FRAME_DURATION_MS
        }
        assertEquals(VadPhase.SPEAKING, vad.currentPhase)
        assertTrue(vad.currentLastFrameRms > vad.currentOnsetThreshold)

        vad.reset()
        assertEquals(VadPhase.IDLE, vad.currentPhase)
        assertEquals(0f, vad.currentLastFrameRms, 0.0001f)
    }

    @Test
    fun concurrentProcessFrameSetTtsPlayingAndResetNeverThrows() {
        val vad = VadStateMachine(silenceTimeoutMs = 400L, sensitivity = VadSensitivity.MEDIUM)
        val speech = toneFrame(0.25)
        val silence = silenceFrame()
        val failure = java.util.concurrent.atomic.AtomicReference<Throwable?>(null)

        val audioThread = Thread {
            try {
                var now = 1_000L
                repeat(2_000) { idx ->
                    val frame = if (idx % 40 < 20) speech else silence
                    val res = vad.processFrame(frame, now)
                    assertTrue("micLevel must always be finite", res.micLevel.isFinite())
                    now += VadStateMachine.FRAME_DURATION_MS
                }
            } catch (t: Throwable) {
                failure.compareAndSet(null, t)
            }
        }
        val controlThread = Thread {
            try {
                var now = 1_000L
                repeat(500) { idx ->
                    when (idx % 5) {
                        0 -> vad.setTtsPlaying(true, now)
                        1 -> vad.setTtsPlaying(false, now)
                        2 -> vad.flushPendingUtterance()
                        3 -> vad.reset()
                        else -> {
                            vad.isEchoGated(now)
                            vad.isSpeaking()
                        }
                    }
                    now += 40L
                }
            } catch (t: Throwable) {
                failure.compareAndSet(null, t)
            }
        }

        audioThread.start()
        controlThread.start()
        audioThread.join(5_000L)
        controlThread.join(5_000L)

        assertNull("Concurrent VadStateMachine access threw: ${failure.get()}", failure.get())
    }

    @Test
    fun learnedNoiseFloorIsPreservedAcrossEmittedUtterancesAndEchoGate() {
        val vad = VadStateMachine(silenceTimeoutMs = 600L, sensitivity = VadSensitivity.MEDIUM)
        var now = 1_000L

        // Adapt down to a quiet room floor (~0.0008 RMS).
        repeat(50) {
            val res = vad.processFrame(silenceFrame(), now)
            assertEquals(VadPhase.LISTENING, res.phase)
            now += VadStateMachine.FRAME_DURATION_MS
        }
        val learnedFloor = vad.currentNoiseFloorRms
        assertTrue("Expected quiet room floor < 0.001, got $learnedFloor", learnedFloor < 0.001f)

        // Speak a complete utterance and let trailing silence emit it.
        val speech = toneFrame(0.020)
        repeat(20) {
            vad.processFrame(speech, now)
            now += VadStateMachine.FRAME_DURATION_MS
        }
        assertTrue("Expected VAD to enter SPEAKING", vad.isSpeaking())

        var emitted: ShortArray? = null
        repeat(35) {
            val res = vad.processFrame(silenceFrame(), now)
            if (res.completedUtterancePcm != null) emitted = res.completedUtterancePcm
            now += VadStateMachine.FRAME_DURATION_MS
        }
        assertNotNull("Expected utterance to emit after trailing silence", emitted)
        assertEquals(
            "Learned noise floor must be preserved after emitting an utterance",
            learnedFloor,
            vad.currentNoiseFloorRms,
            0.0001f,
        )
        assertEquals(
            "Onset threshold must stay anchored to MEDIUM minRms after utterance emission",
            VadSensitivity.MEDIUM.minRms,
            vad.currentOnsetThreshold,
            0.0001f,
        )

        // Start a second utterance, then engage TTS echo gate mid-speech (flushing & clearing state).
        repeat(20) {
            vad.processFrame(speech, now)
            now += VadStateMachine.FRAME_DURATION_MS
        }
        assertTrue(vad.isSpeaking())
        vad.setTtsPlaying(true, now)
        val gatedFlush = vad.processFrame(silenceFrame(), now)
        assertEquals(VadPhase.ECHO_GATED, gatedFlush.phase)
        assertNotNull(gatedFlush.completedUtterancePcm)
        assertEquals(
            "Learned noise floor must be preserved across echo-gate flush",
            learnedFloor,
            vad.currentNoiseFloorRms,
            0.0001f,
        )

        // End TTS and verify echo-gate clearing without speaking also preserves the noise floor.
        now += VadStateMachine.FRAME_DURATION_MS
        vad.setTtsPlaying(false, now)
        now += VadStateMachine.TTS_ECHO_COOLDOWN_MS + VadStateMachine.FRAME_DURATION_MS
        // Put one frame into pre-roll, then re-engage echo gate to trigger the non-speaking reset path.
        vad.processFrame(silenceFrame(), now)
        now += VadStateMachine.FRAME_DURATION_MS
        vad.setTtsPlaying(true, now)
        val gatedIdle = vad.processFrame(silenceFrame(), now)
        assertEquals(VadPhase.ECHO_GATED, gatedIdle.phase)
        assertEquals(
            "Learned noise floor must be preserved across idle echo-gate clear",
            learnedFloor,
            vad.currentNoiseFloorRms,
            0.0001f,
        )

        // Explicit reset() still restores the initial baseline.
        vad.reset()
        assertTrue(
            "Expected explicit reset() to restore initial noise floor baseline above learned quiet floor",
            vad.currentNoiseFloorRms > 0.0015f,
        )
    }

    @Test
    fun onsetToleratesSingleBriefConsonantDipWhileStillRejectingClicks() {
        val vad = VadStateMachine(silenceTimeoutMs = 600L, sensitivity = VadSensitivity.MEDIUM)
        var now = 1_000L

        // Settle onto a quiet room baseline.
        repeat(40) {
            assertEquals(VadPhase.LISTENING, vad.processFrame(silenceFrame(), now).phase)
            now += VadStateMachine.FRAME_DURATION_MS
        }

        // Soft speech (~0.0078 RMS >= MEDIUM 0.007) and a brief consonant dip (~0.0035 RMS < 0.007).
        val softSpeech = toneFrame(0.011)
        val briefDip = toneFrame(0.005)

        // 1-frame and 2-frame transient clicks/taps must stay LISTENING.
        for (clickFrames in listOf(1, 2)) {
            repeat(clickFrames) {
                val res = vad.processFrame(softSpeech, now)
                assertEquals(VadPhase.LISTENING, res.phase)
                now += VadStateMachine.FRAME_DURATION_MS
            }
            repeat(4) {
                val res = vad.processFrame(silenceFrame(), now)
                assertEquals(VadPhase.LISTENING, res.phase)
                now += VadStateMachine.FRAME_DURATION_MS
            }
            assertFalse("Expected $clickFrames-frame click to stay LISTENING", vad.isSpeaking())
        }

        // Two dips before reaching ONSET_CONFIRM_FRAMES must still abort onset.
        val twoDipSequence = listOf(softSpeech, softSpeech, briefDip, softSpeech, briefDip, softSpeech, softSpeech)
        for (frame in twoDipSequence) {
            val res = vad.processFrame(frame, now)
            assertEquals(VadPhase.LISTENING, res.phase)
            now += VadStateMachine.FRAME_DURATION_MS
        }
        assertFalse("Expected two dips before onset confirmation to abort onset", vad.isSpeaking())
        repeat(3) {
            assertEquals(VadPhase.LISTENING, vad.processFrame(silenceFrame(), now).phase)
            now += VadStateMachine.FRAME_DURATION_MS
        }

        // Single brief dip mid-onset (active, active, dip, active, active, active) must confirm SPEAKING on frame 6.
        val singleDipOnset = listOf(softSpeech, softSpeech, briefDip, softSpeech, softSpeech, softSpeech)
        var confirmedOnIdx = -1
        singleDipOnset.forEachIndexed { idx, frame ->
            val res = vad.processFrame(frame, now)
            if (res.phase == VadPhase.SPEAKING && confirmedOnIdx == -1) {
                confirmedOnIdx = idx
            }
            now += VadStateMachine.FRAME_DURATION_MS
        }
        assertEquals("Expected SPEAKING confirmation on 6th frame (5 active + 1 dip)", 5, confirmedOnIdx)
        assertTrue("Expected VAD to be in SPEAKING phase after single-dip onset", vad.isSpeaking())
    }

    @Test
    fun discardCurrentUtteranceDropsSpeechPreservesNoiseFloorAndEnforcesCooldown() {
        val vad = VadStateMachine(silenceTimeoutMs = 1_500L, sensitivity = VadSensitivity.MEDIUM)
        var now = 1_000L

        // Idle discard returns false.
        assertFalse(vad.discardCurrentUtterance(nowMs = now))

        // Adapt down to a quiet room noise floor.
        repeat(50) {
            vad.processFrame(silenceFrame(), now)
            now += VadStateMachine.FRAME_DURATION_MS
        }
        val learnedFloor = vad.currentNoiseFloorRms
        assertTrue("Expected learned quiet floor < 0.001, got $learnedFloor", learnedFloor < 0.001f)

        // Start speaking and buffer active speech.
        val speech = toneFrame(0.25)
        repeat(15) {
            vad.processFrame(speech, now)
            now += VadStateMachine.FRAME_DURATION_MS
        }
        assertTrue("Expected VAD to be actively speaking", vad.isSpeaking())

        // Discard mid-sentence with 550ms cooldown.
        val discarded = vad.discardCurrentUtterance(nowMs = now, cooldownMs = 550L)
        assertTrue("Expected discardCurrentUtterance to report active speech was discarded", discarded)
        assertFalse("Expected VAD speaking flag to clear immediately", vad.isSpeaking())
        assertEquals(VadPhase.LISTENING, vad.currentPhase)
        assertEquals(
            "Expected learned noise floor to be preserved after discard",
            learnedFloor,
            vad.currentNoiseFloorRms,
            0.0001f,
        )

        // During the 550ms cooldown, speech frames must stay LISTENING with 0 micLevel and never emit or start onset.
        val cooldownStart = now
        while (now < cooldownStart + 550L) {
            val res = vad.processFrame(speech, now)
            assertEquals(VadPhase.LISTENING, res.phase)
            assertEquals(0f, res.micLevel, 0.0001f)
            assertNull(res.completedUtterancePcm)
            assertFalse(vad.isSpeaking())
            now += VadStateMachine.FRAME_DURATION_MS
        }

        // Once cooldown expires, normal speech detection resumes cleanly.
        var retriggered = false
        repeat(VadStateMachine.ONSET_CONFIRM_FRAMES + 2) {
            val res = vad.processFrame(speech, now)
            if (res.phase == VadPhase.SPEAKING) retriggered = true
            now += VadStateMachine.FRAME_DURATION_MS
        }
        assertTrue("Expected VAD to resume speech detection after cooldown", retriggered)

        // Discard while TTS echo gate is active transitions phase to ECHO_GATED.
        vad.setTtsPlaying(true, now)
        assertTrue(vad.discardCurrentUtterance(nowMs = now))
        assertEquals(VadPhase.ECHO_GATED, vad.currentPhase)
    }

    @Test
    fun discardCurrentUtteranceDuringOnsetReturnsTrueAndPreventsTrigger() {
        val vad = VadStateMachine(silenceTimeoutMs = 1_000L, sensitivity = VadSensitivity.MEDIUM)
        var now = 2_000L
        val speech = toneFrame(0.25)

        // Feed fewer than ONSET_CONFIRM_FRAMES so onsetFrames are buffered without entering SPEAKING.
        repeat(VadStateMachine.ONSET_CONFIRM_FRAMES - 1) {
            val res = vad.processFrame(speech, now)
            assertEquals(VadPhase.LISTENING, res.phase)
            now += VadStateMachine.FRAME_DURATION_MS
        }
        assertFalse(vad.isSpeaking())
        assertTrue(
            "Expected discardCurrentUtterance to return true when onset frames are buffered",
            vad.discardCurrentUtterance(nowMs = now, cooldownMs = 0L),
        )
        assertFalse("Second discard when buffer is empty must return false", vad.discardCurrentUtterance(nowMs = now))
    }

    @Test
    fun earlyProbeFiresOnceAt1600msWithoutMutatingFinalUtteranceAndResetsOnCancelAndNextUtterance() {
        val vad = VadStateMachine(silenceTimeoutMs = 600L, sensitivity = VadSensitivity.MEDIUM)
        var now = 1_000L

        // Prime 400ms pre-roll (20 frames)
        repeat(VadStateMachine.PRE_ROLL_FRAME_COUNT) {
            val res = vad.processFrame(silenceFrame(), now)
            assertNull(res.earlyProbePcm)
            now += VadStateMachine.FRAME_DURATION_MS
        }

        // Speak for 2000ms (100 frames of 20ms). Early probe must fire exactly once at frame index 79 (80th frame = 1600ms).
        val speech = toneFrame(0.25)
        var earlyProbeCount = 0
        var earlyProbeAtFrame = -1
        var earlyProbePcm: ShortArray? = null
        repeat(100) { idx ->
            val res = vad.processFrame(speech, now)
            assertNull(res.completedUtterancePcm)
            if (res.earlyProbePcm != null) {
                earlyProbeCount += 1
                earlyProbeAtFrame = idx
                earlyProbePcm = res.earlyProbePcm
            }
            now += VadStateMachine.FRAME_DURATION_MS
        }

        assertEquals("Early probe must fire exactly once per utterance", 1, earlyProbeCount)
        assertEquals("Early probe must fire on the 80th speech frame (1600ms)", 79, earlyProbeAtFrame)
        assertNotNull(earlyProbePcm)
        val expectedProbeSamples = (VadStateMachine.PRE_ROLL_FRAME_COUNT + 80) * VadStateMachine.FRAME_SAMPLES
        assertEquals(expectedProbeSamples, earlyProbePcm!!.size)

        // Mutating the returned probe copy must not corrupt the internal utterance buffer.
        val savedFirstProbeSample = earlyProbePcm!![0]
        earlyProbePcm!![0] = 12345

        // Trailing silence completes the utterance; verify complete PCM is intact and un-truncated.
        var completedPcm: ShortArray? = null
        repeat(35) {
            val res = vad.processFrame(silenceFrame(), now)
            assertNull("Early probe must not fire again during trailing silence", res.earlyProbePcm)
            if (res.completedUtterancePcm != null) completedPcm = res.completedUtterancePcm
            now += VadStateMachine.FRAME_DURATION_MS
        }
        assertNotNull("Expected completed utterance after trailing silence", completedPcm)
        val minCompletedSamples = (VadStateMachine.PRE_ROLL_FRAME_COUNT + 100) * VadStateMachine.FRAME_SAMPLES
        assertTrue(
            "Expected completed PCM >= $minCompletedSamples samples, got ${completedPcm!!.size}",
            completedPcm!!.size >= minCompletedSamples,
        )
        assertEquals(
            "Mutating earlyProbePcm copy must not mutate internal utterance frames",
            savedFirstProbeSample,
            completedPcm!![0],
        )

        // Start a second utterance, trigger early probe, then discard mid-sentence.
        var secondProbeCount = 0
        repeat(85) {
            val res = vad.processFrame(speech, now)
            if (res.earlyProbePcm != null) secondProbeCount += 1
            now += VadStateMachine.FRAME_DURATION_MS
        }
        assertEquals("Early probe must reset and fire again on next utterance", 1, secondProbeCount)

        assertTrue(vad.discardCurrentUtterance(nowMs = now, cooldownMs = 0L))

        // Third utterance after cancel must also fire early probe cleanly once at 1600ms.
        var thirdProbeCount = 0
        repeat(85) {
            val res = vad.processFrame(speech, now)
            if (res.earlyProbePcm != null) thirdProbeCount += 1
            now += VadStateMachine.FRAME_DURATION_MS
        }
        assertEquals("Early probe must reset cleanly after discardCurrentUtterance", 1, thirdProbeCount)
    }

    @Test
    fun bargeInDisabledKeepsEchoGateAndPostTtsCooldown() {
        val vad = VadStateMachine(silenceTimeoutMs = 600L, sensitivity = VadSensitivity.MEDIUM)
        vad.setBargeInConfig(active = false, strictSpeaker = false)
        var now = 1_000L
        val speech = toneFrame(0.25)

        vad.setTtsPlaying(true, now)
        repeat(VadStateMachine.BARGE_IN_ONSET_FRAMES + 4) {
            val res = vad.processFrame(speech, now)
            assertEquals(VadPhase.ECHO_GATED, res.phase)
            assertFalse(vad.isSpeaking())
            now += VadStateMachine.FRAME_DURATION_MS
        }

        // Immediately after TTS ends, 450ms echo cooldown still holds.
        vad.setTtsPlaying(false, now)
        val cooldownStart = now
        while (now < cooldownStart + VadStateMachine.TTS_ECHO_COOLDOWN_MS) {
            val res = vad.processFrame(speech, now)
            assertEquals(VadPhase.ECHO_GATED, res.phase)
            now += VadStateMachine.FRAME_DURATION_MS
        }

        // After cooldown elapses, normal 5-frame onset triggers SPEAKING.
        var entered = false
        repeat(VadStateMachine.ONSET_CONFIRM_FRAMES) {
            val res = vad.processFrame(speech, now)
            if (res.phase == VadPhase.SPEAKING) entered = true
            now += VadStateMachine.FRAME_DURATION_MS
        }
        assertTrue("Expected normal onset after post-TTS echo cooldown", entered)
    }

    @Test
    fun bargeInActiveDetectsSpeechDuringTtsAfterBargeInOnsetFramesAndSkipsPostTtsCooldown() {
        val vad = VadStateMachine(silenceTimeoutMs = 600L, sensitivity = VadSensitivity.MEDIUM)
        vad.setBargeInConfig(active = true, strictSpeaker = false)
        var now = 1_000L

        // Prime quiet ambient floor and pre-roll.
        repeat(40) {
            assertEquals(VadPhase.LISTENING, vad.processFrame(silenceFrame(), now).phase)
            now += VadStateMachine.FRAME_DURATION_MS
        }

        vad.setTtsPlaying(true, now)
        val speech = toneFrame(0.25)

        // Normal 5-frame burst is NOT enough during TTS barge-in (requires 9 frames).
        repeat(VadStateMachine.BARGE_IN_ONSET_FRAMES - 1) {
            val res = vad.processFrame(speech, now)
            assertEquals("Expected LISTENING (not ECHO_GATED) during barge-in onset", VadPhase.LISTENING, res.phase)
            assertFalse("Must not confirm SPEAKING before BARGE_IN_ONSET_FRAMES", vad.isSpeaking())
            now += VadStateMachine.FRAME_DURATION_MS
        }

        // 9th frame confirms SPEAKING!
        val confirmRes = vad.processFrame(speech, now)
        assertEquals(VadPhase.SPEAKING, confirmRes.phase)
        assertTrue(vad.isSpeaking())
        now += VadStateMachine.FRAME_DURATION_MS

        // Simulate TTS pausing immediately on barge-in -> VAD keeps capturing with no echo-gate cooldown.
        vad.setTtsPlaying(false, now)
        val continueRes = vad.processFrame(speech, now)
        assertEquals(VadPhase.SPEAKING, continueRes.phase)
        now += VadStateMachine.FRAME_DURATION_MS

        // Complete utterance with trailing silence.
        var emitted: ShortArray? = null
        repeat(35) {
            val res = vad.processFrame(silenceFrame(), now)
            if (res.completedUtterancePcm != null) emitted = res.completedUtterancePcm
            now += VadStateMachine.FRAME_DURATION_MS
        }
        assertNotNull("Expected barge-in utterance to complete cleanly", emitted)

        // Also verify post-TTS 450ms cooldown is skipped when bargeInActive=true.
        vad.setTtsPlaying(true, now)
        vad.processFrame(silenceFrame(), now)
        now += VadStateMachine.FRAME_DURATION_MS
        vad.setTtsPlaying(false, now)
        assertFalse("Post-TTS echo cooldown must be skipped when bargeInActive=true", vad.isEchoGated(now))
        var triggeredRightAfterTts = false
        repeat(VadStateMachine.ONSET_CONFIRM_FRAMES) {
            val res = vad.processFrame(speech, now)
            assertTrue("Must not be ECHO_GATED right after TTS", res.phase != VadPhase.ECHO_GATED)
            if (res.phase == VadPhase.SPEAKING) triggeredRightAfterTts = true
            now += VadStateMachine.FRAME_DURATION_MS
        }
        assertTrue("Expected immediate normal speech detection right after TTS ends", triggeredRightAfterTts)
    }

    @Test
    fun bargeInStrictSpeakerRaisesOnsetThresholdBy1Point5xFreezesNoiseFloorAndShortensPreRoll() {
        val vad = VadStateMachine(silenceTimeoutMs = 600L, sensitivity = VadSensitivity.MEDIUM)
        vad.setBargeInConfig(active = true, strictSpeaker = true)
        var now = 1_000L

        // Adapt down to quiet room floor so base onsetThreshold == MEDIUM.minRms (0.007).
        repeat(50) {
            vad.processFrame(silenceFrame(), now)
            now += VadStateMachine.FRAME_DURATION_MS
        }
        val floorBeforeTts = vad.currentNoiseFloorRms
        assertEquals(VadSensitivity.MEDIUM.minRms, vad.currentOnsetThreshold, 0.0001f)

        // Start TTS under strictSpeaker=true -> onset threshold becomes 0.007 * 1.5 = 0.0105.
        vad.setTtsPlaying(true, now)

        // Speaker bleed at ~0.0092 RMS (> 0.007 normal threshold, but < 0.0105 strict threshold)
        // must NOT trigger barge-in AND must NOT inflate the ambient noise floor.
        val speakerBleed = toneFrame(0.013) // RMS ~ 0.00919
        repeat(30) {
            val res = vad.processFrame(speakerBleed, now)
            assertEquals("Speaker bleed below 1.5x threshold must stay LISTENING", VadPhase.LISTENING, res.phase)
            assertFalse(vad.isSpeaking())
            now += VadStateMachine.FRAME_DURATION_MS
        }
        assertEquals(
            "Ambient noise floor must stay frozen during TTS playback",
            floorBeforeTts,
            vad.currentNoiseFloorRms,
            0.00001f,
        )
        assertEquals(
            VadSensitivity.MEDIUM.minRms * VadStateMachine.BARGE_IN_STRICT_SPEAKER_MULTIPLIER,
            vad.currentOnsetThreshold,
            0.0002f,
        )

        // Clear close-mic user speech (~0.05 RMS >> 0.0105) triggers after BARGE_IN_ONSET_FRAMES (9 frames).
        val userSpeech = toneFrame(0.07)
        var confirmed = false
        repeat(VadStateMachine.BARGE_IN_ONSET_FRAMES) {
            val res = vad.processFrame(userSpeech, now)
            if (res.phase == VadPhase.SPEAKING) confirmed = true
            now += VadStateMachine.FRAME_DURATION_MS
        }
        assertTrue("Expected user speech above 1.5x threshold to confirm barge-in", confirmed)

        // Immediately flush (after adding enough frames to pass MIN_UTTERANCE_MS) to verify shorter ~140ms pre-roll.
        repeat(10) {
            vad.processFrame(userSpeech, now)
            now += VadStateMachine.FRAME_DURATION_MS
        }
        val flushed = vad.flushPendingUtterance()
        assertNotNull(flushed)
        // Strict speaker pre-roll is 7 frames (140ms) + 9 onset frames + 10 extra speech frames = 26 frames.
        // Normal 400ms pre-roll would have been 20 + 9 + 10 = 39 frames.
        val expectedFrames = VadStateMachine.BARGE_IN_STRICT_PRE_ROLL_FRAMES +
            VadStateMachine.BARGE_IN_ONSET_FRAMES + 10
        assertEquals(
            "Expected strictSpeaker barge-in to use shorter 140ms pre-roll",
            expectedFrames * VadStateMachine.FRAME_SAMPLES,
            flushed!!.size,
        )
    }
}
