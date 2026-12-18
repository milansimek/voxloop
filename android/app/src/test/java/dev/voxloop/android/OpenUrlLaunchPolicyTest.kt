package dev.voxloop.android

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class OpenUrlLaunchPolicyTest {

    @Test
    fun rejectsUnsafeOrMissingUrls() {
        val unsafeUrls = listOf(
            null,
            "",
            "   ",
            "javascript:alert(1)",
            "file:///etc/passwd",
            "intent://example.com#Intent;scheme=https;end",
            "https://example.com/path with space",
            "https://",
        )
        for (url in unsafeUrls) {
            assertNull(
                "Expected unsafe URL to be rejected: $url",
                OpenUrlLaunchPolicy.decide(
                    url = url,
                    allowRemoteOpen = true,
                    isAppInForeground = true,
                    canDrawOverlays = true,
                ),
            )
        }
    }

    @Test
    fun launchesDirectlyWhenAppIsInForeground() {
        val decision = OpenUrlLaunchPolicy.decide(
            url = "https://example.com/docs",
            allowRemoteOpen = true,
            isAppInForeground = true,
            canDrawOverlays = false,
        )
        assertEquals(
            OpenUrlLaunchDecision(
                mode = OpenUrlLaunchMode.DIRECT_FOREGROUND,
                missingOverlayHint = false,
            ),
            decision,
        )
    }

    @Test
    fun launchesViaTrampolineWhenBackgroundedWithOverlayPermission() {
        val decision = OpenUrlLaunchPolicy.decide(
            url = "http://localhost:8080/preview",
            allowRemoteOpen = true,
            isAppInForeground = false,
            canDrawOverlays = true,
        )
        assertEquals(
            OpenUrlLaunchDecision(
                mode = OpenUrlLaunchMode.TRAMPOLINE_BACKGROUND,
                missingOverlayHint = false,
            ),
            decision,
        )
    }

    @Test
    fun fallsBackToNotificationWithOverlayHintWhenBackgroundedWithoutOverlayPermission() {
        val decision = OpenUrlLaunchPolicy.decide(
            url = "https://example.com/report",
            allowRemoteOpen = true,
            isAppInForeground = false,
            canDrawOverlays = false,
        )
        assertEquals(
            OpenUrlLaunchDecision(
                mode = OpenUrlLaunchMode.NOTIFICATION_ONLY,
                missingOverlayHint = true,
            ),
            decision,
        )
    }

    @Test
    fun fallsBackToNotificationWithoutOverlayHintWhenRemoteOpenDisabled() {
        val decision = OpenUrlLaunchPolicy.decide(
            url = "https://example.com/report",
            allowRemoteOpen = false,
            isAppInForeground = true,
            canDrawOverlays = true,
        )
        assertEquals(
            OpenUrlLaunchDecision(
                mode = OpenUrlLaunchMode.NOTIFICATION_ONLY,
                missingOverlayHint = false,
            ),
            decision,
        )
    }

    @Test
    fun buildsNotificationBigTextWithOptionalOverlayHint() {
        val url = "https://example.com/dashboard"
        assertEquals(url, OpenUrlLaunchPolicy.buildNotificationBigText(url, missingOverlayHint = false))

        val hinted = OpenUrlLaunchPolicy.buildNotificationBigText(url, missingOverlayHint = true)
        assertTrue(hinted.startsWith("$url\n"))
        assertTrue(hinted.contains("Display over other apps"))
        assertFalse(hinted.contains("null"))
    }
}
