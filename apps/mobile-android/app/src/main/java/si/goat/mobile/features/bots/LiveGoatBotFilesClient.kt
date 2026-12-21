package si.goat.mobile.features.bots

import android.util.Base64
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withPermit
import org.json.JSONObject
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.bots.chat.GoatBotFileKind
import si.goat.mobile.features.bots.chat.GoatBotFilePreview
import si.goat.mobile.features.bots.chat.GoatBotFilesFormatting
import si.goat.mobile.features.bots.chat.GoatBotFilesListingResult
import si.goat.mobile.features.bots.chat.GoatBotLibraryFile
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import java.nio.ByteBuffer
import java.nio.charset.CodingErrorAction
import java.util.Locale

/**
 * Real Bot Files RPC transport (`S2-P1-8`, aligned with iOS
 * `LiveGoatCoreClient+BotProposalsAndFiles.swift`):
 * 1. Tries canonical `list_bot_artifacts` on the directly connected Hub host.
 * 2. On unsupported / `bad_frame` rejection from a GOAT 2 Rust host, falls back to
 *    `artifact_list` + bounded-concurrency `artifact_get` real `rawBytes` hydration
 *    (cap 40 newest, concurrency 4; unhydrated items set `sizeKnown = false`, never fake `0 B`).
 * 3. Previews via `read_bot_artifact` (with client-side path traversal guard) or
 *    `artifact_read_text`, failing closed on remote-relayed Hubs so 1-hop frames never hit a secondary.
 */
internal object LiveGoatBotFilesClient {
    private const val MAX_HYDRATE_ITEMS: Int = 40
    private const val HYDRATE_CONCURRENCY: Int = 4
    private const val MAX_PREVIEW_CHARS: Int = 64_000
    private const val READ_CHUNK_LIMIT_BYTES: Int = 65_536

    suspend fun listBotFiles(
        route: BotTargetRoute,
        runtime: LiveGoatCoreClientRuntime,
        freshCid: () -> String,
    ): M4CResult<GoatBotFilesListingResult> {
        val directHubEnv = LiveGoatBotRouting.resolveDirectHubEnvironmentId(route, runtime)
        if (directHubEnv == null) {
            return if (route.isRemoteHub) {
                M4CResult.Success(GoatBotFilesListingResult(files = emptyList(), truncated = false, supported = false))
            } else {
                M4CResult.Failure(M4CServiceError.Offline("No host connected."))
            }
        }

        when (val directRes = runtime.performCanonicalRpc(directHubEnv, "list_bot_artifacts", JSONObject(), freshCid(), timeoutMs = 12_000L)) {
            is CoreValueResult.Success -> {
                val root = runCatching { JSONObject(directRes.value) }.getOrNull()
                if (root != null) {
                    parseDirectBotArtifactsListing(root)?.let { return M4CResult.Success(it) }
                }
            }
            is CoreValueResult.Failure -> {
                if (!isUnsupportedBotArtifactsError(directRes.message, directRes.errorCode)) {
                    return M4CResult.Failure(
                        if (directRes.isUnavailable) M4CServiceError.Offline(directRes.message)
                        else M4CServiceError.ValidationFailed(directRes.message),
                    )
                }
            }
        }

        return listHydratedArtifactFiles(directHubEnv, runtime, freshCid)
    }

