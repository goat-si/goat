package si.goat.mobile.features.voice.live

import java.io.BufferedInputStream
import java.io.BufferedOutputStream
import java.io.ByteArrayOutputStream
import java.io.DataInputStream
import java.io.EOFException
import java.io.IOException
import java.net.InetSocketAddress
import java.net.Socket
import java.net.URI
import java.net.URLEncoder
import java.security.MessageDigest
import java.security.SecureRandom
import java.util.Locale
import java.util.concurrent.atomic.AtomicBoolean
import javax.net.ssl.SSLParameters
import javax.net.ssl.SSLSocket
import javax.net.ssl.SSLSocketFactory
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.receiveAsFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.voice.encodeBase64Standard

private const val WS_GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
private const val DEFAULT_CONNECT_TIMEOUT_MS = 10_000
private const val DEFAULT_READ_TIMEOUT_MS = 0
private const val MAX_HANDSHAKE_HEADERS = 64
private const val MAX_HANDSHAKE_LINE_BYTES = 8 * 1024
private const val MAX_CONTROL_PAYLOAD_BYTES = 125
private const val INCOMING_FRAME_BUFFER_CAPACITY = 128

private const val OP_CONTINUATION = 0x0
private const val OP_TEXT = 0x1
private const val OP_BINARY = 0x2
private const val OP_CLOSE = 0x8
private const val OP_PING = 0x9
private const val OP_PONG = 0xA

/**
 * Redacted authentication credentials for `/ws/speech/live/v2/{session_id}` matching Rust
 * `crates/goat2-host-speech/src/speech/realtime/{http,ws}.rs` (`Authorization: Bearer`,
 * `?ticket=`, or `?token=`).
 */
class VoiceWsAuth(
    val bearerToken: String? = null,
    val wsTicket: String? = null,
    val queryToken: String? = null,
    val extraHeaders: Map<String, String> = emptyMap(),
) {
    override fun toString(): String = "VoiceWsAuth(<redacted>)"
}

data class VoiceWsEndpoint(
    val baseUrl: String,
    val auth: VoiceWsAuth = VoiceWsAuth(),
    val connectTimeoutMs: Int = DEFAULT_CONNECT_TIMEOUT_MS,
    val readTimeoutMs: Int = DEFAULT_READ_TIMEOUT_MS,
)

/**
 * Clean binary/text WebSocket transport boundary for Live Voice v2.
 *
 * Production uses [SocketVoiceWsTransport] for direct host sockets and checks
 * [LiveVoiceWsTransportRegistry] first so post-R-19D Rust FFI binary Pen WebSockets drop in
 * with zero changes to callers or state holders.
 */
interface VoiceWsTransport : LiveVoiceWebSocketTransport {
    suspend fun connect(path: String, authOverride: VoiceWsAuth? = null): LiveVoiceWebSocketConnection

    override suspend fun connect(path: String): LiveVoiceWebSocketConnection =
        connect(path, authOverride = null)
}

/**
 * Validates that [path] is strictly `/ws/speech/live/v2/<valid_session_id>` with zero query,
 * fragment, encoding, or path traversal segments (mirroring RN `penHttpTunnel.ts:863-872`).
 */
fun isValidLiveVoiceV2WsPath(path: String): Boolean {
    if (!path.startsWith(LIVE_V2_WS_PATH_PREFIX)) return false
    val sessionId = path.removePrefix(LIVE_V2_WS_PATH_PREFIX)
    return isValidLiveV2SocketId(sessionId)
}

/** Computes the RFC 6455 `Sec-WebSocket-Accept` digest without `java.util.Base64` (API 24+ safe). */
internal fun computeWebSocketAcceptKey(secWebSocketKey: String): String {
    val digest = MessageDigest.getInstance("SHA-1")
        .digest((secWebSocketKey + WS_GUID).toByteArray(Charsets.US_ASCII))
    return encodeBase64Standard(digest)
}

private fun hasControlChars(value: String): Boolean =
    value.any { ch -> ch == '\r' || ch == '\n' || ch.code < 0x20 || ch.code == 0x7F }

/**
 * Resolves a validated WebSocket [URI] from [endpoint] + validated `/ws/speech/live/v2/<id>` [path]
 * and optional query auth (`ticket` or `token`).
 */
