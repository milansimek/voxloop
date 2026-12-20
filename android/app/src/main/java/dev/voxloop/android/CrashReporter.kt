package dev.voxloop.android

import android.content.Context
import android.content.SharedPreferences
import android.os.Build
import java.time.Instant
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Lightweight uncaught-exception persistence and formatting helper.
 *
 * Installs a single chained [Thread.UncaughtExceptionHandler] per process that formats a compact
 * stack trace, flushes it synchronously via [SharedPreferences.Editor.commit], and then delegates
 * to the previous/system handler so the process terminates normally.
 */
object CrashReporter {
    const val PREFS_NAME = "voxloop_crash_reporter"
    const val KEY_PENDING_CRASH = "pending_crash_report"
    const val MAX_REPORT_CHARS = 2800
    const val MAX_STACK_FRAMES = 15
    const val MAX_CAUSE_STACK_FRAMES = 6
    private const val MAX_CAUSE_DEPTH = 2

    private val installed = AtomicBoolean(false)

    fun install(context: Context) {
        if (!installed.compareAndSet(false, true)) return
        val appContext = context.applicationContext
        val prefs = appContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        val previousHandler = Thread.getDefaultUncaughtExceptionHandler()
        val deviceModel = buildDeviceModel(Build.MANUFACTURER, Build.MODEL)

        Thread.setDefaultUncaughtExceptionHandler { thread, throwable ->
            try {
                val report = formatCrashReport(
                    threadName = thread.name,
                    throwable = throwable,
                    appVersion = BuildConfig.VERSION_NAME,
                    versionCode = BuildConfig.VERSION_CODE,
                    sdkInt = Build.VERSION.SDK_INT,
                    deviceModel = deviceModel,
                )
                persistPendingReport(prefs, report)
            } catch (_: Throwable) {
                // Never interfere with the original crash handler.
            } finally {
                previousHandler?.uncaughtException(thread, throwable)
            }
        }
    }

    fun peekPendingReport(context: Context): String? {
        val prefs = context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        return peekPendingReport(prefs)
    }

    fun clearPendingReportIfMatches(context: Context, expectedReport: String) {
        val prefs = context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        clearPendingReportIfMatches(prefs, expectedReport)
    }

    internal fun persistPendingReport(prefs: SharedPreferences, report: String): Boolean {
        val trimmed = report.trim().take(MAX_REPORT_CHARS)
        if (trimmed.isEmpty()) return false
        return prefs.edit().putString(KEY_PENDING_CRASH, trimmed).commit()
    }

    internal fun peekPendingReport(prefs: SharedPreferences): String? {
        return prefs.getString(KEY_PENDING_CRASH, null)?.trim()?.takeIf { it.isNotEmpty() }
    }

    internal fun clearPendingReportIfMatches(prefs: SharedPreferences, expectedReport: String) {
        val current = peekPendingReport(prefs) ?: return
        if (current == expectedReport.trim()) {
            prefs.edit().remove(KEY_PENDING_CRASH).apply()
        }
    }

    internal fun formatCrashReport(
        threadName: String?,
        throwable: Throwable,
        appVersion: String = "",
        versionCode: Int = 0,
        sdkInt: Int = 0,
        deviceModel: String = "",
        timestampMs: Long = System.currentTimeMillis(),
        maxChars: Int = MAX_REPORT_CHARS,
        maxFrames: Int = MAX_STACK_FRAMES,
    ): String {
        val limit = maxChars.coerceAtLeast(64)
        val frameLimit = maxFrames.coerceAtLeast(1)
        val sb = StringBuilder(limit.coerceAtMost(MAX_REPORT_CHARS))

        val ts = runCatching { Instant.ofEpochMilli(timestampMs).toString() }
            .getOrDefault(timestampMs.toString())
        sb.append("ts=").append(ts)
        if (appVersion.isNotBlank() || versionCode > 0) {
            sb.append(" v=").append(appVersion.ifBlank { "?" })
            if (versionCode > 0) {
                sb.append('(').append(versionCode).append(')')
            }
        }
        if (sdkInt > 0) {
            sb.append(" sdk=").append(sdkInt)
        }
        if (deviceModel.isNotBlank()) {
            sb.append(" dev=").append(deviceModel.trim().take(48))
        }
        sb.append(" thread=").append(threadName?.trim().orEmpty().ifEmpty { "unknown" })
        sb.append('\n')

        appendThrowable(sb, throwable, prefix = "", frameLimit = frameLimit)

        val seen = HashSet<Throwable>(4).apply { add(throwable) }
        var cause = throwable.cause
        var depth = 0
        while (cause != null && depth < MAX_CAUSE_DEPTH && seen.add(cause)) {
            appendThrowable(
                sb,
                cause,
                prefix = "Caused by: ",
                frameLimit = MAX_CAUSE_STACK_FRAMES.coerceAtMost(frameLimit),
            )
            cause = cause.cause
            depth += 1
        }

        val raw = sb.toString().trimEnd()
        return if (raw.length <= limit) {
            raw
        } else {
            raw.substring(0, limit - 3).trimEnd() + "..."
        }
    }

    private fun appendThrowable(
        sb: StringBuilder,
        throwable: Throwable,
        prefix: String,
        frameLimit: Int,
    ) {
        val className = throwable.javaClass.name
        val message = throwable.message?.replace('\n', ' ')?.trim().orEmpty()
        sb.append(prefix).append(className)
        if (message.isNotEmpty()) {
            sb.append(": ").append(message.take(240))
        }
        sb.append('\n')

        val frames = throwable.stackTrace ?: emptyArray()
        val count = frames.size.coerceAtMost(frameLimit)
        for (i in 0 until count) {
            sb.append("  at ").append(frames[i].toString()).append('\n')
        }
        if (frames.size > count) {
            sb.append("  ... ").append(frames.size - count).append(" more\n")
        }
    }

    private fun buildDeviceModel(manufacturer: String?, model: String?): String {
        val mfg = manufacturer?.trim().orEmpty()
        val mdl = model?.trim().orEmpty()
        return when {
            mdl.isEmpty() -> mfg
            mfg.isEmpty() || mdl.startsWith(mfg, ignoreCase = true) -> mdl
            else -> "$mfg $mdl"
        }.take(48)
    }
}
