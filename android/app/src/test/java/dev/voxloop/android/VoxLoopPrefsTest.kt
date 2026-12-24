package dev.voxloop.android

import android.content.SharedPreferences
import android.media.AudioDeviceInfo
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.security.SecureRandom

class VoxLoopPrefsTest {

    @Test
    fun safeHttpUrlAcceptsValidHttpAndHttps() {
        assertTrue(UrlValidator.isSafeHttpUrl("https://voxloop.example.com"))
        assertTrue(UrlValidator.isSafeHttpUrl("http://192.168.1.25:8787/dashboard?tab=live#top"))
        assertTrue(UrlValidator.isSafeHttpUrl("HTTPS://EXAMPLE.ORG/path/to/page"))
        assertTrue(UrlValidator.isSafeHttpUrl("http://[::1]:8080/health"))
    }

    @Test
    fun safeHttpUrlRejectsUnsafeSchemesAndMalformedInputs() {
        assertFalse(UrlValidator.isSafeHttpUrl(null))
        assertFalse(UrlValidator.isSafeHttpUrl(""))
        assertFalse(UrlValidator.isSafeHttpUrl("   "))
        assertFalse(UrlValidator.isSafeHttpUrl("file:///etc/passwd"))
        assertFalse(UrlValidator.isSafeHttpUrl("javascript:alert(1)"))
        assertFalse(UrlValidator.isSafeHttpUrl("intent://scan/#Intent;scheme=zxing;end"))
        assertFalse(UrlValidator.isSafeHttpUrl("data:text/html,<script>alert(1)</script>"))
        assertFalse(UrlValidator.isSafeHttpUrl("tel:+1234567890"))
        assertFalse(UrlValidator.isSafeHttpUrl("content://media/external/file/1"))
        assertFalse(UrlValidator.isSafeHttpUrl("https://"))
        assertFalse(UrlValidator.isSafeHttpUrl("https:///missing-host"))
        assertFalse(UrlValidator.isSafeHttpUrl("https://example.com/has space"))
        assertFalse(UrlValidator.isSafeHttpUrl("https://example.com/\nnewline"))
    }

    @Test
    fun normalizeServerUrlAddsHttpsAndStripsTrailingSlash() {
        assertEquals("https://voice.example.com", UrlValidator.normalizeServerUrl("voice.example.com/"))
        assertEquals("http://10.0.0.5:8080", UrlValidator.normalizeServerUrl("  http://10.0.0.5:8080///  "))
        assertEquals("", UrlValidator.normalizeServerUrl("javascript:alert(1)"))
        assertEquals("", UrlValidator.normalizeServerUrl("   "))
    }

    @Test
    fun deviceIdGeneratorFollowsAndroidEightHexFormat() {
        val id = VoxLoopPrefs.generateDeviceId(SecureRandom())
        assertTrue("Unexpected device id format: $id", Regex("^android-[0-9a-f]{8}$").matches(id))
    }

    @Test
    fun normalizeSilenceTimeoutMapsOlderValuesAndClampsOutOfRange() {
        assertEquals(1500L, VoxLoopPrefs.normalizeSilenceTimeoutMs(1500L))
        assertEquals(2000L, VoxLoopPrefs.normalizeSilenceTimeoutMs(2000L))
        assertEquals(2500L, VoxLoopPrefs.normalizeSilenceTimeoutMs(2500L))
        assertEquals(3000L, VoxLoopPrefs.normalizeSilenceTimeoutMs(3000L))
        assertEquals(4000L, VoxLoopPrefs.normalizeSilenceTimeoutMs(4000L))
        assertEquals(5000L, VoxLoopPrefs.normalizeSilenceTimeoutMs(5000L))

        // Out-of-range and intermediate values normalize cleanly without cutting pauses short.
        assertEquals(1500L, VoxLoopPrefs.normalizeSilenceTimeoutMs(1000L))
        assertEquals(2000L, VoxLoopPrefs.normalizeSilenceTimeoutMs(1750L))
        assertEquals(2500L, VoxLoopPrefs.normalizeSilenceTimeoutMs(2250L))
        assertEquals(3000L, VoxLoopPrefs.normalizeSilenceTimeoutMs(2750L))
        assertEquals(4000L, VoxLoopPrefs.normalizeSilenceTimeoutMs(3500L))
        assertEquals(5000L, VoxLoopPrefs.normalizeSilenceTimeoutMs(7500L))
        assertEquals(3000L, VoxLoopPrefs.normalizeSilenceTimeoutMs(0L))
        assertEquals(3000L, VoxLoopPrefs.normalizeSilenceTimeoutMs(-500L))
    }

