package dev.voxloop.android

import android.content.Context
import android.net.Uri
import android.provider.OpenableColumns
import java.util.Locale

/**
 * Resolved shared file payload ready for multipart upload to `/api/v1/voice/attachments`.
 */
data class SharedFilePayload(
    val bytes: ByteArray,
    val filename: String,
    val mime: String,
) {
    override fun equals(other: Any?): Boolean {
        if (this === other) return true
        if (other !is SharedFilePayload) return false
        return bytes.contentEquals(other.bytes) &&
            filename == other.filename &&
            mime == other.mime
    }

    override fun hashCode(): Int {
        var result = bytes.contentHashCode()
        result = 31 * result + filename.hashCode()
        result = 31 * result + mime.hashCode()
        return result
    }
}

/**
 * Classification of an incoming `ACTION_SEND` intent payload.
 */
enum class IncomingShareKind {
    TEXT_ONLY,
    FILE_ONLY,
    FILE_AND_TEXT,
    NONE,
}

/**
 * Pure Kotlin helpers plus Android ContentResolver reader for universal Share-to-Record
 * (`ACTION_SEND` for any file up to 50 MiB, plus `EXTRA_TEXT` URLs/snippets).
 */
object SharedContentResolver {

    const val MAX_SHARED_FILE_BYTES = ImageAttachmentEncoder.MAX_RAW_READ_BYTES
    const val MAX_SHARED_TEXT_CHARS = 1500
    private const val MAX_FILENAME_CHARS = 120

    private val IMAGE_EXTENSIONS = arrayOf(".png", ".jpg", ".jpeg", ".webp", ".heic", ".heif")

    fun classifyIncomingShare(
        intentType: String?,
        hasExtraStream: Boolean,
        hasClipDataUri: Boolean,
        sharedText: String?,
    ): IncomingShareKind {
        val mime = normalizeMime(intentType)
        val hasText = !sharedText.isNullOrBlank()

        // Rule 1: Chrome / Firefox / YouTube / Twitter URL & text shares.
        // Ignore clipData URI (e.g. Chrome's 144x144 share-sheet preview thumbnail JPEG)
        // when intentType is text/* with no explicit EXTRA_STREAM and non-blank sharedText.
        if (mime.startsWith("text/") && !hasExtraStream && hasText) {
            return IncomingShareKind.TEXT_ONLY
        }

        // Rule 2: Explicit EXTRA_STREAM file share, optionally paired with a text caption/link.
        if (hasExtraStream) {
            return if (hasText) IncomingShareKind.FILE_AND_TEXT else IncomingShareKind.FILE_ONLY
        }

        // Rule 3: Fallback clipData URI when not text/* (apps that share a file solely via clipData).
        if (hasClipDataUri) {
            return if (hasText) IncomingShareKind.FILE_AND_TEXT else IncomingShareKind.FILE_ONLY
        }

        // Rule 4: Plain text without any file URI, or nothing shareable.
        return if (hasText) IncomingShareKind.TEXT_ONLY else IncomingShareKind.NONE
    }

    fun isImageAttachment(mime: String?, filename: String?): Boolean {
        val cleanMime = normalizeMime(mime)
        if (cleanMime.startsWith("image/")) {
            // Keep vector SVGs as raw files rather than attempting raster bitmap decode.
            return cleanMime != "image/svg+xml"
        }
        if (cleanMime.isNotEmpty() &&
            cleanMime != "application/octet-stream" &&
            cleanMime != "*/*"
        ) {
            return false
        }
        val lowerName = filename?.trim()?.lowercase(Locale.ROOT).orEmpty()
        return IMAGE_EXTENSIONS.any { ext -> lowerName.endsWith(ext) }
    }

    fun sanitizeSharedFilename(raw: String?, fallbackMime: String?): String {
        val rawStr = raw?.trim().orEmpty()
        if (rawStr.isNotEmpty()) {
            // Strip any Unix or Windows directory path components to defeat path traversal.
            val slashIdx = maxOf(rawStr.lastIndexOf('/'), rawStr.lastIndexOf('\\'))
            var candidate = if (slashIdx >= 0) rawStr.substring(slashIdx + 1) else rawStr

            // Remove control chars and replace unsafe filename characters with '_'.
            val sb = StringBuilder(candidate.length)
            for (ch in candidate) {
                if (ch.code < 0x20 || ch.code == 0x7F) continue
                if (ch.isLetterOrDigit() || ch == '.' || ch == '_' || ch == '-' || ch == ' ') {
                    sb.append(ch)
                } else {
                    sb.append('_')
                }
            }
            candidate = sb.toString()
                .replace(Regex("\\.{2,}"), ".")
                .trim()
                .trimStart('.')
                .trim()

            if (candidate.isNotEmpty() && candidate.any { it.isLetterOrDigit() }) {
                return clampFilenameLength(candidate)
            }
        }
        return fallbackFilenameForMime(fallbackMime)
    }

