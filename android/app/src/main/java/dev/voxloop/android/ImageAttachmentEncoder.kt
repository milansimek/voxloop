package dev.voxloop.android

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.ImageDecoder
import android.net.Uri
import android.os.Build
import android.util.Log
import java.io.ByteArrayOutputStream
import java.io.FileInputStream
import java.io.IOException
import java.io.InputStream
import java.nio.ByteBuffer
import kotlin.math.max
import kotlin.math.roundToInt

/**
 * Result of encoding or passing through an image attachment ready for multipart upload.
 */
data class EncodedAttachment(
    val bytes: ByteArray,
    val mime: String,
    val filename: String,
) {
    override fun equals(other: Any?): Boolean {
        if (this === other) return true
        if (other !is EncodedAttachment) return false
        return bytes.contentEquals(other.bytes) &&
            mime == other.mime &&
            filename == other.filename
    }

    override fun hashCode(): Int {
        var result = bytes.contentHashCode()
        result = 31 * result + mime.hashCode()
        result = 31 * result + filename.hashCode()
        return result
    }
}

/**
 * Thrown when a content URI exceeds the configured maximum byte size while streaming.
 */
class FileTooLargeException(message: String) : IOException(message)

/**
 * Memory-safe, 3-tier SAF-resilient image encoder shared by on-demand screenshots
 * and Android Share Sheet (`ACTION_SEND`) image attachments.
 */
object ImageAttachmentEncoder {

    private const val TAG = "ImageAttachmentEncoder"
    const val DEFAULT_MAX_DIM_PX = 1600
    const val DEFAULT_JPEG_QUALITY = 84
    const val MAX_RAW_READ_BYTES = 50 * 1024 * 1024
    const val MAX_RAW_PASSTHROUGH_BYTES = 10 * 1024 * 1024
    private const val FLUSH_RETRY_DELAY_MS = 250L
    private const val READ_BUFFER_BYTES = 16 * 1024

    fun computeTargetDimensions(
        width: Int,
        height: Int,
        maxDimPx: Int = DEFAULT_MAX_DIM_PX,
    ): Pair<Int, Int> {
        if (width <= 0 || height <= 0) return 0 to 0
        val cap = maxDimPx.coerceAtLeast(1)
        val longest = max(width, height)
        if (longest <= cap) return width to height
        val scale = cap.toFloat() / longest.toFloat()
        val targetW = (width * scale).roundToInt().coerceAtLeast(1)
        val targetH = (height * scale).roundToInt().coerceAtLeast(1)
        return targetW to targetH
    }

    /**
     * Detects an image MIME type from raw file magic bytes (PNG, JPEG, or WebP).
     * Returns null if the buffer does not start with a supported image header.
     */
    fun detectRawImageMime(bytes: ByteArray): String? {
        if (bytes.size >= 4 &&
            bytes[0] == 0x89.toByte() &&
            bytes[1] == 0x50.toByte() &&
            bytes[2] == 0x4E.toByte() &&
            bytes[3] == 0x47.toByte()
        ) {
            return "image/png"
        }
        if (bytes.size >= 3 &&
            bytes[0] == 0xFF.toByte() &&
            bytes[1] == 0xD8.toByte() &&
            bytes[2] == 0xFF.toByte()
        ) {
            return "image/jpeg"
        }
        if (bytes.size >= 12 &&
            bytes[0] == 0x52.toByte() &&
            bytes[1] == 0x49.toByte() &&
            bytes[2] == 0x46.toByte() &&
            bytes[3] == 0x46.toByte() &&
            bytes[8] == 0x57.toByte() &&
            bytes[9] == 0x45.toByte() &&
            bytes[10] == 0x42.toByte() &&
            bytes[11] == 0x50.toByte()
        ) {
            return "image/webp"
        }
        return null
    }

    fun shortErrorReason(err: Throwable?): String {
        if (err == null) return "unknown error"
        if (err is FileTooLargeException) {
            return err.message?.trim()?.take(60).orEmpty().ifEmpty { "File exceeds 50 MB limit" }
        }
        val simpleName = err.javaClass.simpleName.ifBlank { "Error" }
        val msg = err.message?.trim()?.replace('\n', ' ')?.take(60).orEmpty()
        return if (msg.isNotEmpty()) "$simpleName: $msg" else simpleName
    }