    @Test
    fun recentUrlDeduperBlocksDuplicatesWithinFiveSecondsAndAllowsAfter() {
        val deduper = RecentUrlDeduper(windowMs = 5_000L)
        assertTrue(deduper.shouldAccept("open-01", nowMs = 1_000L))
        assertFalse(deduper.shouldAccept("open-01", nowMs = 3_500L))
        assertFalse(deduper.shouldAccept("open-01", nowMs = 5_999L))
        assertTrue(deduper.shouldAccept("open-01", nowMs = 6_000L))
        assertTrue(deduper.shouldAccept("open-02", nowMs = 6_100L))
    }

    @Test
    fun floatingBubbleEnabledAndCoordinatesPersistAcrossRestarts() {
        val backing = InMemorySharedPreferences()
        val firstSession = VoxLoopPrefs(backing)

        assertTrue(firstSession.floatingBubbleEnabled)
        assertFalse(firstSession.hasSavedBubblePosition())
        assertTrue(firstSession.bubbleSnapRight)

        firstSession.floatingBubbleEnabled = false
        firstSession.saveBubblePosition(x = 24, y = 740, snapRight = false)

        // Fresh VoxLoopPrefs reading same backing store simulates process restart
        val secondSession = VoxLoopPrefs(backing)
        assertFalse(secondSession.floatingBubbleEnabled)
        assertTrue(secondSession.hasSavedBubblePosition())
        assertEquals(24, secondSession.bubbleX)
        assertEquals(740, secondSession.bubbleY)
        assertFalse(secondSession.bubbleSnapRight)

        secondSession.floatingBubbleEnabled = true
        secondSession.saveBubblePosition(x = 890, y = 1120, snapRight = true)

        val thirdSession = VoxLoopPrefs(backing)
        assertTrue(thirdSession.floatingBubbleEnabled)
        assertEquals(890, thirdSession.bubbleX)
        assertEquals(1120, thirdSession.bubbleY)
        assertTrue(thirdSession.bubbleSnapRight)
    }

    @Test
    fun popoverMediaPauseAnd1500msSilencePersistAcrossRestarts() {
        val backing = InMemorySharedPreferences()
        val firstSession = VoxLoopPrefs(backing)

        assertTrue(firstSession.bubbleReplyPopoverEnabled)
        assertTrue(firstSession.pauseDuringMediaPlayback)
        assertEquals(3000L, firstSession.silenceTimeoutMs)

        firstSession.bubbleReplyPopoverEnabled = false
        firstSession.pauseDuringMediaPlayback = false
        firstSession.silenceTimeoutMs = 1500L

        val secondSession = VoxLoopPrefs(backing)
        assertFalse(secondSession.bubbleReplyPopoverEnabled)
        assertFalse(secondSession.pauseDuringMediaPlayback)
        assertEquals(1500L, secondSession.silenceTimeoutMs)

        secondSession.bubbleReplyPopoverEnabled = true
        secondSession.pauseDuringMediaPlayback = true

        val thirdSession = VoxLoopPrefs(backing)
        assertTrue(thirdSession.bubbleReplyPopoverEnabled)
        assertTrue(thirdSession.pauseDuringMediaPlayback)
        assertEquals(1500L, thirdSession.silenceTimeoutMs)
    }

    @Test
    fun floatingBubbleOpacityDefaultsTo85Clamps20To100AndPersists() {
        val backing = InMemorySharedPreferences()
        val firstSession = VoxLoopPrefs(backing)

        assertEquals(85, firstSession.floatingBubbleOpacity)

        firstSession.floatingBubbleOpacity = 5
        assertEquals(20, firstSession.floatingBubbleOpacity)

        firstSession.floatingBubbleOpacity = 150
        assertEquals(100, firstSession.floatingBubbleOpacity)

        firstSession.floatingBubbleOpacity = 42
        val secondSession = VoxLoopPrefs(backing)
        assertEquals(42, secondSession.floatingBubbleOpacity)
    }

