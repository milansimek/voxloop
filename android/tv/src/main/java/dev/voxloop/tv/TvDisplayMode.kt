package dev.voxloop.tv

import org.json.JSONObject
import java.util.Locale
import kotlin.math.abs

data class TvPictureSettings(
    val contrast: Float = DEFAULT_CONTRAST,
    val brightness: Float = DEFAULT_BRIGHTNESS,
    val saturation: Float = DEFAULT_SATURATION,
    val warmth: Float = DEFAULT_WARMTH,
    val blackLevel: Float = DEFAULT_BLACK_LEVEL,
    val whiteLevel: Float = DEFAULT_WHITE_LEVEL,
) {
    fun clamped(): TvPictureSettings = TvPictureSettings(
        contrast = clampFinite(contrast, MIN_CONTRAST, MAX_CONTRAST, DEFAULT_CONTRAST),
        brightness = clampFinite(brightness, MIN_BRIGHTNESS, MAX_BRIGHTNESS, DEFAULT_BRIGHTNESS),
        saturation = clampFinite(saturation, MIN_SATURATION, MAX_SATURATION, DEFAULT_SATURATION),
        warmth = clampFinite(warmth, MIN_WARMTH, MAX_WARMTH, DEFAULT_WARMTH),
        blackLevel = clampFinite(blackLevel, MIN_BLACK_LEVEL, MAX_BLACK_LEVEL, DEFAULT_BLACK_LEVEL),
        whiteLevel = clampFinite(whiteLevel, MIN_WHITE_LEVEL, MAX_WHITE_LEVEL, DEFAULT_WHITE_LEVEL),
    )

    fun isIdentity(): Boolean {
        val c = clamped()
        return abs(c.contrast - DEFAULT_CONTRAST) <= IDENTITY_EPSILON &&
            abs(c.brightness - DEFAULT_BRIGHTNESS) <= IDENTITY_EPSILON &&
            abs(c.saturation - DEFAULT_SATURATION) <= IDENTITY_EPSILON &&
            abs(c.warmth - DEFAULT_WARMTH) <= IDENTITY_EPSILON &&
            abs(c.blackLevel - DEFAULT_BLACK_LEVEL) <= IDENTITY_EPSILON &&
            abs(c.whiteLevel - DEFAULT_WHITE_LEVEL) <= IDENTITY_EPSILON
    }

    fun toJson(): JSONObject {
        val c = clamped()
        return JSONObject()
            .put(KEY_CONTRAST, c.contrast.toDouble())
            .put(KEY_BRIGHTNESS, c.brightness.toDouble())
            .put(KEY_SATURATION, c.saturation.toDouble())
            .put(KEY_WARMTH, c.warmth.toDouble())
            .put(KEY_BLACK_LEVEL, c.blackLevel.toDouble())
            .put(KEY_WHITE_LEVEL, c.whiteLevel.toDouble())
    }

    fun buildColorMatrixArray(): FloatArray? {
        val c = clamped()
        if (c.isIdentity()) return null

        // Stage 1: Saturation (ITU-R BT.709 luminance weights)
        val s = c.saturation
        val inv = 1f - s
        val satMatrix = floatArrayOf(
            inv * LUMA_R + s, inv * LUMA_G, inv * LUMA_B, 0f, 0f,
            inv * LUMA_R, inv * LUMA_G + s, inv * LUMA_B, 0f, 0f,
            inv * LUMA_R, inv * LUMA_G, inv * LUMA_B + s, 0f, 0f,
            0f, 0f, 0f, 1f, 0f,
        )

        // Stage 2: Warmth (channel gain shift)
        val w = c.warmth / MAX_WARMTH
        val rScale = 1f + w * 0.14f
        val gScale = 1f + w * 0.02f
        val bScale = 1f - w * 0.16f
        val warmthMatrix = floatArrayOf(
            rScale, 0f, 0f, 0f, 0f,
            0f, gScale, 0f, 0f, 0f,
            0f, 0f, bScale, 0f, 0f,
            0f, 0f, 0f, 1f, 0f,
        )

        // Stage 3: Contrast around mid-grey (128) + Brightness
        val contrast = c.contrast
        val offset = 128f * (1f - contrast) + c.brightness
        val contrastBrightMatrix = floatArrayOf(
            contrast, 0f, 0f, 0f, offset,
            0f, contrast, 0f, 0f, offset,
            0f, 0f, contrast, 0f, offset,
            0f, 0f, 0f, 1f, 0f,
        )

        // Stage 4: Output black/white floor and ceiling
        val rangeScale = (c.whiteLevel - c.blackLevel) / 255f
        val rangeOffset = c.blackLevel
        val rangeMatrix = floatArrayOf(
            rangeScale, 0f, 0f, 0f, rangeOffset,
            0f, rangeScale, 0f, 0f, rangeOffset,
            0f, 0f, rangeScale, 0f, rangeOffset,
            0f, 0f, 0f, 1f, 0f,
        )

        val warmSat = concatColorMatrices(warmthMatrix, satMatrix)
        val cbWarmSat = concatColorMatrices(contrastBrightMatrix, warmSat)
        return concatColorMatrices(rangeMatrix, cbWarmSat)
    }

    companion object {
        const val MIN_CONTRAST = 0.50f
        const val MAX_CONTRAST = 1.50f
        const val DEFAULT_CONTRAST = 1.0f

        const val MIN_BRIGHTNESS = -60f
        const val MAX_BRIGHTNESS = 60f
        const val DEFAULT_BRIGHTNESS = 0.0f

        const val MIN_SATURATION = 0.0f
        const val MAX_SATURATION = 1.6f
        const val DEFAULT_SATURATION = 1.0f

        const val MIN_WARMTH = -50f
        const val MAX_WARMTH = 50f
        const val DEFAULT_WARMTH = 0.0f

        const val MIN_BLACK_LEVEL = 0f
        const val MAX_BLACK_LEVEL = 40f
        const val DEFAULT_BLACK_LEVEL = 0.0f

        const val MIN_WHITE_LEVEL = 200f
        const val MAX_WHITE_LEVEL = 255f
        const val DEFAULT_WHITE_LEVEL = 255.0f

        private const val IDENTITY_EPSILON = 0.001f
        private const val LUMA_R = 0.213f
        private const val LUMA_G = 0.715f
        private const val LUMA_B = 0.072f

        const val KEY_CONTRAST = "contrast"
        const val KEY_BRIGHTNESS = "brightness"
        const val KEY_SATURATION = "saturation"
        const val KEY_WARMTH = "warmth"
        const val KEY_BLACK_LEVEL = "black_level"
        const val KEY_WHITE_LEVEL = "white_level"

        fun fromJson(obj: JSONObject?): TvPictureSettings? {
            if (obj == null) return null
            val contrast = optFiniteFloat(obj, KEY_CONTRAST)
            val brightness = optFiniteFloat(obj, KEY_BRIGHTNESS)
            val saturation = optFiniteFloat(obj, KEY_SATURATION)
            val warmth = optFiniteFloat(obj, KEY_WARMTH)
            val blackLevel = optFiniteFloat(obj, KEY_BLACK_LEVEL)
            val whiteLevel = optFiniteFloat(obj, KEY_WHITE_LEVEL)

            if (
                contrast == null &&
                brightness == null &&
                saturation == null &&
                warmth == null &&
                blackLevel == null &&
                whiteLevel == null
            ) {
                return null
            }

            return TvPictureSettings(
                contrast = contrast ?: DEFAULT_CONTRAST,
                brightness = brightness ?: DEFAULT_BRIGHTNESS,
                saturation = saturation ?: DEFAULT_SATURATION,
                warmth = warmth ?: DEFAULT_WARMTH,
                blackLevel = blackLevel ?: DEFAULT_BLACK_LEVEL,
                whiteLevel = whiteLevel ?: DEFAULT_WHITE_LEVEL,
            ).clamped()
        }

        fun fromJsonString(raw: String?): TvPictureSettings? {
            val trimmed = raw?.trim().orEmpty()
            if (trimmed.isEmpty()) return null
            val obj = runCatching { JSONObject(trimmed) }.getOrNull() ?: return null
            return fromJson(obj)
        }

        fun concatColorMatrices(post: FloatArray, pre: FloatArray): FloatArray {
            require(post.size == 20 && pre.size == 20) {
                "Color matrices must have 20 elements"
            }
            val out = FloatArray(20)
            for (row in 0 until 4) {
                val r = row * 5
                val p0 = post[r]
                val p1 = post[r + 1]
                val p2 = post[r + 2]
                val p3 = post[r + 3]
                val p4 = post[r + 4]
                for (col in 0 until 4) {
                    out[r + col] =
                        p0 * pre[col] +
                        p1 * pre[5 + col] +
                        p2 * pre[10 + col] +
                        p3 * pre[15 + col]
                }
                out[r + 4] =
                    p0 * pre[4] +
                    p1 * pre[9] +
                    p2 * pre[14] +
                    p3 * pre[19] +
                    p4
            }
            return out
        }

        private fun clampFinite(value: Float, min: Float, max: Float, default: Float): Float {
            if (!value.isFinite()) return default
            return value.coerceIn(min, max)
        }

        private fun optFiniteFloat(obj: JSONObject, key: String): Float? {
            if (!obj.has(key) || obj.isNull(key)) return null
            val raw = obj.opt(key) ?: return null
            val value = when (raw) {
                is Number -> raw.toFloat()
                is String -> raw.trim().toFloatOrNull()
                else -> null
            }
            return value?.takeIf { it.isFinite() }
        }
    }
}

