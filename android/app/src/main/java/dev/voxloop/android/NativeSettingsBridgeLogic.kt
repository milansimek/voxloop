package dev.voxloop.android

import org.json.JSONObject
import java.util.Locale

data class NativePermissionsState(
    val mic: Boolean,
    val notifications: Boolean,
    val battery: Boolean,
    val overlay: Boolean,
    val screenCapture: Boolean = false,
)

enum class NativeSettingKey(val wireKey: String) {
    AUTO_PLAY_AUDIO("autoPlayAudio"),
    PAUSE_DURING_MEDIA_PLAYBACK("pauseDuringMediaPlayback"),
    FLOATING_BUBBLE_ENABLED("floatingBubbleEnabled"),
    FLOATING_BUBBLE_OPACITY("floatingBubbleOpacity"),
    BUBBLE_REPLY_POPOVER_ENABLED("bubbleReplyPopoverEnabled"),
    LIVE_TARGET_PREVIEW_ENABLED("liveTargetPreviewEnabled"),
    ALLOW_REMOTE_OPEN("allowRemoteOpen"),
    BACKGROUND_SERVICE_ENABLED("backgroundServiceEnabled"),
    SILENCE_TIMEOUT_MS("silenceTimeoutMs"),
    VAD_SENSITIVITY("vadSensitivity");

    companion object {
        fun fromWireKey(raw: String?): NativeSettingKey? {
            val trimmed = raw?.trim().orEmpty()
            if (trimmed.isEmpty()) return null
            return entries.firstOrNull { it.wireKey == trimmed }
        }
    }
}

enum class NativePermissionKind(val wireKind: String) {
    MIC("mic"),
    NOTIFICATIONS("notifications"),
    BATTERY("battery"),
    OVERLAY("overlay"),
    SCREEN_CAPTURE("screenCapture");

    companion object {
        fun fromWireKind(raw: String?): NativePermissionKind? {
            val trimmed = raw?.trim().orEmpty()
            if (trimmed.isEmpty()) return null
            return entries.firstOrNull { it.wireKind.equals(trimmed, ignoreCase = true) }
        }
    }
}

sealed class NativeSettingUpdateResult {
    data class Applied(
        val key: NativeSettingKey,
        val boolValue: Boolean? = null,
        val intValue: Int? = null,
        val longValue: Long? = null,
        val vadSensitivity: VadSensitivity? = null,
    ) : NativeSettingUpdateResult()

    data object Rejected : NativeSettingUpdateResult()
}

object NativeSettingsBridgeLogic {
    const val EVENT_NATIVE_SETTINGS_CHANGED = "voxloop:native-settings-changed"

    fun serialize(
        prefs: VoxLoopPrefs,
        permissions: NativePermissionsState,
    ): String {
        val permsJson = JSONObject()
            .put("mic", permissions.mic)
            .put("notifications", permissions.notifications)
            .put("battery", permissions.battery)
            .put("overlay", permissions.overlay)
            .put("screenCapture", permissions.screenCapture)

        return JSONObject()
            .put("autoPlayAudio", prefs.autoPlayAudio)
            .put("pauseDuringMediaPlayback", prefs.pauseDuringMediaPlayback)
            .put("floatingBubbleEnabled", prefs.floatingBubbleEnabled && permissions.overlay)
            .put("floatingBubbleOpacity", prefs.floatingBubbleOpacity)
            .put("bubbleReplyPopoverEnabled", prefs.bubbleReplyPopoverEnabled)
            .put("liveTargetPreviewEnabled", prefs.liveTargetPreviewEnabled)
            .put("allowRemoteOpen", prefs.allowRemoteOpen)
            .put("backgroundServiceEnabled", prefs.backgroundServiceEnabled)
            .put("silenceTimeoutMs", prefs.silenceTimeoutMs)
            .put("vadSensitivity", prefs.vadSensitivity.key)
            .put("permissions", permsJson)
            .toString()
    }