    @Test
    fun screenshotFolderUriDefaultsEmptyTrimsAndPersistsAcrossRestarts() {
        val backing = InMemorySharedPreferences()
        val firstSession = VoxLoopPrefs(backing)

        assertEquals("", firstSession.screenshotFolderUri)

        val treeUri = "content://com.android.externalstorage.documents/tree/primary%3ADCIM%2FScreenshots"
        firstSession.screenshotFolderUri = "  $treeUri  "
        assertEquals(treeUri, firstSession.screenshotFolderUri)

        val secondSession = VoxLoopPrefs(backing)
        assertEquals(treeUri, secondSession.screenshotFolderUri)

        secondSession.screenshotFolderUri = ""
        val thirdSession = VoxLoopPrefs(backing)
        assertEquals("", thirdSession.screenshotFolderUri)
    }

    @Test
    fun keepScreenOnDefaultsFalseAndPersistsAcrossRestarts() {
        val backing = InMemorySharedPreferences()
        val firstSession = VoxLoopPrefs(backing)

        assertFalse(firstSession.keepScreenOn)

        firstSession.keepScreenOn = true
        assertTrue(firstSession.keepScreenOn)

        val secondSession = VoxLoopPrefs(backing)
        assertTrue(secondSession.keepScreenOn)

        secondSession.keepScreenOn = false
        assertFalse(secondSession.keepScreenOn)

        val thirdSession = VoxLoopPrefs(backing)
        assertFalse(thirdSession.keepScreenOn)
    }

    @Test
    fun liveTargetPreviewEnabledDefaultsTrueAndPersistsAcrossRestarts() {
        val backing = InMemorySharedPreferences()
        val firstSession = VoxLoopPrefs(backing)

        assertTrue(firstSession.liveTargetPreviewEnabled)

        firstSession.liveTargetPreviewEnabled = false
        assertFalse(firstSession.liveTargetPreviewEnabled)

        val secondSession = VoxLoopPrefs(backing)
        assertFalse(secondSession.liveTargetPreviewEnabled)

        secondSession.liveTargetPreviewEnabled = true
        assertTrue(VoxLoopPrefs(backing).liveTargetPreviewEnabled)
    }

    @Test
    fun playbackRateDefaultsToOneClampsAndPersistsAcrossRestarts() {
        val backing = InMemorySharedPreferences()
        val firstSession = VoxLoopPrefs(backing)

        assertEquals(1.0f, firstSession.playbackRate, 0.0001f)

        // All web presets and range boundaries persist cleanly.
        for (rate in floatArrayOf(0.5f, 0.75f, 1.0f, 1.25f, 1.5f, 1.75f, 2.0f, 2.5f)) {
            firstSession.playbackRate = rate
            assertEquals(rate, firstSession.playbackRate, 0.0001f)
            assertEquals(rate, VoxLoopPrefs(backing).playbackRate, 0.0001f)
        }

        // Out-of-range values clamp to [0.5f, 2.5f].
        firstSession.playbackRate = 0.1f
        assertEquals(0.5f, firstSession.playbackRate, 0.0001f)
        firstSession.playbackRate = 0.0f
        assertEquals(0.5f, firstSession.playbackRate, 0.0001f)
        firstSession.playbackRate = -2.0f
        assertEquals(0.5f, firstSession.playbackRate, 0.0001f)
        firstSession.playbackRate = 3.5f
        assertEquals(2.5f, firstSession.playbackRate, 0.0001f)

        // Non-finite values fall back safely to 1.0f.
        firstSession.playbackRate = Float.NaN
        assertEquals(1.0f, firstSession.playbackRate, 0.0001f)
        firstSession.playbackRate = Float.POSITIVE_INFINITY
        assertEquals(1.0f, firstSession.playbackRate, 0.0001f)
        firstSession.playbackRate = Float.NEGATIVE_INFINITY
        assertEquals(1.0f, firstSession.playbackRate, 0.0001f)

        // Corrupted persisted values are sanitized on read as well.
        backing.edit().putFloat("playback_rate", Float.NaN).apply()
        assertEquals(1.0f, VoxLoopPrefs(backing).playbackRate, 0.0001f)
        backing.edit().putFloat("playback_rate", 9.0f).apply()
        assertEquals(2.5f, VoxLoopPrefs(backing).playbackRate, 0.0001f)
        backing.edit().putFloat("playback_rate", -1.0f).apply()
        assertEquals(0.5f, VoxLoopPrefs(backing).playbackRate, 0.0001f)
    }