enum class TvDisplayMode(
    val key: String,
    val label: String,
    val defaultSettings: TvPictureSettings,
) {
    STANDARD("standard", "Standard (Full 0–255)", TvPictureSettings(1.0f, 0f, 1.0f, 0f, 0f, 255f)),
    TV_RANGE("tv_range", "TV Range (16–235)", TvPictureSettings(1.0f, 0f, 1.0f, 0f, 16f, 235f)),
    SOFT("soft", "Soft Contrast", TvPictureSettings(0.88f, 0f, 0.92f, 8f, 18f, 234f)),
    VIVID("vivid", "Vivid Boost", TvPictureSettings(1.12f, 0f, 1.18f, 0f, 0f, 255f)),
    CUSTOM("custom", "Custom Picture", TvPictureSettings());

    val shortLabel: String
        get() = when (this) {
            STANDARD -> "Standard"
            TV_RANGE -> "TV Range"
            SOFT -> "Soft"
            VIVID -> "Vivid"
            CUSTOM -> "Custom"
        }

    fun next(): TvDisplayMode = when (this) {
        STANDARD -> TV_RANGE
        TV_RANGE -> SOFT
        SOFT -> VIVID
        VIVID -> STANDARD
        CUSTOM -> STANDARD
    }

    fun buildColorMatrixArray(): FloatArray? = defaultSettings.buildColorMatrixArray()

    companion object {
        fun fromKey(raw: String?): TvDisplayMode {
            val normalized = raw?.trim()?.lowercase(Locale.US).orEmpty()
            return entries.firstOrNull { it.key == normalized } ?: STANDARD
        }

        fun presetFromKey(raw: String?): TvDisplayMode? {
            val normalized = raw?.trim()?.lowercase(Locale.US).orEmpty()
            return entries.firstOrNull { it != CUSTOM && it.key == normalized }
        }
    }
}
