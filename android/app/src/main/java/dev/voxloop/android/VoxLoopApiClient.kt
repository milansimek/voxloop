package dev.voxloop.android

import okhttp3.MediaType.Companion.toMediaType
import okhttp3.MediaType.Companion.toMediaTypeOrNull
import okhttp3.MultipartBody
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import okhttp3.sse.EventSource
import okhttp3.sse.EventSourceListener
import okhttp3.sse.EventSources
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.io.IOException
import java.net.URLEncoder
import java.time.Instant
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import javax.net.SocketFactory

data class DispatchMatchResult(
    val peer: String,
    val source: String,
    val displayName: String,
    val cleanedBody: String,
    val explicitAddress: Boolean,
)

data class DispatchConfigInfo(
    val defaultTarget: String?,
)

data class UploadedAttachment(
    val id: String,
    val url: String,
    val mime: String,
    val width: Int,
    val height: Int,
    val bytes: Long,
    val rawJson: String,
)

class VoxLoopApiClient internal constructor(
    socketFactory: SocketFactory? = null,
) {
    constructor() : this(socketFactory = null)

    private val shutdownInitiated = AtomicBoolean(false)

    private val apiClient: OkHttpClient = OkHttpClient.Builder()
        .connectTimeout(12, TimeUnit.SECONDS)
        .readTimeout(30, TimeUnit.SECONDS)
        .writeTimeout(60, TimeUnit.SECONDS)
        .retryOnConnectionFailure(true)
        .apply { if (socketFactory != null) socketFactory(socketFactory) }
        .build()

    private val sseClient: OkHttpClient = OkHttpClient.Builder()
        .connectTimeout(12, TimeUnit.SECONDS)
        // Server emits SSE keepalives every 15s; 45s readTimeout ensures OkHttp drops
        // half-open TCP sockets even when Android Doze pauses coroutine watchdogs.
        .readTimeout(SSE_READ_TIMEOUT_SECONDS, TimeUnit.SECONDS)
        .writeTimeout(15, TimeUnit.SECONDS)
        .pingInterval(25, TimeUnit.SECONDS)
        .retryOnConnectionFailure(true)
        .apply { if (socketFactory != null) socketFactory(socketFactory) }
        .build()

    private val diagnosticsClient: OkHttpClient = OkHttpClient.Builder()
        .connectTimeout(4, TimeUnit.SECONDS)
        .readTimeout(4, TimeUnit.SECONDS)
        .writeTimeout(4, TimeUnit.SECONDS)
        .retryOnConnectionFailure(false)
        .apply { if (socketFactory != null) socketFactory(socketFactory) }
        .build()

    fun openEventStream(
        serverUrl: String,
        token: String,
        deviceId: String,
        listener: EventSourceListener,
    ): EventSource {
        val encodedDevice = URLEncoder.encode(deviceId, "UTF-8")
        val url = "${serverUrl.trimEnd('/')}$API_PREFIX/stream?device_id=$encodedDevice"
        val req = requestBuilder(url, token)
            .header("Accept", "text/event-stream")
            .header("Cache-Control", "no-cache")
            .get()
            .build()
        return EventSources.createFactory(sseClient).newEventSource(req, listener)
    }

    fun registerDevice(
        serverUrl: String,
        token: String,
        deviceId: String,
        label: String,
        appVersion: String = BuildConfig.VERSION_NAME,
        versionCode: Int = BuildConfig.VERSION_CODE,
    ) {
        val body = JSONObject()
            .put("device_id", deviceId)
            .put("label", label)
            .put("platform", PLATFORM_ANDROID)
            .put("app_version", appVersion)
            .put("version_code", versionCode)
        postJson("${serverUrl.trimEnd('/')}$API_PREFIX/devices/register", token, body)
    }

    fun postDiagnostics(
        serverUrl: String,
        token: String,
        deviceId: String,
        event: String,
        appVersion: String = BuildConfig.VERSION_NAME,
        versionCode: Int = BuildConfig.VERSION_CODE,
        fields: Map<String, Any?> = emptyMap(),
    ): Boolean {
        if (!UrlValidator.isSafeHttpUrl(serverUrl) || deviceId.isBlank() || event.isBlank()) {
            return false
        }
        return runCatching {
            val fieldsJson = JSONObject()
            for ((key, value) in fields) {
                if (value == null) continue
                when (value) {
                    is Boolean, is Int, is Long, is String -> fieldsJson.put(key, value)
                    is Float -> if (value.isFinite()) fieldsJson.put(key, value.toDouble())
                    is Double -> if (value.isFinite()) fieldsJson.put(key, value)
                    else -> fieldsJson.put(key, value.toString())
                }
            }
            val payload = JSONObject()
                .put("event", event)
                .put("app_version", appVersion)
                .put("version_code", versionCode)
                .put("fields", fieldsJson)
            val encodedDevice = URLEncoder.encode(deviceId, "UTF-8")
            val url = "${serverUrl.trimEnd('/')}$API_PREFIX/devices/$encodedDevice/diagnostics"
            val req = requestBuilder(url, token)
                .post(payload.toString().toRequestBody(MEDIA_JSON))
                .build()
            diagnosticsClient.newCall(req).execute().use { resp -> resp.isSuccessful }
        }.getOrDefault(false)
    }

    fun claimActiveSpeaker(
        serverUrl: String,
        token: String,
        deviceId: String,
        label: String,
    ) {
        val body = JSONObject()
            .put("device_id", deviceId)
            .put("label", label)
            .put("platform", PLATFORM_ANDROID)
        postJson("${serverUrl.trimEnd('/')}$API_PREFIX/devices/active-speaker", token, body)
    }

    data class TranscribeResult(
        val text: String,
        val speakerRejected: Boolean,
        val speakerScore: Double?,
    )

    fun transcribeWav(
        serverUrl: String,
        token: String,
        wavBytes: ByteArray,
        isPtt: Boolean = false,
        verifySpeaker: Boolean = true,
    ): TranscribeResult {
        val url = "${serverUrl.trimEnd('/')}$API_PREFIX/transcribe?strip_fillers=true&verify_speaker=$verifySpeaker&is_ptt=$isPtt"
        val multipart = MultipartBody.Builder()
            .setType(MultipartBody.FORM)
            .addFormDataPart(
                "audio",
                "utterance.wav",
                wavBytes.toRequestBody(MEDIA_WAV),
            )
            .build()

        val req = requestBuilder(url, token)
            .post(multipart)
            .build()

        apiClient.newCall(req).execute().use { resp ->
            val raw = resp.body?.string().orEmpty()
            if (!resp.isSuccessful) {
                throw IOException("Transcribe failed (HTTP ${resp.code}): ${extractError(raw)}")
            }
            val json = JSONObject(raw)
            val rejected = json.optBoolean("speaker_rejected", false)
            val score = if (json.has("speaker_score") && !json.isNull("speaker_score")) {
                json.optDouble("speaker_score")
            } else {
                null
            }
            return TranscribeResult(
                text = optNonNullString(json, "text"),
                speakerRejected = rejected,
                speakerScore = score,
            )
        }
    }

    fun uploadAttachment(
        serverUrl: String,
        token: String,
        fileBytes: ByteArray,
        filename: String = "screenshot.jpg",
        mime: String = "image/jpeg",
    ): UploadedAttachment {
        val url = "${serverUrl.trimEnd('/')}$API_PREFIX/attachments"
        val mediaType = mime.toMediaTypeOrNull() ?: MEDIA_OCTET_STREAM
        val multipart = MultipartBody.Builder()
            .setType(MultipartBody.FORM)
            .addFormDataPart(
                "file",
                filename,
                fileBytes.toRequestBody(mediaType),
            )
            .build()

        val req = requestBuilder(url, token)
            .post(multipart)
            .build()

        apiClient.newCall(req).execute().use { resp ->
            val raw = resp.body?.string().orEmpty()
            if (!resp.isSuccessful) {
                throw IOException("Attachment upload failed (HTTP ${resp.code}): ${extractError(raw)}")
            }
            val json = JSONObject(raw)
            val id = optNonNullString(json, "id")
            if (id.isEmpty()) {
                throw IOException("Attachment upload returned empty id")
            }
            return UploadedAttachment(
                id = id,
                url = optNonNullString(json, "url"),
                mime = optNonNullString(json, "mime").ifEmpty { mime },
                width = json.optInt("width", 0),
                height = json.optInt("height", 0),
                bytes = json.optLong("bytes", fileBytes.size.toLong()),
                rawJson = json.toString(),
            )
        }
    }

    fun replyToMessage(
        serverUrl: String,
        token: String,
        messageId: String,
        text: String,
        deviceId: String,
        attachmentIds: List<String> = emptyList(),
    ) {
        val encodedId = URLEncoder.encode(messageId, "UTF-8")
        val body = JSONObject()
            .put("text", text)
            .put("via", "voice")
            .put("device_id", deviceId)
        if (attachmentIds.isNotEmpty()) {
            body.put("attachment_ids", JSONArray(attachmentIds))
        }
        postJson("${serverUrl.trimEnd('/')}$API_PREFIX/messages/$encodedId/reply", token, body)
    }

    fun dismissMessage(
        serverUrl: String,
        token: String,
        messageId: String,
    ) {
        val encodedId = URLEncoder.encode(messageId, "UTF-8")
        postJson("${serverUrl.trimEnd('/')}$API_PREFIX/messages/$encodedId/dismiss", token, JSONObject())
    }

    fun matchDispatch(
        serverUrl: String,
        token: String,
        transcript: String,
        activeNotifyPeer: String? = null,
        activeNotifyAgeSecs: Long? = null,
    ): DispatchMatchResult? {
        val body = JSONObject().put("transcript", transcript)
        if (!activeNotifyPeer.isNullOrBlank()) {
            body.put("active_notify_peer", activeNotifyPeer)
        }
        if (activeNotifyAgeSecs != null && activeNotifyAgeSecs >= 0L) {
            body.put("active_notify_age_secs", activeNotifyAgeSecs)
        }
        val raw = postJson("${serverUrl.trimEnd('/')}$API_PREFIX/dispatch/match", token, body)
        return parseDispatchMatchResponse(raw, transcript)
    }

    /**
     * Resolves a spoken "switch chat <target>" query against the server's fuzzy session matcher.
     * Only accepts explicit session matches (`explicitAddress == true`) so unaddressed server
     * fallbacks (default catch-all or sole listening session) never masquerade as a match.
     */
    fun matchDispatchTarget(
        serverUrl: String,
        token: String,
        targetQuery: String,
    ): DispatchMatchResult? {
        val formattedQuery = VoiceCommandParser.formatSwitchChatMatchQuery(targetQuery)
        if (formattedQuery.isEmpty()) return null
        val match = matchDispatch(
            serverUrl = serverUrl,
            token = token,
            transcript = formattedQuery,
        ) ?: return null
        return match.takeIf { it.explicitAddress }
    }

    fun listSessions(
        serverUrl: String,
        token: String,
    ): List<CachedSessionInfo> {
        val req = requestBuilder("${serverUrl.trimEnd('/')}$API_PREFIX/sessions", token)
            .get()
            .build()
        apiClient.newCall(req).execute().use { resp ->
            if (!resp.isSuccessful) return emptyList()
            val raw = resp.body?.string().orEmpty()
            if (raw.isBlank()) return emptyList()
            return parseSessionsResponse(raw)
        }
    }

    fun fetchDispatchConfig(
        serverUrl: String,
        token: String,
    ): DispatchConfigInfo? {
        val req = requestBuilder("${serverUrl.trimEnd('/')}$API_PREFIX/dispatch/config", token)
            .get()
            .build()
        apiClient.newCall(req).execute().use { resp ->
            if (!resp.isSuccessful) return null
            val raw = resp.body?.string().orEmpty()
            if (raw.isBlank()) return null
            return parseDispatchConfigResponse(raw)
        }
    }

    fun findSessionSource(
        serverUrl: String,
        token: String,
        peer: String,
    ): String? {
        val trimmedPeer = peer.trim()
        if (trimmedPeer.isEmpty()) return null
        return listSessions(serverUrl, token)
            .firstOrNull { it.peer == trimmedPeer }
            ?.source
            ?.takeIf { it.isNotEmpty() }
    }

    fun sendDispatch(
        serverUrl: String,
        token: String,
        peer: String,
        source: String,
        text: String,
        deviceId: String,
        attachmentIds: List<String> = emptyList(),
    ) {
        val body = JSONObject()
            .put("peer", peer)
            .put("source", source)
            .put("text", text)
            .put("device_id", deviceId)
        if (attachmentIds.isNotEmpty()) {
            body.put("attachment_ids", JSONArray(attachmentIds))
        }
        postJson("${serverUrl.trimEnd('/')}$API_PREFIX/dispatch/send", token, body)
    }

    fun downloadAudioToFile(
        serverUrl: String,
        token: String,
        audioUrl: String,
        destFile: File,
    ): String? {
        val resolved = resolveUrl(serverUrl, audioUrl)
        val req = requestBuilder(resolved, token).get().build()
        apiClient.newCall(req).execute().use { resp ->
            if (!resp.isSuccessful) {
                throw IOException("Audio download failed (HTTP ${resp.code})")
            }
            val body = resp.body ?: throw IOException("Empty audio response")
            val contentType = resp.header("Content-Type")
            body.byteStream().use { input ->
                destFile.outputStream().use { output ->
                    input.copyTo(output)
                }
            }
            return contentType
        }
    }

    fun resolveUrl(serverUrl: String, rawPathOrUrl: String): String {
        if (UrlValidator.isSafeHttpUrl(rawPathOrUrl)) return rawPathOrUrl
        val base = serverUrl.trimEnd('/')
        val path = if (rawPathOrUrl.startsWith("/")) rawPathOrUrl else "/$rawPathOrUrl"
        return "$base$path"
    }

    private fun postJson(url: String, token: String, payload: JSONObject): String {
        val req = requestBuilder(url, token)
            .post(payload.toString().toRequestBody(MEDIA_JSON))
            .build()
        apiClient.newCall(req).execute().use { resp ->
            val raw = resp.body?.string().orEmpty()
            if (!resp.isSuccessful) {
                throw IOException("HTTP ${resp.code}: ${extractError(raw)}")
            }
            return raw
        }
    }

    private fun requestBuilder(url: String, token: String): Request.Builder {
        val builder = Request.Builder()
            .url(url)
            .header(
                "X-VoxLoop-Client-Version",
                "$PLATFORM_ANDROID/${BuildConfig.VERSION_NAME}/${BuildConfig.VERSION_CODE}",
            )
        if (token.isNotBlank()) {
            builder.header("Authorization", "Bearer $token")
        }
        return builder
    }

    private fun extractError(raw: String): String {
        if (raw.isBlank()) return "request failed"
        return try {
            val obj = JSONObject(raw)
            optNonNullString(obj, "error").ifBlank { optNonNullString(obj, "message").ifBlank { raw.take(140) } }
        } catch (_: Exception) {
            raw.take(140)
        }
    }

    fun shutdown() {
        if (!shutdownInitiated.compareAndSet(false, true)) return
        // Conscrypt TLS socket close() writes close_notify synchronously, which triggers
        // NetworkOnMainThreadException if invoked from Service/Activity.onDestroy().
        runNetworkTeardownAsync("voxloop-api-shutdown") {
            teardownClient(apiClient)
            teardownClient(sseClient)
            teardownClient(diagnosticsClient)
        }
    }

    private fun teardownClient(client: OkHttpClient) {
        runCatching { client.dispatcher.cancelAll() }
        runCatching { client.connectionPool.evictAll() }
        runCatching { client.dispatcher.executorService.shutdown() }
    }

    companion object {
        const val API_PREFIX = "/api/v1/voice"
        private const val SSE_READ_TIMEOUT_SECONDS = 45L
        private const val PLATFORM_ANDROID = "android"
        private val MEDIA_JSON = "application/json; charset=utf-8".toMediaType()
        private val MEDIA_WAV = "audio/wav".toMediaType()
        private val MEDIA_OCTET_STREAM = "application/octet-stream".toMediaType()

        /**
         * Dispatches socket/OkHttp teardown onto a dedicated daemon thread so it never runs
         * synchronously on the Android main thread and cannot be aborted by coroutine scope cancellation.
         */
        internal fun runNetworkTeardownAsync(threadName: String, block: () -> Unit): Thread {
            return Thread(
                {
                    runCatching(block)
                },
                threadName,
            ).apply {
                isDaemon = true
                start()
            }
        }

        internal fun cancelEventSourceAsync(eventSource: EventSource?): Thread? {
            if (eventSource == null) return null
            return runNetworkTeardownAsync("voxloop-sse-close") {
                eventSource.cancel()
            }
        }

        internal fun parseDispatchMatchResponse(
            raw: String,
            transcript: String,
        ): DispatchMatchResult? {
            val json = JSONObject(raw)
            val matched = json.optJSONObject("matched") ?: return null
            val session = matched.optJSONObject("session") ?: return null
            val peer = optNonNullString(session, "peer")
            if (peer.isEmpty()) return null

            val source = optNonNullString(session, "source").ifEmpty { "voxloop" }
            val displayName = optNonNullString(session, "nickname")
                .ifEmpty { optNonNullString(session, "title") }
                .ifEmpty { optNonNullString(session, "project") }
                .ifEmpty { peer }
            val cleaned = if (json.has("cleaned_body") && !json.isNull("cleaned_body")) {
                json.optString("cleaned_body", "").trim()
            } else {
                transcript
            }
            val explicit = json.optBoolean("explicit_address", false)

            return DispatchMatchResult(
                peer = peer,
                source = source,
                displayName = displayName,
                cleanedBody = cleaned,
                explicitAddress = explicit,
            )
        }

        internal fun parseSessionsResponse(raw: String): List<CachedSessionInfo> {
            val sessions = JSONArray(raw)
            val result = ArrayList<CachedSessionInfo>(sessions.length())
            for (i in 0 until sessions.length()) {
                val obj = sessions.optJSONObject(i) ?: continue
                val peer = optNonNullString(obj, "peer")
                if (peer.isEmpty()) continue
                val lastSeenAtMs = parseOptionalIsoMillis(optNonNullString(obj, "last_seen_at"))
                val lastInteractionAtMs = parseOptionalIsoMillis(optNonNullString(obj, "last_interaction_at"))
                result.add(
                    CachedSessionInfo(
                        peer = peer,
                        source = optNonNullString(obj, "source").ifEmpty { null },
                        nickname = optNonNullString(obj, "nickname").ifEmpty { null },
                        title = optNonNullString(obj, "title").ifEmpty { null },
                        project = optNonNullString(obj, "project").ifEmpty { null },
                        listening = obj.optBoolean("listening", true),
                        lastSeenAtMs = lastSeenAtMs,
                        lastInteractionAtMs = lastInteractionAtMs,
                    ),
                )
            }
            return result
        }

        private fun parseOptionalIsoMillis(raw: String): Long {
            if (raw.isEmpty()) return 0L
            return runCatching { Instant.parse(raw).toEpochMilli() }.getOrDefault(0L)
        }

        internal fun parseDispatchConfigResponse(raw: String): DispatchConfigInfo {
            val json = JSONObject(raw)
            val defaultTarget = optNonNullString(json, "default_target").ifEmpty { null }
            return DispatchConfigInfo(defaultTarget = defaultTarget)
        }

        private fun optNonNullString(obj: JSONObject, key: String): String {
            return if (obj.isNull(key)) "" else obj.optString(key, "").trim()
        }
    }
}