    @Test
    fun heardNotifyIdsPersistBoundedFifoAndClearOnlyWhenServerUrlChanges() {
        val backing = InMemorySharedPreferences()
        val firstSession = VoxLoopPrefs(backing)

        firstSession.serverUrl = "https://server-a.example.com"
        assertTrue(firstSession.heardNotifyIds.isEmpty())

        val ids = (1..140).map { "msg-$it" }
        firstSession.heardNotifyIds = ids

        val secondSession = VoxLoopPrefs(backing)
        val restored = secondSession.heardNotifyIds
        assertEquals(VoxLoopPrefs.MAX_PERSISTED_HEARD_NOTIFY_IDS, restored.size)
        assertEquals("msg-13", restored.first())
        assertEquals("msg-140", restored.last())

        // Re-saving same server URL (with trailing slash difference) or changing token preserves heard IDs.
        secondSession.serverUrl = "https://server-a.example.com/"
        secondSession.token = "new-token-123"
        assertEquals(restored, VoxLoopPrefs(backing).heardNotifyIds)

        // Switching to a different server URL clears heard IDs.
        secondSession.serverUrl = "https://server-b.example.com"
        assertTrue(VoxLoopPrefs(backing).heardNotifyIds.isEmpty())

        // Clearing server URL (logout/reset) also clears heard IDs.
        secondSession.heardNotifyIds = listOf("msg-x", "msg-y")
        assertEquals(listOf("msg-x", "msg-y"), VoxLoopPrefs(backing).heardNotifyIds)
        secondSession.serverUrl = ""
        assertTrue(VoxLoopPrefs(backing).heardNotifyIds.isEmpty())
    }

    @Test
    fun pinnedTargetPersistsAcrossRestartsAndClearsWhenServerUrlChangesOrClears() {
        val backing = InMemorySharedPreferences()
        val first = VoxLoopPrefs(backing)
        first.serverUrl = "https://server-a.example.com"

        assertEquals("", first.pinnedPeer)
        assertEquals("", first.pinnedLabel)
        assertEquals("", first.pinnedSource)

        first.savePinnedTarget(peer = "  peer-builder  ", label = "  Builder  ", source = "  agent-bus  ")

        val restarted = VoxLoopPrefs(backing)
        assertEquals("peer-builder", restarted.pinnedPeer)
        assertEquals("Builder", restarted.pinnedLabel)
        assertEquals("agent-bus", restarted.pinnedSource)

        // Re-saving same server URL (trailing slash difference) preserves pinned target.
        restarted.serverUrl = "https://server-a.example.com/"
        assertEquals("peer-builder", VoxLoopPrefs(backing).pinnedPeer)

        // Switching to a different server URL clears pinned target.
        restarted.serverUrl = "https://server-b.example.com"
        assertEquals("", VoxLoopPrefs(backing).pinnedPeer)
        assertEquals("", VoxLoopPrefs(backing).pinnedLabel)
        assertEquals("", VoxLoopPrefs(backing).pinnedSource)

        // Saving with blank label falls back to peer; clearing server URL clears pinned target.
        restarted.savePinnedTarget(peer = "peer-ops", label = "  ", source = null)
        assertEquals("peer-ops", VoxLoopPrefs(backing).pinnedPeer)
        assertEquals("peer-ops", VoxLoopPrefs(backing).pinnedLabel)
        assertEquals("", VoxLoopPrefs(backing).pinnedSource)

        restarted.serverUrl = ""
        assertEquals("", VoxLoopPrefs(backing).pinnedPeer)
        assertEquals("", VoxLoopPrefs(backing).pinnedLabel)
        assertEquals("", VoxLoopPrefs(backing).pinnedSource)

        // Explicit clearPinnedTarget wipes all three fields atomically.
        restarted.serverUrl = "https://server-c.example.com"
        restarted.savePinnedTarget(peer = "peer-nova", label = "Nova", source = "voxloop")
        restarted.clearPinnedTarget()
        assertEquals("", VoxLoopPrefs(backing).pinnedPeer)
        assertEquals("", VoxLoopPrefs(backing).pinnedLabel)
        assertEquals("", VoxLoopPrefs(backing).pinnedSource)
    }

