package dev.voxloop.android

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.provider.DocumentsContract
import android.util.Log
import java.util.Locale

/**
 * Metadata snapshot of a single SAF document child row inside the user-selected Screenshots folder.
 */
data class TreeImageCandidate(
    val documentId: String,
    val displayName: String?,
    val mimeType: String?,
    val lastModifiedMs: Long,
)

/**
 * Pure Kotlin filtering, recency, and OEM initial-folder hint rules for folder-scoped
 * Storage Access Framework (`ACTION_OPEN_DOCUMENT_TREE`) screenshot pickup.
 */
object RecentScreenshotPolicy {

    const val DEFAULT_MAX_AGE_MS = 5 * 60 * 1000L
    const val EXTERNAL_STORAGE_AUTHORITY = "com.android.externalstorage.documents"
    const val XIAOMI_SCREENSHOTS_DOC_ID = "primary:DCIM/Screenshots"
    const val DEFAULT_SCREENSHOTS_DOC_ID = "primary:Pictures/Screenshots"
    private const val MIME_TYPE_DIRECTORY = "vnd.android.document/directory"

    private val SUPPORTED_EXTENSIONS = arrayOf(".png", ".jpg", ".jpeg", ".webp")

    fun preferredInitialFolderDocId(manufacturer: String?, brand: String?): String {
        return if (OemPermissionHelper.isXiaomiFamily(manufacturer, brand)) {
            XIAOMI_SCREENSHOTS_DOC_ID
        } else {
            DEFAULT_SCREENSHOTS_DOC_ID
        }
    }

    fun isSupportedImage(mimeType: String?, displayName: String?): Boolean {
        val name = displayName?.trim().orEmpty()
        if (name.startsWith(".")) {
            return false
        }

        val mime = mimeType?.trim()?.lowercase(Locale.ROOT).orEmpty()
        if (mime == MIME_TYPE_DIRECTORY) {
            return false
        }
        if (mime.startsWith("image/")) {
            return mime != "image/gif" && mime != "image/svg+xml"
        }
        if (mime.isNotEmpty() && mime != "application/octet-stream") {
            return false
        }

        val lowerName = name.lowercase(Locale.ROOT)
        return SUPPORTED_EXTENSIONS.any { ext -> lowerName.endsWith(ext) }
    }

    fun selectLatestDocumentId(
        candidates: List<TreeImageCandidate>,
        nowMs: Long,
        maxAgeMs: Long = DEFAULT_MAX_AGE_MS,
    ): String? {
        if (candidates.isEmpty() || maxAgeMs < 0L) return null
        val minTimestampMs = nowMs - maxAgeMs

        var bestId: String? = null
        var bestTimestampMs = Long.MIN_VALUE

        for (candidate in candidates) {
            val docId = candidate.documentId.trim()
            if (docId.isEmpty()) continue
            if (!isSupportedImage(candidate.mimeType, candidate.displayName)) continue
            if (candidate.lastModifiedMs <= 0L || candidate.lastModifiedMs < minTimestampMs) continue

            if (candidate.lastModifiedMs > bestTimestampMs) {
                bestTimestampMs = candidate.lastModifiedMs
                bestId = docId
            }
        }
        return bestId
    }
}

/**
 * Queries ONLY the single folder URI the user explicitly linked via `ACTION_OPEN_DOCUMENT_TREE`
 * (Storage Access Framework). Never requests broad photo or external storage permissions.
 */
object RecentScreenshotFinder {

    private const val TAG = "RecentScreenshotFinder"
    const val DEFAULT_MAX_AGE_MS = RecentScreenshotPolicy.DEFAULT_MAX_AGE_MS

    fun hasScreenshotFolderPermission(context: Context, prefs: VoxLoopPrefs): Boolean {
        val saved = prefs.screenshotFolderUri
        if (saved.isBlank()) return false
        return runCatching {
            context.contentResolver.persistedUriPermissions.any { perm ->
                perm.isReadPermission && perm.uri.toString() == saved
            }
        }.getOrDefault(false)
    }

