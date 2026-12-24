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

        // Feed steady sub-threshold ambient noise (RMS ~0.0247 < LOW minRms 0.032)
        // so the adaptive noise floor climbs above its initial baseline,
        // raising onsetThreshold well above 0.057 (noiseFloor * 5.0 -> ~0.12).
        val ambientNoise = toneFrame(0.035)
        repeat(150) {
            val res = vad.processFrame(ambientNoise, now)
            assertEquals(VadPhase.LISTENING, res.phase)
            now += VadStateMachine.FRAME_DURATION_MS
        }

        // Moderate speech (RMS ~0.0566) is suppressed while the stale elevated noise floor holds.
        val moderateSpeech = toneFrame(0.080)
        var triggeredBeforeReset = false
        repeat(VadSensitivity.LOW.onsetFrames + 4) {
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
        repeat(VadSensitivity.LOW.onsetFrames + 2) {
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

        // Desk-distance VOICE_RECOGNITION speech (~0.018 RMS >= MEDIUM 0.014) triggers SPEAKING cleanly.
        val deskSpeech = toneFrame(0.025)
        var enteredSpeaking = false
        repeat(25) {
            val res = vad.processFrame(deskSpeech, now)
            if (res.phase == VadPhase.SPEAKING) enteredSpeaking = true
            now += VadStateMachine.FRAME_DURATION_MS
        }
        assertTrue("Expected desk-distance speech (~0.018 RMS) to trigger SPEAKING on MEDIUM", enteredSpeaking)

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
        repeat(VadSensitivity.MEDIUM.onsetFrames) {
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
        val speech = toneFrame(0.028)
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

        // Soft speech (~0.017 RMS >= MEDIUM 0.014) and a brief consonant dip (~0.0056 RMS < 0.014).
        val softSpeech = toneFrame(0.024)
        val briefDip = toneFrame(0.008)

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

        // Two dips before reaching MEDIUM onsetFrames (8) must still abort onset.
        val twoDipSequence = listOf(
            softSpeech, softSpeech, briefDip, softSpeech, briefDip,
            softSpeech, softSpeech, softSpeech, softSpeech,
        )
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

        // Single brief dip mid-onset (2 active + 1 dip + 6 active = 9 frames) must confirm SPEAKING on frame 9 (idx 8).
        val singleDipOnset = listOf(
            softSpeech, softSpeech, briefDip,
            softSpeech, softSpeech, softSpeech, softSpeech, softSpeech, softSpeech,
        )
        var confirmedOnIdx = -1
        singleDipOnset.forEachIndexed { idx, frame ->
            val res = vad.processFrame(frame, now)
            if (res.phase == VadPhase.SPEAKING && confirmedOnIdx == -1) {
                confirmedOnIdx = idx
            }
            now += VadStateMachine.FRAME_DURATION_MS
        }
        assertEquals("Expected SPEAKING confirmation on 9th frame (8 active + 1 dip)", 8, confirmedOnIdx)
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
        repeat(VadSensitivity.MEDIUM.onsetFrames + 2) {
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

        // Feed fewer than MEDIUM onsetFrames so onsetFrames are buffered without entering SPEAKING.
        repeat(VadSensitivity.MEDIUM.onsetFrames - 1) {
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

        // After cooldown elapses, normal MEDIUM onset triggers SPEAKING.
        var entered = false
        repeat(VadSensitivity.MEDIUM.onsetFrames) {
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
        repeat(VadSensitivity.MEDIUM.onsetFrames) {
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

        // Adapt down to quiet room floor so base onsetThreshold == MEDIUM.minRms (0.014).
        repeat(50) {
            vad.processFrame(silenceFrame(), now)
            now += VadStateMachine.FRAME_DURATION_MS
        }
        val floorBeforeTts = vad.currentNoiseFloorRms
        assertEquals(VadSensitivity.MEDIUM.minRms, vad.currentOnsetThreshold, 0.0001f)

        // Start TTS under strictSpeaker=true -> onset threshold becomes 0.014 * 1.5 = 0.021.
        vad.setTtsPlaying(true, now)

        // Speaker bleed at ~0.0177 RMS (> 0.014 normal threshold, but < 0.021 strict threshold)
        // must NOT trigger barge-in AND must NOT inflate the ambient noise floor.
        val speakerBleed = toneFrame(0.025) // RMS ~ 0.0177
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

    private fun sineFrame(freqHz: Double, amplitude: Double): ShortArray {
        return ShortArray(VadStateMachine.FRAME_SAMPLES) { idx ->
            val angle = 2.0 * PI * freqHz * idx / VadStateMachine.SAMPLE_RATE_HZ
            (sin(angle) * amplitude * Short.MAX_VALUE).toInt().toShort()
        }
    }

    @Test
    fun mechanicalKeystrokeImpulsesAreRejectedAndNeverTriggerSpeaking() {
        val threshold = VadSensitivity.MEDIUM.minRms

        // Case 1: High crest factor (> 6.5) sharp transient (4-sample spike well above onsetThreshold).
        val sharpImpulse = ShortArray(VadStateMachine.FRAME_SAMPLES).apply {
            this[10] = 22_000
            this[11] = -22_000
            this[12] = 18_000
            this[13] = -18_000
        }
        val sharpRms = VadStateMachine.computeRms(sharpImpulse)
        assertTrue("Expected sharp impulse RMS ($sharpRms) >> onset threshold ($threshold)", sharpRms > threshold * 3f)
        assertFalse(
            "High crest factor keystroke spike must be rejected by onset classifier",
            VadStateMachine.isSpeechLikeOnsetFrame(sharpImpulse, sharpRms, threshold),
        )

        // Case 2: Single 5 ms subframe burst (80 samples of 400 Hz tone in subframe 0 only, rest silent).
        // Crest factor is ~2.83 (<= 6.5) and ZCR is ~0.0125 (>= 0.012), but only 1 of 4 subframes is active!
        val singleSubframeClick = ShortArray(VadStateMachine.FRAME_SAMPLES) { idx ->
            if (idx < 80) {
                val angle = 2.0 * PI * 400.0 * idx / VadStateMachine.SAMPLE_RATE_HZ
                (sin(angle) * 0.25 * Short.MAX_VALUE).toInt().toShort()
            } else {
                0
            }
        }
        val subClickRms = VadStateMachine.computeRms(singleSubframeClick)
        assertTrue("Expected single-subframe click RMS ($subClickRms) >> onset threshold ($threshold)", subClickRms > threshold * 4f)
        assertFalse(
            "Single 5ms subframe click must be rejected by 4-subframe steadiness check",
            VadStateMachine.isSpeechLikeOnsetFrame(singleSubframeClick, subClickRms, threshold),
        )

        // Feed repeated keystroke impulses into VadStateMachine — must NEVER trigger SPEAKING.
        val vad = VadStateMachine(silenceTimeoutMs = 1_000L, sensitivity = VadSensitivity.HIGH)
        var now = 1_000L
        repeat(30) {
            val res1 = vad.processFrame(sharpImpulse, now)
            assertEquals(VadPhase.LISTENING, res1.phase)
            assertFalse(vad.isSpeaking())
            now += VadStateMachine.FRAME_DURATION_MS

            val res2 = vad.processFrame(singleSubframeClick, now)
            assertEquals(VadPhase.LISTENING, res2.phase)
            assertFalse(vad.isSpeaking())
            now += VadStateMachine.FRAME_DURATION_MS
        }
    }

    @Test
    fun highFrequencyHissAndLowFrequencyDeskThumpAreRejectedWhileVoicedSpeechPasses() {
        val threshold = VadSensitivity.MEDIUM.minRms

        // Ultra-high-frequency click/hiss: 4500 Hz (ZCR ~ 0.56 > 0.38)
        val highFreqHiss = sineFrame(freqHz = 4500.0, amplitude = 0.25)
        val hissRms = VadStateMachine.computeRms(highFreqHiss)
        assertTrue(hissRms > threshold * 5f)
        assertFalse(
            "High-frequency hiss (ZCR > 0.38) must be rejected on onset",
            VadStateMachine.isSpeechLikeOnsetFrame(highFreqHiss, hissRms, threshold),
        )

        // DC / sub-bass desk thump: 40 Hz (ZCR ~ 0.003 < 0.012) and pure DC offset (ZCR = 0)
        val subBassThump = sineFrame(freqHz = 40.0, amplitude = 0.25)
        val thumpRms = VadStateMachine.computeRms(subBassThump)
        assertTrue(thumpRms > threshold * 5f)
        assertFalse(
            "Sub-bass desk thump (ZCR < 0.012) must be rejected on onset",
            VadStateMachine.isSpeechLikeOnsetFrame(subBassThump, thumpRms, threshold),
        )

        val dcOffset = ShortArray(VadStateMachine.FRAME_SAMPLES) { 4_000 }
        val dcRms = VadStateMachine.computeRms(dcOffset)
        assertFalse(
            "DC offset thump (ZCR = 0) must be rejected on onset",
            VadStateMachine.isSpeechLikeOnsetFrame(dcOffset, dcRms, threshold),
        )

        // 200 Hz and 400 Hz voiced fundamentals pass effortlessly with ample headroom.
        for (freq in listOf(200.0, 300.0, 440.0)) {
            val voiced = sineFrame(freqHz = freq, amplitude = 0.08)
            val voicedRms = VadStateMachine.computeRms(voiced)
            assertTrue(
                "Voiced fundamental ${freq}Hz must pass onset classifier",
                VadStateMachine.isSpeechLikeOnsetFrame(voiced, voicedRms, threshold),
            )
        }

        // Verify VAD never enters SPEAKING on hiss/thumps, AND never clips high-ZCR fricatives
        // once already in SPEAKING (sustain is RMS-only).
        val vad = VadStateMachine(silenceTimeoutMs = 600L, sensitivity = VadSensitivity.MEDIUM)
        var now = 1_000L
        repeat(20) {
            assertEquals(VadPhase.LISTENING, vad.processFrame(highFreqHiss, now).phase)
            now += VadStateMachine.FRAME_DURATION_MS
            assertEquals(VadPhase.LISTENING, vad.processFrame(subBassThump, now).phase)
            now += VadStateMachine.FRAME_DURATION_MS
        }
        assertFalse(vad.isSpeaking())

        // Enter SPEAKING with voiced speech, then sustain with high-ZCR fricative (must keep SPEAKING without timing out).
        val voicedSpeech = sineFrame(freqHz = 300.0, amplitude = 0.25)
        repeat(VadSensitivity.MEDIUM.onsetFrames) {
            vad.processFrame(voicedSpeech, now)
            now += VadStateMachine.FRAME_DURATION_MS
        }
        assertTrue(vad.isSpeaking())
        repeat(40) {
            val res = vad.processFrame(highFreqHiss, now)
            assertEquals("Active speech sustain must not reject high-ZCR fricatives", VadPhase.SPEAKING, res.phase)
            assertNull(res.completedUtterancePcm)
            now += VadStateMachine.FRAME_DURATION_MS
        }
    }

    @Test
    fun lowSensitivityIgnoresDistantRoomNoiseAt0025AndTriggersOnRealVoiceAt006Plus() {
        val vad = VadStateMachine(silenceTimeoutMs = 1_000L, sensitivity = VadSensitivity.LOW)
        var now = 1_000L

        // Quiet room baseline first.
        repeat(30) {
            assertEquals(VadPhase.LISTENING, vad.processFrame(silenceFrame(), now).phase)
            now += VadStateMachine.FRAME_DURATION_MS
        }

        // Distant room noise at ~0.025 RMS (< LOW minRms 0.032) stays LISTENING indefinitely.
        val distantNoise = toneFrame(0.0354) // RMS ~ 0.0250
        val noiseRms = VadStateMachine.computeRms(distantNoise)
        assertEquals(0.025f, noiseRms, 0.001f)
        repeat(25) {
            val res = vad.processFrame(distantNoise, now)
            assertEquals(VadPhase.LISTENING, res.phase)
            assertFalse(vad.isSpeaking())
            now += VadStateMachine.FRAME_DURATION_MS
        }

        // Reset to clean quiet room floor, then verify real voice at ~0.065 RMS triggers after 10 frames (200 ms).
        vad.reset()
        repeat(30) {
            vad.processFrame(silenceFrame(), now)
            now += VadStateMachine.FRAME_DURATION_MS
        }
        val realVoice = toneFrame(0.092) // RMS ~ 0.065
        assertTrue(VadStateMachine.computeRms(realVoice) >= 0.06f)
        repeat(VadSensitivity.LOW.onsetFrames - 1) {
            val res = vad.processFrame(realVoice, now)
            assertEquals("LOW must require full 10 onset frames (200 ms)", VadPhase.LISTENING, res.phase)
            now += VadStateMachine.FRAME_DURATION_MS
        }
        val confirmed = vad.processFrame(realVoice, now)
        assertEquals(VadPhase.SPEAKING, confirmed.phase)
        assertTrue(vad.isSpeaking())
    }

    @Test
    fun veryLowSensitivityIgnores0042NoiseAndTriggersOnRealVoiceAt008Plus() {
        val vad = VadStateMachine(silenceTimeoutMs = 1_000L, sensitivity = VadSensitivity.VERY_LOW)
        var now = 1_000L

        // Quiet room baseline first.
        repeat(30) {
            assertEquals(VadPhase.LISTENING, vad.processFrame(silenceFrame(), now).phase)
            now += VadStateMachine.FRAME_DURATION_MS
        }

        // Room/office chatter at ~0.042 RMS (< VERY_LOW minRms 0.050) stays LISTENING.
        val officeNoise = toneFrame(0.0594) // RMS ~ 0.0420
        val noiseRms = VadStateMachine.computeRms(officeNoise)
        assertEquals(0.042f, noiseRms, 0.001f)
        repeat(25) {
            val res = vad.processFrame(officeNoise, now)
            assertEquals(VadPhase.LISTENING, res.phase)
            assertFalse(vad.isSpeaking())
            now += VadStateMachine.FRAME_DURATION_MS
        }

        // Reset to clean quiet room floor, then verify close-mic voice at ~0.085 RMS triggers after 12 frames (240 ms).
        vad.reset()
        repeat(30) {
            vad.processFrame(silenceFrame(), now)
            now += VadStateMachine.FRAME_DURATION_MS
        }
        val closeVoice = toneFrame(0.120) // RMS ~ 0.085
        assertTrue(VadStateMachine.computeRms(closeVoice) >= 0.08f)
        repeat(VadSensitivity.VERY_LOW.onsetFrames - 1) {
            val res = vad.processFrame(closeVoice, now)
            assertEquals("VERY_LOW must require full 12 onset frames (240 ms)", VadPhase.LISTENING, res.phase)
            now += VadStateMachine.FRAME_DURATION_MS
        }
        val confirmed = vad.processFrame(closeVoice, now)
        assertEquals(VadPhase.SPEAKING, confirmed.phase)
        assertTrue(vad.isSpeaking())
    }
}
