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
import java.util.concurrent.atomic.AtomicReference
import javax.net.ssl.SSLSocket
import javax.net.ssl.SSLSocketFactory
import kotlin.coroutines.coroutineContext
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.TimeoutCancellationException
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeout
import org.json.JSONObject
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.ffi.DirectWave19BinaryWsAndPushUniFfi
import si.goat.mobile.core.ffi.PenOpenSocketRequest
import si.goat.mobile.core.ffi.RustLiveVoiceV2TransportBinding
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.rpc.isLiveBacked
import si.goat.mobile.core.rpc.rawPenTransport
import si.goat.mobile.core.rpc.sidePenSocketRequest
import si.goat.mobile.core.rpc.unwrapLiveCoreClient
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.voice.encodeBase64Standard

private const val WS_GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
private const val DEFAULT_CONNECT_TIMEOUT_MS = 10_000
private const val MAX_HANDSHAKE_HEADERS = 64
private const val MAX_HANDSHAKE_LINE_BYTES = 8 * 1024
private const val LIVE_VOICE_SOCKET_PURPOSE = "live-voice-v2"
private val RUST_LIVE_VOICE_SAMPLE_RATES_HZ = 8_000..48_000
private val HTTP_HEADER_TOKEN_REGEX = Regex("""^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$""")

/** Redacted authentication credentials for `/ws/speech/live/v2/{session_id}`. */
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
    val readTimeoutMs: Int = 0,
    val allowCleartextNonLoopback: Boolean = false,
)

/** Bootstrap parameters needed to attach a Rust R-19D `LiveVoiceV2TransportHandle` Pen socket. */
data class RustLiveVoiceSessionBootstrap(
    val openOptions: PenOpenSocketRequest,
    val targetRef: String,
    val startedJson: String,
    val sampleRateHz: Int = 16_000,
    val onBargeInCut: ((String?) -> Unit)? = null,
    val onEnvelope: ((FfiLiveVoiceEnvelope) -> Unit)? = null,
)

/** Clean binary/text WebSocket transport boundary for Live Voice v2 (R-19D Rust FFI first). */
interface VoiceWsTransport : LiveVoiceWebSocketTransport {
    suspend fun connect(path: String, authOverride: VoiceWsAuth? = null): LiveVoiceWebSocketConnection
    override suspend fun connect(path: String): LiveVoiceWebSocketConnection = connect(path, authOverride = null)
}

/** Validates `/ws/speech/live/v2/<valid_session_id>` via Rust `pen_is_live_voice_v2_route` (stub fallback on CI). */
fun isValidLiveVoiceV2WsPath(path: String): Boolean {
    DirectWave19BinaryWsAndPushUniFfi.penIsLiveVoiceV2Route(path)?.let { return it }
    return path.startsWith(LIVE_V2_WS_PATH_PREFIX) && isValidLiveV2SocketId(path.removePrefix(LIVE_V2_WS_PATH_PREFIX))
}

internal fun computeWebSocketAcceptKey(secWebSocketKey: String): String =
    encodeBase64Standard(MessageDigest.getInstance("SHA-1").digest((secWebSocketKey + WS_GUID).toByteArray(Charsets.US_ASCII)))

private fun hasControlChars(value: String): Boolean = value.any { it == '\r' || it == '\n' || it.code < 0x20 || it.code == 0x7F }
private fun isPrintableAscii(value: String): Boolean = value.all { it.code in 0x20..0x7E }
private fun isLoopbackHost(host: String): Boolean =
    host.trim('[', ']').lowercase(Locale.ROOT).let { it == "localhost" || it == "127.0.0.1" || it == "::1" || it == "10.0.2.2" }

