package dev.voxloop.android

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.ByteArrayInputStream
import java.io.IOException

class SharedContentResolverTest {

    @Test
    fun classifiesChromeUrlShareWithClipDataThumbnailAsTextOnly() {
        // Chrome / Firefox / YouTube URL shares set type="text/plain" + EXTRA_TEXT,
        // and put a 144x144 share-sheet preview thumbnail JPEG in clipData (no EXTRA_STREAM).
        assertEquals(
            IncomingShareKind.TEXT_ONLY,
            SharedContentResolver.classifyIncomingShare(
                intentType = "text/plain",
                hasExtraStream = false,
                hasClipDataUri = true,
                sharedText = "https://example.com",
            ),
        )
        assertEquals(
            IncomingShareKind.TEXT_ONLY,
            SharedContentResolver.classifyIncomingShare(
                intentType = "TEXT/PLAIN; charset=utf-8",
                hasExtraStream = false,
                hasClipDataUri = true,
                sharedText = "https://example.com/article",
            ),
        )
    }

    @Test
    fun classifiesExplicitFileAndCaptionAndClipDataFallbackShares() {
        // Gallery / PDF file share via EXTRA_STREAM without text.
        assertEquals(
            IncomingShareKind.FILE_ONLY,
            SharedContentResolver.classifyIncomingShare(
                intentType = "application/pdf",
                hasExtraStream = true,
                hasClipDataUri = false,
                sharedText = null,
            ),
        )
        // File + caption share via EXTRA_STREAM with EXTRA_TEXT.
        assertEquals(
            IncomingShareKind.FILE_AND_TEXT,
            SharedContentResolver.classifyIncomingShare(
                intentType = "image/jpeg",
                hasExtraStream = true,
                hasClipDataUri = true,
                sharedText = "Look at this",
            ),
        )
        // clipData-only image share (no EXTRA_STREAM, non-text/* MIME).
        assertEquals(
            IncomingShareKind.FILE_ONLY,
            SharedContentResolver.classifyIncomingShare(
                intentType = "image/png",
                hasExtraStream = false,
                hasClipDataUri = true,
                sharedText = null,
            ),
        )
        // clipData-only image share with text caption.
        assertEquals(
            IncomingShareKind.FILE_AND_TEXT,
            SharedContentResolver.classifyIncomingShare(
                intentType = "image/png",
                hasExtraStream = false,
                hasClipDataUri = true,
                sharedText = "Annotated capture",
            ),
        )
        // Explicit EXTRA_STREAM text file share still routes as file.
        assertEquals(
            IncomingShareKind.FILE_ONLY,
            SharedContentResolver.classifyIncomingShare(
                intentType = "text/plain",
                hasExtraStream = true,
                hasClipDataUri = true,
                sharedText = null,
            ),
        )
        // Plain text without intentType or URIs, and empty share.
        assertEquals(
            IncomingShareKind.TEXT_ONLY,
            SharedContentResolver.classifyIncomingShare(
                intentType = null,
                hasExtraStream = false,
                hasClipDataUri = false,
                sharedText = "Quick snippet",
            ),
        )
        assertEquals(
            IncomingShareKind.NONE,
            SharedContentResolver.classifyIncomingShare(
                intentType = "text/plain",
                hasExtraStream = false,
                hasClipDataUri = false,
                sharedText = "   ",
            ),
        )
    }

