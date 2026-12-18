package dev.voxloop.android

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class RecentScreenshotPolicyTest {

    @Test
    fun acceptsSupportedImageTypesAndExtensions() {
        assertTrue(RecentScreenshotPolicy.isSupportedImage("image/png", "Screenshot_2026-12-17.png"))
        assertTrue(RecentScreenshotPolicy.isSupportedImage("image/jpeg", "Screenshot_2026-12-17.jpg"))
        assertTrue(RecentScreenshotPolicy.isSupportedImage("image/webp", "capture.webp"))
        assertTrue(RecentScreenshotPolicy.isSupportedImage("IMAGE/PNG", "IMG_001.PNG"))
        assertTrue(RecentScreenshotPolicy.isSupportedImage(null, "Screenshot_01.JPEG"))
        assertTrue(RecentScreenshotPolicy.isSupportedImage("application/octet-stream", "shot.webp"))
    }

    @Test
    fun ignoresHiddenPendingDirectoriesAndNonImages() {
        assertFalse(RecentScreenshotPolicy.isSupportedImage("image/png", ".pending-1734469200-Screenshot.png"))
        assertFalse(RecentScreenshotPolicy.isSupportedImage("image/jpeg", ".trashed-123-shot.jpg"))
        assertFalse(RecentScreenshotPolicy.isSupportedImage("image/png", ".hidden.png"))
        assertFalse(RecentScreenshotPolicy.isSupportedImage("vnd.android.document/directory", "Subfolder.png"))
        assertFalse(RecentScreenshotPolicy.isSupportedImage("video/mp4", "Screenrecorder.mp4"))
        assertFalse(RecentScreenshotPolicy.isSupportedImage("text/plain", "notes.txt"))
        assertFalse(RecentScreenshotPolicy.isSupportedImage("image/gif", "anim.gif"))
        assertFalse(RecentScreenshotPolicy.isSupportedImage(null, "notes.pdf"))
        assertFalse(RecentScreenshotPolicy.isSupportedImage(null, null))
    }

    @Test
    fun selectsNewestSupportedImageWithinFiveMinutesAndIgnoresStaleOrUnsupported() {
        val nowMs = 1_797_541_500_000L
        val fiveMinMs = RecentScreenshotPolicy.DEFAULT_MAX_AGE_MS

        assertNull(RecentScreenshotPolicy.selectLatestDocumentId(emptyList(), nowMs, fiveMinMs))

        val candidates = listOf(
            // Newer, but it's a pending temp file -> must be ignored
            TreeImageCandidate(
                documentId = "primary:DCIM/Screenshots/.pending-999.png",
                displayName = ".pending-999.png",
                mimeType = "image/png",
                lastModifiedMs = nowMs - 1_000L,
            ),
            // Newer, but it's a video -> must be ignored
            TreeImageCandidate(
                documentId = "primary:DCIM/Screenshots/clip.mp4",
                displayName = "clip.mp4",
                mimeType = "video/mp4",
                lastModifiedMs = nowMs - 2_000L,
            ),
            // Older valid screenshot (2 minutes ago)
            TreeImageCandidate(
                documentId = "primary:DCIM/Screenshots/Screenshot_older.png",
                displayName = "Screenshot_older.png",
                mimeType = "image/png",
                lastModifiedMs = nowMs - 120_000L,
            ),
            // Newest valid screenshot (15 seconds ago, listed out-of-order as SAF returns)
            TreeImageCandidate(
                documentId = "primary:DCIM/Screenshots/Screenshot_newest.jpg",
                displayName = "Screenshot_newest.jpg",
                mimeType = "image/jpeg",
                lastModifiedMs = nowMs - 15_000L,
            ),
            // Boundary valid screenshot (exactly 5 minutes ago)
            TreeImageCandidate(
                documentId = "primary:DCIM/Screenshots/Screenshot_boundary.webp",
                displayName = "Screenshot_boundary.webp",
                mimeType = "image/webp",
                lastModifiedMs = nowMs - fiveMinMs,
            ),
        )

        assertEquals(
            "primary:DCIM/Screenshots/Screenshot_newest.jpg",
            RecentScreenshotPolicy.selectLatestDocumentId(candidates, nowMs, fiveMinMs),
        )
    }

    @Test
    fun rejectsImagesOlderThanMaxAgeAndZeroTimestamps() {
        val nowMs = 1_797_541_500_000L
        val fiveMinMs = RecentScreenshotPolicy.DEFAULT_MAX_AGE_MS

        val staleOnly = listOf(
            TreeImageCandidate(
                documentId = "primary:Pictures/Screenshots/old.png",
                displayName = "old.png",
                mimeType = "image/png",
                lastModifiedMs = nowMs - fiveMinMs - 1_000L,
            ),
            TreeImageCandidate(
                documentId = "primary:Pictures/Screenshots/zero.png",
                displayName = "zero.png",
                mimeType = "image/png",
                lastModifiedMs = 0L,
            ),
        )
        assertNull(RecentScreenshotPolicy.selectLatestDocumentId(staleOnly, nowMs, fiveMinMs))

        val exactBoundary = listOf(
            TreeImageCandidate(
                documentId = "primary:Pictures/Screenshots/edge.png",
                displayName = "edge.png",
                mimeType = "image/png",
                lastModifiedMs = nowMs - fiveMinMs,
            ),
        )
        assertEquals(
            "primary:Pictures/Screenshots/edge.png",
            RecentScreenshotPolicy.selectLatestDocumentId(exactBoundary, nowMs, fiveMinMs),
        )
    }

    @Test
    fun choosesOemSpecificInitialFolderHintDocId() {
        assertEquals(
            "primary:DCIM/Screenshots",
            RecentScreenshotPolicy.preferredInitialFolderDocId("Xiaomi", "POCO"),
        )
        assertEquals(
            "primary:DCIM/Screenshots",
            RecentScreenshotPolicy.preferredInitialFolderDocId("Xiaomi", "Redmi"),
        )
        assertEquals(
            "primary:Pictures/Screenshots",
            RecentScreenshotPolicy.preferredInitialFolderDocId("Google", "google"),
        )
        assertEquals(
            "primary:Pictures/Screenshots",
            RecentScreenshotPolicy.preferredInitialFolderDocId("samsung", "samsung"),
        )
    }
}