internal fun buildVoiceWsUri(endpoint: VoiceWsEndpoint, path: String, auth: VoiceWsAuth = endpoint.auth): URI {
    require(isValidLiveVoiceV2WsPath(path)) { "Invalid Live Voice v2 WebSocket path." }
    val rawBase = normalizeEndpointBaseUrl(endpoint.baseUrl) ?: throw IllegalArgumentException("Invalid Live Voice WebSocket endpoint URL.")
    val base = URI(rawBase)
    val wsScheme = when (base.scheme?.lowercase(Locale.ROOT)) {
        "ws", "http" -> "ws"
        "wss", "https" -> "wss"
        else -> throw IllegalArgumentException("Unsupported WebSocket scheme: ${base.scheme}")
    }
    val host = base.host?.takeIf { it.isNotBlank() } ?: throw IllegalArgumentException("Missing host in Live Voice WebSocket endpoint.")
    if (wsScheme == "ws" && !isLoopbackHost(host) && !endpoint.allowCleartextNonLoopback) {
        throw IllegalArgumentException("Cleartext ws:// is restricted to loopback hosts; use wss://.")
    }
    val port = if (base.port > 0) base.port else if (wsScheme == "wss") 443 else 80
    val query = buildList {
        auth.wsTicket?.trim()?.takeIf { it.isNotEmpty() }?.let { t ->
            require(!hasControlChars(t)) { "Invalid ws ticket." }
            add("ticket=${URLEncoder.encode(t, "UTF-8").replace("+", "%20")}")
        }
        auth.queryToken?.trim()?.takeIf { it.isNotEmpty() }?.let { t ->
            require(!hasControlChars(t)) { "Invalid ws token." }
            add("token=${URLEncoder.encode(t, "UTF-8").replace("+", "%20")}")
        }
    }.joinToString("&").ifEmpty { null }
    val authority = if (host.contains(':') && !host.startsWith('[')) "[$host]" else host
    return URI(buildString { append(wsScheme).append("://").append(authority).append(':').append(port).append(path); query?.let { append('?').append(it) } })
}

internal fun normalizeEndpointBaseUrl(raw: String?): String? {
    val cleaned = raw?.trim()?.substringBefore(" \u00B7 ")?.substringBefore(" · ")?.trim()
        ?.takeIf { it.isNotEmpty() && !hasControlChars(it) } ?: return null
    val lower = cleaned.lowercase(Locale.ROOT)
    if (lower == "offline" || lower == "pen relay" || lower == "direct lan" || lower == "tailscale") return null
    val candidate = when {
        lower.startsWith("ws://") || lower.startsWith("wss://") || lower.startsWith("http://") || lower.startsWith("https://") -> cleaned
        cleaned.contains("://") -> return null
        cleaned.contains(':') && !cleaned.contains(' ') -> {
            val scheme = if (isLoopbackHost(cleaned.substringBeforeLast(':').trim('[', ']'))) "ws" else "wss"
            "$scheme://$cleaned"
        }
        else -> return null
    }
    return runCatching {
        val uri = URI(candidate)
        val wsScheme = when (uri.scheme?.lowercase(Locale.ROOT)) { "ws", "http" -> "ws"; "wss", "https" -> "wss"; else -> return@runCatching null }
        val host = uri.host?.takeIf { it.isNotBlank() } ?: return@runCatching null
        val port = if (uri.port > 0) uri.port else if (wsScheme == "wss") 443 else 80
        val authority = if (host.contains(':') && !host.startsWith('[')) "[$host]" else host
        URI("$wsScheme://$authority:$port").toString()
    }.getOrNull()
}

private fun classifyWsUpgradeHttpError(status: Int): LiveVoiceV2Error = when (status) {
    401, 403 -> LiveVoiceV2Error(LiveV2ErrorCode.NOT_ALLOWED, false, status)
    404 -> LiveVoiceV2Error(LiveV2ErrorCode.DISCONNECTED, true, status, detail = "Live Voice session expired or was not found.")
    409 -> LiveVoiceV2Error(LiveV2ErrorCode.START_FAILED, false, status, detail = "Live Voice session is already attached or in conflict.")
    413 -> LiveVoiceV2Error(LiveV2ErrorCode.LIMIT, false, status)
    429 -> LiveVoiceV2Error(LiveV2ErrorCode.OVERLOADED, true, status)
    502, 503, 504 -> LiveVoiceV2Error(LiveV2ErrorCode.HOST_OFFLINE, true, status)
    else -> LiveVoiceV2Error(LiveV2ErrorCode.DISCONNECTED, status >= 500, status, detail = "WebSocket upgrade rejected (HTTP $status).")
}