internal fun buildVoiceWsUri(
    endpoint: VoiceWsEndpoint,
    path: String,
    auth: VoiceWsAuth = endpoint.auth,
): URI {
    require(isValidLiveVoiceV2WsPath(path)) { "Invalid Live Voice v2 WebSocket path." }
    val rawBase = normalizeEndpointBaseUrl(endpoint.baseUrl)
        ?: throw IllegalArgumentException("Invalid Live Voice WebSocket endpoint URL.")
    val base = URI(rawBase)
    val wsScheme = when (base.scheme?.lowercase(Locale.ROOT)) {
        "ws", "http" -> "ws"
        "wss", "https" -> "wss"
        else -> throw IllegalArgumentException("Unsupported WebSocket scheme: ${base.scheme}")
    }
    val host = base.host?.takeIf { it.isNotBlank() }
        ?: throw IllegalArgumentException("Missing host in Live Voice WebSocket endpoint.")
    val port = if (base.port > 0) base.port else if (wsScheme == "wss") 443 else 80
    val queryParts = buildList {
        auth.wsTicket?.trim()?.takeIf { it.isNotEmpty() }?.let { ticket ->
            require(!hasControlChars(ticket)) { "Invalid ws ticket." }
            add("ticket=${URLEncoder.encode(ticket, "UTF-8")}")
        }
        auth.queryToken?.trim()?.takeIf { it.isNotEmpty() }?.let { token ->
            require(!hasControlChars(token)) { "Invalid ws token." }
            add("token=${URLEncoder.encode(token, "UTF-8")}")
        }
    }
    val query = queryParts.joinToString("&").ifEmpty { null }
    return URI(wsScheme, null, host, port, path, query, null)
}

/**
 * Normalizes a host endpoint string (such as `"http://127.0.0.1:4123"`, `"wss://host:8443"`, or
 * `"192.168.1.42:8443 · LAN direct"`) into a clean base URL, or returns `null` when the string
 * is a relay/offline label without a directly dialable `host:port`.
 */
internal fun normalizeEndpointBaseUrl(raw: String?): String? {
    val cleaned = raw?.trim()
        ?.substringBefore(" \u00B7 ")
        ?.substringBefore(" · ")
        ?.trim()
        ?.takeIf { it.isNotEmpty() && !hasControlChars(it) }
        ?: return null
    val lower = cleaned.lowercase(Locale.ROOT)
    if (lower == "offline" || lower == "pen relay" || lower == "direct lan" || lower == "tailscale") {
        return null
    }
    val candidate = when {
        lower.startsWith("ws://") || lower.startsWith("wss://") ||
            lower.startsWith("http://") || lower.startsWith("https://") -> cleaned
        cleaned.contains("://") -> return null
        cleaned.contains(':') && !cleaned.contains(' ') -> {
            val hostPart = cleaned.substringBeforeLast(':').trim('[', ']')
            val scheme = if (isPrivateOrLoopbackHost(hostPart)) "ws" else "wss"
            "$scheme://$cleaned"
        }
        else -> return null
    }
    return runCatching {
        val uri = URI(candidate)
        val rawScheme = uri.scheme?.lowercase(Locale.ROOT) ?: return@runCatching null
        val wsScheme = when (rawScheme) {
            "ws", "http" -> "ws"
            "wss", "https" -> "wss"
            else -> return@runCatching null
        }
        val host = uri.host?.takeIf { it.isNotBlank() } ?: return@runCatching null
        val defaultPort = if (wsScheme == "wss") 443 else 80
        val port = if (uri.port > 0) uri.port else defaultPort
        URI(wsScheme, null, host, port, null, null, null).toString()
    }.getOrNull()
}

private fun isPrivateOrLoopbackHost(host: String): Boolean {
    val lower = host.lowercase(Locale.ROOT)
    if (lower == "localhost" || lower == "127.0.0.1" || lower == "::1" || lower == "10.0.2.2") return true
    if (lower.startsWith("10.") || lower.startsWith("192.168.")) return true
    if (lower.startsWith("172.")) {
        val second = lower.removePrefix("172.").substringBefore('.').toIntOrNull()
        if (second != null && second in 16..31) return true
    }
    if (lower.startsWith("100.")) {
        val second = lower.removePrefix("100.").substringBefore('.').toIntOrNull()
        if (second != null && second in 64..127) return true
    }
    return false
}

