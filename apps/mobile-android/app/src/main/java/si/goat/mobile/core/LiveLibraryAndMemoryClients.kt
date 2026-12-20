package si.goat.mobile.core

import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONArray
import org.json.JSONObject
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap

/**
 * Live implementation of [GoatLibraryClient], [GoatMemoryClient], and [GoatBotLibraryClient]
 * over canonical GOAT 2 `memory_*`, `subscribe_memory`, `list_bot_notes`, `artifact_list`,
 * `artifact_read_text`, and `workspace_read_file` RPCs.
 *
 * Wire discipline (`P1-17`, `S5-06`, `S5-07`):
 * - All `memory_*` RPCs are strictly 1-hop (`machine` is NEVER sent; remote fleet peers fail cleanly).
 * - `memoryStatus()` awaits the initial `memory_status` frame after subscribing (bounded wait).
 * - `memoryWriteFile()` passes `baseRevision` for optimistic conflict detection.
 * - `readBotLibraryFile()` never falls back to relative `cwd = "."`.
 */
internal class LiveLibraryAndMemoryClients(
    private val runtime: LiveGoatCoreClientRuntime,
    private val richContent: LiveRichContentHost,
) : GoatLibraryClient, GoatMemoryClient, GoatBotLibraryClient {

    private data class ArtifactLookupEntry(
        val artifactId: String,
        val latestVersion: Int,
        val kind: String,
    )

    private val botArtifactsByKey = ConcurrentHashMap<Pair<String, String>, ArtifactLookupEntry>()
    private val subscribedMemorySocketByEnv = ConcurrentHashMap<String, String>()
    private val lastMemoryRevisionByKey = ConcurrentHashMap<Pair<String, String>, String>()

    private fun freshCid(): String = "crq-${UUID.randomUUID()}"

    // ---- GoatLibraryClient ----

    override val libraryProjects: StateFlow<List<LibraryProject>> = combine(
        runtime.frames.projectsVersion,
        runtime.workspaceFlow,
    ) { _, ws ->
        val threadsByEnv = ws.threads.groupBy { it.environmentId }
        runtime.frames.allProjects()
            .filterNot { (_, proj) -> proj.archived }
            .map { (envId, proj) ->
                val envThreads = threadsByEnv[envId].orEmpty()
                val count = envThreads.count { thread ->
                    val meta = runtime.frames.threadsListMetadata.value[thread.id]
                    meta?.projectId == proj.id || thread.projectName.equals(proj.title, ignoreCase = true)
                }
                LibraryProject(
                    environmentId = envId,
                    projectId = proj.id,
                    projectName = proj.title,
                    workspaceRoot = proj.workspaceRoot,
                    threadCount = count,
                )
            }
    }.stateIn(runtime.scope, SharingStarted.Eagerly, emptyList())

    override val libraryPhoneCapabilities: StateFlow<Map<String, LibraryPhoneCapabilities>>
        get() = runtime.frames.phoneCapabilities

    // ---- GoatMemoryClient (strictly 1-hop: machine = None) ----

    private fun requireDirectMemoryEnv(environmentId: String): String {
        val envId = environmentId.trim()
        if (envId.isEmpty() || runtime.resolveAttachedSocket(envId) == null) {
            throw MemoryClientException(
                message = "Memory requires a direct connection to this computer.",
                code = "not_available",
            )
        }
        return envId
    }

    override suspend fun memoryStatus(environmentId: String): MemoryStatus? {
        val envId = environmentId.trim()
        val currentSocket = runtime.resolveAttachedSocket(envId)?.socketId ?: return null
        val newlySubscribed = subscribedMemorySocketByEnv.put(envId, currentSocket) != currentSocket
        if (newlySubscribed) {
            runtime.subscribeOnHost("ws:memory:$envId", envId, "subscribe_memory", null)
        }
        runtime.frames.memoryStatusFor(envId)?.let { return it }
        return withTimeoutOrNull(MEMORY_STATUS_AWAIT_MS) {
            while (runtime.resolveAttachedSocket(envId)?.socketId == currentSocket) {
                runtime.frames.memoryStatusFor(envId)?.let { return@withTimeoutOrNull it }
                delay(MEMORY_STATUS_POLL_MS)
            }
            null
        }
    }

    override suspend fun memoryListFiles(environmentId: String): List<MemoryFile> {
        val envId = requireDirectMemoryEnv(environmentId)
        val params = JSONObject().put("includeConflicts", true)
        return when (val res = runtime.performCanonicalRpc(envId, "memory_list_files", params, freshCid())) {
            is CoreValueResult.Failure -> throw MemoryClientException(
                message = res.message,
                code = if (res.isUnavailable) "not_available" else null,
            )
            is CoreValueResult.Success -> {
                val root = runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()
                val arr = root.optJSONArray("memoryFiles")
                    ?: root.optJSONArray("files")
                    ?: JSONArray()
                buildList(arr.length()) {
                    for (i in 0 until arr.length()) {
                        val obj = arr.optJSONObject(i) ?: continue
                        val path = obj.optNonNullString("path").trim()
                        if (path.isEmpty()) continue
                        add(
                            MemoryFile(
                                path = path,
                                bytes = obj.optLong("bytes", 0L),
                                hasConflict = obj.optBoolean("hasConflict", false),
                                title = obj.optNonNullString("title").ifBlank { null },
                                subtitle = obj.optNonNullString("subtitle").ifBlank { null },
                                summary = obj.optNonNullString("summary").ifBlank { null },
                                provenance = obj.optNonNullString("provenance").ifBlank { null },
                            ),
                        )
                    }
                }
            }
        }
    }

    override suspend fun memoryReadFile(environmentId: String, path: String): MemoryDocument {
        val envId = requireDirectMemoryEnv(environmentId)
        val params = JSONObject().put("path", path)
        return when (val res = runtime.performCanonicalRpc(envId, "memory_read_file", params, freshCid())) {
            is CoreValueResult.Failure -> throw MemoryClientException(
                message = res.message,
                code = if (res.isUnavailable) "not_available" else null,
            )
            is CoreValueResult.Success -> {
                val root = runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()
                val doc = root.optJSONObject("memoryFile") ?: root
                val content = doc.optNonNullString("content")
                val resolvedPath = doc.optNonNullString("path").ifBlank { path }
                val bytes = doc.optLong("bytes", content.toByteArray(Charsets.UTF_8).size.toLong())
                val rev = doc.optNonNullString("revision").ifBlank { doc.optNonNullString("baseRevision") }
                if (rev.isNotBlank()) {
                    lastMemoryRevisionByKey[envId to resolvedPath] = rev
                }
                MemoryDocument(path = resolvedPath, content = content, bytes = bytes)
            }
        }
    }

    fun lastKnownMemoryRevision(environmentId: String, path: String): String? =
        lastMemoryRevisionByKey[environmentId.trim() to path]

    /** Writes a memory file strictly 1-hop (`machine: None`) with optimistic `baseRevision` concurrency guard (`P1-17`). */
    suspend fun memoryWriteFile(
        environmentId: String,
        path: String,
        content: String,
        baseRevision: String? = lastKnownMemoryRevision(environmentId, path),
    ): JSONObject {
        val envId = requireDirectMemoryEnv(environmentId)
        val params = JSONObject()
            .put("path", path)
            .put("content", content)
            .apply {
                val rev = baseRevision?.trim()
                if (!rev.isNullOrEmpty()) put("baseRevision", rev)
            }
        return when (val res = runtime.performCanonicalRpc(envId, "memory_write_file", params, freshCid())) {
            is CoreValueResult.Failure -> throw MemoryClientException(
                message = res.message,
                code = res.errorCode ?: if (res.isUnavailable) "not_available" else null,
            )
            is CoreValueResult.Success -> {
                val root = runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()
                val newRev = root.optJSONObject("memoryEdit")?.optNonNullString("revision").orEmpty()
                    .ifBlank { root.optJSONObject("value")?.optJSONObject("memoryEdit")?.optNonNullString("revision").orEmpty() }
                    .ifBlank { root.optNonNullString("revision") }
                    .ifBlank { root.optJSONObject("memoryWrite")?.optNonNullString("revision").orEmpty() }
                if (newRev.isNotBlank()) {
                    lastMemoryRevisionByKey[envId to path] = newRev
                }
                root
            }
        }
    }

    /** Forgets memory entries strictly 1-hop (`MemoryForget` rejects unknown fields like `baseRevision`). */
    suspend fun memoryForget(
        environmentId: String,
        path: String? = null,
        memoryId: String? = null,
        sentence: String? = null,
        sourceId: String? = null,
    ): JSONObject {
        val envId = requireDirectMemoryEnv(environmentId)
        val params = JSONObject().apply {
            path?.trim()?.takeIf { it.isNotEmpty() }?.let { put("path", it) }
            memoryId?.trim()?.takeIf { it.isNotEmpty() }?.let { put("memoryId", it) }
            sentence?.trim()?.takeIf { it.isNotEmpty() }?.let { put("sentence", it) }
            sourceId?.trim()?.takeIf { it.isNotEmpty() }?.let { put("sourceId", it) }
        }
        return runDirectMemoryRpc(envId, "memory_forget", params)
    }

    suspend fun memorySearch(environmentId: String, query: String, limit: Int = 20): JSONObject {
        val envId = requireDirectMemoryEnv(environmentId)
        val params = JSONObject().put("query", query).put("limit", limit.coerceIn(1, 100))
        return runDirectMemoryRpc(envId, "memory_search", params)
    }

    suspend fun memoryListHistoryRuns(environmentId: String, limit: Int = 20): JSONObject {
        val envId = requireDirectMemoryEnv(environmentId)
        val params = JSONObject().put("limit", limit.coerceIn(1, 100))
        return runDirectMemoryRpc(envId, "memory_list_history_runs", params)
    }

    suspend fun memoryEffectivePrompt(environmentId: String): JSONObject {
        val envId = requireDirectMemoryEnv(environmentId)
        return runDirectMemoryRpc(envId, "memory_effective_prompt", JSONObject())
    }

    suspend fun memoryExternalSources(environmentId: String): JSONObject {
        val envId = requireDirectMemoryEnv(environmentId)
        return runDirectMemoryRpc(envId, "memory_external_sources", JSONObject())
    }

    private suspend fun runDirectMemoryRpc(envId: String, method: String, params: JSONObject): JSONObject =
        when (val res = runtime.performCanonicalRpc(envId, method, params, freshCid())) {
            is CoreValueResult.Failure -> throw MemoryClientException(
                message = res.message,
                code = res.errorCode ?: if (res.isUnavailable) "not_available" else null,
            )
            is CoreValueResult.Success -> runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()
        }

    override suspend fun listBotNotes(environmentId: String): BotNotes {
        val botId = resolveMainBotId(environmentId)
        val params = JSONObject().put("botId", botId)
        return when (val res = runtime.performCanonicalRpc(environmentId, "list_bot_notes", params, freshCid())) {
            is CoreValueResult.Failure -> throw BotNotesException(
                tag = if (res.message.contains("not_authorized", true) || res.message.contains("forbidden", true)) {
                    "EnvironmentAuthorizationError"
                } else {
                    "ChannelGatewayError"
                },
                reason = res.message,
            )
            is CoreValueResult.Success -> {
                val root = runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()
                val notesObj = root.optJSONObject("notes") ?: root
                val arr = notesObj.optJSONArray("notes") ?: root.optJSONArray("notes") ?: JSONArray()
                val list = buildList(arr.length()) {
                    for (i in 0 until arr.length()) {
                        val n = arr.optJSONObject(i) ?: continue
                        val text = n.optNonNullString("text")
                        if (text.isBlank()) continue
                        add(
                            BotNote(
                                index = n.optInt("index", i),
                                text = text,
                                date = n.optNonNullString("date").ifBlank { null },
                                replaces = n.optNonNullString("replaces").ifBlank { null },
                                replacedBy = if (n.has("replacedBy") && !n.isNull("replacedBy")) n.optInt("replacedBy") else null,
                            ),
                        )
                    }
                }
                BotNotes(notes = list, truncated = notesObj.optBoolean("truncated", false))
            }
        }
    }

    private fun resolveMainBotId(environmentId: String): String {
        val machine = runtime.frames.botRoster.machines.value[environmentId]
        val mainBot = machine?.profiles?.values?.firstOrNull { it.entry.isMain }?.entry?.id
        return mainBot?.takeIf { it.isNotBlank() } ?: DEFAULT_MAIN_BOT_ID
    }

    // ---- GoatBotLibraryClient ----

    override suspend fun listBotLibraryFiles(environmentId: String): BotLibraryListing {
        val listResult = richContent.listArtifacts(environmentId)
        val listRead = when (listResult) {
            is HostCallResult.Success -> listResult.value
            is HostCallResult.Failure -> throw IllegalStateException(
                listResult.error.message ?: "Could not load GOAT Bot's files.",
            )
        }
        val files = listRead.records.map { rec ->
            val relPath = rec.title.trim().ifBlank { rec.artifactId }
            botArtifactsByKey[environmentId to relPath] = ArtifactLookupEntry(
                artifactId = rec.artifactId,
                latestVersion = rec.latestVersion.coerceAtLeast(1),
                kind = rec.kind,
            )
            BotLibraryFile(
                relativePath = relPath,
                size = 0L,
                modifiedAtMs = if (rec.updatedAtMs > 0L) rec.updatedAtMs else rec.createdAtMs,
            )
        }
        return BotLibraryListing(files = files, truncated = !listRead.complete)
    }

    override suspend fun readBotLibraryFile(environmentId: String, relativePath: String): BotLibraryContent {
        val entry = botArtifactsByKey[environmentId to relativePath]
        if (entry != null) {
            return when (val textRes = richContent.readArtifactText(environmentId, entry.artifactId, entry.latestVersion)) {
                is HostCallResult.Success -> {
                    val mime = mimeTypeForArtifactKind(textRes.value.artifact.kind.ifBlank { entry.kind }, relativePath)
                    BotLibraryContent(mimeType = mime, bytes = textRes.value.text.toByteArray(Charsets.UTF_8))
                }
                is HostCallResult.Failure -> throw IllegalStateException(
                    textRes.error.message ?: "Could not read artifact '$relativePath'.",
                )
            }
        }
        val absoluteRoot = resolveAbsoluteWorkspaceRoot(environmentId)
            ?: throw IllegalStateException("File '$relativePath' is not available on this host.")
        val params = JSONObject().put("cwd", absoluteRoot).put("relativePath", relativePath)
        return when (val res = runtime.performCanonicalRpc(environmentId, LiveGoatCoreClientDevSurfaces.METHOD_WORKSPACE_READ_FILE, params, freshCid())) {
            is CoreValueResult.Failure -> throw IllegalStateException(res.message)
            is CoreValueResult.Success -> {
                val root = runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()
                val fileObj = root.optJSONObject("workspaceFile") ?: root
                val contents = fileObj.optNonNullString("contents").ifEmpty { fileObj.optNonNullString("content") }
                BotLibraryContent(
                    mimeType = mimeTypeForPath(relativePath),
                    bytes = contents.toByteArray(Charsets.UTF_8),
                )
            }
        }
    }

    private fun resolveAbsoluteWorkspaceRoot(environmentId: String): String? {
        val candidate = runtime.frames.allProjects()
            .firstOrNull { (envId, proj) ->
                envId == environmentId && !proj.archived && isAbsolutePath(proj.workspaceRoot)
            }?.second?.workspaceRoot
        return candidate?.takeIf(::isAbsolutePath)
    }

    private fun isAbsolutePath(path: String?): Boolean {
        val trimmed = path?.trim().orEmpty()
        if (trimmed.isEmpty() || trimmed == "." || trimmed == "/") return false
        if (trimmed.startsWith("/")) return true
        return trimmed.length >= 3 && trimmed[0].isLetter() && trimmed[1] == ':' && (trimmed[2] == '\\' || trimmed[2] == '/')
    }

    private fun mimeTypeForArtifactKind(kind: String, path: String): String = when (kind.lowercase()) {
        "markdown" -> "text/markdown"
        "html" -> "text/html"
        "svg" -> "image/svg+xml"
        "chart_json" -> "application/json"
        "mermaid", "code" -> "text/plain"
        else -> mimeTypeForPath(path)
    }

    private fun mimeTypeForPath(path: String): String = when (path.substringAfterLast('.', "").lowercase()) {
        "md", "markdown" -> "text/markdown"
        "html", "htm" -> "text/html"
        "svg" -> "image/svg+xml"
        "json" -> "application/json"
        "png" -> "image/png"
        "jpg", "jpeg" -> "image/jpeg"
        "webp" -> "image/webp"
        "gif" -> "image/gif"
        "pdf" -> "application/pdf"
        else -> "text/plain"
    }

    private fun JSONObject.optNonNullString(key: String): String =
        if (isNull(key)) "" else optString(key, "")

    companion object {
        // GOAT 2 names the host's main bot "goat" (packages/client-runtime/src/goat2/botMethods.ts:1278).
        private const val DEFAULT_MAIN_BOT_ID = "goat"
        private const val MEMORY_STATUS_AWAIT_MS: Long = 1_500L
        private const val MEMORY_STATUS_POLL_MS: Long = 25L
    }
}