    @Test
    fun identifiesImageAttachmentsByMimeOrExtension() {
        assertTrue(SharedContentResolver.isImageAttachment("image/png", "shot.png"))
        assertTrue(SharedContentResolver.isImageAttachment("image/jpeg", "photo"))
        assertTrue(SharedContentResolver.isImageAttachment("IMAGE/HEIC; charset=binary", null))
        assertTrue(SharedContentResolver.isImageAttachment(null, "capture.webp"))
        assertTrue(SharedContentResolver.isImageAttachment("application/octet-stream", "IMG_001.HEIF"))
        assertTrue(SharedContentResolver.isImageAttachment("*/*", "screen.JPG"))

        // Vector SVGs and non-image files should be uploaded raw without raster bitmap re-encoding.
        assertFalse(SharedContentResolver.isImageAttachment("image/svg+xml", "diagram.svg"))
        assertFalse(SharedContentResolver.isImageAttachment("application/pdf", "report.pdf"))
        assertFalse(SharedContentResolver.isImageAttachment("video/mp4", "demo.mp4"))
        assertFalse(SharedContentResolver.isImageAttachment("text/markdown", "README.md"))
        assertFalse(SharedContentResolver.isImageAttachment("application/vnd.android.package-archive", "app.apk"))
        assertFalse(SharedContentResolver.isImageAttachment("text/plain", "looks_like.png"))
        assertFalse(SharedContentResolver.isImageAttachment("application/octet-stream", "archive.zip"))
    }

    @Test
    fun sanitizesSharedFilenamesAndStripsPathTraversal() {
        assertEquals("report.pdf", SharedContentResolver.sanitizeSharedFilename("report.pdf", "application/pdf"))
        assertEquals("passwd", SharedContentResolver.sanitizeSharedFilename("../../etc/passwd", null))
        assertEquals("installer.apk", SharedContentResolver.sanitizeSharedFilename("C:\\Users\\demo\\..\\installer.apk", "application/vnd.android.package-archive"))
        assertEquals("my_file 1.json", SharedContentResolver.sanitizeSharedFilename("  /tmp/my:file\u0000 1.json  ", "application/json"))
        assertEquals("hidden.png", SharedContentResolver.sanitizeSharedFilename("...hidden.png", "image/png"))

        // Pure traversal / blank names fall back to MIME-based defaults.
        assertEquals("shared.jpg", SharedContentResolver.sanitizeSharedFilename("../../..", "image/jpeg"))
        assertEquals("shared.pdf", SharedContentResolver.sanitizeSharedFilename("   ", "application/pdf"))
        assertEquals("shared.apk", SharedContentResolver.sanitizeSharedFilename(null, "application/vnd.android.package-archive"))
        assertEquals("shared.bin", SharedContentResolver.sanitizeSharedFilename("...", "application/octet-stream"))
        assertEquals("shared.bin", SharedContentResolver.sanitizeSharedFilename(null, null))
    }

    @Test
    fun clampsOverlongFilenamesWhileKeepingExtension() {
        val longName = "a".repeat(160) + ".tar.gz"
        val sanitized = SharedContentResolver.sanitizeSharedFilename(longName, "application/gzip")
        assertTrue(sanitized.length <= 120)
        assertTrue(sanitized.endsWith(".gz"))
    }

    @Test
    fun formatsSharedTextPrefixesAndHandlesBlankAndClamping() {
        assertNull(SharedContentResolver.formatSharedTextPrefix(null, null))
        assertNull(SharedContentResolver.formatSharedTextPrefix("   \n  ", "  "))

        assertEquals(
            "[Shared: https://example.com/article]",
            SharedContentResolver.formatSharedTextPrefix("  https://example.com/article  ", null),
        )
        assertEquals(
            "[Shared: Release Notes — https://example.com/v1]",
            SharedContentResolver.formatSharedTextPrefix("https://example.com/v1", "Release Notes"),
        )
        // Deduplicates when subject equals text.
        assertEquals(
            "[Shared: https://example.com/same]",
            SharedContentResolver.formatSharedTextPrefix("https://example.com/same", "https://example.com/same"),
        )
        // Subject only without EXTRA_TEXT body.
        assertEquals(
            "[Shared: Quick Note]",
            SharedContentResolver.formatSharedTextPrefix(null, "Quick Note"),
        )

        val longText = "x".repeat(SharedContentResolver.MAX_SHARED_TEXT_CHARS + 200)
        val formatted = SharedContentResolver.formatSharedTextPrefix(longText, null)!!
        assertTrue(formatted.startsWith("[Shared: "))
        assertTrue(formatted.endsWith("…]"))
        val inner = formatted.removePrefix("[Shared: ").removeSuffix("]")
        assertEquals(SharedContentResolver.MAX_SHARED_TEXT_CHARS, inner.length)
    }

