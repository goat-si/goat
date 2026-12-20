package si.goat.mobile.core.media

import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.io.FileInputStream
import java.net.URLEncoder
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.ffi.LivePenHttp

/**
 * Live [MediaHostCalls] implementation over [LivePenHttp] (`/api/media-gen/` endpoints, matching RN
 * `apps/mobile/src/features/media-gen/api.ts`).
 */
internal class LiveMediaHostCalls(
    private val penHttp: LivePenHttp,
    private val resolveTarget: (String) -> Pair<String, String?> = { parseFleetTarget(it) },
) : MediaHostCalls {

    private fun encodePath(segment: String): String = URLEncoder.encode(segment, "UTF-8").replace("+", "%20")

    private fun resolveRoute(environmentId: String, rawPath: String): Pair<String, String> {
        val (transportEnvId, machineNodeId) = resolveTarget(environmentId)
        val routedPath = LivePenHttp.appendMachineQuery(rawPath, machineNodeId)
        return transportEnvId to routedPath
    }

    private fun extractHttpErrorMessage(body: String, status: Int): String {
        val parsed = runCatching {
            val root = JSONObject(body)
            val errObj = root.optJSONObject("error")
            val nestedMsg = errObj?.optString("message")?.takeIf { !errObj.isNull("message") && it.isNotBlank() }
            val nestedCode = errObj?.optString("code")?.takeIf { !errObj.isNull("code") && it.isNotBlank() }
            val plainError = (root.opt("error") as? String)?.takeIf { it.isNotBlank() }
            val topMsg = root.optString("message").takeIf { !root.isNull("message") && it.isNotBlank() }
            nestedMsg ?: plainError ?: topMsg ?: nestedCode.orEmpty()
        }.getOrDefault("")
        return parsed.ifBlank { "Host media request failed (HTTP $status)." }
    }

    private suspend inline fun <T> runHttp(
        block: () -> Pair<Int, String>,
        parse: (String) -> T,
    ): CoreValueResult<T> = try {
        val (status, body) = block()
        if (status in 200..299) {
            CoreValueResult.Success(parse(body))
        } else {
            CoreValueResult.Failure(extractHttpErrorMessage(body, status), isUnavailable = status == 0 || status >= 500)
        }
    } catch (cancelled: kotlinx.coroutines.CancellationException) {
        throw cancelled
    } catch (error: Throwable) {
        CoreValueResult.Failure(error.message ?: "Host media transport is unavailable.", isUnavailable = true)
    }

    override suspend fun fetchMediaLibrary(
        environmentId: String,
        query: MediaLibraryQuery,
    ): CoreValueResult<MediaLibraryPage> {
        val params = buildList {
            query.kind?.let { add("kind=${it.name.lowercase()}") }
            query.saved?.let { add("saved=$it") }
            query.cursor?.takeIf { it.isNotBlank() }?.let { add("cursor=${encodePath(it)}") }
            add("limit=${query.limit.coerceIn(1, 100)}")
        }.joinToString("&")
        val (transportId, path) = resolveRoute(environmentId, "/api/media-gen/library?$params")
        return runHttp({ penHttp.get(transportId, path) }) { parseLibraryPage(it) }
    }

    override suspend fun updateMediaItem(
        environmentId: String,
        itemId: String,
        args: MediaLibraryUpdateArgs,
    ): CoreValueResult<MediaLibraryItem> {
        val body = JSONObject().put("saved", args.saved).toString().toByteArray(Charsets.UTF_8)
        val (transportId, path) = resolveRoute(environmentId, "/api/media-gen/library/${encodePath(itemId)}")
        return runHttp({ penHttp.send("PATCH", transportId, path, "application/json", body) }) { raw ->
            val root = runCatching { JSONObject(raw) }.getOrNull() ?: JSONObject()
            parseLibraryItem(root.optJSONObject("item") ?: root, fallbackId = itemId, fallbackSaved = args.saved)
        }
    }

    override suspend fun deleteMediaItem(
        environmentId: String,
        itemId: String,
    ): CoreValueResult<Unit> {
        val (transportId, path) = resolveRoute(environmentId, "/api/media-gen/library/${encodePath(itemId)}/delete")
        return runHttp({ penHttp.post(transportId, path, "application/json", "{}".toByteArray()) }) { Unit }
    }

    override suspend fun uploadMediaInput(
        environmentId: String,
        bytes: ByteArray,
        mimeType: String,
    ): CoreValueResult<MediaInputUploadResult> {
        val (transportId, path) = resolveRoute(environmentId, "/api/media-gen/inputs")
        return runHttp({ penHttp.post(transportId, path, mimeType, bytes) }) { raw ->
            val root = runCatching { JSONObject(raw) }.getOrNull() ?: JSONObject()
            MediaInputUploadResult(
                path = root.optString("path"),
                mimeType = root.optString("mimeType").ifBlank { mimeType },
                sizeBytes = root.optLong("sizeBytes", bytes.size.toLong()),
            )
        }
    }

    override suspend fun fetchMediaCapabilities(environmentId: String): CoreValueResult<MediaCapabilitiesResponse> {
        val (transportId, path) = resolveRoute(environmentId, "/api/media-gen/capabilities")
        return runHttp({ penHttp.get(transportId, path) }) { parseCapabilities(it) }
    }

    override suspend fun setMediaProviderEnabled(
        environmentId: String,
        provider: String,
        enabled: Boolean,
    ): CoreValueResult<MediaCapabilitiesResponse> {
        val body = JSONObject().put("enabled", enabled).toString().toByteArray(Charsets.UTF_8)
        val (transportId, path) = resolveRoute(environmentId, "/api/media-gen/providers/${encodePath(provider)}")
        return runHttp({ penHttp.send("PATCH", transportId, path, "application/json", body) }) {
            parseCapabilities(it)
        }
    }

    override suspend fun saveMediaProviderKey(
        environmentId: String,
        provider: String,
        apiKey: String,
    ): CoreValueResult<MediaCapabilitiesResponse> {
        val body = JSONObject().put("apiKey", apiKey).toString().toByteArray(Charsets.UTF_8)
        val (transportId, path) = resolveRoute(environmentId, "/api/media-gen/providers/${encodePath(provider)}/key")
        return runHttp({ penHttp.send("PUT", transportId, path, "application/json", body) }) {
            parseCapabilities(it)
        }
    }

    override suspend fun deleteMediaProviderKey(
        environmentId: String,
        provider: String,
    ): CoreValueResult<MediaCapabilitiesResponse> {
        val (transportId, path) = resolveRoute(environmentId, "/api/media-gen/providers/${encodePath(provider)}/key/delete")
        return runHttp({ penHttp.post(transportId, path, "application/json", "{}".toByteArray()) }) {
            parseCapabilities(it)
        }
    }

    override suspend fun generateMediaImage(
        environmentId: String,
        args: MediaGenerateImageArgs,
    ): CoreValueResult<MediaGenerationResult> {
        val json = JSONObject().apply {
            put("prompt", args.prompt)
            put("model", args.model)
            args.provider?.let { put("provider", it) }
            if (args.referenceImages.isNotEmpty()) put("referenceImages", JSONArray(args.referenceImages))
            args.aspectRatio?.let { put("aspectRatio", it) }
            args.resolution?.let { put("resolution", it) }
            args.outputFormat?.let { put("outputFormat", it) }
            args.outputPath?.let { put("outputPath", it) }
            if (args.transparentBackground) put("transparentBackground", true)
            args.clientRequestId?.let { put("clientRequestId", it) }
        }
        val (transportId, path) = resolveRoute(environmentId, "/api/media-gen/generate-image")
        return runHttp({ penHttp.post(transportId, path, "application/json", json.toString().toByteArray()) }) {
            parseGenerationResult(it)
        }
    }

    override suspend fun editMediaImage(
        environmentId: String,
        args: MediaEditImageArgs,
    ): CoreValueResult<MediaGenerationResult> {
        val json = JSONObject().apply {
            put("prompt", args.prompt)
            put("model", args.model)
            args.provider?.let { put("provider", it) }
            if (args.referenceImages.isNotEmpty()) put("referenceImages", JSONArray(args.referenceImages))
            args.aspectRatio?.let { put("aspectRatio", it) }
            args.resolution?.let { put("resolution", it) }
            args.maskPath?.let { put("maskPath", it) }
            args.outputFormat?.let { put("outputFormat", it) }
            args.outputPath?.let { put("outputPath", it) }
            if (args.transparentBackground) put("transparentBackground", true)
            args.clientRequestId?.let { put("clientRequestId", it) }
        }
        val (transportId, path) = resolveRoute(environmentId, "/api/media-gen/edit-image")
        return runHttp({ penHttp.post(transportId, path, "application/json", json.toString().toByteArray()) }) {
            parseGenerationResult(it)
        }
    }

    override suspend fun generateMediaVideo(
        environmentId: String,
        args: MediaGenerateVideoArgs,
    ): CoreValueResult<MediaGenerationResult> {
        val json = JSONObject().apply {
            put("prompt", args.prompt)
            put("model", args.model)
            args.provider?.let { put("provider", it) }
            args.imagePath?.let { put("imagePath", it) }
            if (args.referenceImages.isNotEmpty()) put("referenceImages", JSONArray(args.referenceImages))
            args.durationSeconds?.let { put("durationSeconds", it) }
            args.aspectRatio?.let { put("aspectRatio", it) }
            args.resolution?.let { put("resolution", it) }
            args.audio?.let { put("audio", it) }
            if (args.keyframes.isNotEmpty()) {
                put(
                    "keyframes",
                    JSONArray().apply {
                        args.keyframes.forEach { kf ->
                            put(JSONObject().put("timestampSeconds", kf.timestampSeconds).put("imagePath", kf.imagePath))
                        }
                    },
                )
            }
            args.outputPath?.let { put("outputPath", it) }
            args.clientRequestId?.let { put("clientRequestId", it) }
        }
        val (transportId, path) = resolveRoute(environmentId, "/api/media-gen/generate-video")
        return runHttp({ penHttp.post(transportId, path, "application/json", json.toString().toByteArray()) }) {
            parseGenerationResult(it)
        }
    }

    override suspend fun fetchMediaBytes(
        environmentId: String,
        urlPath: String,
    ): CoreValueResult<MediaBinaryPayload> = try {
        val (transportId, path) = resolveRoute(environmentId, urlPath)
        val (bytes, mime) = penHttp.fetchBytes(transportId, path)
        CoreValueResult.Success(MediaBinaryPayload(bytes = bytes, mimeType = mime))
    } catch (cancelled: kotlinx.coroutines.CancellationException) {
        throw cancelled
    } catch (error: Throwable) {
        CoreValueResult.Failure(error.message ?: "Could not load media from host.", isUnavailable = true)
    }

    override suspend fun openMediaStream(
        environmentId: String,
        urlPath: String,
    ): CoreValueResult<MediaByteStream> {
        val tempFile = runCatching { File.createTempFile("pen-media-stream-", ".bin") }
            .getOrElse { err ->
                return CoreValueResult.Failure(err.message ?: "Could not prepare media stream.", isUnavailable = false)
            }
        return try {
            val (transportId, path) = resolveRoute(environmentId, urlPath)
            val mime = penHttp.fetchToFile(transportId, path, tempFile, maxBytes = LivePenHttp.MAX_VIDEO_BYTES)
            val length = tempFile.length()
            CoreValueResult.Success(
                MediaByteStream(DeletingFileInputStream(tempFile), mime, length),
            )
        } catch (cancelled: kotlinx.coroutines.CancellationException) {
            tempFile.delete()
            throw cancelled
        } catch (error: Throwable) {
            tempFile.delete()
            CoreValueResult.Failure(error.message ?: "Could not stream media from host.", isUnavailable = true)
        }
    }

    private fun parseLibraryPage(raw: String): MediaLibraryPage {
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: return MediaLibraryPage(emptyList(), 0)
        val arr = root.optJSONArray("items") ?: JSONArray()
        val items = buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                arr.optJSONObject(i)?.let { add(parseLibraryItem(it)) }
            }
        }
        return MediaLibraryPage(
            items = items,
            total = root.optInt("total", items.size),
            nextCursor = root.optString("nextCursor").ifBlank { null },
        )
    }

    private fun parseLibraryItem(
        obj: JSONObject,
        fallbackId: String = "",
        fallbackSaved: Boolean = false,
    ): MediaLibraryItem {
        val kind = if (obj.optString("kind").equals("video", ignoreCase = true)) MediaKind.VIDEO else MediaKind.IMAGE
        val op = when (obj.optString("operation").lowercase()) {
            "edit_image", "edit-image" -> MediaOperation.EDIT_IMAGE
            "generate_video", "generate-video" -> MediaOperation.GENERATE_VIDEO
            else -> MediaOperation.GENERATE_IMAGE
        }
        return MediaLibraryItem(
            id = obj.optString("id").ifBlank { fallbackId },
            kind = kind,
            operation = op,
            prompt = obj.optString("prompt"),
            provider = obj.optString("provider"),
            model = obj.optString("model"),
            aspectRatio = obj.optString("aspectRatio").ifBlank { null },
            width = if (obj.has("width")) obj.optInt("width") else null,
            height = if (obj.has("height")) obj.optInt("height") else null,
            durationMs = if (obj.has("durationMs")) obj.optLong("durationMs") else null,
            createdAtMs = obj.optLong("createdAtMs", 0L),
            fileName = obj.optString("fileName"),
            mimeType = obj.optString("mimeType").ifBlank { if (kind == MediaKind.VIDEO) "video/mp4" else "image/png" },
            inputPath = obj.optString("inputPath"),
            url = obj.optString("url").ifBlank { null },
            thumbUrl = obj.optString("thumbUrl").ifBlank { null },
            saved = obj.optBoolean("saved", fallbackSaved),
            sourceItemId = obj.optString("sourceItemId").ifBlank { null },
            urlsExpireAtMs = if (obj.has("urlsExpireAtMs")) obj.optLong("urlsExpireAtMs") else null,
        )
    }

    private fun parseCapabilities(raw: String): MediaCapabilitiesResponse {
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: return MediaCapabilitiesResponse(emptyList())
        val providersArr = root.optJSONArray("providers") ?: JSONArray()
        val providers = buildList(providersArr.length()) {
            for (i in 0 until providersArr.length()) {
                val p = providersArr.optJSONObject(i) ?: continue
                val routeKind = if (p.optString("routeKind").equals("byos_cli", ignoreCase = true)) {
                    MediaRouteKind.BYOS_CLI
                } else {
                    MediaRouteKind.BYOK
                }
                val cliAuth = when (p.optString("cliAuth").lowercase()) {
                    "signed_in" -> MediaCliAuthState.SIGNED_IN
                    "not_signed_in" -> MediaCliAuthState.NOT_SIGNED_IN
                    "not_installed" -> MediaCliAuthState.NOT_INSTALLED
                    else -> null
                }
                add(
                    MediaProviderStatus(
                        provider = p.optString("provider"),
                        displayName = p.optString("displayName").ifBlank { p.optString("provider") },
                        routeKind = routeKind,
                        detected = p.optBoolean("detected", false),
                        enabled = p.optBoolean("enabled", true),
                        ready = p.optBoolean("ready", false),
                        hasStoredKey = p.optBoolean("hasStoredKey", false),
                        cliAuth = cliAuth,
                    ),
                )
            }
        }
        val providerRouteByKey = providers.associate { it.provider to it.routeKind }
        val modelsArr = root.optJSONArray("models") ?: JSONArray()
        val models = buildList(modelsArr.length()) {
            for (i in 0 until modelsArr.length()) {
                val m = modelsArr.optJSONObject(i) ?: continue
                val kind = if (m.optString("kind").equals("video", ignoreCase = true)) MediaKind.VIDEO else MediaKind.IMAGE
                val opsArr = m.optJSONArray("operations") ?: JSONArray()
                val ops = buildList(opsArr.length()) {
                    for (j in 0 until opsArr.length()) {
                        when (opsArr.optString(j).lowercase()) {
                            "generate_image", "generate-image" -> add(MediaOperation.GENERATE_IMAGE)
                            "edit_image", "edit-image" -> add(MediaOperation.EDIT_IMAGE)
                            "generate_video", "generate-video" -> add(MediaOperation.GENERATE_VIDEO)
                        }
                    }
                }.ifEmpty { listOf(if (kind == MediaKind.VIDEO) MediaOperation.GENERATE_VIDEO else MediaOperation.GENERATE_IMAGE) }
                val providerId = m.optString("provider")
                val modelRouteKind = when (m.optString("routeKind").lowercase()) {
                    "byos_cli", "byos-cli" -> MediaRouteKind.BYOS_CLI
                    "byok" -> MediaRouteKind.BYOK
                    else -> providerRouteByKey[providerId]
                }
                val aspectRatios = parseStringArray(m.optJSONArray("aspectRatios"))
                val resolutions = parseStringArray(m.optJSONArray("resolutions"))
                val durationsSeconds = parseIntArray(m.optJSONArray("durationsSeconds"))
                val r2vMaxResolution = m.optString("r2vMaxResolution")
                    .takeIf { !m.isNull("r2vMaxResolution") && it.isNotBlank() }
                add(
                    MediaModelCapability(
                        provider = providerId,
                        modelId = m.optString("modelId").ifBlank { m.optString("id") },
                        displayName = m.optString("displayName").ifBlank { m.optString("modelId") },
                        kind = kind,
                        operations = ops,
                        configured = m.optBoolean("configured", false),
                        routeKind = modelRouteKind,
                        maxReferenceImages = m.optInt("maxReferenceImages", 4),
                        supportsTransparentBackground = m.optBoolean("supportsTransparentBackground", false),
                        supportsMask = m.optBoolean("supportsMask", false),
                        supportsFirstFrame = m.optBoolean("supportsFirstFrame", false),
                        supportsAudio = m.optBoolean("supportsAudio", false),
                        r2vMaxResolution = r2vMaxResolution,
                        aspectRatios = aspectRatios,
                        resolutions = resolutions,
                        durationsSeconds = durationsSeconds,
                    ),
                )
            }
        }
        return MediaCapabilitiesResponse(models = models, providers = providers)
    }

    private fun parseStringArray(arr: JSONArray?): List<String> {
        if (arr == null) return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val value = arr.optString(i).trim()
                if (value.isNotEmpty()) add(value)
            }
        }
    }

    private fun parseIntArray(arr: JSONArray?): List<Int> {
        if (arr == null) return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val value = arr.optInt(i, -1)
                if (value > 0) add(value)
            }
        }
    }

    private fun parseGenerationResult(raw: String): MediaGenerationResult {
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: JSONObject()
        return MediaGenerationResult(
            jobId = root.optString("jobId").ifBlank { root.optString("id") },
            libraryItemId = root.optString("libraryItemId").ifBlank { null },
        )
    }

    private class DeletingFileInputStream(private val file: File) : FileInputStream(file) {
        override fun close() {
            try {
                super.close()
            } finally {
                runCatching { file.delete() }
            }
        }
    }

    companion object {
        private const val FLEET_TARGET_PREFIX = "goat2-fleet-media:"

        internal fun encodeFleetTarget(transportEnvId: String, machineNodeId: String): String =
            "$FLEET_TARGET_PREFIX$transportEnvId\u0000$machineNodeId"

        internal fun parseFleetTarget(raw: String): Pair<String, String?> {
            if (!raw.startsWith(FLEET_TARGET_PREFIX)) return raw to null
            val rest = raw.removePrefix(FLEET_TARGET_PREFIX)
            val sep = rest.indexOf('\u0000')
            if (sep <= 0 || sep >= rest.lastIndex) return raw to null
            return rest.substring(0, sep) to rest.substring(sep + 1)
        }
    }
}