internal fun mapRustLiveVoiceError(err: RustLiveVoiceError): LiveVoiceV2Error = when (err) {
    is RustLiveVoiceError.AuthRejected -> LiveVoiceV2Error(LiveV2ErrorCode.NOT_ALLOWED, false, detail = err.reason)
    is RustLiveVoiceError.InvalidInput -> LiveVoiceV2Error(
        if (err.field == "transport") LiveV2ErrorCode.TRANSPORT_UNAVAILABLE else LiveV2ErrorCode.INVALID_FRAME,
        recoverable = false,
        detail = err.reason,
    )
    is RustLiveVoiceError.InvalidTransition -> LiveVoiceV2Error(LiveV2ErrorCode.START_FAILED, false, detail = err.reason)
    is RustLiveVoiceError.ProtocolError -> when {
        err.code == "frame_too_large" || err.code == "limit" ->
            LiveVoiceV2Error(LiveV2ErrorCode.LIMIT, false, detail = err.reason)
        err.code == "invalid_frame" || err.code.startsWith("invalid_") ->
            LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, false, detail = err.reason)
        else ->
            LiveVoiceV2Error(LiveV2ErrorCode.DISCONNECTED, true, detail = err.reason)
    }
}

private fun parseBindingFromStartedJson(startedJson: String): LiveV2Binding? = runCatching {
    val j = JSONObject(startedJson)
    val sid = j.optStringOrNull("sessionId")?.takeIf(::isValidLiveV2SocketId) ?: return null
    val epoch = j.optStringOrNull("epoch")?.takeIf { it.isNotBlank() } ?: return null
    LiveV2Binding(sid, epoch, j.optLong("scopeRevision", 0L).coerceAtLeast(0L))
}.getOrNull()

/**
 * R-19D Rust FFI Pen WebSocket transport backed by [DirectWave19BinaryWsAndPushUniFfi.createLiveVoiceV2Transport]
 * (`LiveVoiceV2TransportHandle`) for bidirectional binary PCM16 + JSON control over Pen.
 */
class RustPenVoiceWsTransport(
    private val rawPenTransportProvider: () -> Any?,
    private val environmentId: String,
    private val bootstrapProvider: suspend (wsPath: String) -> RustLiveVoiceSessionBootstrap?,
    private val transportFactory: (Any?, String, Int) -> RustLiveVoiceV2TransportBinding? =
        DirectWave19BinaryWsAndPushUniFfi::createLiveVoiceV2Transport,
) : VoiceWsTransport {
    override suspend fun connect(path: String, authOverride: VoiceWsAuth?): LiveVoiceWebSocketConnection {
        if (!isValidLiveVoiceV2WsPath(path)) {
            throw LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, false, detail = "Invalid Live Voice WebSocket path.")
        }
        val bootstrap = bootstrapProvider(path)
            ?: throw LiveVoiceV2Error(LiveV2ErrorCode.TRANSPORT_UNAVAILABLE, false, detail = "Missing Rust Pen Live Voice bootstrap.")
        val binding = try {
            transportFactory(rawPenTransportProvider(), environmentId, bootstrap.sampleRateHz)
        } catch (err: RustLiveVoiceError) {
            throw mapRustLiveVoiceError(err)
        } ?: throw LiveVoiceV2Error(LiveV2ErrorCode.TRANSPORT_UNAVAILABLE, false, detail = "Rust LiveVoiceV2TransportHandle unavailable.")
        val conn = RustLiveVoiceV2WsConnection(
            binding = binding,
            initialBinding = parseBindingFromStartedJson(bootstrap.startedJson),
            onBargeInCutCallback = bootstrap.onBargeInCut,
            onEnvelopeCallback = bootstrap.onEnvelope,
        )
        try {
            binding.openSession(bootstrap.openOptions.copy(wsPath = path), bootstrap.targetRef, bootstrap.startedJson, conn.listener)
            withTimeout(bootstrap.openOptions.timeoutMs.coerceAtLeast(1_000L)) { conn.openReady.await() }
            return conn
        } catch (e: TimeoutCancellationException) {
            conn.close(1000, "open_timeout")
            throw LiveVoiceV2Error(LiveV2ErrorCode.HOST_OFFLINE, true, detail = "Timed out opening Live Voice WebSocket.")
        } catch (c: CancellationException) {
            conn.close(1000, "cancelled")
            throw c
        } catch (err: LiveVoiceV2Error) {
            conn.close(1000, "open_failed")
            throw err
        } catch (err: RustLiveVoiceError) {
            conn.close(1000, "open_failed")
            throw mapRustLiveVoiceError(err)
        } catch (t: Throwable) {
            conn.close(1000, "open_failed")
            throw LiveVoiceV2Error(LiveV2ErrorCode.DISCONNECTED, true, detail = t.message?.take(160) ?: "Rust Live Voice open failed.")
        }
    }
}

