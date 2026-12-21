package dev.voxloop.tv

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Test

class TvDisplayModeTest {

    @Test
    fun parsesKeysAndFallsBackToStandard() {
        assertEquals(TvDisplayMode.STANDARD, TvDisplayMode.fromKey("standard"))
        assertEquals(TvDisplayMode.TV_RANGE, TvDisplayMode.fromKey("tv_range"))
        assertEquals(TvDisplayMode.SOFT, TvDisplayMode.fromKey("SOFT"))
        assertEquals(TvDisplayMode.VIVID, TvDisplayMode.fromKey("  vivid  "))

        assertEquals(TvDisplayMode.STANDARD, TvDisplayMode.fromKey(null))
        assertEquals(TvDisplayMode.STANDARD, TvDisplayMode.fromKey(""))
        assertEquals(TvDisplayMode.STANDARD, TvDisplayMode.fromKey("   "))
        assertEquals(TvDisplayMode.STANDARD, TvDisplayMode.fromKey("unknown_preset"))
    }

    @Test
    fun cyclesThroughAllPresetsInOrder() {
        var mode = TvDisplayMode.STANDARD
        mode = mode.next()
        assertEquals(TvDisplayMode.TV_RANGE, mode)
        mode = mode.next()
        assertEquals(TvDisplayMode.SOFT, mode)
        mode = mode.next()
        assertEquals(TvDisplayMode.VIVID, mode)
        mode = mode.next()
        assertEquals(TvDisplayMode.STANDARD, mode)
    }

    @Test
    fun buildsExactColorMatricesForEachPreset() {
        assertNull(TvDisplayMode.STANDARD.buildColorMatrixArray())

        assertRgbScaleOffsetMatrix(
            mode = TvDisplayMode.TV_RANGE,
            expectedScale = 219f / 255f,
            expectedOffset = 16f,
        )
        val tvMatrix = TvDisplayMode.TV_RANGE.buildColorMatrixArray()!!
        assertEquals(16f, 0f * tvMatrix[0] + tvMatrix[4], 0.0001f)
        assertEquals(235f, 255f * tvMatrix[0] + tvMatrix[4], 0.001f)

        assertRgbScaleOffsetMatrix(
            mode = TvDisplayMode.SOFT,
            expectedScale = 0.80f,
            expectedOffset = 24f,
        )
        assertRgbScaleOffsetMatrix(
            mode = TvDisplayMode.VIVID,
            expectedScale = 1.12f,
            expectedOffset = -12f,
        )
    }

    private fun assertRgbScaleOffsetMatrix(
        mode: TvDisplayMode,
        expectedScale: Float,
        expectedOffset: Float,
    ) {
        val m = mode.buildColorMatrixArray()
        assertNotNull(m)
        assertEquals(20, m!!.size)

        val expected = floatArrayOf(
            expectedScale, 0f, 0f, 0f, expectedOffset,
            0f, expectedScale, 0f, 0f, expectedOffset,
            0f, 0f, expectedScale, 0f, expectedOffset,
            0f, 0f, 0f, 1f, 0f,
        )
        for (i in expected.indices) {
            assertEquals("index $i for ${mode.key}", expected[i], m[i], 0.0001f)
        }
    }
}