/**
 * Real RFC 6455 binary + text WebSocket transport built on standard JDK [Socket]/[SSLSocket]
 * (zero third-party dependencies, zero `java.util.Base64`, zero reflection).
 *
 * Implements full-duplex masked client uplink (text JSON controls + binary PCM16 frames),
 * fragmented server downlink reassembly (text JSON events + binary PCM16 audio), automatic
 * PING/PONG keepalive, RFC 6455 `Sec-WebSocket-Accept` verification, and clean close handshakes.
 */
class SocketVoiceWsTransport(
    private val endpointProvider: suspend () -> VoiceWsEndpoint,
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
    private val socketOpener: (host: String, port: Int, useTls: Boolean, connectTimeoutMs: Int, readTimeoutMs: Int) -> Socket =
        ::defaultOpenSocket,
    private val random: SecureRandom = SecureRandom(),
) : VoiceWsTransport {

    constructor(
        endpoint: VoiceWsEndpoint,
        ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
    ) : this(endpointProvider = { endpoint }, ioDispatcher = ioDispatcher)

    override suspend fun connect(
        path: String,
        authOverride: VoiceWsAuth?,
    ): LiveVoiceWebSocketConnection = withContext(ioDispatcher) {
        if (!isValidLiveVoiceV2WsPath(path)) {
            throw LiveVoiceV2Error(
                code = LiveV2ErrorCode.INVALID_FRAME,
                recoverable = false,
                detail = "Invalid Live Voice WebSocket path.",
            )
        }
        val endpoint = endpointProvider()
        val auth = authOverride ?: endpoint.auth
        val uri = try {
            buildVoiceWsUri(endpoint, path, auth)
        } catch (err: IllegalArgumentException) {
            throw LiveVoiceV2Error(
                code = LiveV2ErrorCode.INVALID_FRAME,
                recoverable = false,
                detail = err.message ?: "Invalid Live Voice WebSocket URL.",
            )
        }
        val useTls = uri.scheme.equals("wss", ignoreCase = true)
        val port = if (uri.port > 0) uri.port else if (useTls) 443 else 80
        val socket = try {
            socketOpener(uri.host, port, useTls, endpoint.connectTimeoutMs, endpoint.readTimeoutMs)
        } catch (err: IOException) {
            throw LiveVoiceV2Error(
                code = LiveV2ErrorCode.HOST_OFFLINE,
                recoverable = true,
                detail = err.message?.take(160) ?: "Could not connect to Live Voice host.",
            )
        }
        try {
            val input = BufferedInputStream(socket.getInputStream())
            val output = BufferedOutputStream(socket.getOutputStream())
            performHandshake(uri, port, useTls, auth, input, output)
            SocketVoiceWsConnection(
                socket = socket,
                input = DataInputStream(input),
                output = output,
                ioDispatcher = ioDispatcher,
                random = random,
            )
        } catch (t: Throwable) {
            runCatching { socket.close() }
            if (t is LiveVoiceV2Error || t is CancellationException) throw t
            throw LiveVoiceV2Error(
                code = LiveV2ErrorCode.DISCONNECTED,
                recoverable = true,
                detail = t.message?.take(160) ?: "Live Voice WebSocket handshake failed.",
            )
        }
    }

    private fun performHandshake(
        uri: URI,
        port: Int,
        useTls: Boolean,
        auth: VoiceWsAuth,
        input: BufferedInputStream,
        output: BufferedOutputStream,
    ) {
        val nonce = ByteArray(16).also(random::nextBytes)
        val secKey = encodeBase64Standard(nonce)
        val expectedAccept = computeWebSocketAcceptKey(secKey)
        val requestTarget = buildString {
            append(uri.rawPath)
            uri.rawQuery?.takeIf { it.isNotEmpty() }?.let { append('?').append(it) }
        }
        val hostHeader = if ((!useTls && port == 80) || (useTls && port == 443)) {
            uri.host
        } else {
            "${uri.host}:$port"
        }

        val req = StringBuilder(256)
            .append("GET ").append(requestTarget).append(" HTTP/1.1\r\n")
            .append("Host: ").append(hostHeader).append("\r\n")
            .append("Upgrade: websocket\r\n")
            .append("Connection: Upgrade\r\n")
            .append("Sec-WebSocket-Key: ").append(secKey).append("\r\n")
            .append("Sec-WebSocket-Version: 13\r\n")
        auth.bearerToken?.trim()?.takeIf { it.isNotEmpty() }?.let { token ->
            if (hasControlChars(token)) {
                throw LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, recoverable = false, detail = "Invalid bearer token.")
            }
            req.append("Authorization: Bearer ").append(token).append("\r\n")
        }
        for ((name, value) in auth.extraHeaders) {
            if (name.isBlank() || hasControlChars(name) || hasControlChars(value)) continue
            if (name.equals("Authorization", ignoreCase = true) ||
                name.equals("Host", ignoreCase = true) ||
                name.equals("Upgrade", ignoreCase = true) ||
                name.equals("Connection", ignoreCase = true) ||
                name.startsWith("Sec-WebSocket-", ignoreCase = true)
            ) {
                continue
            }
            req.append(name.trim()).append(": ").append(value.trim()).append("\r\n")
        }
        req.append("\r\n")
        output.write(req.toString().toByteArray(Charsets.US_ASCII))
        output.flush()

        val statusLine = readHttpLine(input)
            ?: throw LiveVoiceV2Error(LiveV2ErrorCode.DISCONNECTED, recoverable = true, detail = "Empty WebSocket upgrade response.")
        val statusCode = parseHttpStatusCode(statusLine)
            ?: throw LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, recoverable = false, detail = "Malformed HTTP upgrade status.")

        val headers = linkedMapOf<String, String>()
        var headerCount = 0
        while (true) {
            val line = readHttpLine(input)
                ?: throw LiveVoiceV2Error(LiveV2ErrorCode.DISCONNECTED, recoverable = true, detail = "Truncated WebSocket upgrade headers.")
            if (line.isEmpty()) break
            headerCount++
            if (headerCount > MAX_HANDSHAKE_HEADERS) {
                throw LiveVoiceV2Error(LiveV2ErrorCode.LIMIT, recoverable = false, detail = "Too many upgrade response headers.")
            }
            val colon = line.indexOf(':')
            if (colon > 0) {
                val key = line.substring(0, colon).trim().lowercase(Locale.ROOT)
                val value = line.substring(colon + 1).trim()
                headers[key] = headers[key]?.let { "$it, $value" } ?: value
            }
        }

        if (statusCode != 101) {
            throw classifyLiveVoiceHttpError(statusCode, "")
        }
        val upgrade = headers["upgrade"]?.lowercase(Locale.ROOT)
        val connection = headers["connection"]?.lowercase(Locale.ROOT).orEmpty()
        val accept = headers["sec-websocket-accept"]
        if (upgrade != "websocket" || !connection.contains("upgrade") || accept != expectedAccept) {
            throw LiveVoiceV2Error(
                code = LiveV2ErrorCode.INVALID_FRAME,
                recoverable = false,
                detail = "Invalid WebSocket upgrade handshake response.",
            )
        }
    }

    private fun readHttpLine(input: BufferedInputStream): String? {
        val buf = ByteArrayOutputStream(128)
        while (true) {
            val next = input.read()
            if (next == -1) {
                return if (buf.size() == 0) null else buf.toString(Charsets.US_ASCII.name()).trimEnd('\r')
            }
            if (next == '\n'.code) {
                val raw = buf.toString(Charsets.US_ASCII.name())
                return raw.trimEnd('\r')
            }
            if (buf.size() >= MAX_HANDSHAKE_LINE_BYTES) {
                throw LiveVoiceV2Error(LiveV2ErrorCode.LIMIT, recoverable = false, detail = "Handshake header line too large.")
            }
            buf.write(next)
        }
    }

    private fun parseHttpStatusCode(statusLine: String): Int? {
        if (!statusLine.startsWith("HTTP/1.")) return null
        val firstSpace = statusLine.indexOf(' ')
        if (firstSpace < 0) return null
        val rest = statusLine.substring(firstSpace + 1).trimStart()
        val codeStr = rest.take(3)
        return codeStr.toIntOrNull()?.takeIf { it in 100..599 }
    }

    companion object {
        private fun defaultOpenSocket(
            host: String,
            port: Int,
            useTls: Boolean,
            connectTimeoutMs: Int,
            readTimeoutMs: Int,
        ): Socket {
            val socket = if (useTls) {
                (SSLSocketFactory.getDefault().createSocket() as SSLSocket).apply {
                    sslParameters = sslParameters.apply {
                        endpointIdentificationAlgorithm = "HTTPS"
                    }
                }
            } else {
                Socket()
            }
            socket.tcpNoDelay = true
            socket.connect(InetSocketAddress(host, port), connectTimeoutMs)
            if (readTimeoutMs > 0) {
                socket.soTimeout = readTimeoutMs
            }
            if (socket is SSLSocket) {
                socket.startHandshake()
            }
            return socket
        }
    }
}

