package dev.voxloop.android

import java.nio.ByteBuffer
import java.nio.ByteOrder

object WavEncoder {
    const val WAV_HEADER_BYTES = 44
    const val DEFAULT_SAMPLE_RATE = 16_000
    const val CHANNELS_MONO = 1
    const val BITS_PER_SAMPLE_16 = 16

    /**
     * Wraps 16-bit mono signed PCM frames in a standard 44-byte RIFF/WAVE header.
     */
    fun encodePcm16MonoWav(
        samples: ShortArray,
        sampleRate: Int = DEFAULT_SAMPLE_RATE,
    ): ByteArray {
        val dataSize = samples.size * 2
        val totalSize = WAV_HEADER_BYTES + dataSize
        val byteRate = sampleRate * CHANNELS_MONO * (BITS_PER_SAMPLE_16 / 8)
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
        buffer.putInt(sampleRate)
        buffer.putInt(byteRate)
        buffer.putShort(blockAlign)
        buffer.putShort(BITS_PER_SAMPLE_16.toShort())

        // data sub-chunk
        buffer.put('d'.code.toByte())
        buffer.put('a'.code.toByte())
        buffer.put('t'.code.toByte())
        buffer.put('a'.code.toByte())
        buffer.putInt(dataSize)

        for (sample in samples) {
            buffer.putShort(sample)
        }

        return buffer.array()
    }
}