    suspend fun readBotFilePreview(
        route: BotTargetRoute,
        file: GoatBotLibraryFile,
        runtime: LiveGoatCoreClientRuntime,
        freshCid: () -> String,
    ): M4CResult<GoatBotFilePreview> {
        val directHubEnv = LiveGoatBotRouting.resolveDirectHubEnvironmentId(route, runtime)
        if (directHubEnv == null) {
            val label = LiveGoatBotRouting.hubDisplayName(route, runtime)
            return M4CResult.Failure(
                if (route.isRemoteHub) M4CServiceError.ValidationFailed("Pair directly with $label to preview bot files.")
                else M4CServiceError.Offline("No host connected."),
            )
        }

        val artifactId = file.artifactId?.trim()?.takeIf { it.isNotEmpty() }
        if (artifactId != null) {
            val version = (file.latestVersion ?: 1).coerceAtLeast(1)
            val params = JSONObject().put("artifactId", artifactId).put("version", version)
            return when (val res = runtime.performCanonicalRpc(directHubEnv, "artifact_read_text", params, freshCid(), timeoutMs = 15_000L)) {
                is CoreValueResult.Failure -> M4CResult.Failure(
                    if (res.isUnavailable) M4CServiceError.Offline(res.message)
                    else M4CServiceError.ValidationFailed(res.message),
                )
                is CoreValueResult.Success -> {
                    val root = runCatching { JSONObject(res.value) }.getOrNull()
                    val textObj = root?.optJSONObject("artifactText")
                    val text = textObj?.optString("text", "")?.takeIf { textObj.has("text") && !textObj.isNull("text") }
                    if (text == null) {
                        M4CResult.Success(GoatBotFilePreview.Unavailable("Preview unavailable."))
                    } else if (text.length > MAX_PREVIEW_CHARS) {
                        M4CResult.Success(GoatBotFilePreview.Text(text.take(MAX_PREVIEW_CHARS), truncated = true))
                    } else {
                        M4CResult.Success(GoatBotFilePreview.Text(text, truncated = false))
                    }
                }
            }
        }

        if (!GoatBotFilesFormatting.isSafeBotArtifactRelativePath(file.relativePath)) {
            return M4CResult.Failure(M4CServiceError.ValidationFailed("Invalid bot file path."))
        }
        val params = JSONObject()
            .put("relativePath", file.relativePath)
            .put("offset", 0)
            .put("limit", READ_CHUNK_LIMIT_BYTES)
        return when (val res = runtime.performCanonicalRpc(directHubEnv, "read_bot_artifact", params, freshCid(), timeoutMs = 15_000L)) {
            is CoreValueResult.Failure -> M4CResult.Failure(
                if (res.isUnavailable) M4CServiceError.Offline(res.message)
                else M4CServiceError.ValidationFailed(res.message),
            )
            is CoreValueResult.Success -> {
                val root = runCatching { JSONObject(res.value) }.getOrNull()
                    ?: return M4CResult.Success(GoatBotFilePreview.Unavailable("Preview unavailable."))
                M4CResult.Success(parseBotArtifactReadPreview(root, file))
            }
        }
    }

    private data class ArtifactListStub(
        val artifactId: String,
        val title: String,
        val kind: String,
        val latestVersion: Int,
        val updatedAtMillis: Long,
    )