/** Direct-host RFC 6455 binary + text WebSocket transport (authenticated `DIRECT_LAN`/`TAILSCALE` fallback). */
class SocketVoiceWsTransport(
    private val endpointProvider: suspend () -> VoiceWsEndpoint,
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
    private val socketOpener: (String, Int, Boolean, Int, Int) -> Socket = ::defaultOpenSocket,
    private val random: SecureRandom = SecureRandom(),
) : VoiceWsTransport {
    constructor(endpoint: VoiceWsEndpoint, ioDispatcher: CoroutineDispatcher = Dispatchers.IO) : this({ endpoint }, ioDispatcher)

    override suspend fun connect(path: String, authOverride: VoiceWsAuth?): LiveVoiceWebSocketConnection = withContext(ioDispatcher) {
        if (!isValidLiveVoiceV2WsPath(path)) throw LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, false, detail = "Invalid Live Voice WebSocket path.")
        val endpoint = endpointProvider()
        val auth = authOverride ?: endpoint.auth
        val uri = try { buildVoiceWsUri(endpoint, path, auth) } catch (e: IllegalArgumentException) {
            throw LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, false, detail = e.message ?: "Invalid Live Voice WebSocket URL.")
        }
        val useTls = uri.scheme.equals("wss", ignoreCase = true)
        val port = if (uri.port > 0) uri.port else if (useTls) 443 else 80
        val timeout = endpoint.connectTimeoutMs.coerceAtLeast(1_000)
        val socket = try { socketOpener(uri.host, port, useTls, timeout, timeout) } catch (e: IOException) {
            throw LiveVoiceV2Error(LiveV2ErrorCode.HOST_OFFLINE, true, detail = e.message?.take(160) ?: "Could not connect to Live Voice host.")
        }
        val cancelHandle = coroutineContext[Job]?.invokeOnCompletion { if (it is CancellationException) runCatching { socket.close() } }
        try {
            if (socket is SSLSocket) socket.startHandshake()
            val input = BufferedInputStream(socket.getInputStream())
            val output = BufferedOutputStream(socket.getOutputStream())
            performHandshake(uri, port, useTls, auth, input, output)
            socket.soTimeout = endpoint.readTimeoutMs
            cancelHandle?.dispose()
            SocketVoiceWsConnection(socket, DataInputStream(input), output, ioDispatcher, random)
        } catch (t: Throwable) {
            cancelHandle?.dispose(); runCatching { socket.close() }
            if (t is LiveVoiceV2Error || t is CancellationException) throw t
            throw LiveVoiceV2Error(LiveV2ErrorCode.DISCONNECTED, true, detail = t.message?.take(160) ?: "Live Voice WebSocket handshake failed.")
        }
    }

    private fun performHandshake(uri: URI, port: Int, useTls: Boolean, auth: VoiceWsAuth, input: BufferedInputStream, output: BufferedOutputStream) {
        val secKey = encodeBase64Standard(ByteArray(16).also(random::nextBytes))
        val target = buildString { append(uri.rawPath); uri.rawQuery?.takeIf { it.isNotEmpty() }?.let { append('?').append(it) } }
        val authority = if (uri.host.contains(':') && !uri.host.startsWith('[')) "[${uri.host}]" else uri.host
        val hostHdr = if ((!useTls && port == 80) || (useTls && port == 443)) authority else "$authority:$port"
        val req = StringBuilder(256)
            .append("GET ").append(target).append(" HTTP/1.1\r\nHost: ").append(hostHdr)
            .append("\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: ").append(secKey)
            .append("\r\nSec-WebSocket-Version: 13\r\n")
        auth.bearerToken?.trim()?.takeIf { it.isNotEmpty() }?.let { token ->
            if (hasControlChars(token) || !isPrintableAscii(token)) throw LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, false, detail = "Invalid bearer token.")
            req.append("Authorization: Bearer ").append(token).append("\r\n")
        }
        for ((k, v) in auth.extraHeaders) {
            val n = k.trim(); val value = v.trim()
            if (!HTTP_HEADER_TOKEN_REGEX.matches(n) || hasControlChars(value) || !isPrintableAscii(value)) continue
            if (n.equals("Authorization", true) || n.equals("Host", true) || n.equals("Upgrade", true) || n.equals("Connection", true) || n.startsWith("Sec-WebSocket-", true)) continue
            req.append(n).append(": ").append(value).append("\r\n")
        }
        output.write(req.append("\r\n").toString().toByteArray(Charsets.US_ASCII)); output.flush()
        val statusLine = readHttpLine(input) ?: throw LiveVoiceV2Error(LiveV2ErrorCode.DISCONNECTED, true, detail = "Empty WebSocket upgrade response.")
        val status = statusLine.takeIf { it.startsWith("HTTP/1.") }?.indexOf(' ')?.takeIf { it >= 0 }
            ?.let { statusLine.substring(it + 1).trimStart().take(3).toIntOrNull()?.takeIf { c -> c in 100..599 } }
            ?: throw LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, false, detail = "Malformed HTTP upgrade status.")
        val headers = linkedMapOf<String, String>()
        var count = 0
        while (true) {
            val line = readHttpLine(input) ?: throw LiveVoiceV2Error(LiveV2ErrorCode.DISCONNECTED, true, detail = "Truncated WebSocket upgrade headers.")
            if (line.isEmpty()) break
            if (++count > MAX_HANDSHAKE_HEADERS) throw LiveVoiceV2Error(LiveV2ErrorCode.LIMIT, false, detail = "Too many upgrade response headers.")
            val colon = line.indexOf(':')
            if (colon > 0) {
                val key = line.substring(0, colon).trim().lowercase(Locale.ROOT)
                val value = line.substring(colon + 1).trim()
                headers[key] = headers[key]?.let { "$it, $value" } ?: value
            }
        }
        if (status != 101) throw classifyWsUpgradeHttpError(status)
        val hasUpgrade = headers["connection"]?.split(',')?.any { it.trim().equals("upgrade", true) } == true
        if (headers["upgrade"]?.trim()?.lowercase(Locale.ROOT) != "websocket" || !hasUpgrade || headers["sec-websocket-accept"] != computeWebSocketAcceptKey(secKey)) {
            throw LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, false, detail = "Invalid WebSocket upgrade handshake response.")
        }
    }

    private fun readHttpLine(input: BufferedInputStream): String? {
        val buf = ByteArrayOutputStream(128)
        while (true) {
            val b = input.read()
            if (b == -1) return if (buf.size() == 0) null else buf.toString(Charsets.US_ASCII.name()).trimEnd('\r')
            if (b == '\n'.code) return buf.toString(Charsets.US_ASCII.name()).trimEnd('\r')
            if (buf.size() >= MAX_HANDSHAKE_LINE_BYTES) throw LiveVoiceV2Error(LiveV2ErrorCode.LIMIT, false, detail = "Handshake header line too large.")
            buf.write(b)
        }
    }

    companion object {
        private fun defaultOpenSocket(host: String, port: Int, useTls: Boolean, connectTimeoutMs: Int, readTimeoutMs: Int): Socket =
            (if (useTls) (SSLSocketFactory.getDefault().createSocket() as SSLSocket).apply {
                sslParameters = sslParameters.apply { endpointIdentificationAlgorithm = "HTTPS" }
            } else Socket()).apply {
                tcpNoDelay = true
                connect(InetSocketAddress(host, port), connectTimeoutMs)
                if (readTimeoutMs > 0) soTimeout = readTimeoutMs
            }
    }
}

