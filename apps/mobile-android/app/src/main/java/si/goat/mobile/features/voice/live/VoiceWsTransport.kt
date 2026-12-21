package si.goat.mobile.features.voice.live

import java.io.BufferedInputStream
import java.io.BufferedOutputStream
import java.io.ByteArrayOutputStream
import java.io.DataInputStream
import java.io.IOException
import java.net.InetSocketAddress
import java.net.Socket
import java.net.URI
import java.net.URLEncoder
import java.security.MessageDigest
import java.security.SecureRandom
import java.util.Locale
import javax.net.ssl.SSLSocket
import javax.net.ssl.SSLSocketFactory
import kotlin.coroutines.coroutineContext
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.withContext
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.voice.encodeBase64Standard

private const val WS_GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
private const val DEFAULT_CONNECT_TIMEOUT_MS = 10_000
private const val DEFAULT_READ_TIMEOUT_MS = 0
private const val MAX_HANDSHAKE_HEADERS = 64
private const val MAX_HANDSHAKE_LINE_BYTES = 8 * 1024

private val HTTP_HEADER_TOKEN_REGEX = Regex("""^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$""")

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
    fun hasCredentials(): Boolean =
        !bearerToken.isNullOrBlank() || !wsTicket.isNullOrBlank() || !queryToken.isNullOrBlank()

    override fun toString(): String = "VoiceWsAuth(<redacted>)"
}

data class VoiceWsEndpoint(
    val baseUrl: String,
    val auth: VoiceWsAuth = VoiceWsAuth(),
    val connectTimeoutMs: Int = DEFAULT_CONNECT_TIMEOUT_MS,
    val readTimeoutMs: Int = DEFAULT_READ_TIMEOUT_MS,
    val allowCleartextNonLoopback: Boolean = false,
)