    private suspend fun listHydratedArtifactFiles(
        directHubEnv: String,
        runtime: LiveGoatCoreClientRuntime,
        freshCid: () -> String,
    ): M4CResult<GoatBotFilesListingResult> {
        val listRes = runtime.performCanonicalRpc(
            directHubEnv,
            "artifact_list",
            JSONObject().put("limit", 100),
            freshCid(),
            timeoutMs = 12_000L,
        )
        if (listRes is CoreValueResult.Failure) {
            return if (isUnsupportedBotArtifactsError(listRes.message, listRes.errorCode)) {
                M4CResult.Success(GoatBotFilesListingResult(files = emptyList(), truncated = false, supported = false))
            } else {
                M4CResult.Failure(
                    if (listRes.isUnavailable) M4CServiceError.Offline(listRes.message)
                    else M4CServiceError.ValidationFailed(listRes.message),
                )
            }
        }
        val root = runCatching { JSONObject((listRes as CoreValueResult.Success).value) }.getOrNull()
            ?: return M4CResult.Success(GoatBotFilesListingResult(files = emptyList(), truncated = false, supported = true))
        val listObj = root.optJSONObject("artifactList")
            ?: return M4CResult.Success(GoatBotFilesListingResult(files = emptyList(), truncated = false, supported = true))
        val rawArtifacts = listObj.optJSONArray("artifacts")
            ?: return M4CResult.Success(GoatBotFilesListingResult(files = emptyList(), truncated = false, supported = true))
        val truncated = !listObj.string("nextCursor").isNullOrBlank()

        val stubs = buildList(rawArtifacts.length()) {
            for (i in 0 until rawArtifacts.length()) {
                val entry = rawArtifacts.optJSONObject(i) ?: continue
                val id = entry.string("artifactId") ?: continue
                val kind = entry.string("kind") ?: continue
                val title = entry.string("title")?.trim().orEmpty()
                val latestVersion = entry.optInt("latestVersion", 1).coerceAtLeast(1)
                val updatedAtMs = entry.optLong("updatedAtMs", 0L).coerceAtLeast(0L)
                add(ArtifactListStub(id, title, kind, latestVersion, updatedAtMs))
            }
        }.sortedByDescending { it.updatedAtMillis }

        val hydrateTargets = stubs.take(MAX_HYDRATE_ITEMS)
        val rawBytesById = HashMap<String, Long>(hydrateTargets.size)
        if (hydrateTargets.isNotEmpty()) {
            val gate = Semaphore(HYDRATE_CONCURRENCY)
            coroutineScope {
                val results = hydrateTargets.map { stub ->
                    async {
                        gate.withPermit {
                            val detailRes = runtime.performCanonicalRpc(
                                directHubEnv,
                                "artifact_get",
                                JSONObject().put("artifactId", stub.artifactId),
                                freshCid(),
                                timeoutMs = 8_000L,
                            )
                            val detailStr = (detailRes as? CoreValueResult.Success)?.value ?: return@withPermit null
                            val detailRoot = runCatching { JSONObject(detailStr) }.getOrNull() ?: return@withPermit null
                            val versions = detailRoot.optJSONObject("artifactDetail")?.optJSONArray("versions")
                                ?: return@withPermit null
                            var matched: JSONObject? = null
                            var last: JSONObject? = null
                            for (v in 0 until versions.length()) {
                                val verObj = versions.optJSONObject(v) ?: continue
                                last = verObj
                                if (verObj.optInt("version", -1) == stub.latestVersion) {
                                    matched = verObj
                                    break
                                }
                            }
                            val target = matched ?: last ?: return@withPermit null
                            if (target.has("rawBytes") && !target.isNull("rawBytes")) {
                                stub.artifactId to target.optLong("rawBytes", 0L).coerceAtLeast(0L)
                            } else {
                                null
                            }
                        }
                    }
                }.awaitAll()
                for (pair in results) {
                    if (pair != null) rawBytesById[pair.first] = pair.second
                }
            }
        }

        val files = stubs.map { stub ->
            val ext = GoatBotFilesFormatting.defaultExtension(stub.kind)
            val rawBase = stub.title.ifEmpty { stub.artifactId }
            val safeBase = rawBase.replace('/', '-').replace('\\', '-')
            val hasExt = GoatBotFilesFormatting.pathExtension(safeBase).isNotEmpty()
            val fileName = if (hasExt || ext.isEmpty()) safeBase else "$safeBase.$ext"
            val hydratedSize = rawBytesById[stub.artifactId]
            GoatBotLibraryFile(
                relativePath = "${stub.kind}/$fileName",
                sizeBytes = hydratedSize ?: 0L,
                updatedAtMillis = stub.updatedAtMillis,
                sizeKnown = hydratedSize != null,
                mimeType = GoatBotFilesFormatting.defaultMimeType(stub.kind),
                artifactId = stub.artifactId,
                artifactKind = stub.kind,
                latestVersion = stub.latestVersion,
            )
        }
        return M4CResult.Success(GoatBotFilesListingResult(files = files, truncated = truncated, supported = true))
    }

    internal fun parseDirectBotArtifactsListing(root: JSONObject): GoatBotFilesListingResult? {
        val container = root.optJSONObject("botArtifacts") ?: root
        val rawItems = container.optJSONArray("artifacts") ?: container.optJSONArray("files") ?: return null
        val truncated = container.optBoolean("truncated", false)
        val files = buildList(rawItems.length()) {
            for (i in 0 until rawItems.length()) {
                val entry = rawItems.optJSONObject(i) ?: continue
                val relativePath = entry.string("relativePath") ?: entry.string("path") ?: continue
                val sizePair = when {
                    entry.has("size") && !entry.isNull("size") -> true to entry.optLong("size", 0L).coerceAtLeast(0L)
                    entry.has("sizeBytes") && !entry.isNull("sizeBytes") -> true to entry.optLong("sizeBytes", 0L).coerceAtLeast(0L)
                    else -> false to 0L
                }
                val modifiedMs = entry.string("modifiedAt")?.let(LiveGoatBotFullSupport::parseIsoMillis)
                    ?: entry.string("updatedAt")?.let(LiveGoatBotFullSupport::parseIsoMillis)
                    ?: entry.optLong("modifiedAtMs", 0L).takeIf { it > 0L }
                    ?: entry.optLong("updatedAtMs", 0L).takeIf { it > 0L }
                    ?: 0L
                val latestVer = if (entry.has("latestVersion") && !entry.isNull("latestVersion")) {
                    entry.optInt("latestVersion", 1)
                } else {
                    null
                }
                add(
                    GoatBotLibraryFile(
                        relativePath = relativePath,
                        sizeBytes = sizePair.second,
                        updatedAtMillis = modifiedMs,
                        sizeKnown = sizePair.first,
                        mimeType = entry.string("mimeType"),
                        artifactId = entry.string("artifactId"),
                        artifactKind = entry.string("kind"),
                        latestVersion = latestVer,
                    ),
                )
            }
        }.sortedByDescending { it.updatedAtMillis }
        return GoatBotFilesListingResult(files = files, truncated = truncated, supported = true)
    }