    fun applyUpdate(
        prefs: VoxLoopPrefs,
        rawKey: String?,
        rawValue: String?,
    ): NativeSettingUpdateResult {
        val key = NativeSettingKey.fromWireKey(rawKey) ?: return NativeSettingUpdateResult.Rejected
        val trimmed = rawValue?.trim() ?: return NativeSettingUpdateResult.Rejected

        return when (key) {
            NativeSettingKey.AUTO_PLAY_AUDIO -> {
                val parsed = parseBooleanStrict(trimmed) ?: return NativeSettingUpdateResult.Rejected
                prefs.autoPlayAudio = parsed
                NativeSettingUpdateResult.Applied(key, boolValue = parsed)
            }
            NativeSettingKey.PAUSE_DURING_MEDIA_PLAYBACK -> {
                val parsed = parseBooleanStrict(trimmed) ?: return NativeSettingUpdateResult.Rejected
                prefs.pauseDuringMediaPlayback = parsed
                NativeSettingUpdateResult.Applied(key, boolValue = parsed)
            }
            NativeSettingKey.FLOATING_BUBBLE_ENABLED -> {
                val parsed = parseBooleanStrict(trimmed) ?: return NativeSettingUpdateResult.Rejected
                prefs.floatingBubbleEnabled = parsed
                NativeSettingUpdateResult.Applied(key, boolValue = parsed)
            }
            NativeSettingKey.FLOATING_BUBBLE_OPACITY -> {
                val parsed = trimmed.toIntOrNull() ?: return NativeSettingUpdateResult.Rejected
                val clamped = VoxLoopPrefs.normalizeFloatingBubbleOpacity(parsed)
                prefs.floatingBubbleOpacity = clamped
                NativeSettingUpdateResult.Applied(key, intValue = clamped)
            }
            NativeSettingKey.BUBBLE_REPLY_POPOVER_ENABLED -> {
                val parsed = parseBooleanStrict(trimmed) ?: return NativeSettingUpdateResult.Rejected
                prefs.bubbleReplyPopoverEnabled = parsed
                NativeSettingUpdateResult.Applied(key, boolValue = parsed)
            }
            NativeSettingKey.LIVE_TARGET_PREVIEW_ENABLED -> {
                val parsed = parseBooleanStrict(trimmed) ?: return NativeSettingUpdateResult.Rejected
                prefs.liveTargetPreviewEnabled = parsed
                NativeSettingUpdateResult.Applied(key, boolValue = parsed)
            }
            NativeSettingKey.ALLOW_REMOTE_OPEN -> {
                val parsed = parseBooleanStrict(trimmed) ?: return NativeSettingUpdateResult.Rejected
                prefs.allowRemoteOpen = parsed
                NativeSettingUpdateResult.Applied(key, boolValue = parsed)
            }
            NativeSettingKey.BACKGROUND_SERVICE_ENABLED -> {
                val parsed = parseBooleanStrict(trimmed) ?: return NativeSettingUpdateResult.Rejected
                prefs.backgroundServiceEnabled = parsed
                if (!parsed) {
                    prefs.alwaysListening = false
                }
                NativeSettingUpdateResult.Applied(key, boolValue = parsed)
            }
            NativeSettingKey.SILENCE_TIMEOUT_MS -> {
                val parsed = trimmed.toLongOrNull() ?: return NativeSettingUpdateResult.Rejected
                if (parsed !in VoxLoopPrefs.SILENCE_TIMEOUT_OPTIONS_MS) {
                    return NativeSettingUpdateResult.Rejected
                }
                prefs.silenceTimeoutMs = parsed
                NativeSettingUpdateResult.Applied(key, longValue = parsed)
            }
            NativeSettingKey.VAD_SENSITIVITY -> {
                val parsed = VadSensitivity.parseOrNull(trimmed) ?: return NativeSettingUpdateResult.Rejected
                prefs.vadSensitivity = parsed
                NativeSettingUpdateResult.Applied(key, vadSensitivity = parsed)
            }
        }
    }

    internal fun parseBooleanStrict(raw: String): Boolean? {
        return when (raw.trim().lowercase(Locale.ROOT)) {
            "true" -> true
            "false" -> false
            else -> null
        }
    }
}
