package si.goat.mobile.core

import java.io.File
import java.lang.reflect.Proxy
import java.util.UUID
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.UniFFIReflectionSupport.constructRecord
import si.goat.mobile.core.UniFFIReflectionSupport.enumConstant
import si.goat.mobile.core.UniFFIReflectionSupport.invokeInstance
import si.goat.mobile.core.UniFFIReflectionSupport.invokeStatic

/** PenHttpMedia is in the optional generated bindings, like PenPairingService. */
internal class LivePenHttp(
    private val channel: PenChannel,
    private val hostFor: (String) -> PersistedPairedHost?,
    private val identityFor: (PersistedPairedHost) -> PenPhoneIdentityRecord,
    private val socketFor: (String) -> String?,
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
    private val execute: suspend (JSONObject, ByteArray?) -> JSONObject = PenMediaService(channel)::execute,
) {
    suspend fun post(
        id: String, path: String, mime: String, bytes: ByteArray,
        expectedSocket: String? = socketFor(id),
    ): Pair<Int, String> = send("POST", id, path, mime, bytes, expectedSocket)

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

    /** Downloads a host-minted asset (`/api/assets/...` or `/api/bots/avatars/...`) over Pen HTTP. */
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

    private suspend fun fetchAssetInternal(
        id: String,
        requestPath: String,
        maxBytes: Long,
    ): Pair<ByteArray, String?> {
        // Android's java.io.tmpdir is the private application cache.
        val file = File.createTempFile("goat-asset-", ".bin")
        return try {
            val response = request(id, requestPath, null) {
                put("method", "GET")
                put("sinkPath", file.absolutePath)
                put("maxBytes", maxBytes)
            }
            val status = response.optInt("status", 0)
            val written = response.optLong("bytesWritten", -1L)
            check(
                (status == 200 || status == 206) &&
                    file.exists() &&
                    file.length() in 0L..maxBytes &&
                    (written < 0L || file.length() == written),
            ) {
                "Could not download asset (status $status)."
            }
            val headers = response.optJSONObject("headers")
            val contentType = headers?.string("content-type")
                ?: headers?.string("Content-Type")
                ?: response.string("contentType")
            file.readBytes() to contentType
        } finally {
            file.delete()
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
                val identity = identityFor(host)
                val effectiveRelays = when {
                    host.relays.isNotEmpty() -> host.relays
                    host.direct.isNotEmpty() -> emptyList()
                    else -> channel.compiledDefaultRelays()
                }
                val request = JSONObject().apply {
                    put("requestId", UUID.randomUUID().toString())
                    put("nodeId", host.nodeId)
                    put("noisePub", host.remoteNoisePubB64)
                    put("noiseKey", identity.noiseKeyB64)
                    put("relays", JSONArray(effectiveRelays))
                    put("direct", JSONArray(host.direct))
                    put("service", LiveGoatCoreClientPairing.PEN_SERVICE_NAME)
                    put("timeoutMs", 120_000)
                    put("path", path)
                    configure()
                }
                check(socket == socketFor(id) && host == hostFor(id))
                val result = checkNotNull(withTimeoutOrNull(125_000) { execute(request, body) })
                check(socket == socketFor(id) && host == hostFor(id))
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

    companion object {
        const val MAX_AVATAR_BYTES = 5 * 1024 * 1024
        const val MAX_JSON_BYTES = 16L * 1024L * 1024L
        const val MAX_VIDEO_BYTES = 100L * 1024L * 1024L
        const val MAX_WORKSPACE_FILE_BYTES = 64L * 1024L * 1024L
        const val MAX_ATTACHMENT_BYTES = 50L * 1024L * 1024L
        const val MAX_MEDIA_BYTES = MAX_VIDEO_BYTES
        const val MAX_ASSET_BYTES: Long = MAX_ATTACHMENT_BYTES
        private val MACHINE_NODE_ID_PATTERN = Regex("^[A-Za-z0-9][A-Za-z0-9._-]{0,255}$")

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

private class PenMediaService(private val channel: PenChannel) {
    private val pkg = UniFFINativeClientBridge.PKG
    private val service by lazy {
        val config = invokeStatic(Class.forName("$pkg.Goat_client_coreKt"), "defaultPenHttpMediaConfig",
            enumConstant("$pkg.PenChannel", channel.name))
        constructRecord(Class.forName("$pkg.PenHttpMedia"), config)
    }

    suspend fun execute(request: JSONObject, body: ByteArray?): JSONObject {
        val completion = Class.forName("$pkg.PenHttpCompletion")
        val transport = service
        val requestId = request.getString("requestId")
        val json = suspendCancellableCoroutine<String> { continuation ->
            val callback = Proxy.newProxyInstance(completion.classLoader, arrayOf(completion)) { proxy, method, args ->
                when (method.name) {
                    "hashCode" -> System.identityHashCode(proxy)
                    "equals" -> proxy === args?.firstOrNull()
                    "toString" -> "PenHttpCompletion"
                    "onSuccess" -> continuation.resume(args!![0] as String)
                    "onFailure" -> continuation.resumeWithException(IllegalStateException("Pen transfer failed."))
                    else -> null
                }
            }
            if (body == null) invokeInstance(transport, "fetchToSink", request.toString(), callback)
            else invokeInstance(transport, "uploadBytes", request.toString(), body, null, callback)
            continuation.invokeOnCancellation { invokeInstance(transport, "cancel", requestId) }
        }
        return JSONObject(json)
    }
}