    @Test
    fun bargeInModePersistsAndNormalizesUnknownValuesToHeadphones() {
        val backing = InMemorySharedPreferences()
        val prefs = VoxLoopPrefs(backing)

        assertEquals(VoxLoopPrefs.BARGE_IN_MODE_HEADPHONES, prefs.bargeInMode)

        prefs.bargeInMode = "ALWAYS"
        assertEquals(VoxLoopPrefs.BARGE_IN_MODE_ALWAYS, VoxLoopPrefs(backing).bargeInMode)

        prefs.bargeInMode = "  off "
        assertEquals(VoxLoopPrefs.BARGE_IN_MODE_OFF, VoxLoopPrefs(backing).bargeInMode)

        prefs.bargeInMode = "unknown-mode"
        assertEquals(VoxLoopPrefs.BARGE_IN_MODE_HEADPHONES, VoxLoopPrefs(backing).bargeInMode)
    }

    @Test
    fun bargeInPolicyResolvesModesAndIsolatedOutputDevices() {
        assertEquals(BargeInConfig(active = true, strictSpeaker = false), BargeInPolicy.resolve("headphones", isHeadsetConnected = true))
        assertEquals(BargeInConfig(active = false, strictSpeaker = false), BargeInPolicy.resolve("headphones", isHeadsetConnected = false))
        assertEquals(BargeInConfig(active = true, strictSpeaker = false), BargeInPolicy.resolve("always", isHeadsetConnected = true))
        assertEquals(BargeInConfig(active = true, strictSpeaker = true), BargeInPolicy.resolve("always", isHeadsetConnected = false))
        assertEquals(BargeInConfig(active = false, strictSpeaker = false), BargeInPolicy.resolve("off", isHeadsetConnected = true))
        assertEquals(BargeInConfig(active = false, strictSpeaker = false), BargeInPolicy.resolve("off", isHeadsetConnected = false))
        assertEquals(BargeInConfig(active = true, strictSpeaker = false), BargeInPolicy.resolve("bogus", isHeadsetConnected = true))

        assertTrue(BargeInPolicy.isIsolatedOutputType(AudioDeviceInfo.TYPE_WIRED_HEADSET))
        assertTrue(BargeInPolicy.isIsolatedOutputType(AudioDeviceInfo.TYPE_WIRED_HEADPHONES))
        assertTrue(BargeInPolicy.isIsolatedOutputType(AudioDeviceInfo.TYPE_USB_HEADSET))
        assertTrue(BargeInPolicy.isIsolatedOutputType(AudioDeviceInfo.TYPE_BLUETOOTH_A2DP))
        assertTrue(BargeInPolicy.isIsolatedOutputType(AudioDeviceInfo.TYPE_BLE_HEADSET))
        assertTrue(BargeInPolicy.isIsolatedOutputType(AudioDeviceInfo.TYPE_BLUETOOTH_SCO))
        assertFalse(BargeInPolicy.isIsolatedOutputType(AudioDeviceInfo.TYPE_BUILTIN_SPEAKER))
        assertFalse(BargeInPolicy.isIsolatedOutputType(AudioDeviceInfo.TYPE_BUILTIN_EARPIECE))
    }

    @Test
    fun vadSensitivityParsesAndPersistsAllFourPresetsIncludingVeryLow() {
        val backing = InMemorySharedPreferences()
        val prefs = VoxLoopPrefs(backing)

        assertEquals(VadSensitivity.MEDIUM, prefs.vadSensitivity)
        assertEquals(VadSensitivity.VERY_LOW, VadSensitivity.parseOrNull("very_low"))
        assertEquals(VadSensitivity.VERY_LOW, VadSensitivity.parseOrNull(" VERY_LOW "))
        assertEquals(VadSensitivity.VERY_LOW, VadSensitivity.fromKey("very_low"))
        assertEquals(VadSensitivity.MEDIUM, VadSensitivity.fromKey("unknown"))
        assertEquals(null, VadSensitivity.parseOrNull("unknown"))

        for (preset in listOf(
            VadSensitivity.VERY_LOW,
            VadSensitivity.LOW,
            VadSensitivity.MEDIUM,
            VadSensitivity.HIGH,
        )) {
            prefs.vadSensitivity = preset
            val reloaded = VoxLoopPrefs(backing)
            assertEquals(preset, reloaded.vadSensitivity)
        }
    }

    private class InMemorySharedPreferences : SharedPreferences {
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
