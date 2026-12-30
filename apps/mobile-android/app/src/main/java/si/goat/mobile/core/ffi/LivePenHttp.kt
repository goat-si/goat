package si.goat.mobile.core.ffi

import java.io.File
import java.lang.ref.WeakReference
import java.net.URI
import java.util.UUID
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.media.LiveMediaHostCalls
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.features.bots.avatarPath
import si.goat.mobile.features.bots.string

/**
 * Seam for registering and releasing Rust `PenHttpMedia` Range-206 loopback streaming routes
 * (`register_media_proxy_route` / `unregister_media_proxy_route`).
 */
internal interface PenMediaProxyClient {
    suspend fun registerMediaProxyRoute(environmentId: String, path: String): String
    fun unregisterMediaProxyRoute(routeUrl: String)
}

/** Is told about every transfer while it runs, because a busy link answers late. */
internal fun interface PenTransfers {
    suspend fun track(environmentId: String, socketId: String, isSending: Boolean, transfer: suspend () -> JSONObject): JSONObject
}

/** PenHttpMedia is in the optional generated bindings, like PenPairingService. */
internal class LivePenHttp private constructor(
    private val channel: PenChannel,
    private val hostFor: (String) -> PersistedPairedHost?,
    private val identityFor: (PersistedPairedHost) -> PenPhoneIdentityRecord,
    private val socketFor: (String) -> String?,
    private val ioDispatcher: CoroutineDispatcher,
    private val execute: (suspend (JSONObject, ByteArray?) -> JSONObject)?,
    private val registerProxyRoute: (suspend (JSONObject) -> String)?,
    private val unregisterProxyRoute: ((String) -> Unit)?,
    private val transfers: PenTransfers = PenTransfers { _, _, _, transfer -> transfer() },
) : PenMediaProxyClient {
    constructor(
        channel: PenChannel,
        hostFor: (String) -> PersistedPairedHost?,
        identityFor: (PersistedPairedHost) -> PenPhoneIdentityRecord,
        socketFor: (String) -> String?,
        ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
        transfers: PenTransfers = PenTransfers { _, _, _, transfer -> transfer() },
        execute: (suspend (JSONObject, ByteArray?) -> JSONObject)? = null,
    ) : this(channel, hostFor, identityFor, socketFor, ioDispatcher, execute, null, null, transfers)

    private val defaultService by lazy { PenMediaService(channel, ioDispatcher) }
    internal fun evictPool() = defaultService.evict()
    private val proxyRegistry = PenMediaProxyRouteRegistry()

    init {
        registerActiveInstance(this)
    }

    suspend fun post(
        id: String, path: String, mime: String, bytes: ByteArray,
        expectedSocket: String? = socketFor(id),
    ): Pair<Int, String> = send("POST", id, path, mime, bytes, expectedSocket)

    /** Streams [sourceFile] directly via Rust `PenHttpMedia.upload` (`sourcePath`) without heap buffering. */
    suspend fun postFile(
        id: String, path: String, mime: String, sourceFile: File,
        expectedSocket: String? = socketFor(id),
    ): Pair<Int, String> {
        val result = request(id, path, null, expectedSocket) {
            put("method", "POST")
            put("headers", JSONObject().put("Content-Type", mime).put("Accept", "application/json"))
            put("sourcePath", sourceFile.absolutePath)
        }
        return result.optInt("status", 0) to result.optString("body")
    }

    suspend fun get(
        id: String, path: String, expectedSocket: String? = socketFor(id),
        maxBytes: Long = MAX_JSON_BYTES,
    ): Pair<Int, String> = withContext(ioDispatcher) {
        val file = File.createTempFile("pen-http-", ".json")
        try {
            val result = request(id, path, null, expectedSocket) {
                put("method", "GET")
                put("headers", JSONObject().put("Accept", "application/json"))
                put("sinkPath", file.absolutePath)
                put("maxBytes", maxBytes)
            }
            val status = result.optInt("status", 0)
            val body = if (file.exists() && file.length() in 0L..maxBytes) {
                file.readText(Charsets.UTF_8)
            } else {
                ""
            }
            status to body
        } finally {
            file.delete()
        }
    }

    suspend fun send(
        method: String, id: String, path: String, mime: String, bytes: ByteArray,
        expectedSocket: String? = socketFor(id),
    ): Pair<Int, String> {
        val result = request(id, path, bytes, expectedSocket) {
            put("method", method)
            put("headers", JSONObject().put("Content-Type", mime).put("Accept", "application/json"))
        }
        return result.optInt("status", 0) to result.optString("body")
    }

    /**
     * Streams a host media asset directly into [sinkFile] via Pen HTTP `fetchToSink` without
     * creating an intermediate temp file or allocating a full-file `ByteArray` on JVM heap.
     */
    suspend fun fetchToFile(
        id: String,
        path: String,
        sinkFile: File,
        maxBytes: Long = MAX_MEDIA_BYTES,
    ): String = withContext(ioDispatcher) {
        require(isValidMediaPath(path)) { "Invalid host asset path." }
        try {
            val response = request(id, path, null) {
                put("method", "GET")
                put("sinkPath", sinkFile.absolutePath)
                put("maxBytes", maxBytes)
            }
            val status = response.optInt("status", 0)
            val bytesWritten = response.optLong("bytesWritten", -1L)
            check(
                status in 200..299 &&
                    sinkFile.exists() &&
                    sinkFile.length() in 0L..maxBytes &&
                    (bytesWritten < 0L || sinkFile.length() == bytesWritten),
            ) { "HTTP $status reading $path" }
            val headers = response.optJSONObject("headers")
            headers?.string("content-type")
                ?: headers?.string("Content-Type")
                ?: response.optString("contentType").ifBlank { "application/octet-stream" }
        } catch (t: Throwable) {
            sinkFile.delete()
            throw t
        }
    }

    suspend fun fetchBytes(
        id: String, path: String, maxBytes: Long = MAX_MEDIA_BYTES,
    ): Pair<ByteArray, String> = withContext(ioDispatcher) {
        require(isValidMediaPath(path)) { "Invalid host asset path." }
        val file = File.createTempFile("pen-media-", ".bin")
        try {
            val mime = fetchToFile(id, path, file, maxBytes)
            file.readBytes() to mime
        } finally {
            file.delete()
        }
    }

    suspend fun image(id: String, path: String, machineNodeId: String? = null): ByteArray = withContext(ioDispatcher) {
        require(avatarPath.matches(path)) { "Invalid bot avatar." }
        val requestPath = if (machineNodeId != null) {
            val trimmed = machineNodeId.trim()
            require(MACHINE_NODE_ID_PATTERN.matches(trimmed)) { "Invalid bot avatar machine." }
            "$path?machine=${java.net.URLEncoder.encode(trimmed, "UTF-8")}"
        } else {
            path
        }
        fetchAssetInternal(id, requestPath, MAX_AVATAR_BYTES.toLong()).first
    }

    /** Downloads a host-minted asset (`/api/assets/...` or `/api/media-gen/...`) over Pen HTTP. */
    suspend fun fetchAsset(
        id: String,
        path: String,
        maxBytes: Long = MAX_ASSET_BYTES,
    ): Pair<ByteArray, String?> = withContext(ioDispatcher) {
        val cleanPath = path.trim()
        require(isAllowedAssetPath(cleanPath)) { "Invalid asset path." }
        fetchAssetInternal(id, cleanPath, maxBytes)
    }

    /** Downloads a host-minted asset directly into [sinkFile] with zero temp-file double I/O. */
    suspend fun fetchAssetToFile(
        id: String,
        path: String,
        sinkFile: File,
        maxBytes: Long = MAX_ASSET_BYTES,
    ): String? = withContext(ioDispatcher) {
        val cleanPath = path.trim()
        require(isAllowedAssetPath(cleanPath)) { "Invalid asset path." }
        try {
            val response = request(id, cleanPath, null) {
                put("method", "GET")
                put("sinkPath", sinkFile.absolutePath)
                put("maxBytes", maxBytes)
            }
            val status = response.optInt("status", 0)
            val written = response.optLong("bytesWritten", -1L)
            check(
                (status == 200 || status == 206) &&
                    sinkFile.exists() &&
                    sinkFile.length() in 0L..maxBytes &&
                    (written < 0L || sinkFile.length() == written),
            ) {
                "Could not download asset (status $status)."
            }
            val headers = response.optJSONObject("headers")
            headers?.string("content-type")
                ?: headers?.string("Content-Type")
                ?: response.string("contentType")
        } catch (t: Throwable) {
            sinkFile.delete()
            throw t
        }
    }

    /**
     * Registers a Rust `PenHttpMedia` Range-206 loopback streaming route (`http://127.0.0.1:<port>/...`)
     * so Android video/audio players stream and seek large host media without full-blob buffering.
     */
    override suspend fun registerMediaProxyRoute(environmentId: String, path: String): String =
        registerMediaProxyRoute(environmentId, path, expectedSocket = null)

    suspend fun registerMediaProxyRoute(
        environmentId: String,
        path: String,
        expectedSocket: String?,
    ): String = withContext(ioDispatcher) {
        val (transportEnvId, machineNodeId) = LiveMediaHostCalls.parseFleetTarget(environmentId)
        val normalizedPath = normalizeMediaProxyPath(path)
            ?: throw IllegalArgumentException("Invalid host media proxy path.")
        val routedPath = appendMachineQuery(normalizedPath, machineNodeId)
        require(isValidMediaPath(routedPath)) { "Invalid host media proxy path." }

        val envGen = proxyRegistry.currentEnvironmentGeneration(transportEnvId)
        var rawUrl: String? = null
        try {
            val socket = checkNotNull(expectedSocket ?: socketFor(transportEnvId))
            check(socketFor(transportEnvId) == socket)
            val host = checkNotNull(hostFor(transportEnvId))
            check(transportEnvId.isNotBlank() && host.environmentId == transportEnvId)
            val reqJson = buildNodeRequestJson(host, routedPath)
            check(socket == socketFor(transportEnvId) && host == hostFor(transportEnvId))

            val registered = checkNotNull(
                withTimeoutOrNull(30_000L) {
                    registerProxyRoute?.invoke(reqJson)
                        ?: defaultService.registerMediaProxyRoute(reqJson) { lateUrl ->
                            unregisterIfUntracked(lateUrl)
                        }
                },
            )
            rawUrl = registered

            val validUrl = validateLoopbackMediaProxyUrl(registered)
            if (validUrl == null) {
                rawUrl = null
                unregisterIfUntracked(registered)
                error("Rejected non-loopback Pen media proxy URL.")
            }
            if (socket != socketFor(transportEnvId) || host != hostFor(transportEnvId)) {
                rawUrl = null
                unregisterIfUntracked(validUrl)
                error("Host connection changed while registering media proxy route.")
            }
            val recorded = proxyRegistry.record(
                environmentId = transportEnvId,
                requestPath = routedPath,
                routeUrl = validUrl,
                expectedEnvGeneration = envGen,
            )
            if (!recorded) {
                rawUrl = null
                unregisterIfUntracked(validUrl)
                error("Environment purged during media proxy registration.")
            }
            rawUrl = null
            validUrl
        } catch (cancelled: CancellationException) {
            rawUrl?.let { url -> unregisterIfUntracked(url) }
            throw cancelled
        } catch (e: IllegalArgumentException) {
            throw e
        } catch (_: Exception) {
            error("Could not start media stream from this computer.")
        } catch (_: LinkageError) {
            error("Pen media transport unavailable.")
        }
    }

    /** Idempotently unregisters a previously registered Range-206 loopback route on Rust `PenHttpMedia`. */
    override fun unregisterMediaProxyRoute(routeUrl: String) {
        if (routeUrl.isBlank()) return
        val shouldUnregister = proxyRegistry.remove(routeUrl)
        if (shouldUnregister) {
            invokeUnregisterProxy(routeUrl)
        }
    }

    /** Purges and unregisters all tracked loopback proxy routes for [environmentId] (fencing in-flight opens). */
    fun purgeEnvironmentMediaProxyRoutes(environmentId: String): Int {
        val (transportEnvId, _) = LiveMediaHostCalls.parseFleetTarget(environmentId)
        val urls = proxyRegistry.purgeEnvironment(transportEnvId)
        urls.forEach(::invokeUnregisterProxy)
        return urls.size
    }

    /** Unregisters all tracked loopback proxy routes owned by this `LivePenHttp` instance. */
    fun unregisterAllMediaProxyRoutes() {
        proxyRegistry.clearAll().forEach(::invokeUnregisterProxy)
    }

    internal fun hasActiveConnectionFor(environmentId: String): Boolean {
        val (transportEnvId, _) = LiveMediaHostCalls.parseFleetTarget(environmentId)
        return transportEnvId.isNotBlank() &&
            hostFor(transportEnvId) != null &&
            socketFor(transportEnvId) != null
    }

    private fun unregisterIfUntracked(routeUrl: String) {
        if (routeUrl.isNotBlank() && proxyRegistry.shouldUnregisterUntracked(routeUrl)) {
            invokeUnregisterProxy(routeUrl)
        }
    }

    private fun invokeUnregisterProxy(routeUrl: String) {
        runCatching {
            unregisterProxyRoute?.invoke(routeUrl) ?: defaultService.unregisterMediaProxyRoute(routeUrl)
        }
    }

    private suspend fun fetchAssetInternal(
        id: String,
        requestPath: String,
        maxBytes: Long,
    ): Pair<ByteArray, String?> {
        // Android's java.io.tmpdir is the private application cache.
        val file = File.createTempFile("goat-asset-", ".bin")
        return try {
            val contentType = fetchAssetToFile(id, requestPath, file, maxBytes)
            file.readBytes() to contentType
        } finally {
            file.delete()
        }
    }

    private fun buildNodeRequestJson(
        host: PersistedPairedHost,
        path: String,
        configure: JSONObject.() -> Unit = {},
    ): JSONObject {
        val identity = identityFor(host)
        val effectiveRelays = when {
            host.relays.isNotEmpty() -> host.relays
            host.direct.isNotEmpty() -> emptyList()
            else -> channel.compiledDefaultRelays()
        }
        return JSONObject().apply {
            put("requestId", UUID.randomUUID().toString())
            put("nodeId", host.nodeId)
            put("noisePub", host.remoteNoisePubB64)
            put("noiseKey", identity.noiseKeyB64)
            put("relays", JSONArray(effectiveRelays))
            put("direct", JSONArray(host.direct))
            put("service", LiveGoatCoreClientPairing.PEN_SERVICE_NAME)
            put("timeoutMs", requestTimeoutMs(path))
            put("path", path)
            configure()
        }
    }

    private suspend fun request(
        id: String, path: String, body: ByteArray?, expectedSocket: String? = socketFor(id),
        configure: JSONObject.() -> Unit,
    ) =
        withContext(ioDispatcher) {
            try {
                val socket = checkNotNull(expectedSocket)
                check(socketFor(id) == socket)
                val host = checkNotNull(hostFor(id))
                check(id.isNotBlank() && host.environmentId == id)
                val request = buildNodeRequestJson(host, path, configure)
                check(socket == socketFor(id) && host == hostFor(id))
                val isJob = isGeneration(path)
                val result = checkNotNull(
                    withTimeoutOrNull(requestTimeoutMs(path) + TIMEOUT_MARGIN_MS) {
                        val transfer: suspend () -> JSONObject = { execute?.invoke(request, body) ?: defaultService.execute(request, body) }
                        // Minutes of waiting for a picture or video are no upload that a check of the connection has to make room for.
                        if (isJob) return@withTimeoutOrNull transfer()
                        val isUpload = body != null || request.has("sourcePath")
                        // Its result would be thrown away below, and whoever wants the same file next would wait behind it.
                        transfers.track(id, socket, isUpload) {
                            if (!isUpload) whileConnected({ socketFor(id) == socket }, transfer) else transfer()
                        }
                    },
                )
                // The computer finishes a job whatever happens to the connection, and the answer comes on a way of its own.
                check((isJob || socket == socketFor(id)) && host == hostFor(id))
                result
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                // The native request contains key material and may include a single-use upload URL.
                error("Could not transfer data to this computer.")
            } catch (_: LinkageError) {
                error("Pen media transport unavailable.")
            }
        }

    /** Ends [download] as soon as the connection it was started for is gone. */
    private suspend fun whileConnected(isConnected: () -> Boolean, download: suspend () -> JSONObject): JSONObject = coroutineScope {
        val running = async { download() }
        var result: JSONObject? = null
        while (result == null) {
            result = withTimeoutOrNull(CONNECTION_CHECK_MS) { running.await() }
            if (result == null) check(isConnected())
        }
        result
    }

    companion object {
        private const val CONNECTION_CHECK_MS = 500L
        private const val REQUEST_TIMEOUT_MS = 120_000L
        /** The longest the native transport takes (http_pool.rs MAX_HTTP_TIMEOUT_MS). It refuses a request that asks for more. */
        private const val GENERATION_TIMEOUT_MS = 300_000L
        private const val TIMEOUT_MARGIN_MS = 5_000L
        private val GENERATION_PATHS = setOf("/api/media-gen/generate-image", "/api/media-gen/edit-image", "/api/media-gen/generate-video")

        /** A computer answers a Media Studio job only once the picture or video is made. */
        internal fun requestTimeoutMs(path: String): Long = if (isGeneration(path)) GENERATION_TIMEOUT_MS else REQUEST_TIMEOUT_MS

        private fun isGeneration(path: String): Boolean = path.substringBefore('?') in GENERATION_PATHS

        const val MAX_AVATAR_BYTES = 5 * 1024 * 1024
        const val MAX_JSON_BYTES = 16L * 1024L * 1024L
        const val MAX_VIDEO_BYTES = 100L * 1024L * 1024L
        const val MAX_WORKSPACE_FILE_BYTES = 64L * 1024L * 1024L
        const val MAX_ATTACHMENT_BYTES = 50L * 1024L * 1024L
        const val MAX_MEDIA_BYTES = MAX_VIDEO_BYTES
        const val MAX_ASSET_BYTES: Long = MAX_ATTACHMENT_BYTES
        private val MACHINE_NODE_ID_PATTERN = Regex("^[A-Za-z0-9][A-Za-z0-9._-]{0,255}$")
        private val activeInstancesLock = Any()
        private val activeInstances = ArrayList<WeakReference<LivePenHttp>>()

        internal fun withMediaProxyHooksForTest(
            channel: PenChannel,
            hostFor: (String) -> PersistedPairedHost?,
            identityFor: (PersistedPairedHost) -> PenPhoneIdentityRecord,
            socketFor: (String) -> String?,
            ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
            execute: (suspend (JSONObject, ByteArray?) -> JSONObject)? = null,
            registerProxyRoute: (suspend (JSONObject) -> String)? = null,
            unregisterProxyRoute: ((String) -> Unit)? = null,
        ): LivePenHttp = LivePenHttp(
            channel = channel,
            hostFor = hostFor,
            identityFor = identityFor,
            socketFor = socketFor,
            ioDispatcher = ioDispatcher,
            execute = execute,
            registerProxyRoute = registerProxyRoute,
            unregisterProxyRoute = unregisterProxyRoute,
        )

        private fun registerActiveInstance(instance: LivePenHttp) {
            synchronized(activeInstancesLock) {
                activeInstances.removeAll { it.get() == null || it.get() === instance }
                activeInstances.add(WeakReference(instance))
            }
        }

        /** After a change of the network: no idle connection of the old one is used again. Transfers that run keep theirs until they end. */
        internal fun evictPools() = synchronized(activeInstancesLock) { activeInstances.mapNotNull { it.get() } }.forEach { it.evictPool() }

        internal fun resolveMediaProxyClient(environmentId: String): PenMediaProxyClient? {
            synchronized(activeInstancesLock) {
                activeInstances.removeAll { it.get() == null }
                for (i in activeInstances.lastIndex downTo 0) {
                    val candidate = activeInstances[i].get() ?: continue
                    if (candidate.hasActiveConnectionFor(environmentId)) return candidate
                }
                return null
            }
        }

        internal fun appendMachineQuery(path: String, machineNodeId: String?): String {
            val trimmed = machineNodeId?.trim().orEmpty()
            if (trimmed.isEmpty()) return path
            require(MACHINE_NODE_ID_PATTERN.matches(trimmed)) { "Invalid machine node id." }
            val query = path.substringAfter('?', missingDelimiterValue = "")
            val hasMachine = query.split('&').any { it.startsWith("machine=") }
            if (hasMachine) return path
            val sep = if ('?' in path) '&' else '?'
            return "$path${sep}machine=${java.net.URLEncoder.encode(trimmed, "UTF-8")}"
        }

        /**
         * Normalizes a host-relative path or `http(s)://pen.invalid/...` URL to a validated host
         * request path suitable for `PenHttpMedia.registerMediaProxyRoute`.
         */
        internal fun normalizeMediaProxyPath(rawUrl: String): String? {
            val trimmed = rawUrl.trim()
            if (trimmed.isEmpty()) return null
            val candidate = if (trimmed.startsWith("/")) {
                trimmed
            } else {
                val uri = runCatching { URI(trimmed) }.getOrNull() ?: return null
                val scheme = uri.scheme?.lowercase()
                if ((scheme != "http" && scheme != "https") || uri.host?.lowercase() != "pen.invalid") {
                    return null
                }
                val rawPath = uri.rawPath ?: return null
                val rawQuery = uri.rawQuery
                if (rawQuery.isNullOrEmpty()) rawPath else "$rawPath?$rawQuery"
            }
            return candidate.takeIf(::isValidMediaPath)
        }

        /** Strictly accepts only Rust `MediaProxy` loopback URLs (`http://127.0.0.1:<port>/...`). */
        internal fun validateLoopbackMediaProxyUrl(rawUrl: String): String? {
            val trimmed = rawUrl.trim()
            if (trimmed.isEmpty() || trimmed.any { it.isISOControl() || it.isWhitespace() }) return null
            val uri = runCatching { URI(trimmed) }.getOrNull() ?: return null
            if (!uri.scheme.equals("http", ignoreCase = true)) return null
            if (uri.host != "127.0.0.1") return null
            if (uri.port !in 1..65535) return null
            if (uri.rawUserInfo != null) return null
            if (uri.rawAuthority != "127.0.0.1:${uri.port}") return null
            if (uri.rawQuery != null || uri.rawFragment != null) return null
            val path = uri.rawPath
            if (path.isNullOrEmpty() || !path.startsWith("/")) return null
            return trimmed
        }

        internal fun isAllowedAssetPath(path: String): Boolean {
            if (path.isEmpty() || path.length > 4096) return false
            if (path.any { it.isWhitespace() || it.code < 0x20 }) return false
            if ('#' in path || ".." in path || "\\" in path) return false
            val basePath = path.substringBefore('?')
            if (basePath.split('/').any { it == ".." || it == "." }) return false
            return basePath.startsWith("/api/assets/") ||
                basePath.startsWith("/api/media-gen/") ||
                avatarPath.matches(basePath)
        }

        internal fun isValidMediaPath(path: String): Boolean {
            if (!path.startsWith("/") || path.startsWith("//")) return false
            if (path.length > 4096 || path.any { it.isISOControl() || it.isWhitespace() }) return false
            val withoutQuery = path.substringBefore('?').substringBefore('#')
            if (withoutQuery.split('/').any { it == ".." || it == "." }) return false
            return true
        }
    }
}

