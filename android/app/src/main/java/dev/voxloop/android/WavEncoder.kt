package dev.voxloop.android

import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.math.abs
import kotlin.math.min
import kotlin.math.roundToInt
import kotlin.math.sqrt

object WavEncoder {
    const val WAV_HEADER_BYTES = 44
    const val DEFAULT_SAMPLE_RATE = 16_000
    const val CHANNELS_MONO = 1
    const val BITS_PER_SAMPLE_16 = 16
    private const val QUIET_RMS_MIN = 0.001f
    private const val QUIET_RMS_BOOST_CEILING = 0.06f
    private const val TARGET_UPLOAD_RMS = 0.08f
    private const val MAX_UPLOAD_GAIN = 6.0f
    private const val MAX_UPLOAD_PEAK = 0.90f

    /**
     * Applies gentle, peak-limited gain normalization to quiet far-field VOICE_RECOGNITION
     * utterances before STT/Voice-Lock upload without boosting dead silence or clipping loud speech.
     */
    fun normalizeQuietSpeech(samples: ShortArray): ShortArray {
        if (samples.isEmpty()) return samples
        var sumSq = 0.0
        var maxAbs = 0
        for (s in samples) {
            val a = abs(s.toInt())
            if (a > maxAbs) maxAbs = a
            val n = s / 32768.0
            sumSq += n * n
        }
        val rms = sqrt(sumSq / samples.size).toFloat()
        if (!rms.isFinite() || rms <= QUIET_RMS_MIN || rms >= QUIET_RMS_BOOST_CEILING || maxAbs <= 0) {
            return samples
        }
        val peakNorm = maxAbs / 32768.0f
        val desiredGain = TARGET_UPLOAD_RMS / rms
        val peakSafeGain = MAX_UPLOAD_PEAK / peakNorm
        val gain = min(MAX_UPLOAD_GAIN, min(desiredGain, peakSafeGain))
        if (!gain.isFinite() || gain <= 1.05f) {
            return samples
        }
        return ShortArray(samples.size) { i ->
            (samples[i] * gain).roundToInt().coerceIn(Short.MIN_VALUE.toInt(), Short.MAX_VALUE.toInt()).toShort()
        }
    }

    /**
     * Wraps 16-bit mono signed PCM frames in a standard 44-byte RIFF/WAVE header.
     */
    fun encodePcm16MonoWav(
        samples: ShortArray,
        sampleRate: Int = DEFAULT_SAMPLE_RATE,
    ): ByteArray {
        val leveled = normalizeQuietSpeech(samples)
        val safeSampleRate = sampleRate.coerceAtLeast(1)
        val dataSize = leveled.size * 2
        val totalSize = WAV_HEADER_BYTES + dataSize
        val byteRate = safeSampleRate * CHANNELS_MONO * (BITS_PER_SAMPLE_16 / 8)
        val blockAlign = (CHANNELS_MONO * (BITS_PER_SAMPLE_16 / 8)).toShort()

        val buffer = ByteBuffer.allocate(totalSize).order(ByteOrder.LITTLE_ENDIAN)

        // RIFF chunk descriptor
        buffer.put('R'.code.toByte())
        buffer.put('I'.code.toByte())
        buffer.put('F'.code.toByte())
        buffer.put('F'.code.toByte())
        buffer.putInt(36 + dataSize)
        buffer.put('W'.code.toByte())
        buffer.put('A'.code.toByte())
        buffer.put('V'.code.toByte())
        buffer.put('E'.code.toByte())

        // fmt sub-chunk
        buffer.put('f'.code.toByte())
        buffer.put('m'.code.toByte())
        buffer.put('t'.code.toByte())
        buffer.put(' '.code.toByte())
        buffer.putInt(16) // PCM sub-chunk size
        buffer.putShort(1) // AudioFormat = 1 (PCM)
        buffer.putShort(CHANNELS_MONO.toShort())
        buffer.putInt(safeSampleRate)
        buffer.putInt(byteRate)
        buffer.putShort(blockAlign)
        buffer.putShort(BITS_PER_SAMPLE_16.toShort())

        // data sub-chunk
        buffer.put('d'.code.toByte())
        buffer.put('a'.code.toByte())
        buffer.put('t'.code.toByte())
        buffer.put('a'.code.toByte())
        buffer.putInt(dataSize)

        for (sample in leveled) {
            buffer.putShort(sample)
        }

        return buffer.array()
    }
}
