package si.goat.mobile.features.notes

import java.util.Locale
import java.util.UUID
import org.json.JSONObject
import si.goat.mobile.core.ffi.RustNotesStoreBackend
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.devtools.CoreValueResult

/**
 * Live [NotesHostCalls] implementation over canonical RN Notes Hub RPCs (`notes.list`,
 * `notes.read`, `notes.write`, `notes.update`, `notes.delete`, `notes.startWork`,
 * `notes.workTargets`, `notes.workTargetProjects`, `assets.createUrl` —
 * `packages/contracts/src/notesRpc.ts` & `apps/mobile/src/features/notes/rpc/notes.ts`),
 * with proper environment routing and durable Rust `NotesStoreHandle` outbox backing
 * (`LiveNotesOutboxBridge`).
 */
internal class LiveNotesHostCalls(
    internal val runtime: LiveGoatCoreClientRuntime,
) : NotesHostCalls {

    private val outboxBridge = LiveNotesOutboxBridge(runtime)

    internal fun attachRustNotesStoreForTest(
        backend: RustNotesStoreBackend?,
        onShellOpen: (() -> RustNotesStoreBackend)? = null,
        onShellReopen: (() -> RustNotesStoreBackend)? = null,
    ) = outboxBridge.attachForTest(
        backend = backend,
        onShellOpen = onShellOpen,
        onShellReopen = onShellReopen,
    )

    private fun freshCid(): String = "crq-${UUID.randomUUID()}"

    private fun hasBotNotesWireCollision(method: String): Boolean {
        val mapped = runtime.bridge.canonicalHostWsMethod(method)
        return mapped != method && mapped in BOT_NOTES_WIRE_COLLISIONS
    }

    private suspend fun performNotesRpc(
        environmentId: String,
        method: String,
        params: JSONObject,
        clientRequestId: String = freshCid(),
    ): CoreValueResult<String> {
        if (hasBotNotesWireCollision(method)) {
            val mapped = runtime.bridge.canonicalHostWsMethod(method)
            return CoreValueResult.Failure(
                "Notes hub RPC '$method' is blocked because native FFI remaps it to '$mapped'.",
                isUnavailable = true,
            )
        }
        val isLocalOnlyNotes = method.startsWith("notes.")
        val (transportEnv, machineRef) = runtime.resolveTransportAndMachine(environmentId)
        if (isLocalOnlyNotes) {
            params.remove("machine")
            if (machineRef != null) {
                return CoreValueResult.Failure(
                    "Notes require a direct connection to this computer.",
                    isUnavailable = true,
                    errorCode = "local_only",
                )
            }
            return runtime.performCanonicalRpc(environmentId, method, params, clientRequestId)
        }
        val targetEnv = transportEnv ?: environmentId
        if (machineRef != null && !params.has("machine")) {
            params.put("machine", machineRef)
        }
        return runtime.performCanonicalRpc(targetEnv, method, params, clientRequestId)
    }

    override suspend fun loadNotesEnvironmentAccess(environmentId: String): CoreValueResult<NotesEnvironmentAccess> {
        val (_, machineRef) = runtime.resolveTransportAndMachine(environmentId)
        val isRelayedPeer = machineRef != null
        val known = !isRelayedPeer && (
            runtime.workspaceFlow.value.hosts.any { it.id == environmentId } ||
                runtime.isConnected(environmentId)
            )
        val connected = !isRelayedPeer && runtime.isConnected(environmentId)
        val revoked = (outboxBridge.isEnvironmentRevoked(environmentId) as? CoreValueResult.Success)?.value == true
        val wireWriteBlocked = hasBotNotesWireCollision(METHOD_NOTES_WRITE)
        val models = runtime.frames.usageAndCatalog.availableModels(environmentId).map { opt ->
            NoteModelOption(
                key = "${opt.providerInstanceId.orEmpty()}:${opt.id}",
                providerKey = opt.provider.lowercase(Locale.US),
                providerLabel = opt.provider,
                label = opt.label,
                selection = NoteModelSelection(opt.providerInstanceId ?: opt.provider.lowercase(Locale.US), opt.id),
            )
        }
        return CoreValueResult.Success(
            NotesEnvironmentAccess(
                canWrite = connected && !revoked && !wireWriteBlocked,
                connected = connected,
                knownEnvironment = known,
                models = models,
                isServed = runtime.frames.hostSupportsCapability(environmentId, NOTES_CAPABILITY),
            ),
        )
    }

    override suspend fun loadNotesFeed(environmentId: String): CoreValueResult<NotesFeedSnapshot> =
        when (val res = performNotesRpc(environmentId, METHOD_NOTES_LIST, JSONObject())) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> {
                LiveNotesWireCodec.parseNotesErrorEnvelope(res.value, "Could not load notes.")?.let { (msg, code) ->
                    return CoreValueResult.Failure(msg, isUnavailable = false, errorCode = code)
                }
                CoreValueResult.Success(LiveNotesWireCodec.parseNotesFeed(res.value))
            }
        }

    override suspend fun readNote(environmentId: String, path: String): CoreValueResult<NoteDocumentItem> {
        val canonicalPath = LiveNotesWireCodec.canonicalNotePath(path)
            ?: return CoreValueResult.Failure("Invalid note path.", isUnavailable = false)
        val params = JSONObject().put("path", canonicalPath)
        return when (val res = performNotesRpc(environmentId, METHOD_NOTES_READ, params)) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> {
                LiveNotesWireCodec.parseNotesErrorEnvelope(res.value, "Could not read note.")?.let { (msg, code) ->
                    return CoreValueResult.Failure(msg, isUnavailable = false, errorCode = code)
                }
                CoreValueResult.Success(LiveNotesWireCodec.parseNoteDocument(canonicalPath, res.value))
            }
        }
    }

    override suspend fun writeNote(
        environmentId: String,
        input: NoteWriteRequest,
    ): CoreValueResult<NoteWriteOutcome> {
        val canonicalPath = LiveNotesWireCodec.canonicalNotePath(input.path)
            ?: return CoreValueResult.Failure("Invalid note path.", isUnavailable = false)
        val cleanBaseRev = input.baseRevision?.trim()?.takeIf { it.isNotEmpty() }
        val params = JSONObject().apply {
            put("path", canonicalPath)
            put("body", input.body)
            input.status?.let { put("status", it.wireName) }
            put("baseRevision", cleanBaseRev ?: JSONObject.NULL)
        }
        return when (val res = performNotesRpc(environmentId, METHOD_NOTES_WRITE, params)) {
            is CoreValueResult.Failure -> mapWriteFailure(canonicalPath, res)
            is CoreValueResult.Success -> {
                val root = runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()
                val payload = root.optJSONObject("note")
                    ?: root.optJSONObject("result")
                    ?: root.optJSONObject("value")
                    ?: root
                when {
                    payload.optBoolean("exists", false) ||
                        payload.optString("reason", "").equals("exists", ignoreCase = true) ->
                        CoreValueResult.Success(NoteWriteOutcome.Exists)
                    payload.optBoolean("conflict", false) || payload.optJSONObject("current") != null -> {
                        val current = LiveNotesWireCodec.parseConflictCurrent(canonicalPath, res.value)
                            ?: LiveNotesWireCodec.parseNoteDocument(canonicalPath, payload.toString())
                        CoreValueResult.Success(NoteWriteOutcome.Conflict(current))
                    }
                    else -> {
                        LiveNotesWireCodec.parseNotesErrorEnvelope(res.value, "Could not save note.")?.let { (msg, code) ->
                            return CoreValueResult.Failure(msg, isUnavailable = false, errorCode = code)
                        }
                        val saved = LiveNotesWireCodec.parseNoteDocument(
                            path = canonicalPath,
                            raw = payload.toString(),
                            fallbackBody = input.body,
                            fallbackStatus = input.status,
                        )
                        CoreValueResult.Success(NoteWriteOutcome.Saved(saved))
                    }
                }
            }
        }
    }

    /** Canonical `notes.update` (`NotesUpdateInput`: pin/unpin or link/unlink reference thread). */
    internal suspend fun updateNote(
        environmentId: String,
        path: String,
        pinned: Boolean? = null,
        relate: Pair<String, String?>? = null,
        unrelate: Pair<String, String?>? = null,
    ): CoreValueResult<NoteDocumentItem> {
        val canonicalPath = LiveNotesWireCodec.canonicalNotePath(path)
            ?: return CoreValueResult.Failure("Invalid note path.", isUnavailable = false)
        val params = JSONObject().apply {
            put("path", canonicalPath)
            pinned?.let { put("pinned", it) }
            relate?.let { (tid, host) ->
                put("relate", JSONObject().put("threadId", tid).put("host", host ?: JSONObject.NULL))
            }
            unrelate?.let { (tid, host) ->
                put("unrelate", JSONObject().put("threadId", tid).put("host", host ?: JSONObject.NULL))
            }
        }
        return when (val res = performNotesRpc(environmentId, METHOD_NOTES_UPDATE, params)) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> {
                LiveNotesWireCodec.parseNotesErrorEnvelope(res.value, "Could not update note.")?.let { (msg, code) ->
                    return CoreValueResult.Failure(msg, isUnavailable = false, errorCode = code)
                }
                CoreValueResult.Success(LiveNotesWireCodec.parseNoteDocument(canonicalPath, res.value))
            }
        }
    }

    override suspend fun deleteNote(
        environmentId: String,
        path: String,
        baseRevision: String,
    ): CoreValueResult<NoteDeleteOutcome> {
        val canonicalPath = LiveNotesWireCodec.canonicalNotePath(path)
            ?: return CoreValueResult.Failure("Invalid note path.", isUnavailable = false)
        val cleanRevision = baseRevision.trim()
        if (cleanRevision.isEmpty()) {
            return CoreValueResult.Failure("Deleting a note requires its current revision.", isUnavailable = false)
        }
        val params = JSONObject()
            .put("path", canonicalPath)
            .put("baseRevision", cleanRevision)
        return when (val res = performNotesRpc(environmentId, METHOD_NOTES_DELETE, params)) {
            is CoreValueResult.Failure -> mapDeleteFailure(canonicalPath, res)
            is CoreValueResult.Success -> {
                val root = runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()
                val payload = root.optJSONObject("result") ?: root.optJSONObject("value") ?: root
                if (payload.optBoolean("conflict", false) || payload.optJSONObject("current") != null) {
                    val current = LiveNotesWireCodec.parseConflictCurrent(canonicalPath, res.value)
                        ?: LiveNotesWireCodec.parseNoteDocument(canonicalPath, payload.toString())
                    CoreValueResult.Success(NoteDeleteOutcome.Conflict(current))
                } else {
                    LiveNotesWireCodec.parseNotesErrorEnvelope(res.value, "Could not delete note.")?.let { (msg, code) ->
                        return CoreValueResult.Failure(msg, isUnavailable = false, errorCode = code)
                    }
                    val deletedPath = LiveNotesWireCodec.stripNotesPrefix(
                        if (payload.isNull("path")) canonicalPath else payload.optString("path", canonicalPath),
                    ).ifBlank { canonicalPath }
                    CoreValueResult.Success(NoteDeleteOutcome.Deleted(deletedPath))
                }
            }
        }
    }

    override suspend fun loadNoteWorkTargets(environmentId: String): CoreValueResult<NoteWorkTargetsSnapshot> =
        when (val res = performNotesRpc(environmentId, METHOD_NOTES_WORK_TARGETS, JSONObject())) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> {
                LiveNotesWireCodec.parseNotesErrorEnvelope(res.value, "Could not load work targets.")?.let { (msg, code) ->
                    return CoreValueResult.Failure(msg, isUnavailable = false, errorCode = code)
                }
                CoreValueResult.Success(LiveNotesWireCodec.parseWorkTargets(res.value))
            }
        }

    override suspend fun loadNoteWorkTargetProjects(
        environmentId: String,
        host: String,
    ): CoreValueResult<List<NoteRemoteProject>> {
        val cleanHost = host.trim()
        if (cleanHost.isEmpty()) {
            return CoreValueResult.Failure("Target host name is required.", isUnavailable = false)
        }
        val params = JSONObject().put("host", cleanHost)
        return when (val res = performNotesRpc(environmentId, METHOD_NOTES_WORK_TARGET_PROJECTS, params)) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> {
                LiveNotesWireCodec.parseNotesErrorEnvelope(res.value, "Could not load target projects.")?.let { (msg, code) ->
                    return CoreValueResult.Failure(msg, isUnavailable = false, errorCode = code)
                }
                CoreValueResult.Success(LiveNotesWireCodec.parseWorkTargetProjects(res.value))
            }
        }
    }

    override suspend fun startNoteWork(
        environmentId: String,
        input: NoteStartWorkRequest,
    ): CoreValueResult<NoteStartWorkOutcome> {
        val canonicalPath = LiveNotesWireCodec.canonicalNotePath(input.path)
            ?: return CoreValueResult.Failure("Invalid note path.", isUnavailable = false)
        val cleanRequestId = input.requestId.trim()
        if (cleanRequestId.isEmpty()) {
            return CoreValueResult.Failure("Start work request id is required.", isUnavailable = false)
        }
        val targetObj = when (val target = input.target) {
            is NoteWorkTarget.Hub -> JSONObject()
                .put("type", "hub")
                .put("projectId", target.projectId)
            is NoteWorkTarget.Host -> JSONObject()
                .put("type", "host")
                .put("host", target.host)
                .put("projectPath", target.projectPath)
        }
        val params = JSONObject().apply {
            put("path", canonicalPath)
            put("requestId", cleanRequestId)
            put("target", targetObj)
            input.modelSelection?.let { sel ->
                put("modelSelection", JSONObject().put("instanceId", sel.instanceId).put("model", sel.model))
            }
        }
        return when (val res = performNotesRpc(environmentId, METHOD_NOTES_START_WORK, params, cleanRequestId)) {
            is CoreValueResult.Failure -> {
                val code = res.errorCode?.trim()?.lowercase(Locale.US).orEmpty()
                if (code == "launch_ambiguous" || code == "unknown_outcome" ||
                    res.message.contains("launch_ambiguous", ignoreCase = true)
                ) {
                    CoreValueResult.Success(NoteStartWorkOutcome.Ambiguous(res.message))
                } else {
                    res
                }
            }
            is CoreValueResult.Success -> {
                val root = runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()
                val payload = root.optJSONObject("result") ?: root.optJSONObject("value") ?: root
                if (payload.optBoolean("ambiguous", false) ||
                    payload.optString("reason", "").equals("launch_ambiguous", ignoreCase = true)
                ) {
                    val msg = if (payload.isNull("message")) "" else payload.optString("message", "")
                    return CoreValueResult.Success(
                        NoteStartWorkOutcome.Ambiguous(msg.ifBlank { "Remote launch outcome is unknown." }),
                    )
                }
                LiveNotesWireCodec.parseNotesErrorEnvelope(res.value, "Could not start work from note.")?.let { (msg, code) ->
                    return CoreValueResult.Failure(msg, isUnavailable = false, errorCode = code)
                }
                val threadId = if (payload.isNull("threadId")) "" else payload.optString("threadId", "").trim()
                val resolvedThreadId = threadId.ifEmpty { if (payload.isNull("id")) "" else payload.optString("id", "").trim() }
                if (resolvedThreadId.isEmpty()) {
                    return CoreValueResult.Failure("Host did not return a created thread ID.", isUnavailable = false)
                }
                val hostName = if (payload.has("host")) {
                    if (payload.isNull("host")) null else payload.optString("host", "").trim().takeIf { it.isNotEmpty() }
                } else {
                    (input.target as? NoteWorkTarget.Host)?.host
                }
                val noteRaw = payload.optJSONObject("note")?.toString() ?: payload.toString()
                val doc = LiveNotesWireCodec.parseNoteDocument(canonicalPath, noteRaw, fallbackStatus = NoteStatus.DOING)
                CoreValueResult.Success(NoteStartWorkOutcome.Started(note = doc, threadId = resolvedThreadId, host = hostName))
            }
        }
    }

    override suspend fun mintNoteFileUrl(
        environmentId: String,
        path: String,
        disposition: String?,
    ): CoreValueResult<NoteFileMintResult> {
        val cleanPath = LiveNotesWireCodec.canonicalNoteAssetPath(path)
            ?: return CoreValueResult.Failure("Invalid note file path.", isUnavailable = false)
        val resource = JSONObject().apply {
            put("_tag", "note-file")
            put("path", cleanPath)
            disposition?.trim()?.takeIf { it.isNotEmpty() }?.let { put("disposition", it) }
        }
        val params = JSONObject().put("resource", resource)
        return when (val res = performNotesRpc(environmentId, METHOD_ASSETS_CREATE_URL, params)) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> {
                val root = runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()
                val payload = root.optJSONObject("assetUrl") ?: root.optJSONObject("value") ?: root
                val relativeUrl = if (payload.isNull("relativeUrl")) "" else payload.optString("relativeUrl", "")
                val fallbackUrl = if (payload.isNull("url")) "" else payload.optString("url", "")
                val url = relativeUrl.ifBlank { fallbackUrl }.ifBlank {
                    if (root.isNull("assetUrl")) "" else root.optString("assetUrl", "")
                }.trim()
                if (url.isEmpty()) {
                    return CoreValueResult.Failure("Host did not return a note asset URL.", isUnavailable = false)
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

    private fun mapWriteFailure(path: String, failure: CoreValueResult.Failure): CoreValueResult<NoteWriteOutcome> {
        val code = failure.errorCode?.trim()?.lowercase(Locale.US).orEmpty()
        val parsed = runCatching { JSONObject(failure.message) }.getOrNull()
        val reason = parsed?.optString("reason", "")?.trim()?.lowercase(Locale.US).orEmpty()
        if (code == "exists" || reason == "exists") {
            return CoreValueResult.Success(NoteWriteOutcome.Exists)
        }
        val current = LiveNotesWireCodec.parseConflictCurrent(path, failure.message)
        if (current != null) {
            return CoreValueResult.Success(NoteWriteOutcome.Conflict(current))
        }
        return failure
    }

    private fun mapDeleteFailure(path: String, failure: CoreValueResult.Failure): CoreValueResult<NoteDeleteOutcome> {
        val current = LiveNotesWireCodec.parseConflictCurrent(path, failure.message)
        if (current != null) {
            return CoreValueResult.Success(NoteDeleteOutcome.Conflict(current))
        }
        return failure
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
        const val METHOD_NOTES_LIST = "notes.list"
        const val METHOD_NOTES_READ = "notes.read"
        const val METHOD_NOTES_WRITE = "notes.write"
        const val METHOD_NOTES_UPDATE = "notes.update"
        const val METHOD_NOTES_DELETE = "notes.delete"
        const val METHOD_NOTES_START_WORK = "notes.startWork"
        const val METHOD_NOTES_WORK_TARGETS = "notes.workTargets"
        const val METHOD_NOTES_WORK_TARGET_PROJECTS = "notes.workTargetProjects"
        const val METHOD_ASSETS_CREATE_URL = "assets.createUrl"
        // Retained for cross-module reference in core/auth/LiveNewTaskAndHistoryCalls.kt.
        const val METHOD_GET_MACHINE_NEW_THREAD_OPTIONS = "get_machine_new_thread_options"
        private val BOT_NOTES_WIRE_COLLISIONS = setOf("list_bot_notes", "write_bot_notes")
    }
}