/**
 * Bounded, refcounted per-client tracker for registered Rust `PenHttpMedia` loopback proxy routes
 * (matching Rust `MAX_PROXY_ROUTES = 64`), enforcing safe shared-URL unregistration and
 * environment purge fencing so stale/cancelled opens never kill an active deduplicated stream.
 */
private class PenMediaProxyRouteRegistry {
    private data class RouteKey(val environmentId: String, val requestPath: String)
    private data class TrackedRoute(val key: RouteKey, val routeUrl: String, val tick: Long)

    private val lock = Any()
    private var tick = 0L
    private val routesByKey = LinkedHashMap<RouteKey, TrackedRoute>()
    private val urlsByEnv = HashMap<String, MutableSet<String>>()
    private val refCountByUrl = HashMap<String, Int>()
    private val envPurgeGeneration = HashMap<String, Long>()

    fun currentEnvironmentGeneration(environmentId: String): Long =
        synchronized(lock) { envPurgeGeneration[environmentId] ?: 0L }

    fun record(
        environmentId: String,
        requestPath: String,
        routeUrl: String,
        expectedEnvGeneration: Long,
    ): Boolean = synchronized(lock) {
        if ((envPurgeGeneration[environmentId] ?: 0L) != expectedEnvGeneration) {
            return@synchronized false
        }
        tick++
        val key = RouteKey(environmentId, requestPath)
        routesByKey[key] = TrackedRoute(key, routeUrl, tick)
        urlsByEnv.getOrPut(environmentId) { HashSet() }.add(routeUrl)
        refCountByUrl[routeUrl] = (refCountByUrl[routeUrl] ?: 0) + 1
        // Keep metadata map bounded without dropping active refCountByUrl or urlsByEnv entries.
        while (routesByKey.size > MAX_PROXY_ROUTES) {
            val oldestKey = routesByKey.values.minByOrNull { it.tick }?.key ?: break
            routesByKey.remove(oldestKey)
        }
        true
    }

