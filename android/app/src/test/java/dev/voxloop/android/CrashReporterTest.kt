package dev.voxloop.android

import android.content.SharedPreferences
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class CrashReporterTest {

    @Test
    fun formatCrashReportIncludesHeaderExceptionTop15FramesAndCauseChainWithinCap() {
        val root = IllegalStateException("root cause failure").apply {
            stackTrace = Array(12) { idx ->
                StackTraceElement("dev.voxloop.android.RootClass", "rootStep$idx", "RootClass.kt", 10 + idx)
            }
        }
        val top = RuntimeException("top level boom", root).apply {
            stackTrace = Array(25) { idx ->
                StackTraceElement("dev.voxloop.android.TopClass", "step$idx", "TopClass.kt", 100 + idx)
            }
        }

        val report = CrashReporter.formatCrashReport(
            threadName = "voxloop-vad-recorder",
            throwable = top,
            appVersion = "0.3.23",
            versionCode = 53,
            sdkInt = 35,
            deviceModel = "Test Tablet",
            timestampMs = 1_700_000_000_000L,
        )

        assertTrue("Report length ${report.length} must stay within cap", report.length <= CrashReporter.MAX_REPORT_CHARS)
        assertTrue(report.contains("thread=voxloop-vad-recorder"))
        assertTrue(report.contains("v=0.3.23(53)"))
        assertTrue(report.contains("sdk=35"))
        assertTrue(report.contains("java.lang.RuntimeException: top level boom"))
        assertTrue(report.contains("TopClass.step0(TopClass.kt:100)"))
        assertTrue(report.contains("TopClass.step14(TopClass.kt:114)"))
        assertFalse("Frame 16 should be trimmed by 15-frame cap", report.contains("TopClass.step15"))
        assertTrue(report.contains("... 10 more"))
        assertTrue(report.contains("Caused by: java.lang.IllegalStateException: root cause failure"))
        assertTrue(report.contains("RootClass.rootStep0(RootClass.kt:10)"))
    }

    @Test
    fun formatCrashReportTruncatesHugeMessagesCleanlyToMaxChars() {
        val hugeMessage = "X".repeat(5_000)
        val err = RuntimeException(hugeMessage).apply {
            stackTrace = Array(20) { idx ->
                StackTraceElement(
                    "dev.voxloop.android.VeryLongClassNameForTestingTruncation$idx",
                    "veryLongMethodNameThatConsumesCharacters$idx",
                    "VeryLongSourceFileName$idx.kt",
                    1000 + idx,
                )
            }
        }

        val report = CrashReporter.formatCrashReport(
            threadName = "main",
            throwable = err,
            maxChars = 500,
        )
        assertTrue("Expected report <= 500 chars, got ${report.length}", report.length <= 500)
        assertTrue("Expected ellipsis on truncated report", report.endsWith("..."))
    }

    @Test
    fun persistUsesSynchronousCommitAndClearIfMatchesGuardsAgainstNewerReport() {
        val backing = TrackingSharedPreferences()
        assertNull(CrashReporter.peekPendingReport(backing))

        val first = "ts=1 thread=main\njava.lang.RuntimeException: first"
        assertTrue(CrashReporter.persistPendingReport(backing, first))
        assertEquals(1, backing.commitCount)
        assertEquals(first, CrashReporter.peekPendingReport(backing))

        // Clearing with a stale/mismatched report must not wipe the current pending report.
        CrashReporter.clearPendingReportIfMatches(backing, "different report")
        assertEquals(first, CrashReporter.peekPendingReport(backing))

        // Clearing with the exact uploaded report removes it cleanly.
        CrashReporter.clearPendingReportIfMatches(backing, first)
        assertNull(CrashReporter.peekPendingReport(backing))
        assertNotNull(backing)
    }

    private class TrackingSharedPreferences : SharedPreferences {
        private val data = LinkedHashMap<String, Any?>()
        var commitCount = 0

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
                commitCount += 1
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