    fun buildInitialFolderHintUri(
        manufacturer: String? = Build.MANUFACTURER,
        brand: String? = Build.BRAND,
    ): Uri {
        val docId = RecentScreenshotPolicy.preferredInitialFolderDocId(manufacturer, brand)
        return DocumentsContract.buildDocumentUri(
            RecentScreenshotPolicy.EXTERNAL_STORAGE_AUTHORITY,
            docId,
        )
    }

    fun buildOpenScreenshotFolderIntent(
        manufacturer: String? = Build.MANUFACTURER,
        brand: String? = Build.BRAND,
    ): Intent {
        return Intent(Intent.ACTION_OPEN_DOCUMENT_TREE).apply {
            addFlags(
                Intent.FLAG_GRANT_READ_URI_PERMISSION or
                    Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION or
                    Intent.FLAG_GRANT_PREFIX_URI_PERMISSION,
            )
            putExtra(
                DocumentsContract.EXTRA_INITIAL_URI,
                buildInitialFolderHintUri(manufacturer, brand),
            )
        }
    }

    fun findLatestScreenshotUri(
        context: Context,
        prefs: VoxLoopPrefs,
        maxAgeMs: Long = DEFAULT_MAX_AGE_MS,
    ): Uri? {
        if (!hasScreenshotFolderPermission(context, prefs)) return null

        val treeUri = runCatching { Uri.parse(prefs.screenshotFolderUri) }.getOrNull() ?: return null
        val treeDocId = runCatching { DocumentsContract.getTreeDocumentId(treeUri) }.getOrNull()
            ?: return null
        val childrenUri = DocumentsContract.buildChildDocumentsUriUsingTree(treeUri, treeDocId)

        val projection = arrayOf(
            DocumentsContract.Document.COLUMN_DOCUMENT_ID,
            DocumentsContract.Document.COLUMN_DISPLAY_NAME,
            DocumentsContract.Document.COLUMN_MIME_TYPE,
            DocumentsContract.Document.COLUMN_LAST_MODIFIED,
        )

        val candidates = ArrayList<TreeImageCandidate>()
        val nowMs = System.currentTimeMillis()

        try {
            context.contentResolver.query(
                childrenUri,
                projection,
                null,
                null,
                null,
            )?.use { cursor ->
                val idCol = cursor.getColumnIndex(DocumentsContract.Document.COLUMN_DOCUMENT_ID)
                val nameCol = cursor.getColumnIndex(DocumentsContract.Document.COLUMN_DISPLAY_NAME)
                val mimeCol = cursor.getColumnIndex(DocumentsContract.Document.COLUMN_MIME_TYPE)
                val modCol = cursor.getColumnIndex(DocumentsContract.Document.COLUMN_LAST_MODIFIED)
                if (idCol < 0) return null

                while (cursor.moveToNext()) {
                    val docId = cursor.getString(idCol)?.trim().orEmpty()
                    if (docId.isEmpty()) continue
                    val displayName = if (nameCol >= 0) cursor.getString(nameCol) else null
                    val mimeType = if (mimeCol >= 0) cursor.getString(mimeCol) else null
                    val lastModifiedMs = if (modCol >= 0 && !cursor.isNull(modCol)) {
                        cursor.getLong(modCol)
                    } else {
                        0L
                    }
                    candidates.add(
                        TreeImageCandidate(
                            documentId = docId,
                            displayName = displayName,
                            mimeType = mimeType,
                            lastModifiedMs = lastModifiedMs,
                        ),
                    )
                }
            }
        } catch (err: Exception) {
            Log.w(TAG, "Failed to query linked Screenshots folder via SAF", err)
            return null
        }

        val selectedDocId = RecentScreenshotPolicy.selectLatestDocumentId(
            candidates = candidates,
            nowMs = nowMs,
            maxAgeMs = maxAgeMs,
        ) ?: return null

        return DocumentsContract.buildDocumentUriUsingTree(treeUri, selectedDocId)
    }
}
