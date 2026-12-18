package dev.voxloop.android

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.util.Log

enum class OpenUrlLaunchMode {
    DIRECT_FOREGROUND,
    TRAMPOLINE_BACKGROUND,
    NOTIFICATION_ONLY,
}

data class OpenUrlLaunchDecision(
    val mode: OpenUrlLaunchMode,
    val missingOverlayHint: Boolean,
)

/**
 * Pure policy deciding how an incoming `open_url` SSE event should be launched on Android.
 */
object OpenUrlLaunchPolicy {
    fun decide(
        url: String?,
        allowRemoteOpen: Boolean,
        isAppInForeground: Boolean,
        canDrawOverlays: Boolean,
    ): OpenUrlLaunchDecision? {
        if (!UrlValidator.isSafeHttpUrl(url)) return null
        if (!allowRemoteOpen) {
            return OpenUrlLaunchDecision(
                mode = OpenUrlLaunchMode.NOTIFICATION_ONLY,
                missingOverlayHint = false,
            )
        }
        return when {
            isAppInForeground -> OpenUrlLaunchDecision(
                mode = OpenUrlLaunchMode.DIRECT_FOREGROUND,
                missingOverlayHint = false,
            )
            canDrawOverlays -> OpenUrlLaunchDecision(
                mode = OpenUrlLaunchMode.TRAMPOLINE_BACKGROUND,
                missingOverlayHint = false,
            )
            else -> OpenUrlLaunchDecision(
                mode = OpenUrlLaunchMode.NOTIFICATION_ONLY,
                missingOverlayHint = true,
            )
        }
    }

    fun buildNotificationBigText(url: String, missingOverlayHint: Boolean): String {
        return if (missingOverlayHint) {
            "$url\nTap to open · Enable 'Display over other apps' in VoxLoop Settings for auto-open"
        } else {
            url
        }
    }
}

/**
 * Translucent internal trampoline Activity that briefly comes to the foreground when
 * `VoxLoopForegroundService` handles an `open_url` event while the app is minimized,
 * delegates to the user's external browser from `onResume()` (so Android 14/15 and
 * browsers observe a RESUMED foreground caller), and finishes shortly thereafter.
 */
class OpenUrlTrampolineActivity : Activity() {

    private val mainHandler = Handler(Looper.getMainLooper())
    private var pendingUrl: String = ""
    private var pendingLabel: String = ""
    private var launched: Boolean = false

    private val finishRunnable = Runnable {
        if (!isFinishing && !isDestroyed) {
            finish()
            suppressTransitionAnimation()
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        suppressTransitionAnimation()

        if (!loadTargetFromIntent(intent)) {
            Log.w(TAG, "Rejected unsafe or missing URL in OpenUrlTrampolineActivity")
            finish()
            suppressTransitionAnimation()
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        mainHandler.removeCallbacks(finishRunnable)
        if (!loadTargetFromIntent(intent)) {
            Log.w(TAG, "Rejected unsafe or missing URL in OpenUrlTrampolineActivity.onNewIntent")
            finish()
            suppressTransitionAnimation()
        }
    }

    override fun onResume() {
        super.onResume()
        if (launched) return

        val url = pendingUrl
        if (!UrlValidator.isSafeHttpUrl(url)) {
            Log.w(TAG, "Rejected unsafe or missing URL in OpenUrlTrampolineActivity.onResume")
            finish()
            suppressTransitionAnimation()
            return
        }

        launched = true
        val browserIntent = Intent(Intent.ACTION_VIEW, Uri.parse(url)).apply {
            addCategory(Intent.CATEGORY_BROWSABLE)
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        try {
            Log.d(TAG, "Launching external browser from trampoline label=$pendingLabel url=$url")
            startActivity(browserIntent)
        } catch (err: Exception) {
            Log.w(TAG, "Failed to launch external browser from trampoline for $url", err)
        }

        mainHandler.removeCallbacks(finishRunnable)
        mainHandler.postDelayed(finishRunnable, FINISH_DELAY_MS)
    }

    override fun onDestroy() {
        mainHandler.removeCallbacks(finishRunnable)
        super.onDestroy()
    }

    private fun loadTargetFromIntent(targetIntent: Intent?): Boolean {
        val url = targetIntent?.getStringExtra(EXTRA_URL)?.trim().orEmpty()
        val label = targetIntent?.getStringExtra(EXTRA_LABEL)?.trim().orEmpty()
        if (!UrlValidator.isSafeHttpUrl(url)) {
            pendingUrl = ""
            pendingLabel = ""
            return false
        }
        pendingUrl = url
        pendingLabel = label
        launched = false
        return true
    }

    @Suppress("DEPRECATION")
    private fun suppressTransitionAnimation() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            overrideActivityTransition(OVERRIDE_TRANSITION_OPEN, 0, 0)
            overrideActivityTransition(OVERRIDE_TRANSITION_CLOSE, 0, 0)
        } else {
            overridePendingTransition(0, 0)
        }
    }

    companion object {
        private const val TAG = "OpenUrlTrampoline"
        private const val FINISH_DELAY_MS = 180L
        const val EXTRA_URL = "dev.voxloop.android.extra.OPEN_URL"
        const val EXTRA_LABEL = "dev.voxloop.android.extra.OPEN_LABEL"

        fun createIntent(context: Context, url: String, label: String): Intent {
            return Intent(context, OpenUrlTrampolineActivity::class.java).apply {
                putExtra(EXTRA_URL, url)
                putExtra(EXTRA_LABEL, label)
                addFlags(
                    Intent.FLAG_ACTIVITY_NEW_TASK or
                        Intent.FLAG_ACTIVITY_NO_ANIMATION or
                        Intent.FLAG_ACTIVITY_EXCLUDE_FROM_RECENTS,
                )
            }
        }
    }
}
