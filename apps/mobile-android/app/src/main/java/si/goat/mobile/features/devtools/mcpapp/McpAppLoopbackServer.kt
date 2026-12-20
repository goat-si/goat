package si.goat.mobile.features.devtools.mcpapp

import java.io.BufferedReader
import java.io.InputStreamReader
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.net.URLEncoder
import java.security.MessageDigest
import java.security.SecureRandom
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Loopback-only (`127.0.0.1`) HTTP server for rendering Pen-fetched MCP App HTML inside
 * [McpAppWebViewHost] without `about:blank` / empty `src` failures (`P0-18`, `S5-01`).
 *
 * Security invariants:
 * - Binds strictly to `127.0.0.1` on an ephemeral port (`0`).
 * - Rejects any request whose `Host` header does not match `127.0.0.1:<port>` (DNS rebinding protection).
 * - Requires a cryptographically random 128-bit route token verified with constant-time comparison.
 * - Enforces a strict `Content-Security-Policy`, `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`,
 *   and `Cache-Control: no-store`.
 */
internal class McpAppLoopbackServer {

    private data class HostedAsset(
        val token: String,
        val fileName: String,
        val bytes: ByteArray,
        val contentType: String,
        val csp: String,
        val expiresAtMs: Long,
    )

    private val lock = Any()
    private val random = SecureRandom()
    private val assetsByToken = ConcurrentHashMap<String, HostedAsset>()
    private val running = AtomicBoolean(false)
    private var serverSocket: ServerSocket? = null
    private var boundPort: Int = -1
    private var acceptThread: Thread? = null
    private var workerPool: ExecutorService? = null

    fun register(
        bytes: ByteArray,
        contentType: String,
        filename: String,
        frameDomains: List<String> = emptyList(),
        expiresAtMs: Long = System.currentTimeMillis() + DEFAULT_TTL_MS,
    ): String {
        val port = ensureStarted()
        pruneExpired()
        val tokenBytes = ByteArray(16)
        random.nextBytes(tokenBytes)
        val token = tokenBytes.joinToString("") { "%02x".format(it) }
        val safeName = sanitizeFilename(filename)
        val normalizedContentType = contentType
            .replace("\r", "")
            .replace("\n", "")
            .trim()
            .ifEmpty { "text/html; charset=utf-8" }
        val csp = buildCspHeader(frameDomains)
        synchronized(lock) {
            if (assetsByToken.size >= MAX_HOSTED_ASSETS) {
                val oldestKey = assetsByToken.entries.minByOrNull { it.value.expiresAtMs }?.key
                if (oldestKey != null) assetsByToken.remove(oldestKey)
            }
            assetsByToken[token] = HostedAsset(
                token = token,
                fileName = safeName,
                bytes = bytes.copyOf(),
                contentType = normalizedContentType,
                csp = csp,
                expiresAtMs = expiresAtMs,
            )
        }
        val encodedName = URLEncoder.encode(safeName, "UTF-8").replace("+", "%20")
        return "http://127.0.0.1:$port/m/$token/$encodedName"
    }

    fun shutdown() {
        running.set(false)
        synchronized(lock) {
            runCatching { serverSocket?.close() }
            serverSocket = null
            boundPort = -1
            acceptThread = null
            workerPool?.shutdownNow()
            workerPool = null
            assetsByToken.clear()
        }
    }

    private fun ensureStarted(): Int = synchronized(lock) {
        if (running.get() && serverSocket != null && serverSocket?.isClosed == false && boundPort > 0) {
            return@synchronized boundPort
        }
        val socket = ServerSocket(0, 16, InetAddress.getByName("127.0.0.1"))
        val port = socket.localPort
        val pool = Executors.newCachedThreadPool { r ->
            Thread(r, "goat-mcp-loopback-worker").apply { isDaemon = true }
        }
        serverSocket = socket
        boundPort = port
        workerPool = pool
        running.set(true)
        val acceptor = Thread({
            while (running.get() && !socket.isClosed) {
                val client = try {
                    socket.accept()
                } catch (_: Throwable) {
                    break
                }
                pool.execute { handleConnection(client, port) }
            }
        }, "goat-mcp-loopback-accept").apply { isDaemon = true }
        acceptThread = acceptor
        acceptor.start()
        port
    }

