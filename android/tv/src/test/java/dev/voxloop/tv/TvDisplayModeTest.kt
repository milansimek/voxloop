package dev.voxloop.tv

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class TvDisplayModeTest {

    @Test
    fun parsesKeysAndPresets() {
        assertEquals(TvDisplayMode.STANDARD, TvDisplayMode.fromKey("standard"))
        assertEquals(TvDisplayMode.TV_RANGE, TvDisplayMode.fromKey("tv_range"))
        assertEquals(TvDisplayMode.SOFT, TvDisplayMode.fromKey("SOFT"))
        assertEquals(TvDisplayMode.VIVID, TvDisplayMode.fromKey("  vivid  "))
        assertEquals(TvDisplayMode.CUSTOM, TvDisplayMode.fromKey("custom"))

        assertEquals(TvDisplayMode.STANDARD, TvDisplayMode.fromKey(null))
        assertEquals(TvDisplayMode.STANDARD, TvDisplayMode.fromKey(""))
        assertEquals(TvDisplayMode.STANDARD, TvDisplayMode.fromKey("   "))
        assertEquals(TvDisplayMode.STANDARD, TvDisplayMode.fromKey("unknown_preset"))

        assertEquals(TvDisplayMode.TV_RANGE, TvDisplayMode.presetFromKey("tv_range"))
        assertNull(TvDisplayMode.presetFromKey("custom"))
        assertNull(TvDisplayMode.presetFromKey("unknown"))
        assertNull(TvDisplayMode.presetFromKey(null))
    }

    @Test
    fun cyclesOnlyThroughNamedPresetsAndCustomReturnsToStandard() {
        var mode = TvDisplayMode.STANDARD
        mode = mode.next()
        assertEquals(TvDisplayMode.TV_RANGE, mode)
        mode = mode.next()
        assertEquals(TvDisplayMode.SOFT, mode)
        mode = mode.next()
        assertEquals(TvDisplayMode.VIVID, mode)
        mode = mode.next()
        assertEquals(TvDisplayMode.STANDARD, mode)

        assertEquals(TvDisplayMode.STANDARD, TvDisplayMode.CUSTOM.next())
    }

    @Test
    fun identitySettingsReturnNullMatrix() {
        assertTrue(TvPictureSettings().isIdentity())
        assertNull(TvPictureSettings().buildColorMatrixArray())
        assertNull(TvDisplayMode.STANDARD.buildColorMatrixArray())

        val withinEpsilon = TvPictureSettings(
            contrast = 1.0005f,
            brightness = -0.0005f,
            saturation = 0.9995f,
            warmth = 0.0005f,
            blackLevel = 0.0005f,
            whiteLevel = 254.9995f,
        )
        assertTrue(withinEpsilon.isIdentity())
        assertNull(withinEpsilon.buildColorMatrixArray())

        val nonIdentity = TvPictureSettings(contrast = 1.01f)
        assertFalse(nonIdentity.isIdentity())
        assertNotNull(nonIdentity.buildColorMatrixArray())
    }

    @Test
    fun tvRangeMapsBlackTo16AndWhiteTo235() {
        val matrix = TvDisplayMode.TV_RANGE.buildColorMatrixArray()
        assertNotNull(matrix)
        assertEquals(20, matrix!!.size)

        val black = applyMatrix(matrix, 0f, 0f, 0f)
        assertRgb(16f, 16f, 16f, black)
        assertEquals(255f, black[3], 0.001f)

        val white = applyMatrix(matrix, 255f, 255f, 255f)
        assertRgb(235f, 235f, 235f, white)
        assertEquals(255f, white[3], 0.001f)
    }

    @Test
    fun contrastScalesAroundMidGrey128() {
        val matrix = TvPictureSettings(contrast = 0.5f).buildColorMatrixArray()!!

        val midGrey = applyMatrix(matrix, 128f, 128f, 128f)
        assertRgb(128f, 128f, 128f, midGrey)

        val black = applyMatrix(matrix, 0f, 0f, 0f)
        assertRgb(64f, 64f, 64f, black)

        val white = applyMatrix(matrix, 255f, 255f, 255f)
        assertRgb(191.5f, 191.5f, 191.5f, white)
    }

    @Test
    fun brightnessShiftsAllRgbChannelsEqually() {
        val matrix = TvPictureSettings(brightness = 24f).buildColorMatrixArray()!!
        val result = applyMatrix(matrix, 100f, 120f, 140f)
        assertRgb(124f, 144f, 164f, result)
    }

    @Test
    fun zeroSaturationConvertsPureRedToRec709Greyscale() {
        val matrix = TvPictureSettings(saturation = 0.0f).buildColorMatrixArray()!!

        val greyFromRed = applyMatrix(matrix, 255f, 0f, 0f)
        assertRgb(54.315f, 54.315f, 54.315f, greyFromRed, delta = 0.05f)

        val neutralGrey = applyMatrix(matrix, 128f, 128f, 128f)
        assertRgb(128f, 128f, 128f, neutralGrey, delta = 0.05f)
    }

    @Test
    fun warmthShiftsRedAndBlueInOppositeDirections() {
        val warmMatrix = TvPictureSettings(warmth = 50f).buildColorMatrixArray()!!
        val warmNeutral = applyMatrix(warmMatrix, 100f, 100f, 100f)
        assertTrue("Positive warmth should boost red", warmNeutral[0] > 100f)
        assertTrue("Positive warmth should lower blue", warmNeutral[2] < 100f)
        assertRgb(114f, 102f, 84f, warmNeutral)

        val coolMatrix = TvPictureSettings(warmth = -50f).buildColorMatrixArray()!!
        val coolNeutral = applyMatrix(coolMatrix, 100f, 100f, 100f)
        assertTrue("Negative warmth should lower red", coolNeutral[0] < 100f)
        assertTrue("Negative warmth should boost blue", coolNeutral[2] > 100f)
        assertRgb(86f, 98f, 116f, coolNeutral)
    }

    @Test
    fun composesAllFourStagesInExactOrder() {
        val settings = TvPictureSettings(
            contrast = 0.88f,
            brightness = -10f,
            saturation = 0.6f,
            warmth = 25f,
            blackLevel = 16f,
            whiteLevel = 235f,
        )
        val matrix = settings.buildColorMatrixArray()!!
        val r0 = 200f
        val g0 = 100f
        val b0 = 50f

        // Compute stage-by-stage manually: sat -> warmth -> contrast+brightness -> range
        val luma = 0.213f * r0 + 0.715f * g0 + 0.072f * b0
        val s = 0.6f
        val r1 = luma * (1f - s) + r0 * s
        val g1 = luma * (1f - s) + g0 * s
        val b1 = luma * (1f - s) + b0 * s

        val w = 25f / 50f
        val r2 = r1 * (1f + w * 0.14f)
        val g2 = g1 * (1f + w * 0.02f)
        val b2 = b1 * (1f - w * 0.16f)

        val c = 0.88f
        val cbOffset = 128f * (1f - c) - 10f
        val r3 = r2 * c + cbOffset
        val g3 = g2 * c + cbOffset
        val b3 = b2 * c + cbOffset

        val rangeScale = (235f - 16f) / 255f
        val r4 = r3 * rangeScale + 16f
        val g4 = g3 * rangeScale + 16f
        val b4 = b3 * rangeScale + 16f

        val actual = applyMatrix(matrix, r0, g0, b0)
        assertRgb(r4, g4, b4, actual, delta = 0.01f)
        assertEquals(255f, actual[3], 0.001f)
    }

    @Test
    fun clampsOutOfRangeAndNonFiniteValues() {
        val clampedHigh = TvPictureSettings(
            contrast = 3.0f,
            brightness = 120f,
            saturation = 4.0f,
            warmth = 99f,
            blackLevel = 80f,
            whiteLevel = 300f,
        ).clamped()
        assertEquals(1.50f, clampedHigh.contrast, 0.0001f)
        assertEquals(60f, clampedHigh.brightness, 0.0001f)
        assertEquals(1.6f, clampedHigh.saturation, 0.0001f)
        assertEquals(50f, clampedHigh.warmth, 0.0001f)
        assertEquals(40f, clampedHigh.blackLevel, 0.0001f)
        assertEquals(255f, clampedHigh.whiteLevel, 0.0001f)

        val clampedLow = TvPictureSettings(
            contrast = -1.0f,
            brightness = -120f,
            saturation = -0.5f,
            warmth = -99f,
            blackLevel = -10f,
            whiteLevel = 100f,
        ).clamped()
        assertEquals(0.50f, clampedLow.contrast, 0.0001f)
        assertEquals(-60f, clampedLow.brightness, 0.0001f)
        assertEquals(0.0f, clampedLow.saturation, 0.0001f)
        assertEquals(-50f, clampedLow.warmth, 0.0001f)
        assertEquals(0f, clampedLow.blackLevel, 0.0001f)
        assertEquals(200f, clampedLow.whiteLevel, 0.0001f)

        val clampedNonFinite = TvPictureSettings(
            contrast = Float.NaN,
            brightness = Float.POSITIVE_INFINITY,
            saturation = Float.NEGATIVE_INFINITY,
            warmth = Float.NaN,
            blackLevel = Float.NaN,
            whiteLevel = Float.POSITIVE_INFINITY,
        ).clamped()
        assertEquals(TvPictureSettings(), clampedNonFinite)
    }

    @Test
    fun roundTripsJsonWithSnakeCaseKeys() {
        val original = TvPictureSettings(
            contrast = 0.88f,
            brightness = -12.5f,
            saturation = 1.25f,
            warmth = 18f,
            blackLevel = 16f,
            whiteLevel = 235f,
        )
        val json = original.toJson()
        assertTrue(json.has("contrast"))
        assertTrue(json.has("brightness"))
        assertTrue(json.has("saturation"))
        assertTrue(json.has("warmth"))
        assertTrue(json.has("black_level"))
        assertTrue(json.has("white_level"))

        val parsed = TvPictureSettings.fromJsonString(json.toString())
        assertNotNull(parsed)
        assertEquals(original.contrast, parsed!!.contrast, 0.0001f)
        assertEquals(original.brightness, parsed.brightness, 0.0001f)
        assertEquals(original.saturation, parsed.saturation, 0.0001f)
        assertEquals(original.warmth, parsed.warmth, 0.0001f)
        assertEquals(original.blackLevel, parsed.blackLevel, 0.0001f)
        assertEquals(original.whiteLevel, parsed.whiteLevel, 0.0001f)

        assertNull(TvPictureSettings.fromJson(null))
        assertNull(TvPictureSettings.fromJson(JSONObject("{}")))
        assertNull(TvPictureSettings.fromJson(JSONObject("""{"unknown":123}""")))
        assertNull(TvPictureSettings.fromJsonString("not-json"))
    }

    private fun applyMatrix(
        m: FloatArray,
        r: Float,
        g: Float,
        b: Float,
        a: Float = 255f,
    ): FloatArray = floatArrayOf(
        m[0] * r + m[1] * g + m[2] * b + m[3] * a + m[4],
        m[5] * r + m[6] * g + m[7] * b + m[8] * a + m[9],
        m[10] * r + m[11] * g + m[12] * b + m[13] * a + m[14],
        m[15] * r + m[16] * g + m[17] * b + m[18] * a + m[19],
    )

    private fun assertRgb(
        expectedR: Float,
        expectedG: Float,
        expectedB: Float,
        actual: FloatArray,
        delta: Float = 0.005f,
    ) {
        assertEquals("R channel", expectedR, actual[0], delta)
        assertEquals("G channel", expectedG, actual[1], delta)
        assertEquals("B channel", expectedB, actual[2], delta)
    }
}
