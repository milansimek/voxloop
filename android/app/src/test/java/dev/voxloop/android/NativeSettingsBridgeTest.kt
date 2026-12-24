package dev.voxloop.android

import android.content.SharedPreferences
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class NativeSettingsBridgeTest {

    @Test
    fun serializeIncludesAllSettingsFieldsAndPermissions() {
        val prefs = VoxLoopPrefs(TestSharedPreferences()).apply {
            autoPlayAudio = false
            pauseDuringMediaPlayback = true
            floatingBubbleEnabled = true
            floatingBubbleOpacity = 60
            bubbleReplyPopoverEnabled = false
            allowRemoteOpen = false
            backgroundServiceEnabled = true
            silenceTimeoutMs = 2500L
            vadSensitivity = VadSensitivity.HIGH
        }
        val permissions = NativePermissionsState(
            mic = true,
            notifications = false,
            battery = true,
            overlay = true,
            screenCapture = true,
        )

        val json = JSONObject(NativeSettingsBridgeLogic.serialize(prefs, permissions))

        assertFalse(json.getBoolean("autoPlayAudio"))
        assertTrue(json.getBoolean("pauseDuringMediaPlayback"))
        assertTrue(json.getBoolean("floatingBubbleEnabled"))
        assertEquals(60, json.getInt("floatingBubbleOpacity"))
        assertFalse(json.getBoolean("bubbleReplyPopoverEnabled"))
        assertTrue(json.getBoolean("liveTargetPreviewEnabled"))
        assertFalse(json.getBoolean("allowRemoteOpen"))
        assertTrue(json.getBoolean("backgroundServiceEnabled"))
        assertEquals(2500L, json.getLong("silenceTimeoutMs"))
        assertEquals("high", json.getString("vadSensitivity"))

        val permsJson = json.getJSONObject("permissions")
        assertTrue(permsJson.getBoolean("mic"))
        assertFalse(permsJson.getBoolean("notifications"))
        assertTrue(permsJson.getBoolean("battery"))
        assertTrue(permsJson.getBoolean("overlay"))
        assertTrue(permsJson.getBoolean("screenCapture"))
    }

    @Test
    fun serializeReportsFloatingBubbleFalseWhenOverlayPermissionMissing() {
        val prefs = VoxLoopPrefs(TestSharedPreferences()).apply {
            floatingBubbleEnabled = true
        }

        val withoutOverlay = JSONObject(
            NativeSettingsBridgeLogic.serialize(
                prefs,
                NativePermissionsState(mic = true, notifications = true, battery = true, overlay = false),
            ),
        )
        assertFalse(withoutOverlay.getBoolean("floatingBubbleEnabled"))
        assertFalse(withoutOverlay.getJSONObject("permissions").getBoolean("overlay"))

        val withOverlay = JSONObject(
            NativeSettingsBridgeLogic.serialize(
                prefs,
                NativePermissionsState(mic = true, notifications = true, battery = true, overlay = true),
            ),
        )
        assertTrue(withOverlay.getBoolean("floatingBubbleEnabled"))
        assertTrue(withOverlay.getJSONObject("permissions").getBoolean("overlay"))
    }

    @Test
    fun applyUpdatePersistsAllEightSupportedKeysAcrossRestart() {
        val backing = TestSharedPreferences()
        val prefs = VoxLoopPrefs(backing).apply {
            alwaysListening = true
        }

        assertEquals(
            NativeSettingUpdateResult.Applied(NativeSettingKey.AUTO_PLAY_AUDIO, boolValue = false),
            NativeSettingsBridgeLogic.applyUpdate(prefs, "autoPlayAudio", "false"),
        )
        assertEquals(
            NativeSettingUpdateResult.Applied(NativeSettingKey.PAUSE_DURING_MEDIA_PLAYBACK, boolValue = false),
            NativeSettingsBridgeLogic.applyUpdate(prefs, "pauseDuringMediaPlayback", "FALSE"),
        )
        assertEquals(
            NativeSettingUpdateResult.Applied(NativeSettingKey.FLOATING_BUBBLE_ENABLED, boolValue = false),
            NativeSettingsBridgeLogic.applyUpdate(prefs, "floatingBubbleEnabled", " false "),
        )
        assertEquals(
            NativeSettingUpdateResult.Applied(NativeSettingKey.BUBBLE_REPLY_POPOVER_ENABLED, boolValue = false),
            NativeSettingsBridgeLogic.applyUpdate(prefs, "bubbleReplyPopoverEnabled", "false"),
        )
        assertEquals(
            NativeSettingUpdateResult.Applied(NativeSettingKey.LIVE_TARGET_PREVIEW_ENABLED, boolValue = false),
            NativeSettingsBridgeLogic.applyUpdate(prefs, "liveTargetPreviewEnabled", "false"),
        )
        assertEquals(
            NativeSettingUpdateResult.Applied(NativeSettingKey.ALLOW_REMOTE_OPEN, boolValue = false),
            NativeSettingsBridgeLogic.applyUpdate(prefs, "allowRemoteOpen", "false"),
        )
        assertEquals(
            NativeSettingUpdateResult.Applied(NativeSettingKey.BACKGROUND_SERVICE_ENABLED, boolValue = false),
            NativeSettingsBridgeLogic.applyUpdate(prefs, "backgroundServiceEnabled", "false"),
        )
        assertEquals(
            NativeSettingUpdateResult.Applied(NativeSettingKey.SILENCE_TIMEOUT_MS, longValue = 2500L),
            NativeSettingsBridgeLogic.applyUpdate(prefs, "silenceTimeoutMs", "2500"),
        )
        assertEquals(
            NativeSettingUpdateResult.Applied(NativeSettingKey.VAD_SENSITIVITY, vadSensitivity = VadSensitivity.LOW),
            NativeSettingsBridgeLogic.applyUpdate(prefs, "vadSensitivity", "LOW"),
        )

        // Fresh VoxLoopPrefs reading same backing store simulates restart
        val reloaded = VoxLoopPrefs(backing)
        assertFalse(reloaded.autoPlayAudio)
        assertFalse(reloaded.pauseDuringMediaPlayback)
        assertFalse(reloaded.floatingBubbleEnabled)
        assertFalse(reloaded.bubbleReplyPopoverEnabled)
        assertFalse(reloaded.liveTargetPreviewEnabled)
        assertFalse(reloaded.allowRemoteOpen)
        assertFalse(reloaded.backgroundServiceEnabled)
        assertFalse(reloaded.alwaysListening)
        assertEquals(2500L, reloaded.silenceTimeoutMs)
        assertEquals(VadSensitivity.LOW, reloaded.vadSensitivity)

        // Flip booleans back to true and verify round-trip serialization
        assertTrue(NativeSettingsBridgeLogic.applyUpdate(reloaded, "autoPlayAudio", "true") is NativeSettingUpdateResult.Applied)
        assertTrue(NativeSettingsBridgeLogic.applyUpdate(reloaded, "pauseDuringMediaPlayback", "true") is NativeSettingUpdateResult.Applied)
        assertTrue(NativeSettingsBridgeLogic.applyUpdate(reloaded, "floatingBubbleEnabled", "true") is NativeSettingUpdateResult.Applied)
        assertTrue(NativeSettingsBridgeLogic.applyUpdate(reloaded, "bubbleReplyPopoverEnabled", "true") is NativeSettingUpdateResult.Applied)
        assertTrue(NativeSettingsBridgeLogic.applyUpdate(reloaded, "liveTargetPreviewEnabled", "true") is NativeSettingUpdateResult.Applied)
        assertTrue(NativeSettingsBridgeLogic.applyUpdate(reloaded, "allowRemoteOpen", "true") is NativeSettingUpdateResult.Applied)
        assertTrue(NativeSettingsBridgeLogic.applyUpdate(reloaded, "backgroundServiceEnabled", "true") is NativeSettingUpdateResult.Applied)

        val serialized = JSONObject(
            NativeSettingsBridgeLogic.serialize(
                reloaded,
                NativePermissionsState(mic = true, notifications = true, battery = true, overlay = true),
            ),
        )
        assertTrue(serialized.getBoolean("autoPlayAudio"))
        assertTrue(serialized.getBoolean("pauseDuringMediaPlayback"))
        assertTrue(serialized.getBoolean("floatingBubbleEnabled"))
        assertTrue(serialized.getBoolean("bubbleReplyPopoverEnabled"))
        assertTrue(serialized.getBoolean("liveTargetPreviewEnabled"))
        assertTrue(serialized.getBoolean("allowRemoteOpen"))
        assertTrue(serialized.getBoolean("backgroundServiceEnabled"))
    }

    @Test
    fun applyUpdateAcceptsAllSupportedSilenceTimeoutsAndSensitivities() {
        val prefs = VoxLoopPrefs(TestSharedPreferences())

        for (ms in longArrayOf(1500L, 2000L, 2500L, 3000L, 4000L, 5000L)) {
            val result = NativeSettingsBridgeLogic.applyUpdate(prefs, "silenceTimeoutMs", ms.toString())
            assertEquals(
                NativeSettingUpdateResult.Applied(NativeSettingKey.SILENCE_TIMEOUT_MS, longValue = ms),
                result,
            )
            assertEquals(ms, prefs.silenceTimeoutMs)
        }

        for ((wire, expected) in listOf(
            "very_low" to VadSensitivity.VERY_LOW,
            "low" to VadSensitivity.LOW,
            "medium" to VadSensitivity.MEDIUM,
            "high" to VadSensitivity.HIGH,
        )) {
            val result = NativeSettingsBridgeLogic.applyUpdate(prefs, "vadSensitivity", wire)
            assertEquals(
                NativeSettingUpdateResult.Applied(NativeSettingKey.VAD_SENSITIVITY, vadSensitivity = expected),
                result,
            )
            assertEquals(expected, prefs.vadSensitivity)
        }
    }

    @Test
    fun applyUpdateRejectsUnknownKeysAndInvalidValuesWithoutMutatingPrefs() {
        val prefs = VoxLoopPrefs(TestSharedPreferences()).apply {
            autoPlayAudio = true
            silenceTimeoutMs = 3000L
            vadSensitivity = VadSensitivity.MEDIUM
        }

        assertEquals(NativeSettingUpdateResult.Rejected, NativeSettingsBridgeLogic.applyUpdate(prefs, null, "true"))
        assertEquals(NativeSettingUpdateResult.Rejected, NativeSettingsBridgeLogic.applyUpdate(prefs, "", "true"))
        assertEquals(NativeSettingUpdateResult.Rejected, NativeSettingsBridgeLogic.applyUpdate(prefs, "unknownKey", "true"))
        assertEquals(NativeSettingUpdateResult.Rejected, NativeSettingsBridgeLogic.applyUpdate(prefs, "serverUrl", "https://example.com"))
        assertEquals(NativeSettingUpdateResult.Rejected, NativeSettingsBridgeLogic.applyUpdate(prefs, "autoPlayAudio", null))
        assertEquals(NativeSettingUpdateResult.Rejected, NativeSettingsBridgeLogic.applyUpdate(prefs, "autoPlayAudio", "yes"))
        assertEquals(NativeSettingUpdateResult.Rejected, NativeSettingsBridgeLogic.applyUpdate(prefs, "autoPlayAudio", "1"))
        assertEquals(NativeSettingUpdateResult.Rejected, NativeSettingsBridgeLogic.applyUpdate(prefs, "silenceTimeoutMs", "not-a-number"))
        assertEquals(NativeSettingUpdateResult.Rejected, NativeSettingsBridgeLogic.applyUpdate(prefs, "silenceTimeoutMs", "0"))
        assertEquals(NativeSettingUpdateResult.Rejected, NativeSettingsBridgeLogic.applyUpdate(prefs, "silenceTimeoutMs", "-1500"))
        assertEquals(NativeSettingUpdateResult.Rejected, NativeSettingsBridgeLogic.applyUpdate(prefs, "silenceTimeoutMs", "1750"))
        assertEquals(NativeSettingUpdateResult.Rejected, NativeSettingsBridgeLogic.applyUpdate(prefs, "silenceTimeoutMs", "9000"))
        assertEquals(NativeSettingUpdateResult.Rejected, NativeSettingsBridgeLogic.applyUpdate(prefs, "vadSensitivity", ""))
        assertEquals(NativeSettingUpdateResult.Rejected, NativeSettingsBridgeLogic.applyUpdate(prefs, "vadSensitivity", "extreme"))
        assertEquals(NativeSettingUpdateResult.Rejected, NativeSettingsBridgeLogic.applyUpdate(prefs, "floatingBubbleOpacity", "abc"))
        assertEquals(NativeSettingUpdateResult.Rejected, NativeSettingsBridgeLogic.applyUpdate(prefs, "floatingBubbleOpacity", ""))

        assertTrue(prefs.autoPlayAudio)
        assertEquals(3000L, prefs.silenceTimeoutMs)
        assertEquals(VadSensitivity.MEDIUM, prefs.vadSensitivity)
        assertEquals(85, prefs.floatingBubbleOpacity)
    }

    @Test
    fun applyUpdateClampsAndSerializesFloatingBubbleOpacity() {
        val backing = TestSharedPreferences()
        val prefs = VoxLoopPrefs(backing)

        assertEquals(
            NativeSettingUpdateResult.Applied(NativeSettingKey.FLOATING_BUBBLE_OPACITY, intValue = 20),
            NativeSettingsBridgeLogic.applyUpdate(prefs, "floatingBubbleOpacity", "10"),
        )
        assertEquals(20, prefs.floatingBubbleOpacity)

        assertEquals(
            NativeSettingUpdateResult.Applied(NativeSettingKey.FLOATING_BUBBLE_OPACITY, intValue = 100),
            NativeSettingsBridgeLogic.applyUpdate(prefs, "floatingBubbleOpacity", "125"),
        )
        assertEquals(100, prefs.floatingBubbleOpacity)

        assertEquals(
            NativeSettingUpdateResult.Applied(NativeSettingKey.FLOATING_BUBBLE_OPACITY, intValue = 55),
            NativeSettingsBridgeLogic.applyUpdate(prefs, "floatingBubbleOpacity", " 55 "),
        )
        val reloaded = VoxLoopPrefs(backing)
        assertEquals(55, reloaded.floatingBubbleOpacity)

        val serialized = JSONObject(
            NativeSettingsBridgeLogic.serialize(
                reloaded,
                NativePermissionsState(mic = true, notifications = true, battery = true, overlay = true),
            ),
        )
        assertEquals(55, serialized.getInt("floatingBubbleOpacity"))
    }

    @Test
    fun serializeReportsScreenCapturePermissionState() {
        val prefs = VoxLoopPrefs(TestSharedPreferences())

        val disabled = JSONObject(
            NativeSettingsBridgeLogic.serialize(
                prefs,
                NativePermissionsState(
                    mic = true,
                    notifications = true,
                    battery = true,
                    overlay = true,
                    screenCapture = false,
                ),
            ),
        )
        assertFalse(disabled.getJSONObject("permissions").getBoolean("screenCapture"))

        val enabled = JSONObject(
            NativeSettingsBridgeLogic.serialize(
                prefs,
                NativePermissionsState(
                    mic = true,
                    notifications = true,
                    battery = true,
                    overlay = true,
                    screenCapture = true,
                ),
            ),
        )
        assertTrue(enabled.getJSONObject("permissions").getBoolean("screenCapture"))
    }

    @Test
    fun permissionKindParserAcceptsAllFiveKnownKindsAndRejectsUnknown() {
        assertEquals(NativePermissionKind.MIC, NativePermissionKind.fromWireKind("mic"))
        assertEquals(NativePermissionKind.NOTIFICATIONS, NativePermissionKind.fromWireKind("NOTIFICATIONS"))
        assertEquals(NativePermissionKind.BATTERY, NativePermissionKind.fromWireKind(" battery "))
        assertEquals(NativePermissionKind.OVERLAY, NativePermissionKind.fromWireKind("overlay"))
        assertEquals(NativePermissionKind.SCREEN_CAPTURE, NativePermissionKind.fromWireKind("screenCapture"))
        assertEquals(NativePermissionKind.SCREEN_CAPTURE, NativePermissionKind.fromWireKind(" screencapture "))
        assertEquals(NativePermissionKind.SCREEN_CAPTURE, NativePermissionKind.fromWireKind("SCREENCAPTURE"))
        assertNull(NativePermissionKind.fromWireKind(""))
        assertNull(NativePermissionKind.fromWireKind(null))
        assertNull(NativePermissionKind.fromWireKind("camera"))
    }

    private class TestSharedPreferences : SharedPreferences {
        private val data = LinkedHashMap<String, Any?>()

        override fun getAll(): MutableMap<String, *> = HashMap(data)
        override fun getString(key: String?, defValue: String?): String? = (data[key] as? String) ?: defValue
        @Suppress("UNCHECKED_CAST")
        override fun getStringSet(key: String?, defValues: MutableSet<String>?): MutableSet<String>? =
            (data[key] as? MutableSet<String>) ?: defValues
        override fun getInt(key: String?, defValue: Int): Int = (data[key] as? Int) ?: defValue
        override fun getLong(key: String?, defValue: Long): Long = (data[key] as? Long) ?: defValue
        override fun getFloat(key: String?, defValue: Float): Float = (data[key] as? Float) ?: defValue
        override fun getBoolean(key: String?, defValue: Boolean): Boolean = (data[key] as? Boolean) ?: defValue
        override fun contains(key: String?): Boolean = data.containsKey(key)
        override fun registerOnSharedPreferenceChangeListener(listener: SharedPreferences.OnSharedPreferenceChangeListener?) = Unit
        override fun unregisterOnSharedPreferenceChangeListener(listener: SharedPreferences.OnSharedPreferenceChangeListener?) = Unit

        override fun edit(): SharedPreferences.Editor = object : SharedPreferences.Editor {
            private val pending = LinkedHashMap<String, Any?>()
            private var clearAll = false

            override fun putString(key: String?, value: String?): SharedPreferences.Editor = apply {
                if (key != null) pending[key] = value
            }
            override fun putStringSet(key: String?, values: MutableSet<String>?): SharedPreferences.Editor = apply {
                if (key != null) pending[key] = values
            }
            override fun putInt(key: String?, value: Int): SharedPreferences.Editor = apply {
                if (key != null) pending[key] = value
            }
            override fun putLong(key: String?, value: Long): SharedPreferences.Editor = apply {
                if (key != null) pending[key] = value
            }
            override fun putFloat(key: String?, value: Float): SharedPreferences.Editor = apply {
                if (key != null) pending[key] = value
            }
            override fun putBoolean(key: String?, value: Boolean): SharedPreferences.Editor = apply {
                if (key != null) pending[key] = value
            }
            override fun remove(key: String?): SharedPreferences.Editor = apply {
                if (key != null) pending[key] = REMOVED
            }
            override fun clear(): SharedPreferences.Editor = apply { clearAll = true }
            override fun commit(): Boolean {
                apply()
                return true
            }
            override fun apply() {
                if (clearAll) data.clear()
                for ((k, v) in pending) {
                    if (v === REMOVED) data.remove(k) else data[k] = v
                }
            }
        }

        private object REMOVED
    }
}