    fun formatSharedTextPrefix(sharedText: String?, sharedSubject: String?): String? {
        val text = sharedText?.replace("\r\n", "\n")?.trim().orEmpty()
        val subject = sharedSubject?.replace("\r\n", "\n")?.trim().orEmpty()
        if (text.isEmpty() && subject.isEmpty()) return null

        val combined = when {
            subject.isNotEmpty() && text.isNotEmpty() -> {
                if (text.equals(subject, ignoreCase = true)) {
                    text
                } else {
                    "$subject — $text"
                }
            }
            text.isNotEmpty() -> text
            else -> subject
        }

        val clamped = if (combined.length > MAX_SHARED_TEXT_CHARS) {
            combined.take(MAX_SHARED_TEXT_CHARS - 1).trimEnd() + "…"
        } else {
            combined
        }
        return "[Shared: $clamped]"
    }

    fun prependSharedTextPrefix(prefix: String?, body: String): String {
        val cleanPrefix = prefix?.trim().orEmpty()
        val cleanBody = body.trim()
        if (cleanPrefix.isEmpty()) return cleanBody
        if (cleanBody.isEmpty()) return cleanPrefix
        return "$cleanPrefix\n$cleanBody"
    }

    /**
     * Quickly resolves a human-friendly sanitized filename for UI feedback before reading file bytes.
     */
    fun resolveDisplayFilename(context: Context, uri: Uri, intentMime: String?): String {
        val meta = queryUriMetadata(context, uri)
        val resolvedMime = resolveMime(context, uri, intentMime, meta.displayName)
        return sanitizeSharedFilename(meta.displayName ?: uri.lastPathSegment, resolvedMime)
    }

    /**
     * Reads any shared `content://` or SAF URI into a [SharedFilePayload] up to 50 MiB.
     * Images are downscaled/re-encoded via [ImageAttachmentEncoder.encodeImageUri];
     * all other file types (PDF, video, HTML, MD, JSON, ZIP, APK, installers, etc.)
     * are streamed raw with a hard 50 MiB OOM-safe cap.
     */
    fun readSharedFilePayload(
        context: Context,
        uri: Uri,
        intentMime: String?,
    ): Result<SharedFilePayload> {
        val meta = queryUriMetadata(context, uri)
        val resolvedMime = resolveMime(context, uri, intentMime, meta.displayName)
        val safeFilename = sanitizeSharedFilename(meta.displayName ?: uri.lastPathSegment, resolvedMime)

        if (meta.sizeBytes != null && meta.sizeBytes > MAX_SHARED_FILE_BYTES) {
            return Result.failure(FileTooLargeException("File exceeds 50 MB limit"))
        }

        if (isImageAttachment(resolvedMime, safeFilename)) {
            return ImageAttachmentEncoder.encodeImageUri(
                context = context,
                uri = uri,
                filenameHint = safeFilename,
                maxDimPx = ImageAttachmentEncoder.DEFAULT_MAX_DIM_PX,
                jpegQuality = ImageAttachmentEncoder.DEFAULT_JPEG_QUALITY,
            ).map { encoded ->
                SharedFilePayload(
                    bytes = encoded.bytes,
                    filename = encoded.filename,
                    mime = encoded.mime,
                )
            }
        }

        return ImageAttachmentEncoder.readUriBytesWithRetry(
            context = context,
            uri = uri,
            maxBytes = MAX_SHARED_FILE_BYTES,
        ).map { bytes ->
            SharedFilePayload(
                bytes = bytes,
                filename = safeFilename,
                mime = resolvedMime,
            )
        }
    }

    private data class UriMetadata(
        val displayName: String?,
        val sizeBytes: Long?,
    )