    /** True only when [routeUrl] currently has zero live holders in this registry. */
    fun shouldUnregisterUntracked(routeUrl: String): Boolean = synchronized(lock) {
        (refCountByUrl[routeUrl] ?: 0) == 0
    }

    /** Decrements the refcount for [routeUrl]. Returns true only when the last holder releases it. */
    fun remove(routeUrl: String): Boolean = synchronized(lock) {
        val count = refCountByUrl[routeUrl] ?: return@synchronized false
        if (count > 1) {
            refCountByUrl[routeUrl] = count - 1
            return@synchronized false
        }
        refCountByUrl.remove(routeUrl)
        routesByKey.entries.removeAll { it.value.routeUrl == routeUrl }
        val envIter = urlsByEnv.entries.iterator()
        while (envIter.hasNext()) {
            val entry = envIter.next()
            entry.value.remove(routeUrl)
            if (entry.value.isEmpty()) envIter.remove()
        }
        true
    }

    fun purgeEnvironment(environmentId: String): List<String> = synchronized(lock) {
        envPurgeGeneration[environmentId] = (envPurgeGeneration[environmentId] ?: 0L) + 1L
        val removedUrls = urlsByEnv.remove(environmentId)?.toList().orEmpty()
        routesByKey.entries.removeAll { it.key.environmentId == environmentId }
        val toUnregister = ArrayList<String>()
        for (url in removedUrls) {
            if (urlsByEnv.values.none { url in it }) {
                refCountByUrl.remove(url)
                toUnregister.add(url)
            }
        }
        toUnregister
    }

