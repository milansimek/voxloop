package dev.voxloop.android

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import kotlin.math.PI
import kotlin.math.sin

class VadStateMachineTest {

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

        // Feed steady sub-threshold ambient noise (RMS ~0.032 < LOW minRms 0.036)
        // so the adaptive noise floor climbs above its initial 0.006 baseline,
        // raising onsetThreshold well above 0.056 (noiseFloor * 4.2 -> ~0.13).
        val ambientNoise = toneFrame(0.045)
        repeat(150) {
            val res = vad.processFrame(ambientNoise, now)
            assertEquals(VadPhase.LISTENING, res.phase)
            now += VadStateMachine.FRAME_DURATION_MS
        }

        // Moderate speech (RMS ~0.056) is suppressed while the stale elevated noise floor holds.
        val moderateSpeech = toneFrame(0.08)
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
}
