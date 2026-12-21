package dev.voxloop.tv

import java.util.Locale

enum class TvDisplayMode(
    val key: String,
    val label: String,
    val scale: Float,
    val offset: Float,
) {
    STANDARD("standard", "Standard (Full 0–255)", 1.0f, 0.0f),
    TV_RANGE("tv_range", "TV Range (16–235)", 219f / 255f, 16f),
    SOFT("soft", "Soft Contrast", 0.80f, 24f),
    VIVID("vivid", "Vivid Boost", 1.12f, -12f);

    val shortLabel: String
        get() = when (this) {
            STANDARD -> "Standard"
            TV_RANGE -> "TV Range"
            SOFT -> "Soft"
            VIVID -> "Vivid"
        }

    fun next(): TvDisplayMode {
        val all = entries
        return all[(ordinal + 1) % all.size]
    }

    fun buildColorMatrixArray(): FloatArray? {
        if (this == STANDARD) return null
        return floatArrayOf(
            scale, 0f, 0f, 0f, offset,
            0f, scale, 0f, 0f, offset,
            0f, 0f, scale, 0f, offset,
            0f, 0f, 0f, 1f, 0f,
        )
    }

    companion object {
        fun fromKey(raw: String?): TvDisplayMode {
            val normalized = raw?.trim()?.lowercase(Locale.US).orEmpty()
            return entries.firstOrNull { it.key == normalized } ?: STANDARD
        }
    }
}
