package dev.voxloop.android

import android.content.Context
import android.content.SharedPreferences
import android.os.Build
import java.net.URI
import java.security.SecureRandom
import java.util.Locale

enum class VadSensitivity(
    val key: String,
    val label: String,
    val minRms: Float,
    val noiseMultiplier: Float,
    val onsetFrames: Int,
) {
    VERY_LOW("very_low", "Very Low", 0.050f, 6.5f, 12),
    LOW("low", "Low", 0.032f, 5.0f, 10),
    MEDIUM("medium", "Medium", 0.014f, 3.5f, 8),
    HIGH("high", "High", 0.006f, 2.5f, 6);

    companion object {
        fun parseOrNull(raw: String?): VadSensitivity? {
            val normalized = raw?.trim().orEmpty()
            if (normalized.isEmpty()) return null
            return entries.firstOrNull { it.key.equals(normalized, ignoreCase = true) }
        }

        fun fromKey(raw: String?): VadSensitivity {
            return parseOrNull(raw) ?: MEDIUM
        }
    }
}

object UrlValidator {
    const val MAX_URL_LENGTH = 4096

    /**
     * Strict allowlist validator for remote URLs and configured server endpoints.
     * Accepts ONLY http:// and https:// with a non-empty host and no whitespace/control chars.
     */
    fun isSafeHttpUrl(url: String?): Boolean {
        if (url.isNullOrEmpty() || url.length > MAX_URL_LENGTH) return false

        for (ch in url) {
            if (ch.code <= 0x20 || ch.code == 0x7F) return false
        }

        val lower = url.lowercase(Locale.ROOT)
        val afterScheme = when {
            lower.startsWith("https://") -> url.substring(8)
            lower.startsWith("http://") -> url.substring(7)
            else -> return false
        }

        if (afterScheme.isEmpty()) return false

        val authorityEnd = afterScheme.indexOfAny(charArrayOf('/', '?', '#'))
        val authority = if (authorityEnd >= 0) afterScheme.substring(0, authorityEnd) else afterScheme
        if (authority.isEmpty()) return false

        val hostPort = authority.substringAfterLast('@', authority)
        if (hostPort.isEmpty()) return false

        val host = if (hostPort.startsWith("[")) {
            val closeBracket = hostPort.indexOf(']')
            if (closeBracket <= 1) return false
            hostPort.substring(1, closeBracket)
        } else {
            hostPort.substringBefore(':')
        }

        if (host.isBlank() || host.startsWith(".") || host.endsWith(".")) return false

        return try {
            val parsed = URI(url)
            val scheme = parsed.scheme?.lowercase(Locale.ROOT)
            (scheme == "http" || scheme == "https") && !parsed.rawAuthority.isNullOrBlank()
        } catch (_: Exception) {
            false
        }
    }

    /**
     * Normalizes a user-entered server URL by trimming whitespace, prepending https:// if no
     * scheme is present (while rejecting non-http schemes like javascript: or data:),
     * and stripping trailing slashes. Returns empty string if invalid.
     */
    fun normalizeServerUrl(raw: String?): String {
        val trimmed = raw?.trim().orEmpty().trimEnd('/')
        if (trimmed.isEmpty()) return ""
        val lower = trimmed.lowercase(Locale.ROOT)
        val withScheme = when {
            lower.startsWith("http://") || lower.startsWith("https://") -> trimmed
            trimmed.contains("://") -> return ""
            else -> {
                val authority = trimmed.substringBefore('/').substringBefore('?').substringBefore('#')
                if (authority.contains(':') && !authority.startsWith("[")) {
                    val afterColon = authority.substringAfter(':')
                    if (afterColon.isEmpty() || !afterColon.all { it.isDigit() }) {
                        return ""
                    }
                }
                "https://$trimmed"
            }
        }
        return if (isSafeHttpUrl(withScheme)) withScheme else ""
    }
}

