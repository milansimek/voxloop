package dev.voxloop.tv

import org.json.JSONObject

sealed interface TvEvent {
    val id: String
    val targetDevice: String
    val fromPeer: String
    val createdAt: String

    data class OpenUrl(
        override val id: String,
        val url: String,
        override val targetDevice: String,
        val label: String,
        override val fromPeer: String,
        override val createdAt: String,
    ) : TvEvent

    data class BrowserAction(
        override val id: String,
        val action: String,
        override val targetDevice: String,
        val amount: Double?,
        val zoomPercent: Int?,
        val selector: String,
        val text: String,
        val dx: Double?,
        val dy: Double?,
        val submit: Boolean,
        val picture: TvPictureSettings? = null,
        override val fromPeer: String,
        override val createdAt: String,
    ) : TvEvent
}

object TvEventParser {
    fun parseEvent(eventType: String, dataJson: String): TvEvent? {
        val normalizedType = eventType.trim().lowercase()
        if (normalizedType != "open_url" && normalizedType != "browser_action") {
            return null
        }
        val trimmedData = dataJson.trim()
        if (trimmedData.isEmpty()) return null

        val obj = runCatching { JSONObject(trimmedData) }.getOrNull() ?: return null
        return when (normalizedType) {
            "open_url" -> {
                val url = optCleanString(obj, "url")
                if (url.isEmpty()) return null
                TvEvent.OpenUrl(
                    id = optCleanString(obj, "id"),
                    url = url,
                    targetDevice = optCleanString(obj, "target_device"),
                    label = optCleanString(obj, "label"),
                    fromPeer = optCleanString(obj, "from_peer"),
                    createdAt = optCleanString(obj, "created_at"),
                )
            }

            "browser_action" -> {
                val action = optCleanString(obj, "action").lowercase()
                if (action.isEmpty()) return null
                TvEvent.BrowserAction(
                    id = optCleanString(obj, "id"),
                    action = action,
                    targetDevice = optCleanString(obj, "target_device"),
                    amount = optCleanDouble(obj, "amount"),
                    zoomPercent = optCleanInt(obj, "zoom_percent"),
                    selector = optCleanString(obj, "selector"),
                    text = optCleanString(obj, "text"),
                    dx = optCleanDouble(obj, "dx"),
                    dy = optCleanDouble(obj, "dy"),
                    submit = optCleanBoolean(obj, "submit"),
                    picture = TvPictureSettings.fromJson(obj.optJSONObject("picture")),
                    fromPeer = optCleanString(obj, "from_peer"),
                    createdAt = optCleanString(obj, "created_at"),
                )
            }

            else -> null
        }
    }

    fun matchesTargetDevice(targetDevice: String, myDeviceId: String): Boolean {
        val target = targetDevice.trim()
        if (target.isEmpty()) return true
        if (target.equals("tv", ignoreCase = true)) return true
        val mine = myDeviceId.trim()
        return mine.isNotEmpty() && target.equals(mine, ignoreCase = true)
    }

    private fun optCleanString(obj: JSONObject, key: String): String {
        if (!obj.has(key) || obj.isNull(key)) return ""
        return obj.optString(key, "").trim()
    }

    private fun optCleanDouble(obj: JSONObject, key: String): Double? {
        if (!obj.has(key) || obj.isNull(key)) return null
        val raw = obj.opt(key) ?: return null
        val value = when (raw) {
            is Number -> raw.toDouble()
            is String -> raw.trim().toDoubleOrNull()
            else -> null
        }
        return value?.takeIf { it.isFinite() }
    }

    private fun optCleanInt(obj: JSONObject, key: String): Int? {
        if (!obj.has(key) || obj.isNull(key)) return null
        val raw = obj.opt(key) ?: return null
        return when (raw) {
            is Number -> raw.toInt()
            is String -> raw.trim().toDoubleOrNull()?.toInt()
            else -> null
        }
    }

    private fun optCleanBoolean(obj: JSONObject, key: String): Boolean {
        if (!obj.has(key) || obj.isNull(key)) return false
        return when (val raw = obj.opt(key)) {
            is Boolean -> raw
            is String -> raw.trim().equals("true", ignoreCase = true) || raw.trim() == "1"
            is Number -> raw.toInt() != 0
            else -> false
        }
    }
}
