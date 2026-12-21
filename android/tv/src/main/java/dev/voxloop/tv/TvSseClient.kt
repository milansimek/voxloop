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
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.atomic.AtomicReference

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
    private val clockMs: () -> Long = { System.nanoTime() / 1_000_000L },
    private val watchdogIntervalMs: Long = WATCHDOG_INTERVAL_MS,
) {
    private val registerClient = OkHttpClient.Builder()
        .connectTimeout(10, TimeUnit.SECONDS)
        .readTimeout(10, TimeUnit.SECONDS)
        .writeTimeout(10, TimeUnit.SECONDS)
        .build()

    private val streamClient = OkHttpClient.Builder()
        .connectTimeout(15, TimeUnit.SECONDS)
        .readTimeout(45, TimeUnit.SECONDS)
        .writeTimeout(15, TimeUnit.SECONDS)
        .pingInterval(25, TimeUnit.SECONDS)
        .retryOnConnectionFailure(true)
        .build()

    private var streamJob: Job? = null
    private var heartbeatJob: Job? = null
    private var watchdogJob: Job? = null
    private val activeCall = AtomicReference<Call?>(null)
    private val streamConnected = AtomicBoolean(false)
    private val lastStreamActivityMs = AtomicLong(0L)
    private val reconnectRequested = AtomicBoolean(false)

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
                val registered = registerDevice(baseUrl, token, deviceId, deviceName)
                if (registered) {
                    checkStreamStaleness(STREAM_STALE_MS, "Stream timed out")
                }
                delay(HEARTBEAT_INTERVAL_MS)
            }
        }

        watchdogJob = scope.launch(Dispatchers.IO) {
            while (isActive) {
                delay(watchdogIntervalMs)
                checkStreamStaleness(STREAM_STALE_MS, "Stream timed out")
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
                reconnectRequested.set(false)
                activeCall.set(call)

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
                        recordStreamActivity(markConnected = true)
                        onStateChanged(ConnectionState.CONNECTED, "Connected")

                        val source = response.body?.source() ?: return@use
                        var currentEvent = ""
                        val dataLines = mutableListOf<String>()

                        while (isActive) {
                            val line = source.readUtf8Line() ?: break
                            recordStreamActivity()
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
                    if (reconnectRequested.getAndSet(false)) {
                        backoffMs = INITIAL_BACKOFF_MS
                        continue
                    }
                    val msg = e.message?.take(48).orEmpty().ifBlank { "Connection lost" }
                    onStateChanged(ConnectionState.RECONNECTING, msg)
                    delay(backoffMs)
                    backoffMs = (backoffMs * 2).coerceAtMost(MAX_BACKOFF_MS)
                } finally {
                    streamConnected.set(false)
                    activeCall.compareAndSet(call, null)
                }
            }
        }
    }

    fun reconnectNowIfStale(force: Boolean = false): Boolean {
        if (force) {
            val hasCall = activeCall.get() != null
            val wasConnected = streamConnected.getAndSet(false)
            if (!hasCall && !wasConnected) return false
            reconnectRequested.set(true)
            onStateChanged(ConnectionState.RECONNECTING, "Reconnecting…")
            cancelActiveCallAsync(evictStreamPool = true)
            return true
        }
        return checkStreamStaleness(
            staleThresholdMs = NETWORK_RECONNECT_STALE_MS,
            reason = "Reconnecting…",
        )
    }

    fun stop() {
        streamConnected.set(false)
        reconnectRequested.set(false)
        streamJob?.cancel()
        streamJob = null
        heartbeatJob?.cancel()
        heartbeatJob = null
        watchdogJob?.cancel()
        watchdogJob = null
        cancelActiveCallAsync(evictStreamPool = false)
    }

    fun shutdown() {
        streamConnected.set(false)
        reconnectRequested.set(false)
        streamJob?.cancel()
        streamJob = null
        heartbeatJob?.cancel()
        heartbeatJob = null
        watchdogJob?.cancel()
        watchdogJob = null
        val callToCancel = activeCall.getAndSet(null)
        runOffThread("voxloop-tv-shutdown") {
            runCatching { callToCancel?.cancel() }
            runCatching { streamClient.dispatcher.cancelAll() }
            runCatching { streamClient.connectionPool.evictAll() }
            runCatching { registerClient.dispatcher.cancelAll() }
            runCatching { registerClient.connectionPool.evictAll() }
        }
    }

    internal fun recordStreamActivity(markConnected: Boolean = false) {
        lastStreamActivityMs.set(clockMs())
        if (markConnected) {
            streamConnected.set(true)
        }
    }

    internal fun isStreamStale(staleThresholdMs: Long = STREAM_STALE_MS): Boolean {
        if (!streamConnected.get()) return false
        return (clockMs() - lastStreamActivityMs.get()) > staleThresholdMs
    }

    internal fun checkStreamStaleness(
        staleThresholdMs: Long = STREAM_STALE_MS,
        reason: String = "Stream timed out",
    ): Boolean {
        if (!isStreamStale(staleThresholdMs)) return false
        if (!streamConnected.compareAndSet(true, false)) return false
        reconnectRequested.set(true)
        onStateChanged(ConnectionState.RECONNECTING, reason)
        cancelActiveCallAsync(evictStreamPool = true)
        return true
    }

    internal fun setActiveCallForTest(call: Call?) {
        activeCall.set(call)
    }

    private fun cancelActiveCallAsync(evictStreamPool: Boolean) {
        val callToCancel = activeCall.getAndSet(null)
        if (callToCancel == null && !evictStreamPool) return
        runOffThread("voxloop-tv-stop") {
            runCatching { callToCancel?.cancel() }
            if (evictStreamPool) {
                runCatching { streamClient.connectionPool.evictAll() }
            }
        }
    }

    private fun runOffThread(threadName: String, block: () -> Unit) {
        Thread(
            { runCatching(block) },
            threadName,
        ).apply {
            isDaemon = true
        }.start()
    }

    private fun registerDevice(
        baseUrl: String,
        token: String,
        deviceId: String,
        deviceName: String,
    ): Boolean {
        return runCatching {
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

            registerClient.newCall(requestBuilder.build()).execute().use { response ->
                response.isSuccessful
            }
        }.getOrDefault(false)
    }

    companion object {
        private val JSON_MEDIA_TYPE = "application/json; charset=utf-8".toMediaType()
        private const val HEARTBEAT_INTERVAL_MS = 60_000L
        internal const val WATCHDOG_INTERVAL_MS = 15_000L
        internal const val STREAM_STALE_MS = 45_000L
        internal const val NETWORK_RECONNECT_STALE_MS = 15_000L
        private const val INITIAL_BACKOFF_MS = 1_000L
        private const val MAX_BACKOFF_MS = 15_000L
    }
}
