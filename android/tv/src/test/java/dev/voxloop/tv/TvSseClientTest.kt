package dev.voxloop.tv

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import okhttp3.Call
import okhttp3.Callback
import okhttp3.Request
import okhttp3.Response
import okio.Timeout
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.BufferedReader
import java.io.InputStreamReader
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong

class TvSseClientTest {

    private class FakeCall(
        private val throwOnCancel: Boolean = false,
    ) : Call {
        val cancelLatch = CountDownLatch(1)
        val cancelCount = AtomicInteger(0)
        val cancelThreadId = AtomicLong(-1L)
        private val canceledFlag = AtomicBoolean(false)

        override fun request(): Request = Request.Builder().url("https://example.org/stream").build()

        override fun execute(): Response = throw UnsupportedOperationException("not used")

        override fun enqueue(responseCallback: Callback) = throw UnsupportedOperationException("not used")

        override fun cancel() {
            canceledFlag.set(true)
            cancelCount.incrementAndGet()
            cancelThreadId.set(Thread.currentThread().id)
            cancelLatch.countDown()
            if (throwOnCancel) {
                throw RuntimeException("simulated close failure")
            }
        }

        override fun isExecuted(): Boolean = false

        override fun isCanceled(): Boolean = canceledFlag.get()

        override fun timeout(): Timeout = Timeout.NONE

        override fun clone(): Call = this
    }

    @Test
    fun healthyKeepalivesDoNotTriggerStaleness() {
        val nowMs = AtomicLong(1_000L)
        val states = CopyOnWriteArrayList<Pair<ConnectionState, String>>()
        val client = TvSseClient(
            onStateChanged = { state, detail -> states.add(state to detail) },
            onEvent = {},
            clockMs = { nowMs.get() },
        )
        val call = FakeCall()
        client.setActiveCallForTest(call)
        client.recordStreamActivity(markConnected = true)

        repeat(5) {
            nowMs.addAndGet(15_000L)
            assertFalse(client.isStreamStale())
            assertFalse(client.checkStreamStaleness())
            client.recordStreamActivity()
        }

        nowMs.addAndGet(45_000L)
        assertFalse(client.isStreamStale())
        assertFalse(client.checkStreamStaleness())
        assertEquals(0, call.cancelCount.get())
        assertTrue(states.isEmpty())
    }

    @Test
    fun silenceOver45SecondsTriggersStalenessAndCancelsCallOffThread() {
        val nowMs = AtomicLong(10_000L)
        val states = CopyOnWriteArrayList<Pair<ConnectionState, String>>()
        val client = TvSseClient(
            onStateChanged = { state, detail -> states.add(state to detail) },
            onEvent = {},
            clockMs = { nowMs.get() },
        )
        val call = FakeCall()
        client.setActiveCallForTest(call)
        client.recordStreamActivity(markConnected = true)

        nowMs.addAndGet(45_001L)
        assertTrue(client.isStreamStale())

        val callingThreadId = Thread.currentThread().id
        assertTrue(client.checkStreamStaleness())
        assertTrue("Expected call.cancel() to run off-thread", call.cancelLatch.await(3, TimeUnit.SECONDS))
        assertEquals(1, call.cancelCount.get())
        assertNotEquals(callingThreadId, call.cancelThreadId.get())
        assertEquals(ConnectionState.RECONNECTING, states.last().first)

        // Subsequent checks do not re-trigger until the stream reconnects.
        assertFalse(client.checkStreamStaleness())
    }

    @Test
    fun reconnectNowIfStaleRespectsThresholdAndForceFlag() {
        val nowMs = AtomicLong(5_000L)
        val client = TvSseClient(
            onStateChanged = { _, _ -> },
            onEvent = {},
            clockMs = { nowMs.get() },
        )

        val healthyCall = FakeCall()
        client.setActiveCallForTest(healthyCall)
        client.recordStreamActivity(markConnected = true)

        nowMs.addAndGet(10_000L)
        assertFalse(client.reconnectNowIfStale(force = false))
        assertEquals(0, healthyCall.cancelCount.get())

        nowMs.addAndGet(6_000L) // 16s total silence (> 15s network reconnect threshold)
        assertTrue(client.reconnectNowIfStale(force = false))
        assertTrue(healthyCall.cancelLatch.await(3, TimeUnit.SECONDS))
        assertEquals(1, healthyCall.cancelCount.get())

        val freshCall = FakeCall()
        client.setActiveCallForTest(freshCall)
        client.recordStreamActivity(markConnected = true)
        nowMs.addAndGet(1_000L)

        val callingThreadId = Thread.currentThread().id
        assertTrue(client.reconnectNowIfStale(force = true))
        assertTrue(freshCall.cancelLatch.await(3, TimeUnit.SECONDS))
        assertNotEquals(callingThreadId, freshCall.cancelThreadId.get())
    }

