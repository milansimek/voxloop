package dev.voxloop.tv

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import okhttp3.Call
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import org.json.JSONObject
import java.net.URLEncoder
import java.nio.charset.StandardCharsets
import java.util.concurrent.TimeUnit

enum class ConnectionState {
    IDLE,
    CONNECTING,
    CONNECTED,
    RECONNECTING,
    ERROR,
}

class TvSseClient(
    private val onStateChanged: (ConnectionState, String) -> Unit,
    private val onEvent: (TvEvent) -> Unit,
) {
    private val registerClient = OkHttpClient.Builder()
        .connectTimeout(10, TimeUnit.SECONDS)
        .readTimeout(10, TimeUnit.SECONDS)
        .writeTimeout(10, TimeUnit.SECONDS)
        .build()

    private val streamClient = OkHttpClient.Builder()
        .connectTimeout(15, TimeUnit.SECONDS)
        .readTimeout(0, TimeUnit.MILLISECONDS)
        .writeTimeout(15, TimeUnit.SECONDS)
        .retryOnConnectionFailure(true)
        .build()

    private var streamJob: Job? = null
    private var heartbeatJob: Job? = null
    @Volatile
    private var activeCall: Call? = null

    fun start(
        scope: CoroutineScope,
        serverUrl: String,
        token: String,
        deviceId: String,
        deviceName: String,
    ) {
        stop()
        val baseUrl = TvPrefs.normalizeServerUrl(serverUrl)
        if (!TvWebActions.isAllowedUrl(baseUrl)) {
            onStateChanged(ConnectionState.ERROR, "Invalid server URL")
            return
        }

        heartbeatJob = scope.launch(Dispatchers.IO) {
            while (isActive) {
                registerDevice(baseUrl, token, deviceId, deviceName)
                delay(HEARTBEAT_INTERVAL_MS)
            }
        }

        streamJob = scope.launch(Dispatchers.IO) {
            var backoffMs = INITIAL_BACKOFF_MS
            var firstAttempt = true
            while (isActive) {
                onStateChanged(
                    if (firstAttempt) ConnectionState.CONNECTING else ConnectionState.RECONNECTING,
                    if (firstAttempt) "Connecting…" else "Reconnecting…",
                )
                firstAttempt = false

                val encodedId = URLEncoder.encode(deviceId, StandardCharsets.UTF_8.name())
                val streamUrl = "$baseUrl/api/v1/voice/stream?device_id=$encodedId"
                val requestBuilder = Request.Builder()
                    .url(streamUrl)
                    .header("Accept", "text/event-stream")
                    .header("Cache-Control", "no-cache")
                if (token.isNotBlank()) {
                    requestBuilder.header("Authorization", "Bearer $token")
                }

                val call = streamClient.newCall(requestBuilder.build())
                activeCall = call

                try {
                    call.execute().use { response ->
                        if (response.code == 401 || response.code == 403) {
                            onStateChanged(ConnectionState.ERROR, "Auth error (HTTP ${response.code})")
                            delay(MAX_BACKOFF_MS)
                            return@use
                        }
                        if (!response.isSuccessful) {
                            onStateChanged(ConnectionState.RECONNECTING, "Server HTTP ${response.code}")
                            delay(backoffMs)
                            backoffMs = (backoffMs * 2).coerceAtMost(MAX_BACKOFF_MS)
                            return@use
                        }

                        backoffMs = INITIAL_BACKOFF_MS
                        onStateChanged(ConnectionState.CONNECTED, "Connected")

                        val source = response.body?.source() ?: return@use
                        var currentEvent = ""
                        val dataLines = mutableListOf<String>()

                        while (isActive && !source.exhausted()) {
                            val line = source.readUtf8Line() ?: break
                            when {
                                line.isEmpty() -> {
                                    if (dataLines.isNotEmpty()) {
                                        val payload = dataLines.joinToString("\n")
                                        val eventType = currentEvent.ifBlank { "message" }
                                        val parsed = TvEventParser.parseEvent(eventType, payload)
                                        if (parsed != null && TvEventParser.matchesTargetDevice(parsed.targetDevice, deviceId)) {
                                            onEvent(parsed)
                                        }
                                    }
                                    currentEvent = ""
                                    dataLines.clear()
                                }

                                line.startsWith(":") -> {
                                    // SSE keepalive comment
                                }

                                line.startsWith("event:") -> {
                                    currentEvent = line.substring(6).trim()
                                }

                                line.startsWith("data:") -> {
                                    dataLines.add(line.substring(5).trimStart())
                                }
                            }
                        }
                    }
                } catch (ce: CancellationException) {
                    throw ce
                } catch (e: Exception) {
                    if (!isActive) break
                    val msg = e.message?.take(48).orEmpty().ifBlank { "Connection lost" }
                    onStateChanged(ConnectionState.RECONNECTING, msg)
                    delay(backoffMs)
                    backoffMs = (backoffMs * 2).coerceAtMost(MAX_BACKOFF_MS)
                } finally {
                    if (activeCall === call) {
                        activeCall = null
                    }
                }
            }
        }
    }

    fun stop() {
        runCatching { activeCall?.cancel() }
        activeCall = null
        streamJob?.cancel()
        streamJob = null
        heartbeatJob?.cancel()
        heartbeatJob = null
    }

    private fun registerDevice(
        baseUrl: String,
        token: String,
        deviceId: String,
        deviceName: String,
    ) {
        runCatching {
            val payload = JSONObject()
                .put("device_id", deviceId)
                .put("label", deviceName)
                .put("platform", "tv")
                .put("app_version", BuildConfig.VERSION_NAME)
                .put("version_code", BuildConfig.VERSION_CODE)
                .toString()

            val requestBuilder = Request.Builder()
                .url("$baseUrl/api/v1/voice/devices/register")
                .post(payload.toRequestBody(JSON_MEDIA_TYPE))
            if (token.isNotBlank()) {
                requestBuilder.header("Authorization", "Bearer $token")
            }

            registerClient.newCall(requestBuilder.build()).execute().use { /* consume & close */ }
        }
    }

    companion object {
        private val JSON_MEDIA_TYPE = "application/json; charset=utf-8".toMediaType()
        private const val HEARTBEAT_INTERVAL_MS = 60_000L
        private const val INITIAL_BACKOFF_MS = 1_000L
        private const val MAX_BACKOFF_MS = 15_000L
    }
}
