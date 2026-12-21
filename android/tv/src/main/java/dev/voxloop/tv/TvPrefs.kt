package dev.voxloop.tv

import android.content.Context
import android.os.Build
import android.provider.Settings
import org.json.JSONArray
import org.json.JSONObject
import java.security.SecureRandom
import java.util.Locale

data class RecentUrl(
    val url: String,
    val label: String,
    val openedAtMs: Long,
)

class TvPrefs(private val context: Context) {
    private val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)

    var serverUrl: String
        get() = normalizeServerUrl(prefs.getString(KEY_SERVER_URL, "").orEmpty())
        set(value) {
            prefs.edit().putString(KEY_SERVER_URL, normalizeServerUrl(value)).apply()
        }

    var token: String
        get() = prefs.getString(KEY_TOKEN, "").orEmpty().trim()
        set(value) {
            prefs.edit().putString(KEY_TOKEN, value.trim()).apply()
        }

    val deviceId: String
        get() {
            val existing = prefs.getString(KEY_DEVICE_ID, "").orEmpty().trim()
            if (existing.isNotEmpty()) return existing
            val generated = generateDeviceId()
            prefs.edit().putString(KEY_DEVICE_ID, generated).apply()
            return generated
        }

    var deviceName: String
        get() {
            val stored = prefs.getString(KEY_DEVICE_NAME, "").orEmpty().trim()
            if (stored.isNotEmpty()) return stored
            return resolveDefaultDeviceName(context)
        }
        set(value) {
            val clean = value.trim()
            if (clean.isEmpty()) {
                prefs.edit().remove(KEY_DEVICE_NAME).apply()
            } else {
                prefs.edit().putString(KEY_DEVICE_NAME, clean).apply()
            }
        }

    var zoomPercent: Int
        get() = TvWebActions.clampZoom(prefs.getInt(KEY_ZOOM_PERCENT, TvWebActions.DEFAULT_ZOOM))
        set(value) {
            prefs.edit().putInt(KEY_ZOOM_PERCENT, TvWebActions.clampZoom(value)).apply()
        }

    var desktopMode: Boolean
        get() = prefs.getBoolean(KEY_DESKTOP_MODE, true)
        set(value) {
            prefs.edit().putBoolean(KEY_DESKTOP_MODE, value).apply()
        }

    var displayMode: TvDisplayMode
        get() = TvDisplayMode.fromKey(prefs.getString(KEY_DISPLAY_MODE, TvDisplayMode.STANDARD.key))
        set(value) {
            prefs.edit().putString(KEY_DISPLAY_MODE, value.key).apply()
        }

    var pictureSettings: TvPictureSettings
        get() = TvPictureSettings.fromJsonString(prefs.getString(KEY_PICTURE_SETTINGS, null))
            ?: displayMode.defaultSettings
        set(value) {
            prefs.edit().putString(KEY_PICTURE_SETTINGS, value.clamped().toJson().toString()).apply()
        }

    val isConfigured: Boolean
        get() = serverUrl.isNotBlank()

    var recentUrls: List<RecentUrl>
        get() = parseRecentUrls(prefs.getString(KEY_RECENT_URLS, "[]").orEmpty())
        set(value) {
            val bounded = value.take(MAX_RECENT_URLS)
            val arr = JSONArray()
            for (item in bounded) {
                arr.put(
                    JSONObject()
                        .put("url", item.url)
                        .put("label", item.label)
                        .put("openedAtMs", item.openedAtMs)
                )
            }
            prefs.edit().putString(KEY_RECENT_URLS, arr.toString()).apply()
        }

    fun addRecentUrl(url: String, label: String, openedAtMs: Long = System.currentTimeMillis()) {
        val cleanUrl = url.trim()
        if (!TvWebActions.isAllowedUrl(cleanUrl)) return
        val cleanLabel = label.trim().ifEmpty { cleanUrl }
        val updated = buildList {
            add(RecentUrl(cleanUrl, cleanLabel, openedAtMs))
            for (existing in recentUrls) {
                if (!existing.url.equals(cleanUrl, ignoreCase = false)) {
                    add(existing)
                }
            }
        }.take(MAX_RECENT_URLS)
        recentUrls = updated
    }

    companion object {
        private const val PREFS_NAME = "voxloop_tv_prefs"
        private const val KEY_SERVER_URL = "server_url"
        private const val KEY_TOKEN = "token"
        private const val KEY_DEVICE_ID = "device_id"
        private const val KEY_DEVICE_NAME = "device_name"
        private const val KEY_ZOOM_PERCENT = "zoom_percent"
        private const val KEY_DESKTOP_MODE = "desktop_mode"
        private const val KEY_DISPLAY_MODE = "display_mode"
        private const val KEY_PICTURE_SETTINGS = "picture_settings"
        private const val KEY_RECENT_URLS = "recent_urls"
        const val MAX_RECENT_URLS = 12

        private val HOST_PORT_PATTERN = Regex("^[a-zA-Z0-9._-]+(:[0-9]{1,5})?(/.*)?$")
        private val random = SecureRandom()

        fun generateDeviceId(): String {
            val bytes = ByteArray(4)
            random.nextBytes(bytes)
            val hex = bytes.joinToString("") { "%02x".format(Locale.US, it) }
            return "tv-$hex"
        }

        fun normalizeServerUrl(raw: String): String {
            var trimmed = raw.trim()
            if (trimmed.isEmpty()) return ""
            if (!trimmed.contains("://") && HOST_PORT_PATTERN.matches(trimmed)) {
                trimmed = "https://$trimmed"
            }
            while (trimmed.endsWith('/')) {
                trimmed = trimmed.dropLast(1)
            }
            return trimmed
        }

        fun resolveDefaultDeviceName(context: Context): String {
            val globalName = runCatching {
                Settings.Global.getString(context.contentResolver, Settings.Global.DEVICE_NAME)
            }.getOrNull()?.trim().orEmpty()
            if (globalName.isNotEmpty()) return globalName

            val bluetoothName = runCatching {
                Settings.Secure.getString(context.contentResolver, "bluetooth_name")
            }.getOrNull()?.trim().orEmpty()
            if (bluetoothName.isNotEmpty()) return bluetoothName

            return fallbackDeviceName(Build.MANUFACTURER.orEmpty(), Build.MODEL.orEmpty())
        }

        fun fallbackDeviceName(manufacturer: String, model: String): String {
            val mfg = manufacturer.trim()
            val mdl = model.trim()
            if (mfg.contains("amazon", ignoreCase = true) || mdl.startsWith("AFT", ignoreCase = true)) {
                return "Fire TV"
            }
            return mdl.ifEmpty { "Android TV" }
        }

        fun parseRecentUrls(json: String): List<RecentUrl> {
            return runCatching {
                val arr = JSONArray(json)
                buildList {
                    for (i in 0 until arr.length()) {
                        val obj = arr.optJSONObject(i) ?: continue
                        val url = obj.optString("url", "").trim()
                        if (url.isEmpty()) continue
                        val label = obj.optString("label", "").trim().ifEmpty { url }
                        val openedAt = obj.optLong("openedAtMs", 0L)
                        add(RecentUrl(url, label, openedAt))
                    }
                }.take(MAX_RECENT_URLS)
            }.getOrDefault(emptyList())
        }
    }
}
