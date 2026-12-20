package si.goat.mobile.features.notes

import org.json.JSONArray
import org.json.JSONObject
import java.util.UUID
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces

/**
 * Live [NotesHostCalls] implementation over canonical GOAT 2 host RPCs (`workspace_list_entries`,
 * `workspace_read_file`, `workspace_write_file`, `workspace_asset_url`, `start_thread`,
 * `list_bot_notes`, `write_bot_notes`) backed durably by Rust `NotesStoreHandle`
 * (`LiveNotesOutboxBridge`) with zero manual Kotlin disk caches.
 */
internal class LiveNotesHostCalls(
    internal val runtime: LiveGoatCoreClientRuntime,
) : NotesHostCalls {

    private val outboxBridge = LiveNotesOutboxBridge(runtime)

    internal fun attachRustNotesStoreForTest(
        rawHandle: Any?,
        writeFactory: ((
            environmentId: String,
            path: String,
            title: String?,
            body: String,
            status: String?,
            tags: List<String>,
            baseRevision: String?,
            nowMs: Long,
        ) -> Any)? = null,
        revocationReasonFactory: ((NoteRevocationReason) -> Any)? = null,
        onShellOpen: (() -> Any)? = null,
        onShellReopen: (() -> Any)? = null,
    ) = outboxBridge.attachForTest(
        rawHandle = rawHandle,
        writeFactory = writeFactory,
        revocationReasonFactory = revocationReasonFactory,
        onShellOpen = onShellOpen,
        onShellReopen = onShellReopen,
    )

    private fun freshCid(): String = "crq-${UUID.randomUUID()}"

    private fun resolveWorkspaceRoot(environmentId: String): String? {
        val projectRoot = runtime.frames.projectsForEnvironment(environmentId)
            .firstOrNull { LiveNotesWireCodec.isAbsolutePath(it.workspaceRoot) }
            ?.workspaceRoot
            ?.trim()
            ?.trimEnd('/', '\\')
        if (projectRoot != null) return projectRoot
        return runtime.workspaceFlow.value.threads
            .firstOrNull { it.environmentId == environmentId && LiveNotesWireCodec.isAbsolutePath(it.workspaceRoot ?: it.threadCwd) }
            ?.let { it.workspaceRoot ?: it.threadCwd }
            ?.trim()
            ?.trimEnd('/', '\\')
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
        val params = JSONObject().put("cwd", workspaceRoot).put("directoryPath", LiveNotesWireCodec.NOTES_SUBDIR)
        return when (val res = performNotesRpc(environmentId, LiveGoatCoreClientDevSurfaces.METHOD_WORKSPACE_LIST_ENTRIES, params)) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> CoreValueResult.Success(LiveNotesWireCodec.parseNotesFeed(res.value))
        }
    }

    override suspend fun readNote(environmentId: String, path: String): CoreValueResult<NoteDocumentItem> {
        val workspaceRoot = resolveWorkspaceRoot(environmentId)
            ?: return CoreValueResult.Failure("Workspace notes root is unavailable for this host.", isUnavailable = false)
        val params = JSONObject().put("cwd", workspaceRoot).put("relativePath", LiveNotesWireCodec.noteRelativePath(path))
        return when (val res = performNotesRpc(environmentId, LiveGoatCoreClientDevSurfaces.METHOD_WORKSPACE_READ_FILE, params)) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> CoreValueResult.Success(LiveNotesWireCodec.parseNoteDocument(path, res.value))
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
            put("relativePath", LiveNotesWireCodec.noteRelativePath(input.path))
            put("contents", input.body)
            input.baseRevision?.trim()?.takeIf { it.isNotEmpty() }?.let { put("expectedVersion", it) }
        }
        return when (val res = performNotesRpc(environmentId, METHOD_WORKSPACE_WRITE_FILE, params)) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> {
                val root = runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()
                val payload = root.optJSONObject("workspaceFileWritten") ?: root
                when {
                    payload.optBoolean("exists", false) -> CoreValueResult.Success(NoteWriteOutcome.Exists)
                    payload.optBoolean("conflict", false) -> {
                        val current = LiveNotesWireCodec.parseNoteDocument(
                            input.path,
                            payload.optJSONObject("current")?.toString() ?: payload.toString(),
                        )
                        CoreValueResult.Success(NoteWriteOutcome.Conflict(current))
                    }
                    else -> {
                        val saved = LiveNotesWireCodec.parseNoteDocument(
                            input.path,
                            payload.toString(),
                            fallbackBody = input.body,
                            fallbackStatus = input.status,
                        )
                        CoreValueResult.Success(NoteWriteOutcome.Saved(saved))
                    }
                }
            }
        }
    }

    override suspend fun deleteNote(
        environmentId: String,
        path: String,
        baseRevision: String,
    ): CoreValueResult<NoteDeleteOutcome> =
        CoreValueResult.Failure("Deleting workspace notes is not supported by this host yet.", isUnavailable = false)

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
                put("modelSelection", JSONObject().put("instanceId", sel.instanceId).put("model", sel.model))
            }
        }
        return when (val res = performNotesRpc(environmentId, LiveGoatCoreClient.METHOD_START_THREAD, params, input.requestId)) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> {
                val root = runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()
                val threadId = root.optString("threadId").ifBlank { root.optString("id") }
                val hostName = (input.target as? NoteWorkTarget.Host)?.host
                val doc = LiveNotesWireCodec.parseNoteDocument(input.path, res.value, fallbackStatus = NoteStatus.DOING)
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
        val params = JSONObject().put("cwd", workspaceRoot).put("relativePath", LiveNotesWireCodec.noteRelativePath(path))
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

    override suspend fun loadNoteOutbox(): CoreValueResult<List<NoteOutboxRow>> = listNoteOutboxRows(environmentId = null)

    override suspend fun listNoteOutboxRows(environmentId: String?): CoreValueResult<List<NoteOutboxRow>> =
        outboxBridge.listRows(environmentId)

    override suspend fun enqueueNoteOutboxRow(
        environmentId: String,
        path: String,
        body: String,
        status: NoteStatus?,
        baseRevision: String?,
        nowMs: Long,
        title: String?,
        tags: List<String>,
    ): CoreValueResult<NoteOutboxRow> =
        outboxBridge.enqueueRowOrNull(environmentId, path, body, status, baseRevision, nowMs, title, tags)
            ?: super.enqueueNoteOutboxRow(environmentId, path, body, status, baseRevision, nowMs, title, tags)

    override suspend fun markNoteOutboxInFlight(environmentId: String, path: String): CoreValueResult<NoteOutboxRow> =
        outboxBridge.markInFlightOrNull(environmentId, path) ?: super.markNoteOutboxInFlight(environmentId, path)

    override suspend fun ackNoteOutboxRow(
        environmentId: String,
        path: String,
        sentUpdatedAtMs: Long,
        newRevision: String,
    ): CoreValueResult<NoteOutboxRow?> =
        outboxBridge.ackRowOrNull(environmentId, path, sentUpdatedAtMs, newRevision)
            ?: super.ackNoteOutboxRow(environmentId, path, sentUpdatedAtMs, newRevision)

    override suspend fun markNoteOutboxConflict(
        environmentId: String,
        path: String,
        current: NoteDocumentItem,
    ): CoreValueResult<NoteOutboxRow> =
        outboxBridge.markConflictOrNull(environmentId, path, current)
            ?: super.markNoteOutboxConflict(environmentId, path, current)

    override suspend fun resolveNoteOutboxConflict(
        environmentId: String,
        path: String,
        keepMine: Boolean,
        newBaseRevision: String?,
    ): CoreValueResult<NoteOutboxRow?> =
        outboxBridge.resolveConflictOrNull(environmentId, path, keepMine, newBaseRevision)
            ?: super.resolveNoteOutboxConflict(environmentId, path, keepMine, newBaseRevision)

    override suspend fun clearNoteOutboxInFlight(environmentId: String, path: String): CoreValueResult<NoteOutboxRow?> =
        outboxBridge.clearInFlightOrNull(environmentId, path) ?: super.clearNoteOutboxInFlight(environmentId, path)

    override suspend fun saveNoteOutboxRow(row: NoteOutboxRow): CoreValueResult<Unit> = outboxBridge.saveRow(row)

    override suspend fun removeNoteOutboxRow(environmentId: String, path: String): CoreValueResult<Unit> =
        outboxBridge.removeRow(environmentId, path)

    override suspend fun revokeNotesEnvironment(
        environmentId: String,
        reason: NoteRevocationReason,
        nowMs: Long,
    ): CoreValueResult<NoteRevokedEnvironmentTombstone> =
        outboxBridge.revokeEnvironment(environmentId, reason, nowMs)

    override suspend fun reinstateNotesEnvironment(environmentId: String): CoreValueResult<NoteRevokedEnvironmentTombstone?> =
        outboxBridge.reinstateEnvironment(environmentId)

    override suspend fun isNotesEnvironmentRevoked(environmentId: String): CoreValueResult<Boolean> =
        outboxBridge.isEnvironmentRevoked(environmentId)

    companion object {
        const val METHOD_WORKSPACE_WRITE_FILE = "workspace_write_file"
        const val METHOD_WORKSPACE_ASSET_URL = "workspace_asset_url"
        const val METHOD_GET_MACHINE_NEW_THREAD_OPTIONS = "get_machine_new_thread_options"
    }
}
