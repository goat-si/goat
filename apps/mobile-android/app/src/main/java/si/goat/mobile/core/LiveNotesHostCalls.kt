package si.goat.mobile.core

import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.util.UUID

/**
 * Live [NotesHostCalls] implementation over canonical GOAT 2 host RPCs (`workspace_list_entries`,
 * `workspace_read_file`, `workspace_write_file`, `workspace_asset_url`, `start_thread`,
 * `list_bot_notes`, `write_bot_notes`) with thread-safe durable note outbox persistence.
 */
internal class LiveNotesHostCalls(
    private val runtime: LiveGoatCoreClientRuntime,
    private val outboxFile: File? = null,
) : NotesHostCalls {

    private val outboxLock = Any()
    private val outboxRows = LinkedHashMap<Pair<String, String>, NoteOutboxRow>()
    private var outboxLoadedFromDisk = false

    private fun freshCid(): String = "crq-${UUID.randomUUID()}"

    private fun isAbsolutePath(path: String?): Boolean {
        val p = path?.trim().orEmpty()
        if (p.isEmpty() || p == ".") return false
        return p.startsWith("/") || (p.length >= 3 && p[0].isLetter() && p[1] == ':' && (p[2] == '\\' || p[2] == '/'))
    }

    private fun resolveWorkspaceRoot(environmentId: String): String? {
        val projectRoot = runtime.frames.projectsForEnvironment(environmentId)
            .firstOrNull { isAbsolutePath(it.workspaceRoot) }
            ?.workspaceRoot
            ?.trim()
            ?.trimEnd('/', '\\')
        if (projectRoot != null) return projectRoot
        return runtime.workspaceFlow.value.threads
            .firstOrNull { it.environmentId == environmentId && isAbsolutePath(it.workspaceRoot ?: it.threadCwd) }
            ?.let { it.workspaceRoot ?: it.threadCwd }
            ?.trim()
            ?.trimEnd('/', '\\')
    }

    private fun noteRelativePath(notePath: String): String {
        val clean = notePath.trim().trimStart('/')
        return if (clean == NOTES_SUBDIR || clean.startsWith("$NOTES_SUBDIR/")) clean else "$NOTES_SUBDIR/$clean"
    }

    private fun stripNotesPrefix(rawPath: String): String {
        val clean = rawPath.trim().trimStart('/')
        return clean.removePrefix("$NOTES_SUBDIR/")
    }

    private fun resolveWriteThreadId(environmentId: String, workspaceRoot: String): String? {
        val normalizedRoot = workspaceRoot.trim().trimEnd('/', '\\')
        val matched = runtime.workspaceFlow.value.threads.firstOrNull { thread ->
            if (thread.environmentId != environmentId) return@firstOrNull false
            val threadRoot = (thread.workspaceRoot ?: thread.threadCwd)?.trim()?.trimEnd('/', '\\')
            threadRoot == normalizedRoot
        } ?: return null
        return HostScopedThreadId.parse(matched.id, environmentId).threadId.takeIf { it.isNotBlank() }
    }

    private suspend fun performNotesRpc(
        environmentId: String,
        method: String,
        params: JSONObject,
        clientRequestId: String = freshCid(),
    ): CoreValueResult<String> {
        val (transportEnv, machineRef) = runtime.resolveTransportAndMachine(environmentId)
        val targetEnv = transportEnv ?: environmentId
        if (machineRef != null && !params.has("machine")) {
            params.put("machine", machineRef)
        }
        return runtime.performCanonicalRpc(targetEnv, method, params, clientRequestId)
    }

    override suspend fun loadNotesEnvironmentAccess(environmentId: String): CoreValueResult<NotesEnvironmentAccess> {
        val known = runtime.workspaceFlow.value.hosts.any { it.id == environmentId } || runtime.isConnected(environmentId)
        val connected = runtime.isConnected(environmentId)
        val workspaceRoot = resolveWorkspaceRoot(environmentId)
        val hasThread = workspaceRoot != null && resolveWriteThreadId(environmentId, workspaceRoot) != null
        val models = runtime.frames.usageAndCatalog.availableModels(environmentId).map { opt ->
            NoteModelOption(
                key = "${opt.providerInstanceId.orEmpty()}:${opt.id}",
                providerKey = opt.provider.lowercase(),
                providerLabel = opt.provider,
                label = opt.label,
                selection = NoteModelSelection(opt.providerInstanceId ?: opt.provider.lowercase(), opt.id),
            )
        }
        return CoreValueResult.Success(
            NotesEnvironmentAccess(
                canWrite = connected && workspaceRoot != null && hasThread,
                connected = connected,
                knownEnvironment = known,
                models = models,
            ),
        )
    }

    override suspend fun loadNotesFeed(environmentId: String): CoreValueResult<NotesFeedSnapshot> {
        val workspaceRoot = resolveWorkspaceRoot(environmentId)
            ?: return CoreValueResult.Failure("Workspace notes root is unavailable for this host.", isUnavailable = false)
        val params = JSONObject().apply {
            put("cwd", workspaceRoot)
            put("directoryPath", NOTES_SUBDIR)
        }
        return when (val res = performNotesRpc(environmentId, LiveGoatCoreClientDevSurfaces.METHOD_WORKSPACE_LIST_ENTRIES, params)) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> CoreValueResult.Success(parseNotesFeed(res.value))
        }
    }

    override suspend fun readNote(environmentId: String, path: String): CoreValueResult<NoteDocumentItem> {
        val workspaceRoot = resolveWorkspaceRoot(environmentId)
            ?: return CoreValueResult.Failure("Workspace notes root is unavailable for this host.", isUnavailable = false)
        val params = JSONObject().apply {
            put("cwd", workspaceRoot)
            put("relativePath", noteRelativePath(path))
        }
        return when (val res = performNotesRpc(environmentId, LiveGoatCoreClientDevSurfaces.METHOD_WORKSPACE_READ_FILE, params)) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> CoreValueResult.Success(parseNoteDocument(path, res.value))
        }
    }

    override suspend fun writeNote(
        environmentId: String,
        input: NoteWriteRequest,
    ): CoreValueResult<NoteWriteOutcome> {
        val workspaceRoot = resolveWorkspaceRoot(environmentId)
            ?: return CoreValueResult.Failure("Workspace notes root is unavailable for this host.", isUnavailable = false)
        val threadId = resolveWriteThreadId(environmentId, workspaceRoot)
            ?: return CoreValueResult.Failure("Writing workspace notes requires an active thread in this workspace.", isUnavailable = false)
        val params = JSONObject().apply {
            put("cwd", workspaceRoot)
            put("threadId", threadId)
            put("relativePath", noteRelativePath(input.path))
            put("contents", input.body)
            input.baseRevision?.trim()?.takeIf { it.isNotEmpty() }?.let { put("expectedVersion", it) }
        }
        return when (val res = performNotesRpc(environmentId, METHOD_WORKSPACE_WRITE_FILE, params)) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> {
                val root = runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()
                val payload = root.optJSONObject("workspaceFileWritten") ?: root
                if (payload.optBoolean("exists", false)) {
                    CoreValueResult.Success(NoteWriteOutcome.Exists)
                } else if (payload.optBoolean("conflict", false)) {
                    val current = parseNoteDocument(input.path, payload.optJSONObject("current")?.toString() ?: payload.toString())
                    CoreValueResult.Success(NoteWriteOutcome.Conflict(current))
                } else {
                    val saved = parseNoteDocument(input.path, payload.toString(), fallbackBody = input.body, fallbackStatus = input.status)
                    CoreValueResult.Success(NoteWriteOutcome.Saved(saved))
                }
            }
        }
    }

    override suspend fun deleteNote(
        environmentId: String,
        path: String,
        baseRevision: String,
    ): CoreValueResult<NoteDeleteOutcome> =
        CoreValueResult.Failure(
            "Deleting workspace notes is not supported by this host yet.",
            isUnavailable = false,
        )

    override suspend fun loadNoteWorkTargets(environmentId: String): CoreValueResult<NoteWorkTargetsSnapshot> {
        val projects = runtime.frames.projectsForEnvironment(environmentId).map { proj ->
            NoteHubProject(proj.id, proj.title, proj.workspaceRoot)
        }
        val hosts = runtime.workspaceFlow.value.hosts
            .filter { it.id != environmentId }
            .map { NoteRemoteHost(it.id, it.name, NoteRemoteHostKind.LINKED) }
        return CoreValueResult.Success(NoteWorkTargetsSnapshot(hubProjects = projects, hosts = hosts))
    }

    override suspend fun loadNoteWorkTargetProjects(
        environmentId: String,
        host: String,
    ): CoreValueResult<List<NoteRemoteProject>> {
        val params = JSONObject().put("machine", runtime.machineRefJson(host))
        return when (val res = performNotesRpc(environmentId, METHOD_GET_MACHINE_NEW_THREAD_OPTIONS, params)) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> {
                val root = runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()
                val payload = root.optJSONObject("machineNewThreadOptions") ?: root
                val arr = payload.optJSONArray("projects") ?: JSONArray()
                val list = buildList(arr.length()) {
                    for (i in 0 until arr.length()) {
                        val obj = arr.optJSONObject(i) ?: continue
                        val path = obj.optString("workspaceRoot").ifBlank { obj.optString("path") }
                        val title = obj.optString("title").ifBlank { path.substringAfterLast('/') }
                        if (path.isNotBlank()) add(NoteRemoteProject(title = title, path = path))
                    }
                }
                CoreValueResult.Success(list)
            }
        }
    }

    override suspend fun startNoteWork(
        environmentId: String,
        input: NoteStartWorkRequest,
    ): CoreValueResult<NoteStartWorkOutcome> {
        val params = JSONObject().apply {
            put("kind", "user")
            put("title", input.path.substringAfterLast('/').removeSuffix(".md"))
            put("text", "Start work from note: ${input.path}")
            when (val target = input.target) {
                is NoteWorkTarget.Hub -> put("projectId", target.projectId)
                is NoteWorkTarget.Host -> {
                    put("machine", runtime.machineRefJson(target.host))
                    put("cwd", target.projectPath)
                }
            }
            input.modelSelection?.let { sel ->
                put(
                    "modelSelection",
                    JSONObject().put("instanceId", sel.instanceId).put("model", sel.model),
                )
            }
        }
        return when (val res = performNotesRpc(environmentId, LiveGoatCoreClient.METHOD_START_THREAD, params, input.requestId)) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> {
                val root = runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()
                val threadId = root.optString("threadId").ifBlank { root.optString("id") }
                val hostName = (input.target as? NoteWorkTarget.Host)?.host
                val doc = parseNoteDocument(input.path, res.value, fallbackStatus = NoteStatus.DOING)
                CoreValueResult.Success(NoteStartWorkOutcome.Started(note = doc, threadId = threadId, host = hostName))
            }
        }
    }

    override suspend fun mintNoteFileUrl(
        environmentId: String,
        path: String,
        disposition: String?,
    ): CoreValueResult<NoteFileMintResult> {
        val workspaceRoot = resolveWorkspaceRoot(environmentId)
            ?: return CoreValueResult.Failure("Workspace notes root is unavailable for this host.", isUnavailable = false)
        val params = JSONObject().apply {
            put("cwd", workspaceRoot)
            put("relativePath", noteRelativePath(path))
        }
        return when (val res = performNotesRpc(environmentId, METHOD_WORKSPACE_ASSET_URL, params)) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> {
                val root = runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()
                val payload = root.optJSONObject("assetUrl") ?: root
                val relativeUrl = if (payload.isNull("relativeUrl")) "" else payload.optString("relativeUrl", "")
                val fallbackUrl = if (payload.isNull("url")) "" else payload.optString("url", "")
                val url = relativeUrl.ifBlank { fallbackUrl }.ifBlank {
                    if (root.isNull("assetUrl")) "" else root.optString("assetUrl", "")
                }
                val defaultExpiry = runtime.clockMs() + 15 * 60_000L
                val expires = when {
                    payload.has("expiresAt") && !payload.isNull("expiresAt") -> payload.optLong("expiresAt", defaultExpiry)
                    payload.has("expiresAtEpochMs") && !payload.isNull("expiresAtEpochMs") ->
                        payload.optLong("expiresAtEpochMs", defaultExpiry)
                    else -> defaultExpiry
                }
                CoreValueResult.Success(NoteFileMintResult(url = url, expiresAtEpochMs = expires))
            }
        }
    }

    override suspend fun loadNoteOutbox(): CoreValueResult<List<NoteOutboxRow>> = synchronized(outboxLock) {
        ensureOutboxLoadedLocked()
        CoreValueResult.Success(outboxRows.values.toList())
    }

    override suspend fun saveNoteOutboxRow(row: NoteOutboxRow): CoreValueResult<Unit> = synchronized(outboxLock) {
        ensureOutboxLoadedLocked()
        outboxRows[row.environmentId to row.path] = row
        persistOutboxLocked()
        CoreValueResult.Success(Unit)
    }

    override suspend fun removeNoteOutboxRow(environmentId: String, path: String): CoreValueResult<Unit> = synchronized(outboxLock) {
        ensureOutboxLoadedLocked()
        outboxRows.remove(environmentId to path)
        persistOutboxLocked()
        CoreValueResult.Success(Unit)
    }

    private fun ensureOutboxLoadedLocked() {
        if (outboxLoadedFromDisk) return
        outboxLoadedFromDisk = true
        val file = outboxFile ?: return
        if (!file.exists()) return
        runCatching {
            val arr = JSONArray(file.readText(Charsets.UTF_8))
            for (i in 0 until arr.length()) {
                val obj = arr.optJSONObject(i) ?: continue
                val envId = obj.optString("environmentId")
                val path = obj.optString("path")
                if (envId.isBlank() || path.isBlank()) continue
                val statusStr = obj.optString("status").lowercase()
                val status = NoteStatus.entries.firstOrNull { it.wireName == statusStr }
                val stateStr = obj.optString("state").uppercase()
                val state = NoteOutboxState.entries.firstOrNull { it.name == stateStr } ?: NoteOutboxState.PENDING
                val row = NoteOutboxRow(
                    environmentId = envId,
                    path = path,
                    body = obj.optString("body"),
                    status = status,
                    baseRevision = if (obj.isNull("baseRevision")) null else obj.optString("baseRevision").ifBlank { null },
                    localUpdatedAt = obj.optLong("localUpdatedAt", 0L),
                    state = state,
                    current = null,
                    inFlight = null,
                )
                outboxRows[envId to path] = row
            }
        }
    }

    private fun persistOutboxLocked() {
        val file = outboxFile ?: return
        runCatching {
            file.parentFile?.mkdirs()
            val arr = JSONArray()
            for (row in outboxRows.values) {
                arr.put(
                    JSONObject().apply {
                        put("environmentId", row.environmentId)
                        put("path", row.path)
                        put("body", row.body)
                        row.status?.let { put("status", it.wireName) }
                        row.baseRevision?.let { put("baseRevision", it) }
                        put("localUpdatedAt", row.localUpdatedAt)
                        put("state", row.state.name)
                    },
                )
            }
            val tmp = File(file.parentFile, "${file.name}.tmp")
            tmp.writeText(arr.toString(), Charsets.UTF_8)
            if (!tmp.renameTo(file)) {
                file.writeText(arr.toString(), Charsets.UTF_8)
                tmp.delete()
            }
        }
    }

    private fun parseNotesFeed(raw: String): NotesFeedSnapshot {
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: return NotesFeedSnapshot(emptyList())
        val payload = root.optJSONObject("workspaceListing") ?: root
        val entries = payload.optJSONArray("notes") ?: payload.optJSONArray("entries") ?: JSONArray()
        val notes = buildList(entries.length()) {
            for (i in 0 until entries.length()) {
                val item = entries.optJSONObject(i) ?: continue
                if (item.optString("kind").equals("directory", ignoreCase = true)) continue
                val rawPath = item.optString("path").ifBlank { item.optString("relativePath") }
                val path = stripNotesPrefix(rawPath)
                if (path.isBlank()) continue
                val folder = path.substringBefore("/", "").takeIf { path.contains("/") && it.isNotEmpty() }
                val statusStr = item.optString("status", "idea").lowercase()
                val status = NoteStatus.entries.firstOrNull { it.wireName == statusStr } ?: NoteStatus.IDEA
                add(
                    NoteSummaryItem(
                        path = path,
                        folder = folder,
                        title = item.optString("title").ifBlank { path.substringAfterLast('/').removeSuffix(".md") },
                        status = status,
                        pinned = item.optBoolean("pinned", false),
                        preview = item.optString("preview"),
                        revision = item.optString("revision").ifBlank { item.optString("version") },
                        updatedAt = item.optString("updatedAt"),
                        size = item.optInt("size", 0),
                    ),
                )
            }
        }
        val folders = notes.mapNotNull { it.folder }.distinct().sorted()
        return NotesFeedSnapshot(notes = notes, folders = folders, truncated = payload.optBoolean("truncated", false))
    }

    private fun parseNoteDocument(
        path: String,
        raw: String,
        fallbackBody: String = "",
        fallbackStatus: NoteStatus? = null,
    ): NoteDocumentItem {
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: JSONObject()
        val payload = root.optJSONObject("workspaceFile")
            ?: root.optJSONObject("workspaceFileWritten")
            ?: root
        val body = payload.optString("body").ifBlank { payload.optString("contents").ifBlank { fallbackBody } }
        val statusStr = payload.optString("status").lowercase()
        val status = NoteStatus.entries.firstOrNull { it.wireName == statusStr } ?: fallbackStatus ?: NoteStatus.IDEA
        val resolvedPath = stripNotesPrefix(
            payload.optString("relativePath").ifBlank { payload.optString("path").ifBlank { path } },
        )
        val folder = resolvedPath.substringBefore("/", "").takeIf { resolvedPath.contains("/") && it.isNotEmpty() }
        val byteLen = if (payload.has("byteLength")) payload.optInt("byteLength") else payload.optInt("size", body.toByteArray(Charsets.UTF_8).size)
        return NoteDocumentItem(
            path = resolvedPath,
            folder = folder,
            title = payload.optString("title").ifBlank { resolvedPath.substringAfterLast('/').removeSuffix(".md") },
            status = status,
            pinned = payload.optBoolean("pinned", false),
            preview = payload.optString("preview").ifBlank { body.lineSequence().firstOrNull { it.isNotBlank() }?.take(140).orEmpty() },
            revision = payload.optString("revision").ifBlank { payload.optString("version") },
            updatedAt = payload.optString("updatedAt"),
            size = byteLen,
            body = body,
        )
    }

    companion object {
        private const val NOTES_SUBDIR = ".goat/notes"
        const val METHOD_WORKSPACE_WRITE_FILE = "workspace_write_file"
        const val METHOD_WORKSPACE_ASSET_URL = "workspace_asset_url"
        const val METHOD_GET_MACHINE_NEW_THREAD_OPTIONS = "get_machine_new_thread_options"
    }
}