internal class SocketVoiceWsConnection(
    private val socket: Socket,
    private val input: DataInputStream,
    private val output: BufferedOutputStream,
    private val ioDispatcher: CoroutineDispatcher,
    private val random: SecureRandom,
) : LiveVoiceWebSocketConnection {

    private val writeLock = Any()
    private val closed = AtomicBoolean(false)
    private val terminalEmitted = AtomicBoolean(false)
    private val scope = CoroutineScope(SupervisorJob() + ioDispatcher)
    private val incomingChannel = Channel<LiveVoiceWsFrame>(capacity = INCOMING_FRAME_BUFFER_CAPACITY)
    private val readerJob: Job

    override val incomingFrames: Flow<LiveVoiceWsFrame> = incomingChannel.receiveAsFlow()

    init {
        readerJob = scope.launch { runReadLoop() }
    }

    override suspend fun sendText(payload: String): Boolean {
        val bytes = payload.toByteArray(Charsets.UTF_8)
        if (bytes.size > LIVE_V2_CLIENT_MAX_BYTES) return false
        return sendFrame(OP_TEXT, bytes)
    }

    override suspend fun sendAudio(pcm16Bytes: ByteArray): Boolean {
        if (pcm16Bytes.isEmpty() || pcm16Bytes.size % 2 != 0 || pcm16Bytes.size > LIVE_V2_PCM_CHUNK_MAX_BYTES) {
            return false
        }
        return sendFrame(OP_BINARY, pcm16Bytes)
    }

    override suspend fun close(code: Int, reason: String) {
        if (!closed.compareAndSet(false, true)) return
        withContext(ioDispatcher) {
            runCatching {
                val closePayload = encodeClosePayload(code, reason)
                writeFrameLocked(OP_CLOSE, closePayload)
            }
            runCatching { socket.close() }
        }
        emitTerminalClose(code, reason)
        readerJob.cancel()
        scope.cancel()
    }

    private suspend fun sendFrame(opcode: Int, payload: ByteArray): Boolean {
        if (closed.get()) return false
        return withContext(ioDispatcher) {
            try {
                writeFrameLocked(opcode, payload)
                true
            } catch (_: IOException) {
                false
            }
        }
    }

    private fun writeFrameLocked(opcode: Int, payload: ByteArray) {
        synchronized(writeLock) {
            val mask = ByteArray(4).also(random::nextBytes)
            val len = payload.size
            val headerLen = when {
                len <= 125 -> 2
                len <= 0xFFFF -> 4
                else -> 10
            }
            val frame = ByteArray(headerLen + 4 + len)
            frame[0] = (0x80 or (opcode and 0x0F)).toByte()
            var pos = 2
            when {
                len <= 125 -> frame[1] = (0x80 or len).toByte()
                len <= 0xFFFF -> {
                    frame[1] = (0x80 or 126).toByte()
                    frame[2] = ((len ushr 8) and 0xFF).toByte()
                    frame[3] = (len and 0xFF).toByte()
                    pos = 4
                }
                else -> {
                    frame[1] = (0x80 or 127).toByte()
                    val longLen = len.toLong()
                    for (i in 0 until 8) {
                        frame[2 + i] = ((longLen ushr ((7 - i) * 8)) and 0xFFL).toByte()
                    }
                    pos = 10
                }
            }
            System.arraycopy(mask, 0, frame, pos, 4)
            pos += 4
            for (i in 0 until len) {
                frame[pos + i] = (payload[i].toInt() xor mask[i and 3].toInt()).toByte()
            }
            output.write(frame)
            output.flush()
        }
    }

    private fun runReadLoop() {
        var fragmentedOpcode: Int? = null
        var fragmentBuffer: ByteArrayOutputStream? = null
        try {
            while (!closed.get()) {
                val b0 = input.read()
                if (b0 == -1) {
                    emitTerminalClose(1006, "eof")
                    return
                }
                val b1 = input.read()
                if (b1 == -1) {
                    emitTerminalClose(1006, "eof")
                    return
                }
                val fin = (b0 and 0x80) != 0
                val rsv = b0 and 0x70
                val opcode = b0 and 0x0F
                if (rsv != 0) {
                    closeFromReader(1002, "unsupported_rsv")
                    return
                }
                val masked = (b1 and 0x80) != 0
                val rawLen = b1 and 0x7F
                val payloadLen: Long = when (rawLen) {
                    126 -> input.readUnsignedShort().toLong()
                    127 -> input.readLong()
                    else -> rawLen.toLong()
                }
                val isControl = (opcode and 0x08) != 0
                if (isControl && (!fin || payloadLen > MAX_CONTROL_PAYLOAD_BYTES)) {
                    closeFromReader(1002, "invalid_control_frame")
                    return
                }
                if (payloadLen < 0 || payloadLen > LIVE_V2_SERVER_MAX_BYTES.toLong()) {
                    closeFromReader(1009, "frame_too_large")
                    return
                }
                val maskKey = if (masked) ByteArray(4).also(input::readFully) else null
                val payload = ByteArray(payloadLen.toInt())
                if (payload.isNotEmpty()) {
                    input.readFully(payload)
                    if (maskKey != null) {
                        for (i in payload.indices) {
                            payload[i] = (payload[i].toInt() xor maskKey[i and 3].toInt()).toByte()
                        }
                    }
                }
                when (opcode) {
                    OP_PING -> {
                        if (!closed.get()) {
                            runCatching { writeFrameLocked(OP_PONG, payload) }
                        }
                    }
                    OP_PONG -> Unit
                    OP_CLOSE -> {
                        val (code, reason) = decodeClosePayload(payload)
                        if (closed.compareAndSet(false, true)) {
                            runCatching { writeFrameLocked(OP_CLOSE, encodeClosePayload(code, "")) }
                            runCatching { socket.close() }
                        }
                        emitTerminalClose(code, reason)
                        return
                    }
                    OP_TEXT, OP_BINARY -> {
                        if (fragmentedOpcode != null) {
                            closeFromReader(1002, "unexpected_data_frame")
                            return
                        }
                        if (fin) {
                            deliverDataFrame(opcode, payload)
                        } else {
                            fragmentedOpcode = opcode
                            fragmentBuffer = ByteArrayOutputStream(payload.size).apply { write(payload) }
                        }
                    }
                    OP_CONTINUATION -> {
                        val activeOpcode = fragmentedOpcode
                        val buffer = fragmentBuffer
                        if (activeOpcode == null || buffer == null) {
                            closeFromReader(1002, "unexpected_continuation")
                            return
                        }
                        if (buffer.size() + payload.size > LIVE_V2_SERVER_MAX_BYTES) {
                            closeFromReader(1009, "fragment_too_large")
                            return
                        }
                        buffer.write(payload)
                        if (fin) {
                            val combined = buffer.toByteArray()
                            fragmentedOpcode = null
                            fragmentBuffer = null
                            deliverDataFrame(activeOpcode, combined)
                        }
                    }
                    else -> {
                        closeFromReader(1002, "unknown_opcode")
                        return
                    }
                }
            }
        } catch (_: EOFException) {
            emitTerminalClose(1006, "eof")
        } catch (err: IOException) {
            emitTerminalClose(1006, err.message?.take(64) ?: "io_error")
        } finally {
            runCatching { socket.close() }
            incomingChannel.close()
        }
    }

    private fun deliverDataFrame(opcode: Int, payload: ByteArray) {
        when (opcode) {
            OP_TEXT -> incomingChannel.trySend(LiveVoiceWsFrame.Text(payload.toString(Charsets.UTF_8)))
            OP_BINARY -> if (payload.isNotEmpty()) {
                incomingChannel.trySend(LiveVoiceWsFrame.BinaryAudio(payload))
            }
        }
    }

    private fun closeFromReader(code: Int, reason: String) {
        if (closed.compareAndSet(false, true)) {
            runCatching { writeFrameLocked(OP_CLOSE, encodeClosePayload(code, reason)) }
            runCatching { socket.close() }
        }
        emitTerminalClose(code, reason)
    }

    private fun emitTerminalClose(code: Int, reason: String) {
        if (terminalEmitted.compareAndSet(false, true)) {
            incomingChannel.trySend(LiveVoiceWsFrame.Closed(code, reason))
            incomingChannel.close()
        }
    }

    private fun encodeClosePayload(code: Int, reason: String): ByteArray {
        val reasonBytes = reason.toByteArray(Charsets.UTF_8)
        val trimmedLen = minOf(reasonBytes.size, MAX_CONTROL_PAYLOAD_BYTES - 2)
        val out = ByteArray(2 + trimmedLen)
        out[0] = ((code ushr 8) and 0xFF).toByte()
        out[1] = (code and 0xFF).toByte()
        if (trimmedLen > 0) {
            System.arraycopy(reasonBytes, 0, out, 2, trimmedLen)
        }
        return out
    }

    private fun decodeClosePayload(payload: ByteArray): Pair<Int, String> {
        if (payload.size < 2) return 1000 to ""
        val code = ((payload[0].toInt() and 0xFF) shl 8) or (payload[1].toInt() and 0xFF)
        val reason = if (payload.size > 2) {
            String(payload, 2, payload.size - 2, Charsets.UTF_8)
        } else {
            ""
        }
        return code to reason
    }
}