/** Process-level registry allowing custom R-19D Rust FFI Pen WebSocket providers or test doubles. */
object LiveVoiceWsTransportRegistry {
    private val lock = Any()
    private var provider: ((GoatCoreClient, String) -> VoiceWsTransport?)? = null

    fun registerProvider(factory: ((GoatCoreClient, String) -> VoiceWsTransport?)?): AutoCloseable {
        synchronized(lock) { provider = factory }
        return AutoCloseable { synchronized(lock) { if (provider === factory) provider = null } }
    }

    internal fun resolve(coreClient: GoatCoreClient, environmentId: String): VoiceWsTransport? =
        synchronized(lock) { provider }?.invoke(coreClient, environmentId)
}

/**
 * Production [VoiceWsTransport] resolving:
 * 1. Explicit [LiveVoiceWsTransportRegistry] provider,
 * 2. R-19D Rust FFI [RustPenVoiceWsTransport] when Pen bootstrap is supplied ([hostLiveVoiceWireClient]), or
 * 3. Authenticated direct (`DIRECT_LAN`/`TAILSCALE`) host WebSocket via [SocketVoiceWsTransport].
 * Fails closed with [LiveV2ErrorCode.TRANSPORT_UNAVAILABLE] for `PEN_RELAY`/`OFFLINE`/unauthenticated hosts.
 */