    fun downscaleAndCompressToJpeg(
        bitmap: Bitmap,
        maxDimPx: Int = DEFAULT_MAX_DIM_PX,
        jpegQuality: Int = DEFAULT_JPEG_QUALITY,
    ): ByteArray? {
        val (targetW, targetH) = computeTargetDimensions(bitmap.width, bitmap.height, maxDimPx)
        if (targetW <= 0 || targetH <= 0) return null

        var scaled: Bitmap? = null
        return try {
            val outBitmap = if (targetW != bitmap.width || targetH != bitmap.height) {
                Bitmap.createScaledBitmap(bitmap, targetW, targetH, true).also { scaled = it }
            } else {
                bitmap
            }
            compressBitmapToJpeg(outBitmap, jpegQuality)
        } catch (err: Exception) {
            Log.w(TAG, "Failed to encode bitmap to JPEG: ${shortErrorReason(err)}", err)
            null
        } finally {
            if (scaled != null && scaled !== bitmap) {
                scaled?.recycle()
            }
        }
    }

    /**
     * Encodes an image content/SAF URI using a 3-tier strategy:
     * 1. API 28+ single-pass `ImageDecoder` (handles PNG/JPEG/WebP/HEIF/10-bit/EXIF/SAF natively).
     * 2. Single-read byte buffer (with 250ms retry + `openFileDescriptor` fallback) + `BitmapFactory.decodeByteArray`.
     * 3. Raw magic-byte passthrough (PNG/JPEG/WebP up to 10 MiB) if bitmap decoding still returns null.
     */
    fun encodeImageUri(
        context: Context,
        uri: Uri,
        filenameHint: String? = null,
        maxDimPx: Int = DEFAULT_MAX_DIM_PX,
        jpegQuality: Int = DEFAULT_JPEG_QUALITY,
    ): Result<EncodedAttachment> {
        var lastError: Throwable? = null

        // Tier 1: Single-pass ImageDecoder on Android 9+ (API 28+).
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            try {
                val decodedBytes = decodeWithImageDecoderUri(
                    context = context,
                    uri = uri,
                    maxDimPx = maxDimPx,
                    jpegQuality = jpegQuality,
                )
                if (decodedBytes != null && decodedBytes.isNotEmpty()) {
                    return Result.success(
                        EncodedAttachment(
                            bytes = decodedBytes,
                            mime = "image/jpeg",
                            filename = filenameWithImageExtension(filenameHint, "image/jpeg"),
                        ),
                    )
                }
            } catch (err: Exception) {
                lastError = err
                Log.w(TAG, "Tier 1 ImageDecoder failed for $uri: ${shortErrorReason(err)}", err)
            } catch (err: OutOfMemoryError) {
                lastError = err
                Log.w(TAG, "Tier 1 ImageDecoder OOM for $uri: ${shortErrorReason(err)}", err)
            }
        }

        // Tier 2: Single-read bytes into memory (with 250ms flush retry + ParcelFileDescriptor fallback)
        // followed by BitmapFactory.decodeByteArray (and ImageDecoder byte buffer fallback on API 28+).
        val rawResult = readUriBytesWithRetry(context, uri, MAX_RAW_READ_BYTES)
        val rawBytes = rawResult.getOrElse { readErr ->
            val cause = if (readErr is FileTooLargeException) readErr else (readErr ?: lastError)
            val reason = shortErrorReason(cause)
            Log.w(TAG, "Image URI read failed for $uri: $reason", cause)
            return Result.failure(
                if (cause is FileTooLargeException) cause else IOException(reason, cause),
            )
        }

        try {
            val decodedBytes = decodeByteArrayToJpeg(
                rawBytes = rawBytes,
                maxDimPx = maxDimPx,
                jpegQuality = jpegQuality,
            )
            if (decodedBytes != null && decodedBytes.isNotEmpty()) {
                return Result.success(
                    EncodedAttachment(
                        bytes = decodedBytes,
                        mime = "image/jpeg",
                        filename = filenameWithImageExtension(filenameHint, "image/jpeg"),
                    ),
                )
            }
        } catch (err: Exception) {
            lastError = err
            Log.w(TAG, "Tier 2 BitmapFactory failed for $uri: ${shortErrorReason(err)}", err)
        } catch (err: OutOfMemoryError) {
            lastError = err
            Log.w(TAG, "Tier 2 BitmapFactory OOM for $uri: ${shortErrorReason(err)}", err)
        }

