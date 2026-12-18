package dev.voxloop.android

/**
 * Pure Kotlin detector for natural spoken voice commands requesting a screenshot attachment.
 * Matches explicit whole-phrase intents case-insensitively while avoiding false positives on
 * incidental mentions like "screenshot feature" or "we talked about screenshots yesterday".
 */
object ScreenshotTriggerDetector {

    private val TRIGGER_REGEX = Regex(
        pattern = """\b(?:(?:attach|send|include)\s+(?:(?:a|the|my|last|latest|recent)\s+|(?:my|the)\s+(?:last|latest|recent)\s+)?screenshot|attach\s+my\s+screen|take\s+(?:a\s+)?screenshot|screenshot\s+this|look\s+at\s+my\s+screen|see\s+my\s+screen|show\s+you\s+my\s+screen)\b""",
        option = RegexOption.IGNORE_CASE,
    )

    fun shouldAutoAttachScreenshot(transcript: String): Boolean {
        val trimmed = transcript.trim()
        if (trimmed.isEmpty()) return false
        return TRIGGER_REGEX.containsMatchIn(trimmed)
    }
}