class HostVoiceWsTransport(
    private val coreClient: GoatCoreClient,
    private val environmentId: String,
    private val authProvider: suspend (environmentId: String) -> VoiceWsAuth = { VoiceWsAuth() },
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
    private val rustBootstrapProvider: (suspend (wsPath: String) -> RustLiveVoiceSessionBootstrap?)? = null,
    private val rustTransportFactory: (Any?, String, Int) -> RustLiveVoiceV2TransportBinding? =
        DirectWave19BinaryWsAndPushUniFfi::createLiveVoiceV2Transport,
) : VoiceWsTransport {
    override suspend fun connect(path: String, authOverride: VoiceWsAuth?): LiveVoiceWebSocketConnection {
        LiveVoiceWsTransportRegistry.resolve(coreClient, environmentId)?.let { return it.connect(path, authOverride) }
        rustBootstrapProvider?.let { provider ->
            val rawPenProvider = { coreClient.unwrapLiveCoreClient()?.rawPenTransport }
            return RustPenVoiceWsTransport(rawPenProvider, environmentId, provider, rustTransportFactory).connect(path, authOverride)
        }
        val host = coreClient.workspace.value.hosts.firstOrNull { it.id == environmentId }
        if (host == null || host.routeKind == ConnectionRouteKind.PEN_RELAY || host.routeKind == ConnectionRouteKind.OFFLINE) {
            throw LiveVoiceV2Error(LiveV2ErrorCode.TRANSPORT_UNAVAILABLE, false, detail = "Live Voice WebSocket requires Pen binary WebSocket transport (R-19D) or a direct host endpoint.")
        }
        val baseUrl = normalizeEndpointBaseUrl(host.endpointSummary)
            ?: throw LiveVoiceV2Error(LiveV2ErrorCode.TRANSPORT_UNAVAILABLE, false, detail = "Live Voice WebSocket requires a dialable direct host URL or Pen binary WebSocket transport.")
        val auth = authOverride ?: authProvider(environmentId)
        if (!auth.hasCredentials()) {
            throw LiveVoiceV2Error(LiveV2ErrorCode.TRANSPORT_UNAVAILABLE, false, detail = "Direct Live Voice WebSocket requires host credentials; paired Pen sessions require R-19D binary WebSocket transport.")
        }
        return SocketVoiceWsTransport(VoiceWsEndpoint(baseUrl, auth), ioDispatcher).connect(path, auth)
    }
}

