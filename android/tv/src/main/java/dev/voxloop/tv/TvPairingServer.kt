package dev.voxloop.tv

import java.io.BufferedInputStream
import java.io.ByteArrayOutputStream
import java.io.OutputStream
import java.net.Inet4Address
import java.net.NetworkInterface
import java.net.ServerSocket
import java.net.Socket
import java.net.SocketException
import java.net.URLDecoder
import java.nio.charset.StandardCharsets
import java.security.SecureRandom
import java.util.Locale
import java.util.concurrent.atomic.AtomicBoolean

data class PairingPayload(
    val serverUrl: String,
    val token: String,
    val deviceName: String,
)

data class LocalAddresses(
    val lanIp: String?,
    val tailscaleIp: String?,
)

data class PairingHttpResponse(
    val statusCode: Int,
    val statusText: String,
    val contentType: String,
    val body: String,
)

class TvPairingServer(
    private val currentServerUrlProvider: () -> String,
    private val currentDeviceNameProvider: () -> String,
    private val onPaired: (PairingPayload) -> Unit,
    private val preferredPort: Int = DEFAULT_PORT,
) {
    private val running = AtomicBoolean(false)
    @Volatile
    private var serverSocket: ServerSocket? = null
    @Volatile
    private var acceptThread: Thread? = null

    var port: Int = 0
        private set

    var pin: String = ""
        private set

    fun start(): Boolean {
        if (running.getAndSet(true)) return true
        pin = generatePin()
        val socket = openServerSocket(preferredPort)
        if (socket == null) {
            running.set(false)
            return false
        }
        serverSocket = socket
        port = socket.localPort

        val thread = Thread({
            while (running.get() && !socket.isClosed) {
                val client = try {
                    socket.accept()
                } catch (_: SocketException) {
                    break
                } catch (_: Exception) {
                    if (!running.get()) break else continue
                }
                handleClient(client)
            }
        }, "VoxLoopTvPairingServer").apply {
            isDaemon = true
        }
        acceptThread = thread
        thread.start()
        return true
    }

    fun stop() {
        if (!running.getAndSet(false)) return
        runCatching { serverSocket?.close() }
        serverSocket = null
        acceptThread = null
    }

    private fun openServerSocket(preferred: Int): ServerSocket? {
        return runCatching {
            ServerSocket(preferred).apply { reuseAddress = true }
        }.getOrNull() ?: runCatching {
            ServerSocket(0).apply { reuseAddress = true }
        }.getOrNull()
    }

    private fun handleClient(socket: Socket) {
        try {
            socket.soTimeout = SOCKET_TIMEOUT_MS
            val input = BufferedInputStream(socket.getInputStream())
            val headerBytes = readUntilHeaderEnd(input, MAX_HEADER_BYTES) ?: return
            val headerText = String(headerBytes, StandardCharsets.ISO_8859_1)
            val lines = headerText.split("\r\n")
            if (lines.isEmpty()) return

            val requestParts = lines[0].trim().split(' ')
            if (requestParts.size < 2) return
            val method = requestParts[0].uppercase(Locale.US)
            val target = requestParts[1]

            var contentLength = 0
            for (i in 1 until lines.size) {
                val line = lines[i]
                val colon = line.indexOf(':')
                if (colon <= 0) continue
                val key = line.substring(0, colon).trim()
                if (key.equals("Content-Length", ignoreCase = true)) {
                    contentLength = line.substring(colon + 1).trim().toIntOrNull()?.coerceIn(0, MAX_BODY_BYTES) ?: 0
                }
            }

            val body = if (contentLength > 0) {
                val buf = ByteArray(contentLength)
                var readTotal = 0
                while (readTotal < contentLength) {
                    val n = input.read(buf, readTotal, contentLength - readTotal)
                    if (n <= 0) break
                    readTotal += n
                }
                String(buf, 0, readTotal, StandardCharsets.UTF_8)
            } else {
                ""
            }

            val response = handleRequest(
                method = method,
                target = target,
                body = body,
                expectedPin = pin,
                currentServerUrl = currentServerUrlProvider(),
                currentDeviceName = currentDeviceNameProvider(),
                onPaired = onPaired,
            )
            writeHttpResponse(socket.getOutputStream(), response)
        } catch (_: Exception) {
            // Ignore malformed/aborted client connections cleanly
        } finally {
            runCatching { socket.close() }
        }
    }

    private fun readUntilHeaderEnd(input: BufferedInputStream, maxBytes: Int): ByteArray? {
        val out = ByteArrayOutputStream()
        var matched = 0
        while (out.size() < maxBytes) {
            val b = input.read()
            if (b == -1) return null
            out.write(b)
            matched = when {
                (matched == 0 || matched == 2) && b == '\r'.code -> matched + 1
                (matched == 1 || matched == 3) && b == '\n'.code -> matched + 1
                b == '\r'.code -> 1
                else -> 0
            }
            if (matched == 4) {
                return out.toByteArray()
            }
        }
        return null
    }

    private fun writeHttpResponse(out: OutputStream, response: PairingHttpResponse) {
        val bodyBytes = response.body.toByteArray(StandardCharsets.UTF_8)
        val headers = buildString {
            append("HTTP/1.1 ").append(response.statusCode).append(' ').append(response.statusText).append("\r\n")
            append("Content-Type: ").append(response.contentType).append("\r\n")
            append("Content-Length: ").append(bodyBytes.size).append("\r\n")
            append("Cache-Control: no-store\r\n")
            append("Connection: close\r\n")
            append("\r\n")
        }
        out.write(headers.toByteArray(StandardCharsets.ISO_8859_1))
        out.write(bodyBytes)
        out.flush()
    }

    companion object {
        const val DEFAULT_PORT = 8799
        private const val SOCKET_TIMEOUT_MS = 5_000
        private const val MAX_HEADER_BYTES = 16 * 1024
        private const val MAX_BODY_BYTES = 32 * 1024
        private val random = SecureRandom()

        fun generatePin(): String = String.format(Locale.US, "%06d", random.nextInt(1_000_000))

        fun discoverLocalAddresses(): LocalAddresses {
            var lanIp: String? = null
            var tailscaleIp: String? = null
            var fallbackIp: String? = null

            runCatching {
                val interfaces = NetworkInterface.getNetworkInterfaces() ?: return@runCatching
                while (interfaces.hasMoreElements()) {
                    val iface = interfaces.nextElement()
                    if (!iface.isUp || iface.isLoopback) continue
                    val addrs = iface.inetAddresses
                    while (addrs.hasMoreElements()) {
                        val addr = addrs.nextElement()
                        if (addr !is Inet4Address || addr.isLoopbackAddress || addr.isLinkLocalAddress) continue
                        val host = addr.hostAddress ?: continue
                        val octets = addr.address
                        val b0 = octets[0].toInt() and 0xFF
                        val b1 = octets[1].toInt() and 0xFF
                        when {
                            b0 == 100 && b1 in 64..127 -> {
                                if (tailscaleIp == null) tailscaleIp = host
                            }

                            b0 == 192 && b1 == 168 -> {
                                if (lanIp == null) lanIp = host
                            }

                            b0 == 10 -> {
                                if (lanIp == null) lanIp = host
                            }

                            b0 == 172 && b1 in 16..31 -> {
                                if (lanIp == null) lanIp = host
                            }

                            else -> {
                                if (fallbackIp == null) fallbackIp = host
                            }
                        }
                    }
                }
            }
            return LocalAddresses(
                lanIp = lanIp ?: fallbackIp ?: tailscaleIp,
                tailscaleIp = tailscaleIp,
            )
        }

        fun parseQueryParams(rawQuery: String): Map<String, String> {
            return parseUrlEncoded(rawQuery)
        }

        fun parseFormBody(body: String): Map<String, String> {
            return parseUrlEncoded(body)
        }

        fun constantTimeEquals(a: String, b: String): Boolean {
            val aBytes = a.toByteArray(StandardCharsets.UTF_8)
            val bBytes = b.toByteArray(StandardCharsets.UTF_8)
            val maxLen = maxOf(aBytes.size, bBytes.size)
            var diff = aBytes.size xor bBytes.size
            for (i in 0 until maxLen) {
                val av = if (i < aBytes.size) aBytes[i].toInt() else 0
                val bv = if (i < bBytes.size) bBytes[i].toInt() else 0
                diff = diff or (av xor bv)
            }
            return diff == 0
        }

        fun handleRequest(
            method: String,
            target: String,
            body: String,
            expectedPin: String,
            currentServerUrl: String,
            currentDeviceName: String,
            onPaired: (PairingPayload) -> Unit,
        ): PairingHttpResponse {
            val qIdx = target.indexOf('?')
            val path = if (qIdx >= 0) target.substring(0, qIdx) else target
            val query = if (qIdx >= 0) target.substring(qIdx + 1) else ""

            return when {
                method == "GET" && (path == "/" || path == "/index.html") -> {
                    val params = parseQueryParams(query)
                    val suppliedPin = params["pin"]?.trim().orEmpty()
                    if (suppliedPin.isNotEmpty() && !constantTimeEquals(suppliedPin, expectedPin)) {
                        PairingHttpResponse(
                            statusCode = 403,
                            statusText = "Forbidden",
                            contentType = "text/html; charset=utf-8",
                            body = renderStatusPage(
                                title = "Invalid Pairing PIN",
                                message = "The PIN in this link does not match your TV. Scan the current QR code on your TV screen.",
                                isSuccess = false,
                            ),
                        )
                    } else {
                        PairingHttpResponse(
                            statusCode = 200,
                            statusText = "OK",
                            contentType = "text/html; charset=utf-8",
                            body = renderPairingForm(
                                prefilledPin = suppliedPin,
                                currentServerUrl = currentServerUrl,
                                currentDeviceName = currentDeviceName,
                            ),
                        )
                    }
                }

                method == "POST" && path == "/pair" -> {
                    val form = parseFormBody(body)
                    val suppliedPin = form["pin"].orEmpty().trim()
                    if (expectedPin.isBlank() || !constantTimeEquals(suppliedPin, expectedPin)) {
                        return PairingHttpResponse(
                            statusCode = 403,
                            statusText = "Forbidden",
                            contentType = "text/html; charset=utf-8",
                            body = renderStatusPage(
                                title = "Invalid Pairing PIN",
                                message = "The 6-digit PIN did not match. Check the PIN shown on your TV and try again.",
                                isSuccess = false,
                            ),
                        )
                    }
                    val normalizedUrl = TvPrefs.normalizeServerUrl(form["server_url"].orEmpty())
                    if (!TvWebActions.isAllowedUrl(normalizedUrl)) {
                        return PairingHttpResponse(
                            statusCode = 400,
                            statusText = "Bad Request",
                            contentType = "text/html; charset=utf-8",
                            body = renderStatusPage(
                                title = "Invalid Server URL",
                                message = "Please enter a valid http:// or https:// server address.",
                                isSuccess = false,
                            ),
                        )
                    }
                    val token = form["token"].orEmpty().trim()
                    val deviceName = form["device_name"].orEmpty().trim().ifEmpty { currentDeviceName }
                    onPaired(
                        PairingPayload(
                            serverUrl = normalizedUrl,
                            token = token,
                            deviceName = deviceName,
                        )
                    )
                    PairingHttpResponse(
                        statusCode = 200,
                        statusText = "OK",
                        contentType = "text/html; charset=utf-8",
                        body = renderStatusPage(
                            title = "Connected!",
                            message = "Your TV ($deviceName) is now connecting to $normalizedUrl. You can close this tab.",
                            isSuccess = true,
                        ),
                    )
                }

                else -> PairingHttpResponse(
                    statusCode = 404,
                    statusText = "Not Found",
                    contentType = "text/plain; charset=utf-8",
                    body = "Not found",
                )
            }
        }

        private fun parseUrlEncoded(raw: String): Map<String, String> {
            if (raw.isBlank()) return emptyMap()
            val result = LinkedHashMap<String, String>()
            for (pair in raw.split('&')) {
                if (pair.isEmpty()) continue
                val eq = pair.indexOf('=')
                val rawKey = if (eq >= 0) pair.substring(0, eq) else pair
                val rawVal = if (eq >= 0) pair.substring(eq + 1) else ""
                val key = decodeComponent(rawKey)
                val value = decodeComponent(rawVal)
                if (key.isNotEmpty()) {
                    result[key] = value
                }
            }
            return result
        }

        private fun decodeComponent(raw: String): String {
            return runCatching {
                URLDecoder.decode(raw, StandardCharsets.UTF_8.name())
            }.getOrDefault(raw)
        }

        private fun htmlEscape(raw: String): String {
            return buildString(raw.length) {
                for (ch in raw) {
                    when (ch) {
                        '&' -> append("&amp;")
                        '<' -> append("&lt;")
                        '>' -> append("&gt;")
                        '"' -> append("&quot;")
                        '\'' -> append("&#39;")
                        else -> append(ch)
                    }
                }
            }
        }

        private fun renderPairingForm(
            prefilledPin: String,
            currentServerUrl: String,
            currentDeviceName: String,
        ): String {
            val escapedUrl = htmlEscape(currentServerUrl)
            val escapedName = htmlEscape(currentDeviceName)
            val escapedPin = htmlEscape(prefilledPin)
            val pinSection = if (prefilledPin.isNotEmpty()) {
                """<input type="hidden" name="pin" value="$escapedPin" />"""
            } else {
                """
                <label for="pin">6-Digit TV PIN</label>
                <input id="pin" name="pin" type="text" inputmode="numeric" pattern="[0-9]{6}" maxlength="6" placeholder="123456" required autocomplete="off" />
                """.trimIndent()
            }
            return """
                <!DOCTYPE html>
                <html lang="en">
                <head>
                  <meta charset="utf-8" />
                  <meta name="viewport" content="width=device-width, initial-scale=1" />
                  <title>Connect VoxLoop TV</title>
                  <style>
                    * { box-sizing: border-box; }
                    body {
                      margin: 0;
                      padding: 20px;
                      min-height: 100vh;
                      display: flex;
                      align-items: center;
                      justify-content: center;
                      background: #0D0F14;
                      color: #F5F6FA;
                      font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif;
                    }
                    .card {
                      width: 100%;
                      max-width: 440px;
                      background: #161821;
                      border: 1px solid #2A2E3B;
                      border-radius: 16px;
                      padding: 24px;
                    }
                    h1 { margin: 0 0 6px; font-size: 22px; font-weight: 700; }
                    p.sub { margin: 0 0 20px; color: #9EA4B8; font-size: 14px; line-height: 1.4; }
                    label { display: block; margin: 14px 0 6px; color: #9EA4B8; font-size: 13px; font-weight: 600; }
                    input[type="text"], input[type="url"], input[type="password"] {
                      width: 100%;
                      min-height: 48px;
                      padding: 12px 14px;
                      border-radius: 10px;
                      border: 1px solid #2A2E3B;
                      background: #1E212D;
                      color: #F5F6FA;
                      font-size: 16px;
                      outline: none;
                    }
                    input:focus { border-color: #FF5A1F; }
                    .hint { margin: 5px 0 0; color: #6D7388; font-size: 12px; }
                    button {
                      margin-top: 22px;
                      width: 100%;
                      min-height: 52px;
                      border: none;
                      border-radius: 12px;
                      background: #FF5A1F;
                      color: #0D0F14;
                      font-size: 16px;
                      font-weight: 700;
                      cursor: pointer;
                    }
                    button:active { background: #FF7442; }
                  </style>
                </head>
                <body>
                  <div class="card">
                    <h1>Connect VoxLoop TV</h1>
                    <p class="sub">Enter your VoxLoop server details and give this TV a friendly name.</p>
                    <form method="POST" action="/pair">
                      $pinSection
                      <label for="device_name">TV Name</label>
                      <input id="device_name" name="device_name" type="text" placeholder="Living Room TV" value="$escapedName" autocomplete="off" />
                      <p class="hint">Give each TV a clear name (e.g. Living Room TV, Bedroom Box).</p>
                      <label for="server_url">Server URL</label>
                      <input id="server_url" name="server_url" type="url" inputmode="url" placeholder="https://your-server:8452" value="$escapedUrl" required autocomplete="off" />
                      <label for="token">Bearer Token (optional)</label>
                      <input id="token" name="token" type="password" placeholder="Leave blank if not required" autocomplete="off" />
                      <button type="submit">Connect TV</button>
                    </form>
                  </div>
                </body>
                </html>
            """.trimIndent()
        }

        private fun renderStatusPage(title: String, message: String, isSuccess: Boolean): String {
            val badgeBg = if (isSuccess) "rgba(34,197,94,0.15)" else "rgba(239,68,68,0.15)"
            val badgeColor = if (isSuccess) "#22C55E" else "#EF4444"
            val badgeText = if (isSuccess) "CONNECTED" else "ERROR"
            return """
                <!DOCTYPE html>
                <html lang="en">
                <head>
                  <meta charset="utf-8" />
                  <meta name="viewport" content="width=device-width, initial-scale=1" />
                  <title>${htmlEscape(title)}</title>
                  <style>
                    body {
                      margin: 0;
                      padding: 20px;
                      min-height: 100vh;
                      display: flex;
                      align-items: center;
                      justify-content: center;
                      background: #0D0F14;
                      color: #F5F6FA;
                      font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif;
                    }
                    .card {
                      width: 100%;
                      max-width: 420px;
                      background: #161821;
                      border: 1px solid #2A2E3B;
                      border-radius: 16px;
                      padding: 28px 24px;
                      text-align: center;
                    }
                    .pill {
                      display: inline-block;
                      padding: 5px 12px;
                      border-radius: 999px;
                      background: $badgeBg;
                      color: $badgeColor;
                      font-size: 12px;
                      font-weight: 700;
                      letter-spacing: 0.06em;
                    }
                    h1 { margin: 14px 0 10px; font-size: 22px; }
                    p { margin: 0; color: #9EA4B8; font-size: 15px; line-height: 1.5; }
                  </style>
                </head>
                <body>
                  <div class="card">
                    <span class="pill">$badgeText</span>
                    <h1>${htmlEscape(title)}</h1>
                    <p>${htmlEscape(message)}</p>
                  </div>
                </body>
                </html>
            """.trimIndent()
        }
    }
}