/**
 * Clean binary/text WebSocket transport boundary for Live Voice v2.
 *
 * Production checks [LiveVoiceWsTransportRegistry] first so post-R-19D Rust FFI binary Pen
 * WebSockets drop in with zero changes to callers or state holders, and falls back to
 * [SocketVoiceWsTransport] only for authenticated direct host endpoints.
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

private fun isPrintableAscii(value: String): Boolean =
    value.all { ch -> ch.code in 0x20..0x7E }

private fun isLoopbackHost(host: String): Boolean {
    val lower = host.trim('[', ']').lowercase(Locale.ROOT)
    return lower == "localhost" || lower == "127.0.0.1" || lower == "::1" || lower == "10.0.2.2"
}

private fun encodeQueryComponent(value: String): String =
    URLEncoder.encode(value, "UTF-8").replace("+", "%20")

/**
 * Resolves a validated WebSocket [URI] from [endpoint] + validated `/ws/speech/live/v2/<id>` [path]
 * and single-encoded query auth (`ticket` or `token`), refusing cleartext `ws://` for non-loopback
 * hosts unless explicitly opted in.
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
    if (wsScheme == "ws" && !isLoopbackHost(host) && !endpoint.allowCleartextNonLoopback) {
        throw IllegalArgumentException("Cleartext ws:// is restricted to loopback hosts; use wss://.")
    }
    val port = if (base.port > 0) base.port else if (wsScheme == "wss") 443 else 80
    val queryParts = buildList {
        auth.wsTicket?.trim()?.takeIf { it.isNotEmpty() }?.let { ticket ->
            require(!hasControlChars(ticket)) { "Invalid ws ticket." }
            add("ticket=${encodeQueryComponent(ticket)}")
        }
        auth.queryToken?.trim()?.takeIf { it.isNotEmpty() }?.let { token ->
            require(!hasControlChars(token)) { "Invalid ws token." }
            add("token=${encodeQueryComponent(token)}")
        }
    }
    val query = queryParts.joinToString("&").ifEmpty { null }
    val hostAuthority = if (host.contains(':') && !host.startsWith('[')) "[$host]" else host
    val fullUrl = buildString {
        append(wsScheme).append("://").append(hostAuthority).append(':').append(port).append(path)
        if (query != null) append('?').append(query)
    }
    return URI(fullUrl)
}

/**
 * Normalizes a direct host endpoint string (`"http://127.0.0.1:4123"`, `"wss://host:8443"`, or
 * `"192.168.1.42:8443 · LAN direct"`) into a canonical `ws://` (loopback only) or `wss://` base
 * URL, returning `null` for relay/offline labels without a dialable host.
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
            val scheme = if (isLoopbackHost(hostPart)) "ws" else "wss"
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
        val hostAuthority = if (host.contains(':') && !host.startsWith('[')) "[$host]" else host
        URI("$wsScheme://$hostAuthority:$port").toString()
    }.getOrNull()
}

private fun classifyWsUpgradeHttpError(statusCode: Int): LiveVoiceV2Error = when (statusCode) {
    401, 403 -> LiveVoiceV2Error(LiveV2ErrorCode.NOT_ALLOWED, recoverable = false, httpStatus = statusCode)
    404 -> LiveVoiceV2Error(
        code = LiveV2ErrorCode.DISCONNECTED,
        recoverable = true,
        httpStatus = statusCode,
        detail = "Live Voice session expired or was not found.",
    )
    409 -> LiveVoiceV2Error(
        code = LiveV2ErrorCode.START_FAILED,
        recoverable = false,
        httpStatus = statusCode,
        detail = "Live Voice session is already attached or in conflict.",
    )
    413 -> LiveVoiceV2Error(LiveV2ErrorCode.LIMIT, recoverable = false, httpStatus = statusCode)
    429 -> LiveVoiceV2Error(LiveV2ErrorCode.OVERLOADED, recoverable = true, httpStatus = statusCode)
    502, 503, 504 -> LiveVoiceV2Error(LiveV2ErrorCode.HOST_OFFLINE, recoverable = true, httpStatus = statusCode)
    else -> LiveVoiceV2Error(
        code = LiveV2ErrorCode.DISCONNECTED,
        recoverable = statusCode >= 500,
        httpStatus = statusCode,
        detail = "WebSocket upgrade rejected (HTTP $statusCode).",
    )
}

/**
 * Real RFC 6455 binary + text WebSocket transport built on standard JDK [Socket]/[SSLSocket]
 * (zero third-party dependencies, zero `java.util.Base64`, zero reflection).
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
        val handshakeTimeoutMs = endpoint.connectTimeoutMs.coerceAtLeast(1_000)
        val socket = try {
            socketOpener(uri.host, port, useTls, handshakeTimeoutMs, handshakeTimeoutMs)
        } catch (err: IOException) {
            throw LiveVoiceV2Error(
                code = LiveV2ErrorCode.HOST_OFFLINE,
                recoverable = true,
                detail = err.message?.take(160) ?: "Could not connect to Live Voice host.",
            )
        }
        val cancelHandle = coroutineContext[Job]?.invokeOnCompletion { cause ->
            if (cause is CancellationException) {
                runCatching { socket.close() }
            }
        }
        try {
            if (socket is SSLSocket) {
                socket.startHandshake()
            }
            val input = BufferedInputStream(socket.getInputStream())
            val output = BufferedOutputStream(socket.getOutputStream())
            performHandshake(uri, port, useTls, auth, input, output)
            socket.soTimeout = endpoint.readTimeoutMs
            cancelHandle?.dispose()
            SocketVoiceWsConnection(
                socket = socket,
                input = DataInputStream(input),
                output = output,
                ioDispatcher = ioDispatcher,
                random = random,
            )
        } catch (t: Throwable) {
            cancelHandle?.dispose()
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
        val hostAuthority = if (uri.host.contains(':') && !uri.host.startsWith('[')) "[${uri.host}]" else uri.host
        val hostHeader = if ((!useTls && port == 80) || (useTls && port == 443)) {
            hostAuthority
        } else {
            "$hostAuthority:$port"
        }

        val req = StringBuilder(256)
            .append("GET ").append(requestTarget).append(" HTTP/1.1\r\n")
            .append("Host: ").append(hostHeader).append("\r\n")
            .append("Upgrade: websocket\r\n")
            .append("Connection: Upgrade\r\n")
            .append("Sec-WebSocket-Key: ").append(secKey).append("\r\n")
            .append("Sec-WebSocket-Version: 13\r\n")
        auth.bearerToken?.trim()?.takeIf { it.isNotEmpty() }?.let { token ->
            if (hasControlChars(token) || !isPrintableAscii(token)) {
                throw LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, recoverable = false, detail = "Invalid bearer token.")
            }
            req.append("Authorization: Bearer ").append(token).append("\r\n")
        }
        for ((rawName, rawValue) in auth.extraHeaders) {
            val name = rawName.trim()
            val value = rawValue.trim()
            if (!HTTP_HEADER_TOKEN_REGEX.matches(name) || hasControlChars(value) || !isPrintableAscii(value)) {
                continue
            }
            if (name.equals("Authorization", ignoreCase = true) ||
                name.equals("Host", ignoreCase = true) ||
                name.equals("Upgrade", ignoreCase = true) ||
                name.equals("Connection", ignoreCase = true) ||
                name.startsWith("Sec-WebSocket-", ignoreCase = true)
            ) {
                continue
            }
            req.append(name).append(": ").append(value).append("\r\n")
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
            throw classifyWsUpgradeHttpError(statusCode)
        }
        val upgrade = headers["upgrade"]?.trim()?.lowercase(Locale.ROOT)
        val hasUpgradeConnection = headers["connection"]
            ?.split(',')
            ?.any { it.trim().equals("upgrade", ignoreCase = true) } == true
        val accept = headers["sec-websocket-accept"]
        if (upgrade != "websocket" || !hasUpgradeConnection || accept != expectedAccept) {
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
                return buf.toString(Charsets.US_ASCII.name()).trimEnd('\r')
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
        return statusLine.substring(firstSpace + 1).trimStart().take(3).toIntOrNull()?.takeIf { it in 100..599 }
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
            return socket
        }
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
 * 2. An authenticated direct (`DIRECT_LAN` / `TAILSCALE`) host WebSocket via [SocketVoiceWsTransport].
 *
 * Fails closed with [LiveV2ErrorCode.TRANSPORT_UNAVAILABLE] for `PEN_RELAY`/`OFFLINE` hosts
 * (never dialing relay URLs directly) and when no direct host credentials exist.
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
        if (host == null ||
            host.routeKind == ConnectionRouteKind.PEN_RELAY ||
            host.routeKind == ConnectionRouteKind.OFFLINE
        ) {
            throw LiveVoiceV2Error(
                code = LiveV2ErrorCode.TRANSPORT_UNAVAILABLE,
                recoverable = false,
                detail = "Live Voice WebSocket requires Pen binary WebSocket transport (R-19D) or a direct host endpoint.",
            )
        }
        val baseUrl = normalizeEndpointBaseUrl(host.endpointSummary)
            ?: throw LiveVoiceV2Error(
                code = LiveV2ErrorCode.TRANSPORT_UNAVAILABLE,
                recoverable = false,
                detail = "Live Voice WebSocket requires a dialable direct host URL or Pen binary WebSocket transport.",
            )
        val auth = authOverride ?: authProvider(environmentId)
        if (!auth.hasCredentials()) {
            throw LiveVoiceV2Error(
                code = LiveV2ErrorCode.TRANSPORT_UNAVAILABLE,
                recoverable = false,
                detail = "Direct Live Voice WebSocket requires host credentials; paired Pen sessions require R-19D binary WebSocket transport.",
            )
        }
        val direct = SocketVoiceWsTransport(
            endpoint = VoiceWsEndpoint(baseUrl = baseUrl, auth = auth),
            ioDispatcher = ioDispatcher,
        )
        return direct.connect(path, auth)
    }
}
