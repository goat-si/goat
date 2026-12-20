package si.goat.mobile.features.notes

import org.json.JSONArray
import org.json.JSONObject
import java.util.UUID
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.ffi.UniFFINativeClientBridge
import si.goat.mobile.core.ffi.UniFFIReflectionSupport

/**
 * Live [NotesHostCalls] implementation over canonical GOAT 2 host RPCs (`workspace_list_entries`,
 * `workspace_read_file`, `workspace_write_file`, `workspace_asset_url`, `start_thread`,
 * `list_bot_notes`, `write_bot_notes`) backed durably by Rust `NotesStoreHandle`
 * (`openWithShellCache`, `note_outbox`, `revoked_envs`) with zero manual Kotlin disk caches.
 */
internal class LiveNotesHostCalls(
    internal val runtime: LiveGoatCoreClientRuntime,
) : NotesHostCalls {

    private sealed interface RustHandleResolution {
        data class Ready(val handle: Any) : RustHandleResolution
        data object Unavailable : RustHandleResolution
        data class OpenFailed(val message: String) : RustHandleResolution
    }

    private val storeLock = Any()
    private var rustNotesHandle: Any? = null
    private var rustHandleResolved = false
    private var rustOpenedFromShellCache = false
    private var rustWriteFactory: ((String, String, String?, String, String?, List<String>, String?, Long) -> Any)? = null
    private var rustRevocationReasonFactory: ((NoteRevocationReason) -> Any)? = null
    private var rustShellOpenHook: (() -> Any)? = null
    private var rustShellReopenHook: (() -> Any)? = null
    private val inFlightSnapshots = mutableMapOf<Pair<String, String>, NoteSentEdit>()
    private val fallbackEntries = LinkedHashMap<Pair<String, String>, NoteOutboxRow>()
    private val fallbackRevoked = LinkedHashMap<String, NoteRevokedEnvironmentTombstone>()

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
    ) = synchronized(storeLock) {
        rustNotesHandle = rawHandle
        rustHandleResolved = rawHandle != null
        rustOpenedFromShellCache = onShellOpen != null || onShellReopen != null
        rustWriteFactory = writeFactory
        rustRevocationReasonFactory = revocationReasonFactory
        rustShellOpenHook = onShellOpen
        rustShellReopenHook = onShellReopen
        inFlightSnapshots.clear()
    }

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

    private inline fun <T> withRustNotesHandleLocked(
        fallbackMessage: String,
        block: (Any) -> T,
    ): CoreValueResult<T>? = when (val resolved = resolveRustNotesHandleLocked()) {
        RustHandleResolution.Unavailable -> null
        is RustHandleResolution.OpenFailed -> CoreValueResult.Failure(resolved.message, isUnavailable = false)
        is RustHandleResolution.Ready -> runCatching {
            CoreValueResult.Success(block(resolved.handle))
        }.getOrElse { err ->
            CoreValueResult.Failure(err.message ?: fallbackMessage, isUnavailable = false)
        }
    }

    override suspend fun loadNoteOutbox(): CoreValueResult<List<NoteOutboxRow>> =
        listNoteOutboxRows(environmentId = null)

    override suspend fun listNoteOutboxRows(environmentId: String?): CoreValueResult<List<NoteOutboxRow>> =
        synchronized(storeLock) {
            withRustNotesHandleLocked("Failed to list Rust note outbox.") { handle ->
                val raw = UniFFIReflectionSupport.invokeInstance(handle, "listNoteOutbox", environmentId) as? List<*>
                    ?: emptyList<Any>()
                raw.mapNotNull { it?.let(::mapFfiOutboxEntryLocked) }
            } ?: CoreValueResult.Success(
                fallbackEntries.values
                    .filter { environmentId == null || it.environmentId == environmentId }
                    .sortedWith(compareBy({ it.localUpdatedAt }, { it.environmentId }, { it.path })),
            )
        }

    override suspend fun enqueueNoteOutboxRow(
        environmentId: String,
        path: String,
        body: String,
        status: NoteStatus?,
        baseRevision: String?,
        nowMs: Long,
        title: String?,
        tags: List<String>,
    ): CoreValueResult<NoteOutboxRow> {
        val rustResult = synchronized(storeLock) {
            withRustNotesHandleLocked("Failed to enqueue note outbox.") { handle ->
                val write = buildFfiOutboxWrite(
                    environmentId = environmentId,
                    path = path,
                    title = title,
                    body = body,
                    status = status?.wireName,
                    tags = tags,
                    baseRevision = baseRevision,
                    nowMs = nowMs,
                )
                val entry = UniFFIReflectionSupport.invokeInstance(handle, "enqueueNoteOutbox", write)
                    ?: error("NotesStoreHandle.enqueueNoteOutbox returned null")
                mapFfiOutboxEntryLocked(entry)
            }
        }
        return rustResult ?: super.enqueueNoteOutboxRow(environmentId, path, body, status, baseRevision, nowMs, title, tags)
    }

    override suspend fun markNoteOutboxInFlight(
        environmentId: String,
        path: String,
    ): CoreValueResult<NoteOutboxRow> {
        val rustResult = synchronized(storeLock) {
            withRustNotesHandleLocked("Failed to mark note outbox in-flight.") { handle ->
                val entry = UniFFIReflectionSupport.invokeInstance(handle, "markNoteOutboxInFlight", environmentId, path)
                    ?: error("NotesStoreHandle.markNoteOutboxInFlight returned null")
                val row = mapFfiOutboxEntryLocked(entry)
                val snapshot = NoteSentEdit(row.body, row.status, row.baseRevision, row.localUpdatedAt)
                inFlightSnapshots[environmentId to path] = snapshot
                row.copy(inFlight = snapshot)
            }
        }
        return rustResult ?: super.markNoteOutboxInFlight(environmentId, path)
    }

    override suspend fun ackNoteOutboxRow(
        environmentId: String,
        path: String,
        sentUpdatedAtMs: Long,
        newRevision: String,
    ): CoreValueResult<NoteOutboxRow?> {
        val rustResult = synchronized(storeLock) {
            withRustNotesHandleLocked("Failed to acknowledge note outbox.") { handle ->
                val raw = UniFFIReflectionSupport.invokeInstance(
                    handle,
                    "ackNoteOutbox",
                    environmentId,
                    path,
                    sentUpdatedAtMs,
                    newRevision,
                )
                val mapped = raw?.let(::mapFfiOutboxEntryLocked)
                if (mapped == null || mapped.inFlight == null) {
                    inFlightSnapshots.remove(environmentId to path)
                }
                mapped
            }
        }
        return rustResult ?: super.ackNoteOutboxRow(environmentId, path, sentUpdatedAtMs, newRevision)
    }

    override suspend fun markNoteOutboxConflict(
        environmentId: String,
        path: String,
        current: NoteDocumentItem,
    ): CoreValueResult<NoteOutboxRow> {
        val rustResult = synchronized(storeLock) {
            withRustNotesHandleLocked("Failed to mark note conflict.") { handle ->
                val remoteJson = serializeNoteDocument(current)
                val raw = UniFFIReflectionSupport.invokeInstance(
                    handle,
                    "markNoteOutboxConflict",
                    environmentId,
                    path,
                    remoteJson,
                ) ?: error("NotesStoreHandle.markNoteOutboxConflict returned null")
                inFlightSnapshots.remove(environmentId to path)
                mapFfiOutboxEntryLocked(raw).copy(current = current, inFlight = null)
            }
        }
        return rustResult ?: super.markNoteOutboxConflict(environmentId, path, current)
    }

    override suspend fun resolveNoteOutboxConflict(
        environmentId: String,
        path: String,
        keepMine: Boolean,
        newBaseRevision: String?,
    ): CoreValueResult<NoteOutboxRow?> {
        val rustResult = synchronized(storeLock) {
            withRustNotesHandleLocked("Failed to resolve note conflict.") { handle ->
                val raw = UniFFIReflectionSupport.invokeInstance(
                    handle,
                    "resolveNoteOutboxConflict",
                    environmentId,
                    path,
                    keepMine,
                    newBaseRevision,
                )
                inFlightSnapshots.remove(environmentId to path)
                raw?.let(::mapFfiOutboxEntryLocked)
            }
        }
        return rustResult ?: super.resolveNoteOutboxConflict(environmentId, path, keepMine, newBaseRevision)
    }

    override suspend fun clearNoteOutboxInFlight(
        environmentId: String,
        path: String,
    ): CoreValueResult<NoteOutboxRow?> {
        val rustResult = synchronized(storeLock) {
            withRustNotesHandleLocked("Failed to clear in-flight note outbox.") { handle ->
                val refreshedHandle = clearInFlightOnHandleLocked(handle, environmentId, path)
                listRawOutboxEntryLocked(refreshedHandle, environmentId, path)?.let(::mapFfiOutboxEntryLocked)
            }
        }
        return rustResult ?: super.clearNoteOutboxInFlight(environmentId, path)
    }

    override suspend fun saveNoteOutboxRow(row: NoteOutboxRow): CoreValueResult<Unit> = synchronized(storeLock) {
        withRustNotesHandleLocked("Failed to persist note outbox row.") { handle ->
            val rawExisting = listRawOutboxEntryLocked(handle, row.environmentId, row.path)
            val existing = rawExisting?.let(::mapFfiOutboxEntryLocked)
            when {
                existing?.state == NoteOutboxState.CONFLICT && row.state == NoteOutboxState.PENDING -> {
                    UniFFIReflectionSupport.invokeInstance(
                        handle,
                        "resolveNoteOutboxConflict",
                        row.environmentId,
                        row.path,
                        true,
                        row.baseRevision,
                    )
                    if (existing.body != row.body || existing.status != row.status) {
                        enqueueRowOnHandleLocked(handle, row, rawExisting)
                    }
                    inFlightSnapshots.remove(row.environmentId to row.path)
                }
                row.state == NoteOutboxState.CONFLICT -> {
                    if (existing == null ||
                        existing.body != row.body ||
                        existing.status != row.status ||
                        existing.localUpdatedAt != row.localUpdatedAt
                    ) {
                        enqueueRowOnHandleLocked(handle, row, rawExisting)
                    }
                    val remoteJson = row.current?.let(::serializeNoteDocument) ?: "{}"
                    UniFFIReflectionSupport.invokeInstance(
                        handle,
                        "markNoteOutboxConflict",
                        row.environmentId,
                        row.path,
                        remoteJson,
                    )
                    inFlightSnapshots.remove(row.environmentId to row.path)
                }
                row.inFlight != null -> {
                    if (existing == null || existing.body != row.body || existing.status != row.status) {
                        enqueueRowOnHandleLocked(handle, row, rawExisting)
                    }
                    if (existing?.inFlight == null) {
                        UniFFIReflectionSupport.invokeInstance(
                            handle,
                            "markNoteOutboxInFlight",
                            row.environmentId,
                            row.path,
                        )
                    }
                    inFlightSnapshots[row.environmentId to row.path] = row.inFlight
                }
                existing?.inFlight != null -> {
                    val sentTs = inFlightSnapshots[row.environmentId to row.path]?.localUpdatedAt
                        ?: existing.inFlight.localUpdatedAt
                    if (!row.baseRevision.isNullOrBlank() && row.baseRevision != existing.baseRevision) {
                        UniFFIReflectionSupport.invokeInstance(
                            handle,
                            "ackNoteOutbox",
                            row.environmentId,
                            row.path,
                            sentTs,
                            row.baseRevision,
                        )
                        inFlightSnapshots.remove(row.environmentId to row.path)
                    } else {
                        clearInFlightOnHandleLocked(handle, row.environmentId, row.path)
                    }
                }
                else -> enqueueRowOnHandleLocked(handle, row, rawExisting)
            }
            Unit
        } ?: run {
            val tomb = fallbackRevoked[row.environmentId]
            if (tomb != null && (tomb.active || row.localUpdatedAt <= tomb.revokedAtMs)) {
                return@synchronized CoreValueResult.Failure("Environment ${row.environmentId} is revoked.", isUnavailable = false)
            }
            fallbackEntries[row.environmentId to row.path] = row
            CoreValueResult.Success(Unit)
        }
    }

    private fun clearInFlightOnHandleLocked(handle: Any, environmentId: String, path: String): Any {
        inFlightSnapshots.remove(environmentId to path)
        if (UniFFIReflectionSupport.findMethod(handle.javaClass, "clearNoteOutboxInFlight", 2) != null) {
            UniFFIReflectionSupport.invokeInstance(handle, "clearNoteOutboxInFlight", environmentId, path)
            return handle
        }
        // Only re-open from shell cache when no other environment/note is concurrently in-flight,
        // because Rust `open_shell` clears `in_flight` & `in_flight_sent_ts` globally across all rows.
        if (inFlightSnapshots.isEmpty() && (rustOpenedFromShellCache || rustShellReopenHook != null)) {
            when (val reopened = resolveRustNotesHandleLocked(forceReopen = true)) {
                is RustHandleResolution.Ready -> {
                    if (reopened.handle !== handle) {
                        runCatching { (handle as? AutoCloseable)?.close() }
                    }
                    return reopened.handle
                }
                is RustHandleResolution.OpenFailed -> throw IllegalStateException(reopened.message)
                RustHandleResolution.Unavailable -> Unit
            }
        }
        // Single-entry reset preserving title, tags, body, status, baseRevision, and timestamp
        // without disturbing concurrently in-flight entries in other environments.
        val rawExisting = listRawOutboxEntryLocked(handle, environmentId, path)
        val existing = rawExisting?.let(::mapFfiOutboxEntryLocked)
        if (existing != null && existing.inFlight != null) {
            UniFFIReflectionSupport.invokeInstance(handle, "removeNoteOutbox", environmentId, path)
            enqueueRowOnHandleLocked(handle, existing, rawExisting)
        }
        return handle
    }

    private fun enqueueRowOnHandleLocked(handle: Any, row: NoteOutboxRow, rawExisting: Any? = null) {
        val preservedTitle = rawExisting?.let { UniFFIReflectionSupport.readNullableString(it, "title") }
        val preservedTags = rawExisting?.let { raw ->
            (UniFFIReflectionSupport.readProperty(raw, "tags") as? List<*>)
                ?.mapNotNull { it?.toString() }
        }.orEmpty()
        val write = buildFfiOutboxWrite(
            environmentId = row.environmentId,
            path = row.path,
            title = preservedTitle,
            body = row.body,
            status = row.status?.wireName,
            tags = preservedTags,
            baseRevision = row.baseRevision,
            nowMs = row.localUpdatedAt,
        )
        UniFFIReflectionSupport.invokeInstance(handle, "enqueueNoteOutbox", write)
    }

    override suspend fun removeNoteOutboxRow(environmentId: String, path: String): CoreValueResult<Unit> =
        synchronized(storeLock) {
            withRustNotesHandleLocked("Failed to remove note outbox row.") { handle ->
                inFlightSnapshots.remove(environmentId to path)
                UniFFIReflectionSupport.invokeInstance(handle, "removeNoteOutbox", environmentId, path)
                Unit
            } ?: run {
                fallbackEntries.remove(environmentId to path)
                CoreValueResult.Success(Unit)
            }
        }

    override suspend fun revokeNotesEnvironment(
        environmentId: String,
        reason: NoteRevocationReason,
        nowMs: Long,
    ): CoreValueResult<NoteRevokedEnvironmentTombstone> = synchronized(storeLock) {
        withRustNotesHandleLocked("Failed to revoke notes environment.") { handle ->
            val ffiReason = rustRevocationReasonFactory?.invoke(reason)
                ?: UniFFIReflectionSupport.enumConstant(
                    "${UniFFINativeClientBridge.PKG}.FfiRevokedEnvReason",
                    reason.ffiEnumName,
                )
            val raw = UniFFIReflectionSupport.invokeInstance(
                handle,
                "revokeEnvironment",
                environmentId,
                ffiReason,
                nowMs,
            ) ?: error("NotesStoreHandle.revokeEnvironment returned null")
            inFlightSnapshots.keys.removeAll { it.first == environmentId }
            mapFfiRevokedTombstone(raw)
        } ?: run {
            val prev = fallbackRevoked[environmentId]
            val isActive = reason == NoteRevocationReason.WS_4401 ||
                reason == NoteRevocationReason.ROOM_REVOKED ||
                prev?.active == true
            val tombstone = NoteRevokedEnvironmentTombstone(
                environmentId = environmentId,
                reason = reason,
                revokedAtMs = if (prev == null) nowMs else maxOf(prev.revokedAtMs, nowMs),
                active = isActive,
                generation = (prev?.generation ?: 0L) + 1L,
            )
            fallbackRevoked[environmentId] = tombstone
            fallbackEntries.keys.removeAll { it.first == environmentId }
            CoreValueResult.Success(tombstone)
        }
    }

    override suspend fun reinstateNotesEnvironment(
        environmentId: String,
    ): CoreValueResult<NoteRevokedEnvironmentTombstone?> = synchronized(storeLock) {
        withRustNotesHandleLocked("Failed to reinstate notes environment.") { handle ->
            val raw = UniFFIReflectionSupport.invokeInstance(handle, "reinstateEnvironment", environmentId)
            raw?.let(::mapFfiRevokedTombstone)
        } ?: run {
            val prev = fallbackRevoked[environmentId] ?: return@synchronized CoreValueResult.Success(null)
            val updated = prev.copy(active = false)
            fallbackRevoked[environmentId] = updated
            CoreValueResult.Success(updated)
        }
    }

    override suspend fun isNotesEnvironmentRevoked(environmentId: String): CoreValueResult<Boolean> =
        synchronized(storeLock) {
            withRustNotesHandleLocked("Failed to query notes environment revocation.") { handle ->
                UniFFIReflectionSupport.invokeInstance(
                    handle,
                    "isEnvironmentRevoked",
                    environmentId,
                ) as? Boolean ?: false
            } ?: CoreValueResult.Success(fallbackRevoked[environmentId]?.active == true)
        }

    private fun resolveRustNotesHandleLocked(forceReopen: Boolean = false): RustHandleResolution {
        if (!forceReopen && rustHandleResolved) {
            return rustNotesHandle?.let(RustHandleResolution::Ready) ?: RustHandleResolution.Unavailable
        }
        if (forceReopen && rustShellReopenHook != null) {
            return try {
                val reopened = rustShellReopenHook!!.invoke()
                rustNotesHandle = reopened
                rustHandleResolved = true
                RustHandleResolution.Ready(reopened)
            } catch (err: Throwable) {
                RustHandleResolution.OpenFailed(err.message ?: "Failed to reopen NotesStoreHandle from shell cache.")
            }
        }
        if (!forceReopen && rustShellOpenHook != null) {
            return try {
                val opened = rustShellOpenHook!!.invoke()
                rustNotesHandle = opened
                rustOpenedFromShellCache = true
                rustHandleResolved = true
                RustHandleResolution.Ready(opened)
            } catch (err: Throwable) {
                // Never latch failure or downgrade to non-durable memory on transient openWithShellCache errors.
                RustHandleResolution.OpenFailed(err.message ?: "Failed to open durable NotesStoreHandle.")
            }
        }
        val shellCache = LiveGoatCoreClientProjections.resolveRustSubHandle(runtime.bridge, "shellCache")
        if (shellCache != null) {
            val handleClass = UniFFIReflectionSupport.loadClassOrNull(
                "${UniFFINativeClientBridge.PKG}.NotesStoreHandle",
            )
            if (handleClass != null) {
                try {
                    val opened = LiveGoatCoreClientProjections.invokeCompanionOrStatic(
                        handleClass,
                        "openWithShellCache",
                        "default",
                        shellCache,
                    )
                    if (opened != null) {
                        rustNotesHandle = opened
                        rustOpenedFromShellCache = true
                        rustHandleResolved = true
                        return RustHandleResolution.Ready(opened)
                    }
                } catch (_: NoSuchMethodException) {
                    // Older binding without RS-2 openWithShellCache: fall through to NativeClientHandle.notes().
                } catch (err: Throwable) {
                    // Transient SQLite/lifecycle failure (Suspended, Paused, Busy, StaleGeneration):
                    // never latch or silently downgrade to non-durable in-memory notes().
                    return RustHandleResolution.OpenFailed(
                        err.message ?: "Failed to open durable NotesStoreHandle with shell cache.",
                    )
                }
            }
        }
        if (!forceReopen) {
            val direct = LiveGoatCoreClientProjections.resolveRustSubHandle(runtime.bridge, "notes")
            if (direct != null) {
                rustNotesHandle = direct
                rustOpenedFromShellCache = false
                rustHandleResolved = true
                return RustHandleResolution.Ready(direct)
            }
        }
        rustHandleResolved = true
        return rustNotesHandle?.let(RustHandleResolution::Ready) ?: RustHandleResolution.Unavailable
    }

    private fun buildFfiOutboxWrite(
        environmentId: String,
        path: String,
        title: String?,
        body: String,
        status: String?,
        tags: List<String>,
        baseRevision: String?,
        nowMs: Long,
    ): Any {
        rustWriteFactory?.let { factory ->
            return factory(environmentId, path, title, body, status, tags, baseRevision, nowMs)
        }
        return UniFFIReflectionSupport.constructRecord(
            UniFFIReflectionSupport.requireClass("${UniFFINativeClientBridge.PKG}.FfiNoteOutboxWrite"),
            environmentId,
            path,
            title,
            body,
            status,
            tags,
            baseRevision,
            nowMs,
        )
    }

    private fun listRawOutboxEntryLocked(handle: Any, environmentId: String, path: String): Any? {
        val raw = UniFFIReflectionSupport.invokeInstance(handle, "listNoteOutbox", environmentId) as? List<*>
            ?: return null
        return raw.firstOrNull { item ->
            item != null &&
                UniFFIReflectionSupport.readString(item, "environmentId") == environmentId &&
                UniFFIReflectionSupport.readString(item, "path") == path
        }
    }

    private fun mapFfiOutboxEntryLocked(raw: Any): NoteOutboxRow {
        val envId = UniFFIReflectionSupport.readString(raw, "environmentId")
        val path = UniFFIReflectionSupport.readString(raw, "path")
        val body = UniFFIReflectionSupport.readString(raw, "body")
        val statusStr = UniFFIReflectionSupport.readNullableString(raw, "status")?.lowercase()
        val status = NoteStatus.entries.firstOrNull { it.wireName == statusStr }
        val baseRevision = UniFFIReflectionSupport.readNullableString(raw, "baseRevision")
        val localUpdatedAt = UniFFIReflectionSupport.readLong(raw, "localUpdatedAtMs", 0L)
        val stateName = UniFFIReflectionSupport.readProperty(raw, "state")?.toString()?.uppercase()
        val state = if (stateName == "CONFLICT") NoteOutboxState.CONFLICT else NoteOutboxState.PENDING
        val conflictRemoteJson = UniFFIReflectionSupport.readNullableString(raw, "conflictRemoteJson")
        val current = conflictRemoteJson?.takeIf { it.isNotBlank() }?.let { deserializeNoteDocument(path, it) }
        val inFlightFlag = UniFFIReflectionSupport.readBoolean(raw, "inFlight", false)
        val inFlight = if (inFlightFlag) {
            inFlightSnapshots[envId to path] ?: NoteSentEdit(
                body = body,
                status = status,
                baseRevision = baseRevision,
                localUpdatedAt = localUpdatedAt,
            )
        } else {
            null
        }
        return NoteOutboxRow(
            environmentId = envId,
            path = path,
            body = body,
            status = status,
            baseRevision = baseRevision,
            localUpdatedAt = localUpdatedAt,
            state = state,
            current = current,
            inFlight = inFlight,
        )
    }

    private fun mapFfiRevokedTombstone(raw: Any): NoteRevokedEnvironmentTombstone =
        NoteRevokedEnvironmentTombstone(
            environmentId = UniFFIReflectionSupport.readString(raw, "environmentId"),
            reason = NoteRevocationReason.fromFfiName(
                UniFFIReflectionSupport.readProperty(raw, "reason")?.toString(),
            ),
            revokedAtMs = UniFFIReflectionSupport.readLong(raw, "revokedAtMs", 0L),
            active = UniFFIReflectionSupport.readBoolean(raw, "active", false),
            generation = UniFFIReflectionSupport.readLong(raw, "generation", 0L),
        )

    private fun serializeNoteDocument(doc: NoteDocumentItem): String = JSONObject().apply {
        put("path", doc.path)
        doc.folder?.let { put("folder", it) }
        put("title", doc.title)
        put("status", doc.status.wireName)
        put("pinned", doc.pinned)
        put("preview", doc.preview)
        doc.updatedBy?.let { put("updatedBy", it.wireName) }
        put("revision", doc.revision)
        put("updatedAt", doc.updatedAt)
        put("size", doc.size)
        put("body", doc.body)
        if (doc.threads.isNotEmpty()) {
            put(
                "threads",
                JSONArray().apply {
                    for (link in doc.threads) {
                        put(
                            JSONObject().apply {
                                put("threadId", link.threadId)
                                link.host?.let { put("host", it) }
                                link.lastResult?.let { lr ->
                                    put(
                                        "lastResult",
                                        JSONObject().apply {
                                            put("runStatus", lr.runStatus)
                                            lr.outcome?.let { put("outcome", it) }
                                            lr.summary?.let { put("summary", it) }
                                        },
                                    )
                                }
                            },
                        )
                    }
                },
            )
        }
    }.toString()

    private fun deserializeNoteDocument(path: String, rawJson: String): NoteDocumentItem? {
        val obj = runCatching { JSONObject(rawJson) }.getOrNull() ?: return null
        if (obj.length() == 0) return null
        val doc = parseNoteDocument(path, rawJson)
        val updatedBy = NoteAuthor.entries.firstOrNull {
            it.wireName.equals(obj.optString("updatedBy"), ignoreCase = true)
        }
        val threadsArr = obj.optJSONArray("threads")
        val threads = if (threadsArr == null) {
            emptyList()
        } else {
            buildList(threadsArr.length()) {
                for (i in 0 until threadsArr.length()) {
                    val t = threadsArr.optJSONObject(i) ?: continue
                    val tid = t.optString("threadId").trim()
                    if (tid.isEmpty()) continue
                    val host = if (t.isNull("host")) null else t.optString("host").takeIf { it.isNotBlank() }
                    val lrObj = t.optJSONObject("lastResult")
                    val lr = lrObj?.let {
                        NoteThreadResult(
                            runStatus = it.optString("runStatus"),
                            outcome = if (it.isNull("outcome")) null else it.optString("outcome").takeIf { s -> s.isNotBlank() },
                            summary = if (it.isNull("summary")) null else it.optString("summary").takeIf { s -> s.isNotBlank() },
                        )
                    }
                    add(NoteThreadLink(threadId = tid, host = host, lastResult = lr))
                }
            }
        }
        return doc.copy(updatedBy = updatedBy, threads = threads)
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