    private fun handleConnection(socket: Socket, expectedPort: Int) {
        socket.use { client ->
            runCatching {
                client.soTimeout = 5_000
                val reader = BufferedReader(InputStreamReader(client.getInputStream(), Charsets.ISO_8859_1))
                val requestLine = reader.readLine() ?: return
                val parts = requestLine.split(' ')
                if (parts.size < 2) {
                    writeStatus(client, 400, "Bad Request")
                    return
                }
                val method = parts[0]
                val rawTarget = parts[1].substringBefore('?')
                var hostHeader: String? = null
                var lineCount = 0
                while (lineCount < 64) {
                    val line = reader.readLine() ?: break
                    if (line.isEmpty()) break
                    lineCount++
                    val colon = line.indexOf(':')
                    if (colon > 0 && line.substring(0, colon).equals("Host", ignoreCase = true)) {
                        hostHeader = line.substring(colon + 1).trim()
                    }
                }
                if (hostHeader != "127.0.0.1:$expectedPort") {
                    writeStatus(client, 403, "Forbidden")
                    return
                }
                if (method != "GET") {
                    writeStatus(client, 405, "Method Not Allowed")
                    return
                }
                val asset = lookupAsset(rawTarget)
                if (asset == null) {
                    writeStatus(client, 404, "Not Found")
                    return
                }
                if (asset.expiresAtMs <= System.currentTimeMillis()) {
                    assetsByToken.remove(asset.token)
                    writeStatus(client, 410, "Gone")
                    return
                }
                val out = client.getOutputStream()
                val headers = buildString {
                    append("HTTP/1.1 200 OK\r\n")
                    append("Content-Type: ${asset.contentType}\r\n")
                    append("Content-Length: ${asset.bytes.size}\r\n")
                    append("Content-Security-Policy: ${asset.csp}\r\n")
                    append("X-Content-Type-Options: nosniff\r\n")
                    append("Referrer-Policy: no-referrer\r\n")
                    append("Cache-Control: no-store\r\n")
                    append("Connection: close\r\n")
                    append("\r\n")
                }
                out.write(headers.toByteArray(Charsets.ISO_8859_1))
                out.write(asset.bytes)
                out.flush()
            }
        }
    }

    private fun lookupAsset(path: String): HostedAsset? {
        if (!path.startsWith("/m/")) return null
        val rest = path.removePrefix("/m/")
        val slash = rest.indexOf('/')
        if (slash <= 0 || slash >= rest.lastIndex) return null
        val candidateToken = rest.substring(0, slash)
        val candidateBytes = candidateToken.toByteArray(Charsets.UTF_8)
        var matched: HostedAsset? = null
        for ((token, asset) in assetsByToken) {
            if (MessageDigest.isEqual(token.toByteArray(Charsets.UTF_8), candidateBytes)) {
                matched = asset
            }
        }
        return matched
    }

    private fun writeStatus(client: Socket, code: Int, reason: String) {
        val body = reason.toByteArray(Charsets.UTF_8)
        val response = buildString {
            append("HTTP/1.1 $code $reason\r\n")
            append("Content-Type: text/plain; charset=utf-8\r\n")
            append("Content-Length: ${body.size}\r\n")
            append("X-Content-Type-Options: nosniff\r\n")
            append("Cache-Control: no-store\r\n")
            append("Connection: close\r\n")
            append("\r\n")
        }
        val out = client.getOutputStream()
        out.write(response.toByteArray(Charsets.ISO_8859_1))
        out.write(body)
        out.flush()
    }

    private fun pruneExpired() {
        val now = System.currentTimeMillis()
        for ((token, asset) in assetsByToken) {
            if (asset.expiresAtMs <= now) {
                assetsByToken.remove(token, asset)
            }
        }
    }

    companion object {
        private const val DEFAULT_TTL_MS: Long = 5L * 60L * 1000L
        private const val MAX_HOSTED_ASSETS: Int = 32
        private val SAFE_FRAME_DOMAIN =
            Regex("^https://(\\*\\.)?[a-z0-9-]+(?:\\.[a-z0-9-]+)*(?::\\d{1,5})?$", RegexOption.IGNORE_CASE)

        val shared: McpAppLoopbackServer = McpAppLoopbackServer()

        internal fun sanitizeFilename(raw: String): String {
            val base = raw.substringAfterLast('/').substringBefore('?').substringBefore('#').trim()
            val cleaned = base.filter { it.isLetterOrDigit() || it == '.' || it == '-' || it == '_' }
            return cleaned.take(128).ifBlank { "app.html" }
        }

        internal fun buildCspHeader(frameDomains: List<String>): String {
            val allowedFrames = frameDomains
                .map { it.trim() }
                .filter { SAFE_FRAME_DOMAIN.matches(it) }
                .distinct()
            val frameSrc = if (allowedFrames.isEmpty()) "'none'" else allowedFrames.joinToString(" ")
            return "default-src 'none'; script-src 'unsafe-inline' 'self'; " +
                "style-src 'unsafe-inline' 'self'; img-src data: blob: 'self'; " +
                "font-src data: 'self'; connect-src 'none'; frame-src $frameSrc; " +
                "base-uri 'none'; form-action 'none'"
        }
    }
}