/**
 * Passes Live Voice HTTP through to [http] and keeps the last session the host started, because Rust `open_session`
 * needs that exact response and its target to open the session's Pen socket ([bootstrap]).
 */
internal class LiveVoicePenBootstrapper(
    private val coreClient: GoatCoreClient,
    private val environmentId: String,
    private val http: LiveVoiceHttpTransport,
) : LiveVoiceHttpTransport {
    private class Started(val wsPath: String, val targetRef: String, val json: String, val sampleRateHz: Int)

    private val lastStarted = AtomicReference<Started?>(null)

    override suspend fun request(method: String, path: String, contentType: String?, body: ByteArray?): LiveVoiceHttpResponse {
        val response = http.request(method, path, contentType, body)
        if (method.equals("POST", ignoreCase = true) && path == LIVE_V2_SESSIONS_PATH && response.status in 200..299) {
            lastStarted.set(parseStarted(body, response.body))
        }
        return response
    }

    private fun parseStarted(requestBody: ByteArray?, responseBody: ByteArray): Started? = runCatching {
        val targetRef = JSONObject(requestBody!!.toString(Charsets.UTF_8)).getString("targetRef")
        val json = responseBody.toString(Charsets.UTF_8)
        val started = JSONObject(json)
        val sampleRateHz = started.optJSONObject("media")?.optInt("sampleRateHz") ?: 0
        Started(
            wsPath = LIVE_V2_WS_PATH_PREFIX + started.getString("sessionId"),
            targetRef = targetRef,
            json = json,
            sampleRateHz = sampleRateHz.takeIf { it in RUST_LIVE_VOICE_SAMPLE_RATES_HZ } ?: LIVE_VOICE_DEFAULT_CAPTURE_SAMPLE_RATE_HZ,
        )
    }.getOrNull()

    /** The Pen bootstrap for the session at [wsPath], once; null when this client did not start that session. */
    suspend fun bootstrap(wsPath: String): RustLiveVoiceSessionBootstrap? {
        val started = lastStarted.get()?.takeIf { it.wsPath == wsPath } ?: return null
        lastStarted.compareAndSet(started, null)
        val live = coreClient.unwrapLiveCoreClient() ?: throw hostOffline()
        val options = withContext(live.runtime.ioDispatcher) {
            live.sidePenSocketRequest(environmentId, wsPath, LIVE_VOICE_SOCKET_PURPOSE)
        } ?: throw hostOffline()
        return RustLiveVoiceSessionBootstrap(options, started.targetRef, started.json, started.sampleRateHz)
    }

    private fun hostOffline() = LiveVoiceV2Error(LiveV2ErrorCode.HOST_OFFLINE, true, detail = "Paired host is offline.")
}

/**
 * The production Live Voice wire client for a thread or bot chat. A live-backed [coreClient] opens the session socket
 * over Pen; any other client keeps [HostVoiceWsTransport]'s direct-host path.
 */
internal fun hostLiveVoiceWireClient(
    coreClient: GoatCoreClient,
    environmentId: String,
    rustTransportFactory: (Any?, String, Int) -> RustLiveVoiceV2TransportBinding? =
        DirectWave19BinaryWsAndPushUniFfi::createLiveVoiceV2Transport,
): LiveVoiceV2WireClient {
    val http = HostLiveVoiceHttpTransport(coreClient as? LiveViewHostRpc, environmentId, coreClient)
    if (!coreClient.isLiveBacked()) return LiveVoiceV2WireClient(http, HostVoiceWsTransport(coreClient, environmentId))
    val pen = LiveVoicePenBootstrapper(coreClient, environmentId, http)
    return LiveVoiceV2WireClient(
        http = pen,
        webSocket = HostVoiceWsTransport(
            coreClient = coreClient,
            environmentId = environmentId,
            rustBootstrapProvider = pen::bootstrap,
            rustTransportFactory = rustTransportFactory,
        ),
    )
}
