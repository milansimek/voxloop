package dev.voxloop.android

import okhttp3.Request
import okhttp3.Response
import okhttp3.sse.EventSource
import okhttp3.sse.EventSourceListener
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNotSame
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.BufferedReader
import java.io.InputStreamReader
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.ServerSocket
import java.net.Socket
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference
import javax.net.SocketFactory

class VoxLoopApiClientTest {

    private class CallerThreadGuardingSocketFactory(
        private val callerThread: Thread,
    ) : SocketFactory() {
        val closedOnCallerThread = AtomicBoolean(false)
        val firstCloseThread = AtomicReference<Thread?>(null)
        val closeLatch = CountDownLatch(1)

        private fun onSocketClose() {
            val current = Thread.currentThread()
            if (current === callerThread) {
                closedOnCallerThread.set(true)
            }
            firstCloseThread.compareAndSet(null, current)
            closeLatch.countDown()
        }

        private inner class GuardingSocket : Socket() {
            override fun close() {
                onSocketClose()
                super.close()
            }
        }

        override fun createSocket(): Socket = GuardingSocket()

        override fun createSocket(host: String, port: Int): Socket =
            GuardingSocket().apply { connect(InetSocketAddress(host, port)) }

        override fun createSocket(host: String, port: Int, localHost: InetAddress, localPort: Int): Socket =
            GuardingSocket().apply {
                bind(InetSocketAddress(localHost, localPort))
                connect(InetSocketAddress(host, port))
            }

        override fun createSocket(host: InetAddress, port: Int): Socket =
            GuardingSocket().apply { connect(InetSocketAddress(host, port)) }

        override fun createSocket(
            address: InetAddress,
            port: Int,
            localAddress: InetAddress,
            localPort: Int,
        ): Socket = GuardingSocket().apply {
            bind(InetSocketAddress(localAddress, localPort))
            connect(InetSocketAddress(address, port))
        }
    }

    private fun startHoldingSseServer(): Pair<ServerSocket, Thread> {
        val server = ServerSocket(0, 1, InetAddress.getLoopbackAddress())
        val thread = Thread(
            {
                runCatching {
                    server.accept().use { clientSocket ->
                        val reader = BufferedReader(InputStreamReader(clientSocket.getInputStream()))
                        while (true) {
                            val line = reader.readLine() ?: break
                            if (line.isEmpty()) break
                        }
                        val out = clientSocket.getOutputStream()
                        out.write(
                            (
                                "HTTP/1.1 200 OK\r\n" +
                                    "Content-Type: text/event-stream\r\n" +
                                    "Cache-Control: no-cache\r\n" +
                                    "\r\n" +
                                    ": keepalive\n\n"
                                ).toByteArray(Charsets.UTF_8),
                        )
                        out.flush()
                        // Hold connection open until client closes its socket.
                        while (clientSocket.getInputStream().read() != -1) {
                            // wait for EOF
                        }
                    }
                }
            },
            "test-sse-server",
        ).apply {
            isDaemon = true
            start()
        }
        return server to thread
    }

    @Test
    fun shutdownClosesActiveSseSocketOffCallerThread() {
        val callerThread = Thread.currentThread()
        val socketFactory = CallerThreadGuardingSocketFactory(callerThread)
        val (server, serverThread) = startHoldingSseServer()
        val apiClient = VoxLoopApiClient(socketFactory = socketFactory)

        try {
            val openedLatch = CountDownLatch(1)
            apiClient.openEventStream(
                serverUrl = "http://127.0.0.1:${server.localPort}",
                token = "",
                deviceId = "test-device",
                listener = object : EventSourceListener() {
                    override fun onOpen(eventSource: EventSource, response: Response) {
                        openedLatch.countDown()
                    }
                },
            )
            assertTrue("SSE stream should open against local server", openedLatch.await(5, TimeUnit.SECONDS))

            apiClient.shutdown()

            assertTrue(
                "shutdown() should close the open SSE socket asynchronously",
                socketFactory.closeLatch.await(5, TimeUnit.SECONDS),
            )
            assertFalse(
                "Socket.close() must never run on the caller thread",
                socketFactory.closedOnCallerThread.get(),
            )
            val closer = socketFactory.firstCloseThread.get()
            assertNotNull(closer)
            assertNotSame(callerThread, closer)
            assertTrue("Teardown thread should be a daemon thread", closer!!.isDaemon)
        } finally {
            apiClient.shutdown()
            runCatching { server.close() }
            serverThread.join(2_000L)
        }
    }