        // Secondary Tier 2 check: if Tier 1 failed while file was still flushing on HyperOS,
        // retry ImageDecoder directly from the already-read byte buffer (handles HEIF/10-bit).
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            try {
                val decodedBytes = decodeWithImageDecoderBytes(
                    rawBytes = rawBytes,
                    maxDimPx = maxDimPx,
                    jpegQuality = jpegQuality,
                )
                if (decodedBytes != null && decodedBytes.isNotEmpty()) {
                    return Result.success(
                        EncodedAttachment(
                            bytes = decodedBytes,
                            mime = "image/jpeg",
                            filename = filenameWithImageExtension(filenameHint, "image/jpeg"),
                        ),
                    )
                }
            } catch (err: Exception) {
                lastError = err
                Log.w(TAG, "Tier 2b ImageDecoder(bytes) failed for $uri: ${shortErrorReason(err)}", err)
            } catch (err: OutOfMemoryError) {
                lastError = err
                Log.w(TAG, "Tier 2b ImageDecoder(bytes) OOM for $uri: ${shortErrorReason(err)}", err)
            }
        }

        // Tier 3: Raw image passthrough for valid PNG/JPEG/WebP buffers <= 10 MiB.
        val rawMime = detectRawImageMime(rawBytes)
        if (rawMime != null && rawBytes.size <= MAX_RAW_PASSTHROUGH_BYTES) {
            Log.i(TAG, "Tier 3 raw image passthrough ($rawMime, ${rawBytes.size} bytes) for $uri")
            return Result.success(
                EncodedAttachment(
                    bytes = rawBytes,
                    mime = rawMime,
                    filename = filenameWithImageExtension(filenameHint, rawMime),
                ),
            )
        }

        val reason = if (lastError != null) {
            shortErrorReason(lastError)
        } else if (rawMime != null) {
            "Image decode failed and raw file (${rawBytes.size / (1024 * 1024)} MB) exceeds 10 MB passthrough cap"
        } else {
            "Unrecognized or corrupt image (${rawBytes.size} bytes)"
        }
        Log.w(TAG, "All image encoding tiers failed for $uri: $reason", lastError)
        return Result.failure(IOException(reason, lastError))
    }

    /**
     * Reads all bytes from a content/SAF URI once, enforcing [maxBytes].
     * Tries `openInputStream` then `openFileDescriptor`, and retries once after 250ms if empty/unavailable
     * (handles HyperOS/OEM screenshot flush races).
     */
    internal fun readUriBytesWithRetry(
        context: Context,
        uri: Uri,
        maxBytes: Int = MAX_RAW_READ_BYTES,
    ): Result<ByteArray> {
        var lastError: Throwable? = null

        for (attempt in 0..1) {
            if (attempt > 0) {
                try {
                    Thread.sleep(FLUSH_RETRY_DELAY_MS)
                } catch (_: InterruptedException) {
                    Thread.currentThread().interrupt()
                    break
                }
            }

            try {
                val streamBytes = context.contentResolver.openInputStream(uri)?.use { input ->
                    readStreamBounded(input, maxBytes)
                }
                if (streamBytes != null && streamBytes.isNotEmpty()) {
                    return Result.success(streamBytes)
                }
            } catch (err: FileTooLargeException) {
                return Result.failure(err)
            } catch (err: Exception) {
                lastError = err
                Log.w(TAG, "openInputStream attempt ${attempt + 1} failed for $uri: ${shortErrorReason(err)}")
            }

            try {
                val fdBytes = context.contentResolver.openFileDescriptor(uri, "r")?.use { pfd ->
                    FileInputStream(pfd.fileDescriptor).use { fis ->
                        readStreamBounded(fis, maxBytes)
                    }
                }
                if (fdBytes != null && fdBytes.isNotEmpty()) {
                    return Result.success(fdBytes)
                }
            } catch (err: FileTooLargeException) {
                return Result.failure(err)
            } catch (err: Exception) {
                lastError = err
                Log.w(TAG, "openFileDescriptor attempt ${attempt + 1} failed for $uri: ${shortErrorReason(err)}")
            }
        }

        val err = lastError ?: IOException("Empty or unreadable content stream")
        return Result.failure(err)
    }

    internal fun readStreamBounded(input: InputStream, maxBytes: Int): ByteArray {
        val buffer = ByteArray(READ_BUFFER_BYTES)
        val out = ByteArrayOutputStream()
        var total = 0L
        while (true) {
            val count = input.read(buffer)
            if (count <= 0) break
            total += count
            if (total > maxBytes) {
                val maxMb = (maxBytes / (1024 * 1024)).coerceAtLeast(1)
                throw FileTooLargeException("File exceeds $maxMb MB limit")
            }
            out.write(buffer, 0, count)
        }
        return out.toByteArray()
    }

    private fun decodeWithImageDecoderUri(
        context: Context,
        uri: Uri,
        maxDimPx: Int,
        jpegQuality: Int,
    ): ByteArray? {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.P) return null
        val source = ImageDecoder.createSource(context.contentResolver, uri)
        return decodeWithImageDecoderSource(source, maxDimPx, jpegQuality)
    }

    private fun decodeWithImageDecoderBytes(
        rawBytes: ByteArray,
        maxDimPx: Int,
        jpegQuality: Int,
    ): ByteArray? {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.P) return null
        val source = ImageDecoder.createSource(ByteBuffer.wrap(rawBytes))
        return decodeWithImageDecoderSource(source, maxDimPx, jpegQuality)
    }

    private fun decodeWithImageDecoderSource(
        source: ImageDecoder.Source,
        maxDimPx: Int,
        jpegQuality: Int,
    ): ByteArray? {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.P) return null
        var decoded: Bitmap? = null
        return try {
            decoded = ImageDecoder.decodeBitmap(source) { decoder, info, _ ->
                decoder.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
                val (targetW, targetH) = computeTargetDimensions(
                    info.size.width,
                    info.size.height,
                    maxDimPx,
                )
                if (targetW > 0 && targetH > 0) {
                    decoder.setTargetSize(targetW, targetH)
                }
            }
            compressBitmapToJpeg(decoded, jpegQuality)
        } finally {
            decoded?.recycle()
        }
    }

    private fun decodeByteArrayToJpeg(
        rawBytes: ByteArray,
        maxDimPx: Int,
        jpegQuality: Int,
    ): ByteArray? {
        val boundsOpts = BitmapFactory.Options().apply {
            inJustDecodeBounds = true
        }
        BitmapFactory.decodeByteArray(rawBytes, 0, rawBytes.size, boundsOpts)
        val rawW = boundsOpts.outWidth
        val rawH = boundsOpts.outHeight
        if (rawW <= 0 || rawH <= 0) return null

        val decodeOpts = BitmapFactory.Options().apply {
            inSampleSize = computeInSampleSize(rawW, rawH, maxDimPx)
            inPreferredConfig = Bitmap.Config.ARGB_8888
        }
        var decoded: Bitmap? = null
        return try {
            decoded = BitmapFactory.decodeByteArray(rawBytes, 0, rawBytes.size, decodeOpts)
            val bmp = decoded ?: return null
            downscaleAndCompressToJpeg(bmp, maxDimPx = maxDimPx, jpegQuality = jpegQuality)
        } finally {
            decoded?.recycle()
        }
    }

    private fun compressBitmapToJpeg(bitmap: Bitmap, jpegQuality: Int): ByteArray? {
        val baos = ByteArrayOutputStream()
        val ok = bitmap.compress(Bitmap.CompressFormat.JPEG, jpegQuality.coerceIn(1, 100), baos)
        return if (ok) baos.toByteArray() else null
    }

    internal fun filenameWithImageExtension(filenameHint: String?, mime: String): String {
        val ext = when (mime.lowercase()) {
            "image/png" -> ".png"
            "image/webp" -> ".webp"
            else -> ".jpg"
        }
        val clean = SharedContentResolver.sanitizeSharedFilename(filenameHint, mime)
        val dotIdx = clean.lastIndexOf('.')
        val stem = if (dotIdx > 0) clean.substring(0, dotIdx) else clean
        val finalStem = stem.trim().ifEmpty { "screenshot" }
        return "$finalStem$ext"
    }

    internal fun computeInSampleSize(width: Int, height: Int, maxDimPx: Int): Int {
        val cap = maxDimPx.coerceAtLeast(1)
        var sampleSize = 1
        var longest = max(width, height)
        while (longest / 2 >= cap) {
            sampleSize *= 2
            longest /= 2
        }
        return sampleSize.coerceAtLeast(1)
    }
}