/**
 * Process-level registry allowing post-R-19D Rust FFI binary Pen WebSocket providers (or tests)
 * to supply a [VoiceWsTransport] for a `(coreClient, environmentId)` pair without modifying UI.
 */
object LiveVoiceWsTransportRegistry {
    private val lock = Any()
    private var provider: ((GoatCoreClient, String) -> VoiceWsTransport?)? = null

    fun registerProvider(factory: ((GoatCoreClient, String) -> VoiceWsTransport?)?): AutoCloseable {
        synchronized(lock) {
            provider = factory
        }
        return AutoCloseable {
            synchronized(lock) {
                if (provider === factory) {
                    provider = null
                }
            }
        }
    }

    internal fun resolve(coreClient: GoatCoreClient, environmentId: String): VoiceWsTransport? =
        synchronized(lock) { provider }?.invoke(coreClient, environmentId)
}

/**
 * Production [VoiceWsTransport] resolving either:
 * 1. A registered R-19D Rust FFI binary Pen WebSocket provider via [LiveVoiceWsTransportRegistry], or
 * 2. A direct LAN / Tailscale / loopback host WebSocket via [SocketVoiceWsTransport].
 */
class HostVoiceWsTransport(
    private val coreClient: GoatCoreClient,
    private val environmentId: String,
    private val authProvider: suspend (environmentId: String) -> VoiceWsAuth = { VoiceWsAuth() },
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
) : VoiceWsTransport {

    override suspend fun connect(
        path: String,
        authOverride: VoiceWsAuth?,
    ): LiveVoiceWebSocketConnection {
        LiveVoiceWsTransportRegistry.resolve(coreClient, environmentId)?.let { registered ->
            return registered.connect(path, authOverride)
        }
        val host = coreClient.workspace.value.hosts.firstOrNull { it.id == environmentId }
        val baseUrl = normalizeEndpointBaseUrl(host?.endpointSummary)
            ?: throw LiveVoiceV2Error(
                code = LiveV2ErrorCode.TRANSPORT_UNAVAILABLE,
                recoverable = false,
                detail = "Live Voice WebSocket requires a direct host endpoint or Pen binary WebSocket transport.",
            )
        val auth = authOverride ?: authProvider(environmentId)
        val direct = SocketVoiceWsTransport(
            endpoint = VoiceWsEndpoint(baseUrl = baseUrl, auth = auth),
            ioDispatcher = ioDispatcher,
        )
        return direct.connect(path, auth)
    }
}