    @Test
    fun cancelEventSourceAsyncClosesActiveSseSocketOffCallerThread() {
        val callerThread = Thread.currentThread()
        val socketFactory = CallerThreadGuardingSocketFactory(callerThread)
        val (server, serverThread) = startHoldingSseServer()
        val apiClient = VoxLoopApiClient(socketFactory = socketFactory)

        try {
            val openedLatch = CountDownLatch(1)
            val eventSource = apiClient.openEventStream(
                serverUrl = "http://127.0.0.1:${server.localPort}",
                token = "",
                deviceId = "test-device",
                listener = object : EventSourceListener() {
                    override fun onOpen(eventSource: EventSource, response: Response) {
                        openedLatch.countDown()
                    }
                },
            )
            assertTrue("SSE stream should open against local server", openedLatch.await(5, TimeUnit.SECONDS))

            val cancelThread = VoxLoopApiClient.cancelEventSourceAsync(eventSource)
            assertNotNull(cancelThread)
            assertTrue(
                "cancelEventSourceAsync() should close the open SSE socket asynchronously",
                socketFactory.closeLatch.await(5, TimeUnit.SECONDS),
            )
            assertFalse(
                "Socket.close() must never run on the caller thread",
                socketFactory.closedOnCallerThread.get(),
            )
            val closer = socketFactory.firstCloseThread.get()
            assertNotNull(closer)
            assertNotSame(callerThread, closer)
            assertTrue("SSE close thread should be a daemon thread", closer!!.isDaemon)
        } finally {
            apiClient.shutdown()
            runCatching { server.close() }
            serverThread.join(2_000L)
        }
    }

    @Test
    fun cancelEventSourceAsyncHandlesNullAndExceptionsOffCallerThread() {
        assertNull(VoxLoopApiClient.cancelEventSourceAsync(null))

        val callerThread = Thread.currentThread()
        val cancelCount = AtomicInteger(0)
        val cancelThreadRef = AtomicReference<Thread?>(null)
        val doneLatch = CountDownLatch(1)
        val fakeEventSource = object : EventSource {
            override fun request(): Request = Request.Builder().url("http://127.0.0.1/stream").build()
            override fun cancel() {
                cancelCount.incrementAndGet()
                cancelThreadRef.set(Thread.currentThread())
                doneLatch.countDown()
                throw IllegalStateException("simulated close failure")
            }
        }

        val thread = VoxLoopApiClient.cancelEventSourceAsync(fakeEventSource)
        assertNotNull(thread)
        assertTrue(doneLatch.await(5, TimeUnit.SECONDS))
        thread!!.join(2_000L)
        assertEquals(1, cancelCount.get())
        assertNotSame(callerThread, cancelThreadRef.get())
        assertTrue(cancelThreadRef.get()!!.isDaemon)
    }

    @Test
    fun parseDispatchConfigResponseExtractsDefaultTarget() {
        val configured = VoxLoopApiClient.parseDispatchConfigResponse(
            """{"default_target":"Main Workspace","friendly_names_enabled":true}""",
        )
        assertEquals("Main Workspace", configured.defaultTarget)

        val nullTarget = VoxLoopApiClient.parseDispatchConfigResponse(
            """{"default_target":null,"friendly_names_enabled":true}""",
        )
        assertNull(nullTarget.defaultTarget)

        val blankTarget = VoxLoopApiClient.parseDispatchConfigResponse(
            """{"default_target":"   "}""",
        )
        assertNull(blankTarget.defaultTarget)
    }
}