    @Test
    fun prependsSharedTextPrefixCleanlyOntoSpokenBody() {
        assertEquals(
            "[Shared: https://example.com]\nSummarize this page",
            SharedContentResolver.prependSharedTextPrefix("[Shared: https://example.com]", "Summarize this page"),
        )
        assertEquals(
            "Summarize this page",
            SharedContentResolver.prependSharedTextPrefix(null, "Summarize this page"),
        )
        assertEquals(
            "[Shared: https://example.com]",
            SharedContentResolver.prependSharedTextPrefix("[Shared: https://example.com]", "  "),
        )
    }

    @Test
    fun detectsRawImageMagicBytesForPngJpegAndWebp() {
        val pngHeader = byteArrayOf(0x89.toByte(), 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A)
        val jpegHeader = byteArrayOf(0xFF.toByte(), 0xD8.toByte(), 0xFF.toByte(), 0xE0.toByte())
        val webpHeader = byteArrayOf(
            0x52, 0x49, 0x46, 0x46, // RIFF
            0x24, 0x00, 0x00, 0x00, // size
            0x57, 0x45, 0x42, 0x50, // WEBP
        )
        val pdfHeader = "%PDF-1.7".toByteArray()
        val zipHeader = byteArrayOf(0x50, 0x4B, 0x03, 0x04, 0x14, 0x00)

        assertEquals("image/png", ImageAttachmentEncoder.detectRawImageMime(pngHeader))
        assertEquals("image/jpeg", ImageAttachmentEncoder.detectRawImageMime(jpegHeader))
        assertEquals("image/webp", ImageAttachmentEncoder.detectRawImageMime(webpHeader))

        assertNull(ImageAttachmentEncoder.detectRawImageMime(pdfHeader))
        assertNull(ImageAttachmentEncoder.detectRawImageMime(zipHeader))
        assertNull(ImageAttachmentEncoder.detectRawImageMime(ByteArray(0)))
        assertNull(ImageAttachmentEncoder.detectRawImageMime(byteArrayOf(0x89.toByte(), 0x50)))
    }

    @Test
    fun enforcesBoundedStreamReadLimit() {
        val payload = ByteArray(1024) { (it % 127).toByte() }
        val readOk = ImageAttachmentEncoder.readStreamBounded(ByteArrayInputStream(payload), maxBytes = 1024)
        assertArrayEquals(payload, readOk)

        var threwTooLarge = false
        try {
            ImageAttachmentEncoder.readStreamBounded(ByteArrayInputStream(payload), maxBytes = 512)
        } catch (err: FileTooLargeException) {
            threwTooLarge = true
            assertTrue(err.message!!.contains("limit"))
        }
        assertTrue("Expected FileTooLargeException when stream exceeds cap", threwTooLarge)
    }

    @Test
    fun formatsFilenameImageExtensionAndShortErrorReason() {
        assertEquals("IMG_01.jpg", ImageAttachmentEncoder.filenameWithImageExtension("IMG_01.heic", "image/jpeg"))
        assertEquals("screenshot.png", ImageAttachmentEncoder.filenameWithImageExtension("screenshot.jpg", "image/png"))
        assertEquals("shared.webp", ImageAttachmentEncoder.filenameWithImageExtension(null, "image/webp"))

        assertEquals(
            "IOException: permission denied",
            ImageAttachmentEncoder.shortErrorReason(IOException("permission denied")),
        )
        assertEquals(
            "File exceeds 50 MB limit",
            ImageAttachmentEncoder.shortErrorReason(FileTooLargeException("File exceeds 50 MB limit")),
        )
    }
}