    private fun queryUriMetadata(context: Context, uri: Uri): UriMetadata {
        var displayName: String? = null
        var sizeBytes: Long? = null
        runCatching {
            val projection = arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE)
            context.contentResolver.query(uri, projection, null, null, null)?.use { cursor ->
                if (cursor.moveToFirst()) {
                    val nameCol = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                    val sizeCol = cursor.getColumnIndex(OpenableColumns.SIZE)
                    if (nameCol >= 0 && !cursor.isNull(nameCol)) {
                        displayName = cursor.getString(nameCol)
                    }
                    if (sizeCol >= 0 && !cursor.isNull(sizeCol)) {
                        val size = cursor.getLong(sizeCol)
                        if (size >= 0L) sizeBytes = size
                    }
                }
            }
        }
        return UriMetadata(displayName = displayName, sizeBytes = sizeBytes)
    }

    private fun resolveMime(
        context: Context,
        uri: Uri,
        intentMime: String?,
        displayName: String?,
    ): String {
        val resolverMime = runCatching { context.contentResolver.getType(uri) }
            .getOrNull()
            ?.let(::normalizeMime)
            ?.takeIf { it.isNotEmpty() && it != "*/*" }
        val cleanIntentMime = normalizeMime(intentMime)
            .takeIf { it.isNotEmpty() && it != "*/*" }
        val guessedFromName = guessMimeFromFilename(displayName ?: uri.lastPathSegment)

        return resolverMime?.takeIf { it != "application/octet-stream" }
            ?: cleanIntentMime?.takeIf { it != "application/octet-stream" }
            ?: guessedFromName
            ?: resolverMime
            ?: cleanIntentMime
            ?: "application/octet-stream"
    }

    internal fun normalizeMime(mime: String?): String {
        return mime?.trim()?.substringBefore(';')?.trim()?.lowercase(Locale.ROOT).orEmpty()
    }

    internal fun guessMimeFromFilename(filename: String?): String? {
        val lower = filename?.trim()?.lowercase(Locale.ROOT).orEmpty()
        if (lower.isEmpty()) return null
        return when {
            lower.endsWith(".jpg") || lower.endsWith(".jpeg") -> "image/jpeg"
            lower.endsWith(".png") -> "image/png"
            lower.endsWith(".webp") -> "image/webp"
            lower.endsWith(".heic") -> "image/heic"
            lower.endsWith(".heif") -> "image/heif"
            lower.endsWith(".gif") -> "image/gif"
            lower.endsWith(".svg") -> "image/svg+xml"
            lower.endsWith(".pdf") -> "application/pdf"
            lower.endsWith(".mp4") -> "video/mp4"
            lower.endsWith(".webm") -> "video/webm"
            lower.endsWith(".mov") -> "video/quicktime"
            lower.endsWith(".mkv") -> "video/x-matroska"
            lower.endsWith(".html") || lower.endsWith(".htm") -> "text/html"
            lower.endsWith(".md") || lower.endsWith(".markdown") -> "text/markdown"
            lower.endsWith(".txt") || lower.endsWith(".log") -> "text/plain"
            lower.endsWith(".json") -> "application/json"
            lower.endsWith(".csv") -> "text/csv"
            lower.endsWith(".xml") -> "application/xml"
            lower.endsWith(".zip") -> "application/zip"
            lower.endsWith(".tar.gz") || lower.endsWith(".tgz") -> "application/gzip"
            lower.endsWith(".gz") -> "application/gzip"
            lower.endsWith(".apk") -> "application/vnd.android.package-archive"
            lower.endsWith(".deb") -> "application/vnd.debian.binary-package"
            lower.endsWith(".exe") -> "application/vnd.microsoft.portable-executable"
            else -> null
        }
    }

    private fun fallbackFilenameForMime(fallbackMime: String?): String {
        return when (normalizeMime(fallbackMime)) {
            "image/jpeg", "image/jpg", "image/heic", "image/heif" -> "shared.jpg"
            "image/png" -> "shared.png"
            "image/webp" -> "shared.webp"
            "image/gif" -> "shared.gif"
            "image/svg+xml" -> "shared.svg"
            "application/pdf" -> "shared.pdf"
            "video/mp4" -> "shared.mp4"
            "video/webm" -> "shared.webm"
            "video/quicktime" -> "shared.mov"
            "text/html" -> "shared.html"
            "text/markdown", "text/x-markdown" -> "shared.md"
            "text/plain" -> "shared.txt"
            "application/json" -> "shared.json"
            "application/zip", "application/x-zip-compressed" -> "shared.zip"
            "application/vnd.android.package-archive" -> "shared.apk"
            else -> "shared.bin"
        }
    }

    private fun clampFilenameLength(name: String): String {
        if (name.length <= MAX_FILENAME_CHARS) return name
        val dotIdx = name.lastIndexOf('.')
        if (dotIdx > 0 && name.length - dotIdx <= 12) {
            val ext = name.substring(dotIdx)
            val stemMax = (MAX_FILENAME_CHARS - ext.length).coerceAtLeast(1)
            return name.substring(0, stemMax).trimEnd() + ext
        }
        return name.take(MAX_FILENAME_CHARS).trimEnd()
    }
}