class VoxLoopPrefs internal constructor(
    private val prefs: SharedPreferences,
) {
    constructor(context: Context) : this(
        context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE),
    )

    var serverUrl: String
        get() = prefs.getString(KEY_SERVER_URL, "")?.trim()?.trimEnd('/').orEmpty()
        set(value) {
            val previous = serverUrl
            val normalized = UrlValidator.normalizeServerUrl(value)
            val editor = prefs.edit().putString(KEY_SERVER_URL, normalized)
            if (normalized.isEmpty() || (previous.isNotEmpty() && normalized != previous)) {
                editor.remove(KEY_HEARD_NOTIFY_IDS)
                    .remove(KEY_PINNED_PEER)
                    .remove(KEY_PINNED_LABEL)
                    .remove(KEY_PINNED_SOURCE)
            }
            editor.apply()
        }

    var token: String
        get() = prefs.getString(KEY_TOKEN, "")?.trim().orEmpty()
        set(value) {
            prefs.edit().putString(KEY_TOKEN, value.trim()).apply()
        }

    val deviceId: String
        get() {
            val existing = prefs.getString(KEY_DEVICE_ID, null)?.trim()
            if (!existing.isNullOrEmpty()) return existing
            val generated = generateDeviceId()
            prefs.edit().putString(KEY_DEVICE_ID, generated).apply()
            return generated
        }

    val deviceLabel: String
        get() {
            val manufacturer = Build.MANUFACTURER?.trim().orEmpty()
            val model = Build.MODEL?.trim().orEmpty()
            val combined = when {
                model.isEmpty() -> "Android"
                manufacturer.isEmpty() || model.startsWith(manufacturer, ignoreCase = true) -> model
                else -> "${manufacturer.replaceFirstChar { it.uppercase(Locale.ROOT) }} $model"
            }
            return combined.take(48)
        }

    var alwaysListening: Boolean
        get() = prefs.getBoolean(KEY_ALWAYS_LISTENING, false)
        set(value) {
            prefs.edit().putBoolean(KEY_ALWAYS_LISTENING, value).apply()
        }

    var silenceTimeoutMs: Long
        get() {
            val stored = prefs.getLong(KEY_SILENCE_TIMEOUT_MS, DEFAULT_SILENCE_TIMEOUT_MS)
            return normalizeSilenceTimeoutMs(stored)
        }
        set(value) {
            val clamped = normalizeSilenceTimeoutMs(value)
            prefs.edit().putLong(KEY_SILENCE_TIMEOUT_MS, clamped).apply()
        }

    var vadSensitivity: VadSensitivity
        get() = VadSensitivity.fromKey(prefs.getString(KEY_VAD_SENSITIVITY, VadSensitivity.MEDIUM.key))
        set(value) {
            prefs.edit().putString(KEY_VAD_SENSITIVITY, value.key).apply()
        }

    var autoPlayAudio: Boolean
        get() = prefs.getBoolean(KEY_AUTO_PLAY_AUDIO, true)
        set(value) {
            prefs.edit().putBoolean(KEY_AUTO_PLAY_AUDIO, value).apply()
        }

    var playbackRate: Float
        get() = sanitizePlaybackRate(prefs.getFloat(KEY_PLAYBACK_RATE, DEFAULT_PLAYBACK_RATE))
        set(value) {
            prefs.edit()
                .putFloat(KEY_PLAYBACK_RATE, sanitizePlaybackRate(value))
                .apply()
        }

    var allowRemoteOpen: Boolean
        get() = prefs.getBoolean(KEY_ALLOW_REMOTE_OPEN, true)
        set(value) {
            prefs.edit().putBoolean(KEY_ALLOW_REMOTE_OPEN, value).apply()
        }

    var backgroundServiceEnabled: Boolean
        get() = prefs.getBoolean(KEY_BACKGROUND_SERVICE_ENABLED, true)
        set(value) {
            prefs.edit().putBoolean(KEY_BACKGROUND_SERVICE_ENABLED, value).apply()
        }

    var floatingBubbleEnabled: Boolean
        get() = prefs.getBoolean(KEY_FLOATING_BUBBLE_ENABLED, true)
        set(value) {
            prefs.edit().putBoolean(KEY_FLOATING_BUBBLE_ENABLED, value).apply()
        }

    var floatingBubbleOpacity: Int
        get() = normalizeFloatingBubbleOpacity(
            prefs.getInt(KEY_FLOATING_BUBBLE_OPACITY, DEFAULT_FLOATING_BUBBLE_OPACITY),
        )
        set(value) {
            prefs.edit()
                .putInt(KEY_FLOATING_BUBBLE_OPACITY, normalizeFloatingBubbleOpacity(value))
                .apply()
        }

    var bubbleReplyPopoverEnabled: Boolean
        get() = prefs.getBoolean(KEY_BUBBLE_REPLY_POPOVER_ENABLED, true)
        set(value) {
            prefs.edit().putBoolean(KEY_BUBBLE_REPLY_POPOVER_ENABLED, value).apply()
        }

    var liveTargetPreviewEnabled: Boolean
        get() = prefs.getBoolean(KEY_LIVE_TARGET_PREVIEW_ENABLED, true)
        set(value) {
            prefs.edit().putBoolean(KEY_LIVE_TARGET_PREVIEW_ENABLED, value).apply()
        }

    var pauseDuringMediaPlayback: Boolean
        get() = prefs.getBoolean(KEY_PAUSE_DURING_MEDIA_PLAYBACK, true)
        set(value) {
            prefs.edit().putBoolean(KEY_PAUSE_DURING_MEDIA_PLAYBACK, value).apply()
        }

    var bargeInMode: String
        get() = normalizeBargeInMode(prefs.getString(KEY_BARGE_IN_MODE, BARGE_IN_MODE_HEADPHONES))
        set(value) {
            prefs.edit().putString(KEY_BARGE_IN_MODE, normalizeBargeInMode(value)).apply()
        }

    var keepScreenOn: Boolean
        get() = prefs.getBoolean(KEY_KEEP_SCREEN_ON, false)
        set(value) {
            prefs.edit().putBoolean(KEY_KEEP_SCREEN_ON, value).apply()
        }

    var screenshotFolderUri: String
        get() = prefs.getString(KEY_SCREENSHOT_FOLDER_URI, "")?.trim().orEmpty()
        set(value) {
            prefs.edit().putString(KEY_SCREENSHOT_FOLDER_URI, value.trim()).apply()
        }

    var bubbleX: Int
        get() = prefs.getInt(KEY_BUBBLE_X, BUBBLE_POS_UNSET)
        set(value) {
            prefs.edit().putInt(KEY_BUBBLE_X, value).apply()
        }

    var bubbleY: Int
        get() = prefs.getInt(KEY_BUBBLE_Y, BUBBLE_POS_UNSET)
        set(value) {
            prefs.edit().putInt(KEY_BUBBLE_Y, value).apply()
        }

    var bubbleSnapRight: Boolean
        get() = prefs.getBoolean(KEY_BUBBLE_SNAP_RIGHT, true)
        set(value) {
            prefs.edit().putBoolean(KEY_BUBBLE_SNAP_RIGHT, value).apply()
        }

    var heardNotifyIds: List<String>
        get() = parseHeardNotifyIds(prefs.getString(KEY_HEARD_NOTIFY_IDS, null))
        set(value) {
            val encoded = encodeHeardNotifyIds(value, MAX_PERSISTED_HEARD_NOTIFY_IDS)
            prefs.edit().putString(KEY_HEARD_NOTIFY_IDS, encoded).apply()
        }

    val pinnedPeer: String
        get() = prefs.getString(KEY_PINNED_PEER, "")?.trim().orEmpty()

    val pinnedLabel: String
        get() = prefs.getString(KEY_PINNED_LABEL, "")?.trim().orEmpty()

    val pinnedSource: String
        get() = prefs.getString(KEY_PINNED_SOURCE, "")?.trim().orEmpty()

    fun savePinnedTarget(peer: String, label: String, source: String?) {
        val trimmedPeer = peer.trim()
        if (trimmedPeer.isEmpty()) {
            clearPinnedTarget()
            return
        }
        val resolvedLabel = label.trim().ifEmpty { trimmedPeer }
        val resolvedSource = source?.trim().orEmpty()
        val editor = prefs.edit()
            .putString(KEY_PINNED_PEER, trimmedPeer)
            .putString(KEY_PINNED_LABEL, resolvedLabel)
        if (resolvedSource.isEmpty()) {
            editor.remove(KEY_PINNED_SOURCE)
        } else {
            editor.putString(KEY_PINNED_SOURCE, resolvedSource)
        }
        editor.apply()
    }

    fun clearPinnedTarget() {
        prefs.edit()
            .remove(KEY_PINNED_PEER)
            .remove(KEY_PINNED_LABEL)
            .remove(KEY_PINNED_SOURCE)
            .apply()
    }

    fun hasSavedBubblePosition(): Boolean =
        bubbleX != BUBBLE_POS_UNSET && bubbleY != BUBBLE_POS_UNSET

    fun saveBubblePosition(x: Int, y: Int, snapRight: Boolean) {
        prefs.edit()
            .putInt(KEY_BUBBLE_X, x)
            .putInt(KEY_BUBBLE_Y, y)
            .putBoolean(KEY_BUBBLE_SNAP_RIGHT, snapRight)
            .apply()
    }

    fun isConfigured(): Boolean = UrlValidator.isSafeHttpUrl(serverUrl)

    companion object {
        private const val PREFS_NAME = "voxloop_android_prefs"
        private const val KEY_SERVER_URL = "server_url"
        private const val KEY_TOKEN = "token"
        private const val KEY_DEVICE_ID = "device_id"
        private const val KEY_ALWAYS_LISTENING = "always_listening"
        private const val KEY_SILENCE_TIMEOUT_MS = "silence_timeout_ms"
        private const val KEY_VAD_SENSITIVITY = "vad_sensitivity"
        private const val KEY_AUTO_PLAY_AUDIO = "auto_play_audio"
        private const val KEY_PLAYBACK_RATE = "playback_rate"
        private const val KEY_ALLOW_REMOTE_OPEN = "allow_remote_open"
        private const val KEY_BACKGROUND_SERVICE_ENABLED = "background_service_enabled"
        private const val KEY_FLOATING_BUBBLE_ENABLED = "floating_bubble_enabled"
        private const val KEY_FLOATING_BUBBLE_OPACITY = "floating_bubble_opacity"
        private const val KEY_BUBBLE_REPLY_POPOVER_ENABLED = "bubble_reply_popover_enabled"
        private const val KEY_LIVE_TARGET_PREVIEW_ENABLED = "live_target_preview_enabled"
        private const val KEY_PAUSE_DURING_MEDIA_PLAYBACK = "pause_during_media_playback"
        private const val KEY_BARGE_IN_MODE = "barge_in_mode"
        private const val KEY_KEEP_SCREEN_ON = "keep_screen_on"
        private const val KEY_SCREENSHOT_FOLDER_URI = "screenshot_folder_uri"
        private const val KEY_BUBBLE_X = "bubble_x"
        private const val KEY_BUBBLE_Y = "bubble_y"
        private const val KEY_BUBBLE_SNAP_RIGHT = "bubble_snap_right"
        private const val KEY_HEARD_NOTIFY_IDS = "heard_notify_ids"
        private const val KEY_PINNED_PEER = "pinned_peer"
        private const val KEY_PINNED_LABEL = "pinned_label"
        private const val KEY_PINNED_SOURCE = "pinned_source"

        const val MAX_PERSISTED_HEARD_NOTIFY_IDS = 128

        fun parseHeardNotifyIds(
            raw: String?,
            maxCount: Int = MAX_PERSISTED_HEARD_NOTIFY_IDS,
        ): List<String> {
            if (raw.isNullOrBlank() || maxCount <= 0) return emptyList()
            val ordered = LinkedHashSet<String>()
            for (part in raw.split('\n', ',')) {
                val id = part.trim()
                if (id.isNotEmpty()) {
                    ordered.remove(id)
                    ordered.add(id)
                }
            }
            return if (ordered.size <= maxCount) ordered.toList() else ordered.toList().takeLast(maxCount)
        }

        fun encodeHeardNotifyIds(
            ids: Collection<String>,
            maxCount: Int = MAX_PERSISTED_HEARD_NOTIFY_IDS,
        ): String {
            if (ids.isEmpty() || maxCount <= 0) return ""
            val ordered = LinkedHashSet<String>()
            for (raw in ids) {
                val id = raw.trim()
                if (id.isNotEmpty() && !id.contains('\n') && !id.contains('\r')) {
                    ordered.remove(id)
                    ordered.add(id)
                }
            }
            val bounded = if (ordered.size <= maxCount) ordered.toList() else ordered.toList().takeLast(maxCount)
            return bounded.joinToString("\n")
        }

        const val BUBBLE_POS_UNSET = Int.MIN_VALUE
        const val MIN_FLOATING_BUBBLE_OPACITY = 20
        const val MAX_FLOATING_BUBBLE_OPACITY = 100
        const val DEFAULT_FLOATING_BUBBLE_OPACITY = 85

        fun normalizeFloatingBubbleOpacity(raw: Int): Int =
            raw.coerceIn(MIN_FLOATING_BUBBLE_OPACITY, MAX_FLOATING_BUBBLE_OPACITY)

        const val MIN_PLAYBACK_RATE = 0.5f
        const val MAX_PLAYBACK_RATE = 2.5f
        const val DEFAULT_PLAYBACK_RATE = 1.0f

        const val BARGE_IN_MODE_HEADPHONES = "headphones"
        const val BARGE_IN_MODE_ALWAYS = "always"
        const val BARGE_IN_MODE_OFF = "off"

        fun normalizeBargeInMode(raw: String?): String {
            return when (raw?.trim()?.lowercase(Locale.ROOT)) {
                BARGE_IN_MODE_ALWAYS -> BARGE_IN_MODE_ALWAYS
                BARGE_IN_MODE_OFF -> BARGE_IN_MODE_OFF
                BARGE_IN_MODE_HEADPHONES -> BARGE_IN_MODE_HEADPHONES
                else -> BARGE_IN_MODE_HEADPHONES
            }
        }

        fun sanitizePlaybackRate(rate: Float): Float {
            if (!rate.isFinite()) return DEFAULT_PLAYBACK_RATE
            return rate.coerceIn(MIN_PLAYBACK_RATE, MAX_PLAYBACK_RATE)
        }

        const val DEFAULT_SILENCE_TIMEOUT_MS = 3000L
        val SILENCE_TIMEOUT_OPTIONS_MS = longArrayOf(1500L, 2000L, 2500L, 3000L, 4000L, 5000L)

        /**
         * Normalizes any stored or requested silence timeout into one of [SILENCE_TIMEOUT_OPTIONS_MS].
         * Maps intermediate values (e.g. 2750 -> 3000) to the nearest valid option, rounding upward
         * on ties so mid-sentence pauses are not cut short.
         */
        fun normalizeSilenceTimeoutMs(rawMs: Long): Long {
            if (rawMs <= 0L) return DEFAULT_SILENCE_TIMEOUT_MS
            if (rawMs in SILENCE_TIMEOUT_OPTIONS_MS) return rawMs
            val minOpt = SILENCE_TIMEOUT_OPTIONS_MS.first()
            val maxOpt = SILENCE_TIMEOUT_OPTIONS_MS.last()
            if (rawMs <= minOpt) return minOpt
            if (rawMs >= maxOpt) return maxOpt
            var best = DEFAULT_SILENCE_TIMEOUT_MS
            var bestDist = Long.MAX_VALUE
            for (opt in SILENCE_TIMEOUT_OPTIONS_MS) {
                val dist = kotlin.math.abs(opt - rawMs)
                if (dist < bestDist || (dist == bestDist && opt > best)) {
                    best = opt
                    bestDist = dist
                }
            }
            return best
        }

        fun isLiveTargetPreviewEnabled(context: Context): Boolean =
            VoxLoopPrefs(context).liveTargetPreviewEnabled

        fun setLiveTargetPreviewEnabled(context: Context, enabled: Boolean) {
            VoxLoopPrefs(context).liveTargetPreviewEnabled = enabled
        }

        fun generateDeviceId(random: SecureRandom = SecureRandom()): String {
            val bytes = ByteArray(4)
            random.nextBytes(bytes)
            val hex = bytes.joinToString("") { "%02x".format(it) }
            return "android-$hex"
        }
    }
}
