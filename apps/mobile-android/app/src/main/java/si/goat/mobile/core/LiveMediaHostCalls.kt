package si.goat.mobile.core

import org.json.JSONArray
import org.json.JSONObject
import java.io.ByteArrayInputStream
import java.net.URLEncoder

/**
 * Live [MediaHostCalls] implementation over [LivePenHttp] (`/api/media-gen/` endpoints, matching RN
 * `apps/mobile/src/features/media-gen/api.ts`).
 */
internal class LiveMediaHostCalls(
    private val penHttp: LivePenHttp,
) : MediaHostCalls {

    private fun encodePath(segment: String): String = URLEncoder.encode(segment, "UTF-8").replace("+", "%20")

    private suspend inline fun <T> runHttp(
        block: () -> Pair<Int, String>,
        parse: (String) -> T,
    ): CoreValueResult<T> = try {
        val (status, body) = block()
        if (status in 200..299) {
            CoreValueResult.Success(parse(body))
        } else {
            val msg = runCatching { JSONObject(body).optString("error").ifBlank { JSONObject(body).optString("message") } }
                .getOrDefault("")
                .ifBlank { "Host media request failed (HTTP $status)." }
            CoreValueResult.Failure(msg, isUnavailable = status == 0 || status >= 500)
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
        return runHttp({ penHttp.get(environmentId, "/api/media-gen/library?$params") }) { parseLibraryPage(it) }
    }

    override suspend fun updateMediaItem(
        environmentId: String,
        itemId: String,
        args: MediaLibraryUpdateArgs,
    ): CoreValueResult<MediaLibraryItem> {
        val body = JSONObject().put("saved", args.saved).toString().toByteArray(Charsets.UTF_8)
        return runHttp({ penHttp.send("PATCH", environmentId, "/api/media-gen/library/${encodePath(itemId)}", "application/json", body) }) { raw ->
            val root = runCatching { JSONObject(raw) }.getOrNull() ?: JSONObject()
            parseLibraryItem(root.optJSONObject("item") ?: root, fallbackId = itemId, fallbackSaved = args.saved)
        }
    }

    override suspend fun deleteMediaItem(
        environmentId: String,
        itemId: String,
    ): CoreValueResult<Unit> = runHttp(
        { penHttp.post(environmentId, "/api/media-gen/library/${encodePath(itemId)}/delete", "application/json", "{}".toByteArray()) },
    ) { Unit }

    override suspend fun uploadMediaInput(
        environmentId: String,
        bytes: ByteArray,
        mimeType: String,
    ): CoreValueResult<MediaInputUploadResult> = runHttp(
        { penHttp.post(environmentId, "/api/media-gen/inputs", mimeType, bytes) },
    ) { raw ->
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: JSONObject()
        MediaInputUploadResult(
            path = root.optString("path"),
            mimeType = root.optString("mimeType").ifBlank { mimeType },
            sizeBytes = root.optLong("sizeBytes", bytes.size.toLong()),
        )
    }

    override suspend fun fetchMediaCapabilities(environmentId: String): CoreValueResult<MediaCapabilitiesResponse> =
        runHttp({ penHttp.get(environmentId, "/api/media-gen/capabilities") }) { parseCapabilities(it) }

    override suspend fun setMediaProviderEnabled(
        environmentId: String,
        provider: String,
        enabled: Boolean,
    ): CoreValueResult<MediaCapabilitiesResponse> {
        val body = JSONObject().put("enabled", enabled).toString().toByteArray(Charsets.UTF_8)
        return runHttp({ penHttp.send("PATCH", environmentId, "/api/media-gen/providers/${encodePath(provider)}", "application/json", body) }) {
            parseCapabilities(it)
        }
    }

    override suspend fun saveMediaProviderKey(
        environmentId: String,
        provider: String,
        apiKey: String,
    ): CoreValueResult<MediaCapabilitiesResponse> {
        val body = JSONObject().put("apiKey", apiKey).toString().toByteArray(Charsets.UTF_8)
        return runHttp({ penHttp.send("PUT", environmentId, "/api/media-gen/providers/${encodePath(provider)}/key", "application/json", body) }) {
            parseCapabilities(it)
        }
    }

    override suspend fun deleteMediaProviderKey(
        environmentId: String,
        provider: String,
    ): CoreValueResult<MediaCapabilitiesResponse> = runHttp(
        { penHttp.post(environmentId, "/api/media-gen/providers/${encodePath(provider)}/key/delete", "application/json", "{}".toByteArray()) },
    ) { parseCapabilities(it) }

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
        return runHttp({ penHttp.post(environmentId, "/api/media-gen/generate-image", "application/json", json.toString().toByteArray()) }) {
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
        return runHttp({ penHttp.post(environmentId, "/api/media-gen/edit-image", "application/json", json.toString().toByteArray()) }) {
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
        return runHttp({ penHttp.post(environmentId, "/api/media-gen/generate-video", "application/json", json.toString().toByteArray()) }) {
            parseGenerationResult(it)
        }
    }

    override suspend fun fetchMediaBytes(
        environmentId: String,
        urlPath: String,
    ): CoreValueResult<MediaBinaryPayload> = try {
        val (bytes, mime) = penHttp.fetchBytes(environmentId, urlPath)
        CoreValueResult.Success(MediaBinaryPayload(bytes = bytes, mimeType = mime))
    } catch (cancelled: kotlinx.coroutines.CancellationException) {
        throw cancelled
    } catch (error: Throwable) {
        CoreValueResult.Failure(error.message ?: "Could not load media from host.", isUnavailable = true)
    }

    override suspend fun openMediaStream(
        environmentId: String,
        urlPath: String,
    ): CoreValueResult<MediaByteStream> = when (val res = fetchMediaBytes(environmentId, urlPath)) {
        is CoreValueResult.Failure -> res
        is CoreValueResult.Success -> CoreValueResult.Success(
            MediaByteStream(ByteArrayInputStream(res.value.bytes), res.value.mimeType, res.value.bytes.size.toLong()),
        )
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
                add(
                    MediaModelCapability(
                        provider = m.optString("provider"),
                        modelId = m.optString("modelId").ifBlank { m.optString("id") },
                        displayName = m.optString("displayName").ifBlank { m.optString("modelId") },
                        kind = kind,
                        operations = ops,
                        configured = m.optBoolean("configured", false),
                        maxReferenceImages = m.optInt("maxReferenceImages", 4),
                        supportsTransparentBackground = m.optBoolean("supportsTransparentBackground", false),
                        supportsMask = m.optBoolean("supportsMask", false),
                        supportsFirstFrame = m.optBoolean("supportsFirstFrame", false),
                        supportsAudio = m.optBoolean("supportsAudio", false),
                    ),
                )
            }
        }
        return MediaCapabilitiesResponse(models = models, providers = providers)
    }

    private fun parseGenerationResult(raw: String): MediaGenerationResult {
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: JSONObject()
        return MediaGenerationResult(
            jobId = root.optString("jobId").ifBlank { root.optString("id") },
            libraryItemId = root.optString("libraryItemId").ifBlank { null },
        )
    }
}