    @Test
    fun stopCancelsActiveCallOffCallingThreadWithoutThrowing() {
        val client = TvSseClient(
            onStateChanged = { _, _ -> },
            onEvent = {},
        )
        val call = FakeCall(throwOnCancel = true)
        client.setActiveCallForTest(call)

        val callingThreadId = Thread.currentThread().id
        client.stop()

        assertTrue("Expected stop() to cancel activeCall asynchronously", call.cancelLatch.await(3, TimeUnit.SECONDS))
        assertEquals(1, call.cancelCount.get())
        assertNotEquals(callingThreadId, call.cancelThreadId.get())
    }

    @Test
    fun watchdogBreaksOutOfSilentHalfOpenSseSocketAndReconnects() {
        val nowMs = AtomicLong(1_000L)
        val streamConnections = AtomicInteger(0)
        val firstEventLatch = CountDownLatch(1)
        val reconnectingLatch = CountDownLatch(1)
        val reconnectedLatch = CountDownLatch(1)
        val openSockets = CopyOnWriteArrayList<Socket>()

        val server = ServerSocket(0, 16, InetAddress.getByName("127.0.0.1"))
        val serverRunning = AtomicBoolean(true)
        val serverThread = Thread {
            while (serverRunning.get()) {
                val socket = runCatching { server.accept() }.getOrNull() ?: break
                openSockets.add(socket)
                Thread {
                    runCatching {
                        val reader = BufferedReader(InputStreamReader(socket.getInputStream()))
                        val requestLine = reader.readLine().orEmpty()
                        while (true) {
                            val header = reader.readLine() ?: break
                            if (header.isEmpty()) break
                        }
                        val out = socket.getOutputStream()
                        if (requestLine.startsWith("POST /api/v1/voice/devices/register")) {
                            val resp = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}"
                            out.write(resp.toByteArray())
                            out.flush()
                            socket.close()
                        } else if (requestLine.startsWith("GET /api/v1/voice/stream")) {
                            val count = streamConnections.incrementAndGet()
                            val body = if (count == 1) {
                                ": ping\n\nevent: open_url\ndata: {\"id\":\"e1\",\"url\":\"https://example.org\",\"target_device\":\"tv-test-1\"}\n\n"
                            } else {
                                ": ping\n\n"
                            }
                            val resp = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\n\r\n$body"
                            out.write(resp.toByteArray())
                            out.flush()
                            if (count >= 2) {
                                reconnectedLatch.countDown()
                            }
                            // Hold socket open silently to simulate a half-open zombie TCP tunnel.
                            while (serverRunning.get() && !socket.isClosed) {
                                Thread.sleep(25)
                            }
                        } else {
                            socket.close()
                        }
                    }
                }.apply { isDaemon = true }.start()
            }
        }.apply { isDaemon = true }
        serverThread.start()

        val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        val client = TvSseClient(
            onStateChanged = { state, _ ->
                if (state == ConnectionState.RECONNECTING && firstEventLatch.count == 0L) {
                    reconnectingLatch.countDown()
                }
            },
            onEvent = {
                firstEventLatch.countDown()
            },
            clockMs = { nowMs.get() },
            watchdogIntervalMs = 25L,
        )

        try {
            client.start(
                scope = scope,
                serverUrl = "http://127.0.0.1:${server.localPort}",
                token = "",
                deviceId = "tv-test-1",
                deviceName = "Test TV",
            )

            assertTrue("Expected initial SSE event", firstEventLatch.await(5, TimeUnit.SECONDS))
            // Advance clock past the 45s staleness window while the server sends nothing.
            nowMs.addAndGet(50_000L)
            assertTrue("Expected RECONNECTING transition", reconnectingLatch.await(5, TimeUnit.SECONDS))
            assertTrue("Expected watchdog to force reconnect on silent socket", reconnectedLatch.await(5, TimeUnit.SECONDS))
            assertTrue(streamConnections.get() >= 2)
        } finally {
            serverRunning.set(false)
            client.shutdown()
            scope.cancel()
            runCatching { server.close() }
            openSockets.forEach { runCatching { it.close() } }
        }
    }
}