    fun clearAll(): List<String> = synchronized(lock) {
        val urls = (refCountByUrl.keys + routesByKey.values.map { it.routeUrl }).distinct()
        routesByKey.clear()
        urlsByEnv.clear()
        refCountByUrl.clear()
        urls
    }

    companion object {
        private const val MAX_PROXY_ROUTES = 64
    }
}

/** Compile-time typed seam over UniFFI `PenHttpMedia` (implemented in `uniffiDirect`/`uniffiStub`). */
internal interface DirectPenHttpMediaHandle {
    fun fetchToSink(requestJson: String, onSuccess: (String) -> Unit, onFailure: (String) -> Unit)
    fun uploadBytes(requestJson: String, body: ByteArray, onSuccess: (String) -> Unit, onFailure: (String) -> Unit)
    fun uploadFile(requestJson: String, onSuccess: (String) -> Unit, onFailure: (String) -> Unit)
    fun registerMediaProxyRoute(requestJson: String, onSuccess: (String) -> Unit, onFailure: (String) -> Unit)
    fun unregisterMediaProxyRoute(routeUrl: String)
    fun cancel(requestId: String)
    fun evict()
}

private class PenMediaService(
    private val channel: PenChannel,
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
) {
    private val asyncScope = CoroutineScope(SupervisorJob() + ioDispatcher)
    private val openedService = lazy { DirectPenHttpMediaUniFfi.open(channel) }
    private val service: DirectPenHttpMediaHandle by openedService

    fun evict() { if (openedService.isInitialized()) service.evict() }

    suspend fun execute(request: JSONObject, body: ByteArray?): JSONObject {
        val transport = service
        val requestId = request.getString("requestId")
        val json = suspendCancellableCoroutine<String> { continuation ->
            val finished = AtomicBoolean(false)
            val onSuccess: (String) -> Unit = { resultJson ->
                if (finished.compareAndSet(false, true)) {
                    continuation.resume(resultJson)
                }
            }
            val onFailure: (String) -> Unit = { _ ->
                if (finished.compareAndSet(false, true)) {
                    continuation.resumeWithException(IllegalStateException("Pen transfer failed."))
                }
            }
            when {
                body != null -> transport.uploadBytes(request.toString(), body, onSuccess, onFailure)
                request.has("sourcePath") -> transport.uploadFile(request.toString(), onSuccess, onFailure)
                else -> transport.fetchToSink(request.toString(), onSuccess, onFailure)
            }
            continuation.invokeOnCancellation {
                finished.set(true)
                runCatching { transport.cancel(requestId) }
            }
        }
        return JSONObject(json)
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    suspend fun registerMediaProxyRoute(
        request: JSONObject,
        onCanceledLateUrl: (String) -> Unit,
    ): String {
        val transport = service
        return suspendCancellableCoroutine { continuation ->
            val finished = AtomicBoolean(false)
            transport.registerMediaProxyRoute(
                requestJson = request.toString(),
                onSuccess = { rawResultJson ->
                    handlePenProxyCompletionSuccess(
                        rawResultJson = rawResultJson,
                        finished = finished,
                        asyncScope = asyncScope,
                        onResume = { rawUrl, onCancel ->
                            continuation.resume(rawUrl) { _, _, _ -> onCancel() }
                        },
                        onMalformed = {
                            continuation.resumeWithException(
                                IllegalStateException("Malformed Pen media proxy route response."),
                            )
                        },
                        onCanceledLateUrl = onCanceledLateUrl,
                    )
                },
                onFailure = { _ ->
                    if (finished.compareAndSet(false, true)) {
                        continuation.resumeWithException(IllegalStateException("Pen media proxy route failed."))
                    }
                },
            )
            continuation.invokeOnCancellation { finished.set(true) }
        }
    }

    fun unregisterMediaProxyRoute(routeUrl: String) {
        dispatchPenProxyUnregisterAsync(asyncScope) {
            service.unregisterMediaProxyRoute(routeUrl)
        }
    }
}

/**
 * Offloads late-cancel proxy route cleanup off the JNA `PenHttpCompletion.onSuccess` callback thread
 * so Rust FFI `unregisterMediaProxyRoute` is never re-entered synchronously on a JNA callback thread.
 */
internal fun handlePenProxyCompletionSuccess(
    rawResultJson: String,
    finished: AtomicBoolean,
    asyncScope: CoroutineScope,
    onResume: (url: String, onCancel: () -> Unit) -> Unit,
    onMalformed: () -> Unit,
    onCanceledLateUrl: (String) -> Unit,
) {
    val rawUrl = runCatching {
        val obj = JSONObject(rawResultJson)
        if (obj.isNull("url")) "" else obj.optString("url", "")
    }.getOrDefault("")
    if (finished.compareAndSet(false, true)) {
        if (rawUrl.isNotBlank()) {
            onResume(rawUrl) {
                dispatchPenProxyUnregisterAsync(asyncScope) { onCanceledLateUrl(rawUrl) }
            }
        } else {
            onMalformed()
        }
    } else if (rawUrl.isNotBlank()) {
        dispatchPenProxyUnregisterAsync(asyncScope) { onCanceledLateUrl(rawUrl) }
    }
}

internal fun dispatchPenProxyUnregisterAsync(
    asyncScope: CoroutineScope,
    unregister: () -> Unit,
) {
    asyncScope.launch {
        runCatching { unregister() }
    }
}