    internal fun parseBotArtifactReadPreview(root: JSONObject, file: GoatBotLibraryFile): GoatBotFilePreview {
        val status = root.string("status")?.lowercase(Locale.ROOT) ?: "chunk"
        if (status == "too_large") {
            val sizeDetail = file.sizeLabel.takeIf { it.isNotBlank() }?.let { " ($it)" }.orEmpty()
            return GoatBotFilePreview.Unavailable("File is too large to preview inline$sizeDetail.")
        }
        if (status == "not_found") {
            return GoatBotFilePreview.Unavailable("File is no longer available on the computer.")
        }
        val eof = root.optBoolean("eof", true)
        if (root.has("text") && !root.isNull("text")) {
            return GoatBotFilePreview.Text(root.optString("text", ""), truncated = !eof)
        }
        val mime = root.string("mimeType") ?: file.mimeType.orEmpty()
        val dataB64 = root.string("dataBase64") ?: root.string("bytesBase64")
        if (!dataB64.isNullOrBlank()) {
            val decoded = runCatching { Base64.decode(dataB64, Base64.DEFAULT) }.getOrNull()
            if (decoded != null) {
                val mimeLower = mime.lowercase(Locale.ROOT)
                val isSvg = mimeLower == "image/svg+xml" ||
                    GoatBotFilesFormatting.pathExtension(file.relativePath) == "svg"
                val isRasterImg = !isSvg &&
                    (mimeLower.startsWith("image/") || file.fileKind == GoatBotFileKind.IMAGE)
                if (isRasterImg) {
                    return GoatBotFilePreview.Image(decoded, mimeType = mime.ifBlank { "image/png" })
                }
                if (file.fileKind == GoatBotFileKind.VIDEO || file.fileKind == GoatBotFileKind.AUDIO) {
                    return GoatBotFilePreview.Unavailable("Preview unavailable for this file type.")
                }
                val strictUtf8 = decodeStrictUtf8Text(decoded)
                if (strictUtf8 != null) {
                    return GoatBotFilePreview.Text(strictUtf8, truncated = !eof)
                }
            }
        }
        return GoatBotFilePreview.Unavailable("Preview unavailable for this file type.")
    }

    private fun decodeStrictUtf8Text(bytes: ByteArray): String? {
        if (bytes.any { it == 0.toByte() }) return null
        return runCatching {
            val decoder = Charsets.UTF_8.newDecoder()
                .onMalformedInput(CodingErrorAction.REPORT)
                .onUnmappableCharacter(CodingErrorAction.REPORT)
            decoder.decode(ByteBuffer.wrap(bytes)).toString()
        }.getOrNull()
    }

    internal fun isUnsupportedBotArtifactsError(message: String, errorCode: String? = null): Boolean {
        val codeLower = errorCode?.trim()?.lowercase(Locale.ROOT).orEmpty()
        if (codeLower in setOf("bad_frame", "not_available", "unsupported", "unknown_method", "local_ui_only")) {
            return true
        }
        val lower = message.lowercase(Locale.ROOT)
        return lower.contains("bad_frame") ||
            lower.contains("not a valid ") ||
            lower.contains("unknown variant") ||
            lower.contains("not_available") ||
            lower.contains("not available") ||
            lower.contains("unsupported") ||
            lower.contains("unknown method") ||
            lower.contains("local_ui_only")
    }
}
