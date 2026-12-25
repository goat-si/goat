package si.goat.mobile.features.library

import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.LiveRichContentHost
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.rpc.stateInWhileSubscribedOnDemand
import si.goat.mobile.features.bots.BotLibraryContent
import si.goat.mobile.features.bots.BotLibraryFile
import si.goat.mobile.features.bots.BotLibraryListing
import si.goat.mobile.features.bots.GoatBotLibraryClient
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces
import si.goat.mobile.features.git.GitDeleteBranchOutcome
import si.goat.mobile.features.git.GitPreparePullRequestThreadMode
import si.goat.mobile.features.git.GitPreparePullRequestThreadOutcome
import si.goat.mobile.features.git.GitThreadStatusSnapshot
import si.goat.mobile.features.git.WorkspaceGitStatusResult
import si.goat.mobile.features.git.WorkspaceSearchContentsResult
import si.goat.mobile.features.prs.data.PullRequestChangeType
import si.goat.mobile.features.prs.data.PullRequestDiffFileContentsResult
import si.goat.mobile.features.settings.AppEventAttemptRecord
import si.goat.mobile.features.settings.AppEventCatalogEntry
import si.goat.mobile.features.settings.AppearanceSettingsResult
import si.goat.mobile.features.settings.BotNotesWriteResult
import si.goat.mobile.features.settings.ComputerUseAppsResult
import si.goat.mobile.features.settings.ComputerUseControlStateResult
import si.goat.mobile.features.settings.ComputerUsePermissionsResult
import si.goat.mobile.features.settings.DirectoryBrowseResult
import si.goat.mobile.features.settings.ForgeProviderStatusRecord
import si.goat.mobile.features.settings.GlobalSkillsInventoryResult
import si.goat.mobile.features.settings.PublishRepositoryResult
import si.goat.mobile.features.settings.VcsPatchResult
import si.goat.mobile.features.settings.WebhookDeliveryRecord
import si.goat.mobile.features.threads.CheckpointRestoreResult
import si.goat.mobile.features.threads.CodexHooksRequestSpec
import si.goat.mobile.features.threads.ThreadLocationResult
import si.goat.mobile.features.threads.WorktreeRemoveTarget

/**
 * Live implementation of [GoatLibraryClient], [GoatMemoryClient], and [GoatBotLibraryClient]
 * backed by Rust `MemoryStoreHandle` ([RustMemoryStoreBridge]) over canonical GOAT 2 RPCs.
 *
 * Wire discipline (`P0-A2`, `P1-17`, `S5-06`, `S5-07`):
 * - `memory_*` RPCs and `subscribe_memory` route directly on attached hosts (no `machine`) and via
 *   the relaying Hub with `machine` for remote fleet peers per `remoteCommandGates.ts` (`remoteMemory`).
 * - `memoryStatus()` tracks `subId -> (transportEnv, logicalEnv)` for demuxing `memory_status` frames
 *   without overwriting the Hub's cached status, and awaits the initial frame (bounded wait).
 * - `memoryWriteFile()` passes `baseRevision` for optimistic conflict detection.
 * - `readBotLibraryFile()` never falls back to relative `cwd = "."`.
 */
internal class LiveLibraryAndMemoryClients(
    internal val runtime: LiveGoatCoreClientRuntime,
    private val richContent: LiveRichContentHost,
) : GoatLibraryClient, GoatMemoryClient, GoatBotLibraryClient {

    private data class ArtifactLookupEntry(val artifactId: String, val latestVersion: Int, val kind: String)

    private val botArtifactsByKey = ConcurrentHashMap<Pair<String, String>, ArtifactLookupEntry>()
    private val subscribedMemorySocketByEnv = ConcurrentHashMap<String, String>()
    private val memorySubRoutesById = ConcurrentHashMap<String, Pair<String, String>>()
    private val memorySubIdByEnv = ConcurrentHashMap<String, String>()
    private val memoryStatusBySubEnv = ConcurrentHashMap<String, MemoryStatus>()
    private val lastMemoryRevisionByKey = ConcurrentHashMap<Pair<String, String>, String>()
    private val memoryStoresByEnv = ConcurrentHashMap<String, RustMemoryStoreHandle>()
    private val localUiOnlyRefusedSocketByEnv = ConcurrentHashMap<String, Pair<String, Long>>()

    internal fun freshCid(): String = "crq-${UUID.randomUUID()}"

    internal fun memoryStoreFor(environmentId: String): RustMemoryStoreHandle =
        memoryStoresByEnv.computeIfAbsent(environmentId.trim(), RustMemoryStoreBridge::open)

    private fun buildLibraryProjects(ws: si.goat.mobile.core.models.WorkspaceSnapshot): List<LibraryProject> {
        val activeProjects = runtime.frames.allProjects().filterNot { (_, proj) -> proj.archived }
        if (activeProjects.isEmpty()) return emptyList()
        val counts = IntArray(activeProjects.size)
        val indexByEnvAndId = HashMap<Pair<String, String>, Int>(activeProjects.size * 2)
        val indicesByEnvAndLowerTitle = HashMap<Pair<String, String>, MutableList<Int>>(activeProjects.size * 2)
        activeProjects.forEachIndexed { idx, (envId, proj) ->
            indexByEnvAndId[envId to proj.id] = idx
            indicesByEnvAndLowerTitle.getOrPut(envId to proj.title.lowercase()) { ArrayList(1) }.add(idx)
        }
        val metaMap = runtime.frames.threadsListMetadata.value
        for (thread in ws.threads) {
            val envId = thread.environmentId
            val metaProjId = metaMap[thread.id]?.projectId
            val matchedById = if (!metaProjId.isNullOrEmpty()) indexByEnvAndId[envId to metaProjId] else null
            if (matchedById != null) counts[matchedById] += 1
            val titleMatches = indicesByEnvAndLowerTitle[envId to thread.projectName.lowercase()]
            if (titleMatches != null) {
                for (idx in titleMatches) {
                    if (idx != matchedById) counts[idx] += 1
                }
            }
        }
        return activeProjects.mapIndexed { idx, (envId, proj) ->
            LibraryProject(envId, proj.id, proj.title, proj.workspaceRoot, counts[idx])
        }
    }

    override val libraryProjects: StateFlow<List<LibraryProject>> = combine(
        runtime.frames.projectsVersion,
        runtime.workspaceFlow,
    ) { _, ws ->
        buildLibraryProjects(ws)
    }.stateInWhileSubscribedOnDemand(runtime.scope, emptyList()) {
        buildLibraryProjects(runtime.workspaceFlow.value)
    }

    override val libraryPhoneCapabilities: StateFlow<Map<String, LibraryPhoneCapabilities>>
        get() = runtime.frames.phoneCapabilities

    // ---- GoatMemoryClient (direct or Hub-routed with `machine` per remoteCommandGates.ts) ----

    private data class MemoryRoute(
        val logicalEnvId: String,
        val transportEnvId: String,
        val machineRef: JSONObject?,
    )

    private fun resolveMemoryRoute(environmentId: String): MemoryRoute {
        val envId = environmentId.trim()
        if (envId.isEmpty()) {
            throw MemoryClientException("Memory requires a connected computer.", code = "not_available")
        }
        val (transportEnv, machineRef) = runtime.resolveTransportAndMachine(envId)
        if (transportEnv == null || runtime.resolveAttachedSocket(transportEnv) == null) {
            throw MemoryClientException("Memory requires a connected computer.", code = "not_available")
        }
        return MemoryRoute(envId, transportEnv, machineRef)
    }

    /**
     * Demuxes an inbound `memory_status` frame by `subId` back to its logical environment ID so
     * remote peer subscriptions never overwrite the Hub's own `MemoryStatus`.
     */
    internal fun handleMemoryStatusFrame(transportEnvironmentId: String, frame: JSONObject): Pair<String, MemoryStatus>? {
        val subId = frame.optText("subId").trim()
        val logicalEnv = if (subId.isNotEmpty()) {
            memorySubRoutesById[subId]?.second ?: transportEnvironmentId.trim()
        } else {
            transportEnvironmentId.trim()
        }
        if (logicalEnv.isEmpty()) return null
        val statusObj = frame.optJSONObject("status") ?: frame
        val parsed = MemoryStatus(
            fileCount = statusObj.optInt("fileCount", 0).coerceAtLeast(0),
            conflictCount = statusObj.optInt("conflictCount", 0).coerceAtLeast(0),
            syncEnabled = statusObj.optBoolean("syncEnabled", false),
            rootPath = statusObj.optText("memoryRootPath").trim().ifEmpty { null },
        )
        memoryStatusBySubEnv[logicalEnv] = parsed
        return logicalEnv to parsed
    }

    internal fun unsubscribeMemoryStatus(environmentId: String) {
        val envId = environmentId.trim().ifEmpty { return }
        subscribedMemorySocketByEnv.remove(envId)
        memoryStatusBySubEnv.remove(envId)
        val subId = memorySubIdByEnv.remove(envId) ?: return
        val transportEnv = memorySubRoutesById.remove(subId)?.first
            ?: runtime.resolveTransportAndMachine(envId).first
            ?: envId
        runtime.unsubscribeOnHost(transportEnv, subId)
    }

    private fun currentMemoryStatus(envId: String, isRemote: Boolean): MemoryStatus? =
        memoryStatusBySubEnv[envId] ?: if (!isRemote) runtime.frames.memoryStatusFor(envId) else null

    override suspend fun memoryStatus(environmentId: String): MemoryStatus? {
        val envId = environmentId.trim()
        if (envId.isEmpty()) return null
        val (transportEnv, machineRef) = runtime.resolveTransportAndMachine(envId)
        val isRemote = machineRef != null
        val currentSocket = transportEnv?.let { runtime.resolveAttachedSocket(it)?.socketId } ?: return null
        if (subscribedMemorySocketByEnv.put(envId, currentSocket) != currentSocket) {
            memorySubIdByEnv.remove(envId)?.let { prevSub -> memorySubRoutesById.remove(prevSub) }
            val subParams = machineRef?.let { JSONObject().put("machine", it) }
            val subId = runtime.subscribeOnHostWithId("ws:memory:$envId", transportEnv, "subscribe_memory", subParams)
            if (!subId.isNullOrBlank()) {
                memorySubIdByEnv[envId] = subId
                memorySubRoutesById[subId] = transportEnv to envId
            }
        }
        currentMemoryStatus(envId, isRemote)?.let { return it }
        return withTimeoutOrNull(MEMORY_STATUS_AWAIT_MS) {
            while (runtime.resolveAttachedSocket(transportEnv)?.socketId == currentSocket) {
                currentMemoryStatus(envId, isRemote)?.let { return@withTimeoutOrNull it }
                delay(MEMORY_STATUS_POLL_MS)
            }
            null
        }
    }

    override suspend fun memoryListFiles(environmentId: String): List<MemoryFile> {
        val route = resolveMemoryRoute(environmentId)
        val envId = route.logicalEnvId
        val root = runRoutedMemoryRpc(route, "memory_list_files", JSONObject().put("includeConflicts", true))
        val arr = root.optJSONArray("memoryFiles") ?: root.optJSONArray("files") ?: JSONArray()
        val files = arr.mapObjects { obj ->
            val path = obj.optText("path").trim().ifEmpty { return@mapObjects null }
            MemoryFile(
                path = path,
                bytes = obj.optLong("bytes", 0L),
                hasConflict = obj.optBoolean("hasConflict", false),
                title = obj.optText("title").ifBlank { null },
                subtitle = obj.optText("subtitle").ifBlank { null },
                summary = obj.optText("summary").ifBlank { null },
                provenance = obj.optText("provenance").ifBlank { null },
            )
        }
        runCatching {
            memoryStoreFor(envId).hydrateEntries(
                entries = files.map { f ->
                    RustMemoryEntry(
                        entryId = f.path,
                        environmentId = envId,
                        bucket = RustMemoryBucket.Shared,
                        scope = RustMemoryScope.WORKSPACE,
                        kind = RustMemoryEntryKind.FACT,
                        title = f.title ?: f.path,
                        content = f.summary.orEmpty(),
                        tags = emptyList(),
                        revision = lastMemoryRevisionByKey[envId to f.path]?.takeIf { it.isNotBlank() } ?: "listed:${f.bytes}",
                        updatedAtMs = 0L,
                        readOnly = false,
                    )
                },
                incomplete = false,
                incompleteReason = null,
            )
        }
        return files
    }

    override suspend fun memoryReadFile(environmentId: String, path: String): MemoryDocument {
        val route = resolveMemoryRoute(environmentId)
        val envId = route.logicalEnvId
        val root = runRoutedMemoryRpc(route, "memory_read_file", JSONObject().put("path", path))
        val doc = root.optJSONObject("memoryFile") ?: root
        val content = doc.optText("content")
        val resolvedPath = doc.optText("path").ifBlank { path }
        val bytes = doc.optLong("bytes", content.toByteArray(Charsets.UTF_8).size.toLong())
        val rev = doc.optText("revision").ifBlank { doc.optText("baseRevision") }
        if (rev.isNotBlank()) lastMemoryRevisionByKey[envId to resolvedPath] = rev
        runCatching {
            memoryStoreFor(envId).upsertRemoteEntry(
                RustMemoryEntry(
                    entryId = resolvedPath,
                    environmentId = envId,
                    bucket = RustMemoryBucket.Shared,
                    scope = RustMemoryScope.WORKSPACE,
                    kind = RustMemoryEntryKind.FACT,
                    title = resolvedPath,
                    content = content,
                    tags = emptyList(),
                    revision = rev.ifBlank { "read:$bytes" },
                    updatedAtMs = System.currentTimeMillis(),
                    readOnly = false,
                ),
            )
        }
        return MemoryDocument(path = resolvedPath, content = content, bytes = bytes)
    }

    fun lastKnownMemoryRevision(environmentId: String, path: String): String? =
        lastMemoryRevisionByKey[environmentId.trim() to path]

    /** Writes a memory file (direct or Hub-routed with `machine`) with optimistic `baseRevision` guard (`P1-17`). */
    suspend fun memoryWriteFile(
        environmentId: String,
        path: String,
        content: String,
        baseRevision: String? = lastKnownMemoryRevision(environmentId, path),
    ): JSONObject {
        val route = resolveMemoryRoute(environmentId)
        val envId = route.logicalEnvId
        val params = JSONObject().put("path", path).put("content", content).apply {
            baseRevision?.trim()?.takeIf { it.isNotEmpty() }?.let { put("baseRevision", it) }
        }
        val root = runRoutedMemoryRpc(route, "memory_write_file", params)
        val newRev = root.optJSONObject("memoryEdit")?.optText("revision").orEmpty()
            .ifBlank { root.optJSONObject("value")?.optJSONObject("memoryEdit")?.optText("revision").orEmpty() }
            .ifBlank { root.optText("revision") }
            .ifBlank { root.optJSONObject("memoryWrite")?.optText("revision").orEmpty() }
        if (newRev.isNotBlank()) {
            lastMemoryRevisionByKey[envId to path] = newRev
            runCatching {
                memoryStoreFor(envId).upsertRemoteEntry(
                    RustMemoryEntry(path, envId, RustMemoryBucket.Shared, RustMemoryScope.WORKSPACE,
                        RustMemoryEntryKind.FACT, path, content, emptyList(), newRev, System.currentTimeMillis(), false),
                )
            }
        }
        return root
    }

    /** Forgets memory entries (`MemoryForget` rejects unknown fields like `baseRevision`). */
    suspend fun memoryForget(
        environmentId: String,
        path: String? = null,
        memoryId: String? = null,
        sentence: String? = null,
        sourceId: String? = null,
    ): JSONObject {
        val route = resolveMemoryRoute(environmentId)
        val params = JSONObject().apply {
            putTrimmed("path", path); putTrimmed("memoryId", memoryId)
            putTrimmed("sentence", sentence); putTrimmed("sourceId", sourceId)
        }
        return runRoutedMemoryRpc(route, "memory_forget", params)
    }

    suspend fun memorySearch(
        environmentId: String,
        query: String,
        limit: Int = 20,
        scope: String? = null,
        projectKey: String? = null,
        threadId: String? = null,
    ): JSONObject {
        val route = resolveMemoryRoute(environmentId)
        val cleanQuery = query.trim().ifEmpty {
            throw MemoryClientException("Search query must not be empty.", code = "invalid_request")
        }
        val cleanScope = scope?.trim()?.takeIf { it.isNotEmpty() }
        if (cleanScope != null && cleanScope !in VALID_MEMORY_SCOPES) {
            throw MemoryClientException("Unsupported memory scope '$cleanScope'.", code = "invalid_request")
        }
        val cleanThreadId = threadId?.trim()?.takeIf { it.isNotEmpty() }
            ?.let { HostScopedThreadId.parse(it).threadId.trim() }
            ?.takeIf { it.isNotEmpty() }
        val params = JSONObject().put("query", cleanQuery).put("limit", limit.coerceIn(1, 100)).apply {
            cleanScope?.let { put("scope", it) }
            putTrimmed("projectKey", projectKey); putTrimmed("threadId", cleanThreadId)
        }
        return runRoutedMemoryRpc(route, "memory_search", params)
    }

    suspend fun memoryListHistoryRuns(environmentId: String, limit: Int = 20, kind: String? = null): JSONObject {
        val route = resolveMemoryRoute(environmentId)
        val cleanKind = kind?.trim()?.takeIf { it.isNotEmpty() }
        if (cleanKind != null && cleanKind !in VALID_MEMORY_HISTORY_KINDS) {
            throw MemoryClientException("Unsupported memory history kind '$cleanKind'.", code = "invalid_request")
        }
        val params = JSONObject().put("limit", limit.coerceIn(1, 100)).apply { cleanKind?.let { put("kind", it) } }
        return runRoutedMemoryRpc(route, "memory_list_history_runs", params)
    }

    suspend fun memoryEffectivePrompt(environmentId: String, botId: String? = null): JSONObject =
        runRoutedMemoryRpc(resolveMemoryRoute(environmentId), "memory_effective_prompt", JSONObject().apply { putTrimmed("botId", botId) })

    suspend fun memoryExternalSources(environmentId: String): JSONObject =
        runRoutedMemoryRpc(resolveMemoryRoute(environmentId), "memory_external_sources", JSONObject())

    // ---- Delegated PAR-08 / PAR-11 / PAR-12 / PAR-13 RPCs (LibraryParityRpcExtensions.kt) ----

    suspend fun proactiveAction(environmentId: String, action: JSONObject): CoreValueResult<JSONObject> =
        performDirectOneHopRpc(environmentId, "proactive_action", JSONObject().put("action", action)) { it }

    suspend fun listForgeProviders(environmentId: String, cwd: String? = null, threadId: String? = null): CoreValueResult<List<ForgeProviderStatusRecord>> =
        execListForgeProviders(environmentId, cwd, threadId)

    suspend fun publishRepository(
        environmentId: String, cwd: String, provider: String, repository: String,
        expectedAccount: String, visibility: String, remoteName: String, protocol: String, threadId: String? = null,
    ): CoreValueResult<PublishRepositoryResult> =
        execPublishRepository(environmentId, cwd, provider, repository, expectedAccount, visibility, remoteName, protocol, threadId)

    suspend fun browseDirectory(environmentId: String, partialPath: String, cwd: String? = null): CoreValueResult<DirectoryBrowseResult> =
        execBrowseDirectory(environmentId, partialPath, cwd)

    suspend fun vcsPatch(
        environmentId: String, threadId: String, from: String, to: String, paths: List<String>, ignoreWhitespace: Boolean = false,
    ): CoreValueResult<VcsPatchResult> = execVcsPatch(environmentId, threadId, from, to, paths, ignoreWhitespace)

    suspend fun readAppearance(environmentId: String): CoreValueResult<AppearanceSettingsResult> =
        execReadAppearance(environmentId)

    suspend fun stopComputerUse(environmentId: String, reason: String? = null): CoreValueResult<ComputerUseControlStateResult> =
        execStopComputerUse(environmentId, reason)

    suspend fun computerUsePermissions(environmentId: String): CoreValueResult<ComputerUsePermissionsResult> =
        execComputerUsePermissions(environmentId)

    fun subscribePullRequest(environmentId: String, cwd: String, host: String, repository: String, number: Int, threadId: String? = null): AutoCloseable? =
        execSubscribePullRequest(environmentId, cwd, host, repository, number, threadId)

    fun subscribePullRequestRefreshes(environmentId: String): AutoCloseable? =
        openDirectSubscription(environmentId, "pr-refreshes:${environmentId.trim()}", "subscribe_pull_request_refreshes", null)

    fun subscribeVcsBranch(environmentId: String, cwd: String, threadId: String? = null): AutoCloseable? =
        execSubscribeVcsBranch(environmentId, cwd, threadId)

    fun subscribeWorkspace(environmentId: String, cwd: String, directories: List<String>, threadId: String? = null): AutoCloseable? =
        execSubscribeWorkspace(environmentId, cwd, directories, threadId)

    fun subscribeFleetUsage(environmentId: String): AutoCloseable? =
        openDirectSubscription(environmentId, "fleet-usage:${environmentId.trim()}", "subscribe_fleet_usage", null)

    fun subscribeProjectClones(environmentId: String): AutoCloseable? =
        openDirectSubscription(environmentId, "project-clones:${environmentId.trim()}", "subscribe_project_clones", null)

    suspend fun listWebhookDeliveries(environmentId: String, scheduledTaskId: String, deliveryId: String? = null): CoreValueResult<List<WebhookDeliveryRecord>> =
        execListWebhookDeliveries(environmentId, scheduledTaskId, deliveryId)

    suspend fun replayWebhookDelivery(environmentId: String, scheduledTaskId: String, deliveryId: String): CoreValueResult<String> =
        execReplayWebhookDelivery(environmentId, scheduledTaskId, deliveryId)

    suspend fun testWebhookTask(environmentId: String, scheduledTaskId: String, body: String? = null): CoreValueResult<String> =
        execTestWebhookTask(environmentId, scheduledTaskId, body)

    suspend fun listAppEventCatalog(environmentId: String): CoreValueResult<List<AppEventCatalogEntry>> =
        execListAppEventCatalog(environmentId)

    suspend fun listAppEventAttempts(environmentId: String, scheduledTaskId: String): CoreValueResult<List<AppEventAttemptRecord>> =
        execListAppEventAttempts(environmentId, scheduledTaskId)

    suspend fun testAppEventTask(environmentId: String, scheduledTaskId: String, text: String? = null): CoreValueResult<AppEventAttemptRecord> =
        execTestAppEventTask(environmentId, scheduledTaskId, text)

    suspend fun listComputerUseApps(environmentId: String, threadId: String): CoreValueResult<ComputerUseAppsResult> =
        execListComputerUseApps(environmentId, threadId)

    suspend fun resumeComputerUse(environmentId: String): CoreValueResult<ComputerUseControlStateResult> =
        execResumeComputerUse(environmentId)

    suspend fun revokeComputerUseApp(environmentId: String, threadId: String, app: String): CoreValueResult<ComputerUseAppsResult> =
        execRevokeComputerUseApp(environmentId, threadId, app)

    suspend fun rescanGlobalSkills(environmentId: String, threadId: String? = null, cwd: String? = null, includeBuiltIn: Boolean? = null): CoreValueResult<GlobalSkillsInventoryResult> =
        execRescanGlobalSkills(environmentId, threadId, cwd, includeBuiltIn)

    suspend fun writeBotNotes(environmentId: String, botId: String, text: String, expectedRevision: String? = null): CoreValueResult<BotNotesWriteResult> =
        execWriteBotNotes(environmentId, botId, text, expectedRevision)

    suspend fun gitDeleteBranch(environmentId: String, cwd: String, branch: String, force: Boolean = false, threadId: String? = null): CoreValueResult<GitDeleteBranchOutcome> =
        execGitDeleteBranch(environmentId, cwd, branch, force, threadId)

    suspend fun gitPreparePullRequestThread(
        environmentId: String, cwd: String, reference: String,
        mode: GitPreparePullRequestThreadMode = GitPreparePullRequestThreadMode.WORKTREE, threadId: String? = null,
    ): CoreValueResult<GitPreparePullRequestThreadOutcome> = execGitPreparePullRequestThread(environmentId, cwd, reference, mode, threadId)

    suspend fun pullRequestDiffFileContents(
        environmentId: String, cwd: String, host: String, repository: String, number: Int,
        changeType: PullRequestChangeType, oldPath: String, newPath: String, commit: String? = null, threadId: String? = null,
    ): CoreValueResult<PullRequestDiffFileContentsResult> =
        execPullRequestDiffFileContents(environmentId, cwd, host, repository, number, changeType, oldPath, newPath, commit, threadId)

    suspend fun vcsRefreshUpstream(
        environmentId: String, cwd: String, threadId: String? = null, includePr: Boolean = false, includeBranchChanges: Boolean = true,
    ): CoreValueResult<GitThreadStatusSnapshot> = execVcsRefreshUpstream(environmentId, cwd, threadId, includePr, includeBranchChanges)

    suspend fun workspaceGitStatus(environmentId: String, cwd: String, threadId: String? = null): CoreValueResult<WorkspaceGitStatusResult> =
        execWorkspaceGitStatus(environmentId, cwd, threadId)

    suspend fun workspaceSearchContents(
        environmentId: String, cwd: String, query: String, limit: Int = 100,
        caseSensitive: Boolean = false, wholeWord: Boolean = false, useRegex: Boolean = false, threadId: String? = null,
    ): CoreValueResult<WorkspaceSearchContentsResult> =
        execWorkspaceSearchContents(environmentId, cwd, query, limit, caseSensitive, wholeWord, useRegex, threadId)

    suspend fun checkpointRestore(
        environmentId: String, threadId: String, checkpointId: String, dryRun: Boolean, expectedPlanHash: String? = null,
    ): CoreValueResult<CheckpointRestoreResult> = execCheckpointRestore(environmentId, threadId, checkpointId, dryRun, expectedPlanHash)

    suspend fun checkpointRedo(environmentId: String, threadId: String, redoId: String): CoreValueResult<CheckpointRestoreResult> =
        execCheckpointRedo(environmentId, threadId, redoId)

    suspend fun codexHooks(environmentId: String, request: CodexHooksRequestSpec): CoreValueResult<JSONObject> =
        execCodexHooks(environmentId, request)

    suspend fun cancelProjectClone(environmentId: String, cloneId: String): CoreValueResult<JSONObject> =
        execCancelProjectClone(environmentId, cloneId)

    suspend fun removeWorktree(
        environmentId: String, target: WorktreeRemoveTarget, force: Boolean? = null,
        deleteBranch: Boolean? = null, deleteUnsavedBranch: Boolean? = null,
    ): CoreValueResult<JSONObject> = execRemoveWorktree(environmentId, target, force, deleteBranch, deleteUnsavedBranch)

    suspend fun openMachine(environmentId: String, machineNodeId: String, machineName: String): CoreValueResult<JSONObject> =
        execOpenMachine(environmentId, machineNodeId, machineName)

    suspend fun locateThread(environmentId: String, threadId: String): CoreValueResult<ThreadLocationResult> =
        execLocateThread(environmentId, threadId)

    fun subscribeStorageCleanup(environmentId: String): AutoCloseable? = execSubscribeStorageCleanup(environmentId)

    suspend fun runStorageCleanup(environmentId: String, background: Boolean = false): CoreValueResult<JSONObject> =
        execRunStorageCleanup(environmentId, background)

    // ---- Shared RPC helpers ----

    internal fun openDirectSubscription(environmentId: String, scopeId: String, topic: String, params: JSONObject?): AutoCloseable? {
        val envId = environmentId.trim()
        if (envId.isEmpty() || runtime.resolveAttachedSocket(envId) == null) return null
        val subId = runtime.subscribeOnHostWithId(scopeId, envId, topic, params) ?: return null
        return AutoCloseable { runtime.unsubscribeOnHost(envId, subId) }
    }

    internal fun openRoutedSubscription(environmentId: String, scopeId: String, topic: String, params: JSONObject?): AutoCloseable? {
        val envId = environmentId.trim().ifEmpty { return null }
        val route = runtime.resolveRouteTarget(envId) ?: return null
        if (runtime.resolveAttachedSocket(route.transportEnvironmentId) == null) return null
        val wireParams = when {
            params == null && route.remoteMachine == null -> null
            else -> (params?.let { JSONObject(it.toString()) } ?: JSONObject()).apply {
                if (!has("machine")) route.remoteMachine?.let { (n, name) -> put("machine", JSONObject().put("nodeId", n).put("name", name)) }
            }
        }
        val subId = runtime.subscribeOnHostWithId(scopeId, route.transportEnvironmentId, topic, wireParams) ?: return null
        return AutoCloseable { runtime.unsubscribeOnHost(route.transportEnvironmentId, subId) }
    }

    internal suspend fun <T> performDirectOneHopRpc(
        environmentId: String,
        method: String,
        params: JSONObject,
        includeClientRequestId: Boolean = true,
        parse: (JSONObject) -> T,
    ): CoreValueResult<T> {
        val envId = environmentId.trim()
        if (envId.isEmpty() || runtime.resolveAttachedSocket(envId) == null) {
            return CoreValueResult.Failure("RPC '$method' requires a direct connection to this computer.", isUnavailable = true, errorCode = "not_available")
        }
        return when (val res = runtime.performCanonicalRpc(envId, method, params, if (includeClientRequestId) freshCid() else null)) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> CoreValueResult.Success(parse(runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()))
        }
    }

    /**
     * Guards `PhoneFramePolicy::LocalUiOnly` RPCs (`phone_policy.rs:784-802`) so remote non-Hub
     * fleet peers are rejected locally before hitting the wire, and a host refusal on an attached
     * phone session latches per-socket to prevent repeated rejected RPC spam.
     */
    internal suspend fun <T> performLocalUiGuardedRpc(
        environmentId: String,
        method: String,
        params: JSONObject,
        parse: (JSONObject) -> T,
    ): CoreValueResult<T> {
        val envId = environmentId.trim()
        val attached = if (envId.isEmpty()) null else runtime.resolveAttachedSocket(envId)
        val isRemotePeer = envId.isNotEmpty() && runtime.resolveRouteTarget(envId)?.remoteMachine != null
        if (envId.isEmpty() || attached == null || isRemotePeer) {
            return CoreValueResult.Failure(
                "RPC '$method' is LocalUiOnly and requires a local Hub host.",
                isUnavailable = true,
                errorCode = "local_ui_only",
            )
        }
        val sessionKey = attached.socketId to attached.attachmentEpoch
        if (localUiOnlyRefusedSocketByEnv[envId] == sessionKey) {
            return CoreValueResult.Failure(
                "RPC '$method' is LocalUiOnly on this phone session.",
                isUnavailable = true,
                errorCode = "local_ui_only",
            )
        }
        return when (val res = performDirectOneHopRpc(envId, method, params, parse = parse)) {
            is CoreValueResult.Failure -> {
                if (isLocalUiOnlyRefusal(res)) {
                    localUiOnlyRefusedSocketByEnv[envId] = sessionKey
                    CoreValueResult.Failure(
                        res.message,
                        isUnavailable = true,
                        errorCode = "local_ui_only",
                    )
                } else {
                    res
                }
            }
            is CoreValueResult.Success -> res
        }
    }

    private fun isLocalUiOnlyRefusal(failure: CoreValueResult.Failure): Boolean {
        val code = failure.errorCode?.trim()?.lowercase().orEmpty()
        if (code in LOCAL_UI_ONLY_ERROR_CODES) return true
        val msg = failure.message.lowercase()
        return msg.contains("local_ui_only") ||
            msg.contains("local ui only") ||
            msg.contains("localuionly") ||
            msg.contains("desktop-only") ||
            msg.contains("desktop only") ||
            msg.contains("not allowed on a phone") ||
            msg.contains("phone connection")
    }

    internal suspend fun <T> performRoutedJsonRpc(
        environmentId: String,
        method: String,
        params: JSONObject,
        includeClientRequestId: Boolean = true,
        parse: (JSONObject) -> T,
    ): CoreValueResult<T> = when (val res = runtime.performRoutedRpc(environmentId.trim(), method, params, if (includeClientRequestId) freshCid() else null)) {
        is CoreValueResult.Failure -> res
        is CoreValueResult.Success -> CoreValueResult.Success(parse(runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()))
    }

    private suspend fun runRoutedMemoryRpc(route: MemoryRoute, method: String, params: JSONObject): JSONObject {
        val wireParams = if (route.machineRef != null && !params.has("machine")) {
            JSONObject(params.toString()).put("machine", route.machineRef)
        } else {
            params
        }
        return when (val res = runtime.performCanonicalRpc(route.transportEnvId, method, wireParams, freshCid())) {
            is CoreValueResult.Failure -> throw MemoryClientException(res.message, code = res.errorCode ?: if (res.isUnavailable) "not_available" else null)
            is CoreValueResult.Success -> runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()
        }
    }

    // ---- GoatBotLibraryClient ----

    override suspend fun listBotNotes(environmentId: String): BotNotes {
        val botId = runtime.frames.botRoster.machines.value[environmentId]?.profiles?.values
            ?.firstOrNull { it.entry.isMain }?.entry?.id?.takeIf { it.isNotBlank() } ?: DEFAULT_MAIN_BOT_ID
        return when (val res = runtime.performCanonicalRpc(environmentId, "list_bot_notes", JSONObject().put("botId", botId), freshCid())) {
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
                val list = arr.mapObjectsIndexed { i, n ->
                    val text = n.optText("text").ifBlank { return@mapObjectsIndexed null }
                    BotNote(
                        index = n.optInt("index", i),
                        text = text,
                        date = n.optText("date").ifBlank { null },
                        replaces = n.optText("replaces").ifBlank { null },
                        replacedBy = n.optNullableInt("replacedBy"),
                    )
                }
                BotNotes(notes = list, truncated = notesObj.optBoolean("truncated", false))
            }
        }
    }

    override suspend fun listBotLibraryFiles(environmentId: String): BotLibraryListing {
        val listRead = when (val r = richContent.listArtifacts(environmentId)) {
            is HostCallResult.Success -> r.value
            is HostCallResult.Failure -> throw IllegalStateException(r.error.message ?: "Could not load GOAT Bot's files.")
        }
        val files = listRead.records.map { rec ->
            val relPath = rec.title.trim().ifBlank { rec.artifactId }
            botArtifactsByKey[environmentId to relPath] = ArtifactLookupEntry(rec.artifactId, rec.latestVersion.coerceAtLeast(1), rec.kind)
            BotLibraryFile(relPath, 0L, if (rec.updatedAtMs > 0L) rec.updatedAtMs else rec.createdAtMs)
        }
        return BotLibraryListing(files = files, truncated = !listRead.complete)
    }

    override suspend fun readBotLibraryFile(environmentId: String, relativePath: String): BotLibraryContent {
        val targetEnv = environmentId.trim()
        (botArtifactsByKey[targetEnv to relativePath] ?: botArtifactsByKey[environmentId to relativePath])?.let { entry ->
            return when (val textRes = richContent.readArtifactText(targetEnv, entry.artifactId, entry.latestVersion)) {
                is HostCallResult.Success -> BotLibraryContent(
                    mimeType = mimeTypeForArtifactKind(textRes.value.artifact.kind.ifBlank { entry.kind }, relativePath),
                    bytes = textRes.value.text.toByteArray(Charsets.UTF_8),
                )
                is HostCallResult.Failure -> throw IllegalStateException(textRes.error.message ?: "Could not read artifact '$relativePath'.")
            }
        }
        val (transportEnv, machineRef) = runtime.resolveTransportAndMachine(targetEnv.ifEmpty { null })
        val activeProjects = runtime.frames.allProjects()
            .filter { (envId, proj) -> envId == targetEnv && !proj.archived }
            .mapNotNull { (_, proj) -> proj.workspaceRoot.trim().takeIf(::isAbsolutePath) }
        val activeThreads = runtime.workspaceFlow.value.threads
            .filter { thread -> thread.environmentId == targetEnv && !thread.isArchived }
        val (absoluteRoot, remoteThreadId) = if (machineRef != null) {
            // Remote `workspace_read_file` requires a matched `(cwd, threadId)` pair from the same
            // workspace (`unary.rs:31-45`, `validate.rs:124-135`). Fail closed if no peer thread exists.
            val matchedFromProject = activeProjects.firstNotNullOfOrNull { projRoot ->
                val thread = activeThreads.firstOrNull { thread ->
                    val rawTid = HostScopedThreadId.parse(thread.id, thread.environmentId).threadId.trim()
                    rawTid.isNotEmpty() &&
                        (thread.workspaceRoot?.trim() == projRoot || thread.threadCwd?.trim() == projRoot)
                }
                thread?.let { projRoot to HostScopedThreadId.parse(it.id, it.environmentId).threadId.trim() }
            }
            val matchedFromThread = matchedFromProject ?: activeThreads.firstNotNullOfOrNull { thread ->
                val rawTid = HostScopedThreadId.parse(thread.id, thread.environmentId).threadId.trim()
                val root = absoluteThreadRoot(thread)
                if (rawTid.isNotEmpty() && root != null) root to rawTid else null
            }
            matchedFromThread
                ?: throw IllegalStateException("File '$relativePath' requires an active thread workspace on this remote host.")
        } else {
            val localRoot = activeProjects.firstOrNull()
                ?: activeThreads.firstNotNullOfOrNull(::absoluteThreadRoot)
                ?: throw IllegalStateException("File '$relativePath' is not available on this host.")
            localRoot to null
        }
        val params = JSONObject().put("cwd", absoluteRoot).put("relativePath", relativePath).apply {
            if (machineRef != null) {
                put("machine", machineRef)
                remoteThreadId?.let { put("threadId", it) }
            }
        }
        return when (val res = runtime.performCanonicalRpc(transportEnv, LiveGoatCoreClientDevSurfaces.METHOD_WORKSPACE_READ_FILE, params, freshCid())) {
            is CoreValueResult.Failure -> throw IllegalStateException(res.message)
            is CoreValueResult.Success -> {
                val root = runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()
                val fileObj = root.optJSONObject("workspaceFile") ?: root
                val contents = fileObj.optText("contents").ifEmpty { fileObj.optText("content") }
                BotLibraryContent(mimeTypeForPath(relativePath), contents.toByteArray(Charsets.UTF_8))
            }
        }
    }

    private fun absoluteThreadRoot(thread: ThreadSummary): String? =
        thread.workspaceRoot?.trim()?.takeIf(::isAbsolutePath)
            ?: thread.threadCwd?.trim()?.takeIf(::isAbsolutePath)

    private fun isAbsolutePath(path: String?): Boolean {
        val t = path?.trim().orEmpty()
        return t.isNotEmpty() && t != "." && t != "/" && (t.startsWith("/") ||
            (t.length >= 3 && t[0].isLetter() && t[1] == ':' && (t[2] == '\\' || t[2] == '/')))
    }

    private fun mimeTypeForArtifactKind(kind: String, path: String): String = when (kind.lowercase()) {
        "markdown" -> "text/markdown"; "html" -> "text/html"; "svg" -> "image/svg+xml"
        "chart_json" -> "application/json"; "mermaid", "code" -> "text/plain"
        else -> mimeTypeForPath(path)
    }

    private fun mimeTypeForPath(path: String): String = when (path.substringAfterLast('.', "").lowercase()) {
        "md", "markdown" -> "text/markdown"; "html", "htm" -> "text/html"; "svg" -> "image/svg+xml"
        "json" -> "application/json"; "png" -> "image/png"; "jpg", "jpeg" -> "image/jpeg"
        "webp" -> "image/webp"; "gif" -> "image/gif"; "pdf" -> "application/pdf"; else -> "text/plain"
    }

    companion object {
        private const val DEFAULT_MAIN_BOT_ID = "goat"
        private const val MEMORY_STATUS_AWAIT_MS: Long = 1_500L
        private const val MEMORY_STATUS_POLL_MS: Long = 25L
        private val VALID_MEMORY_SCOPES = setOf("user", "project", "thread")
        private val VALID_MEMORY_HISTORY_KINDS = setOf("extraction", "dreaming", "edit", "remove", "revert")
        private val LOCAL_UI_ONLY_ERROR_CODES = setOf("local_ui_only", "desktop_only", "permission_denied", "not_authorized", "forbidden")
    }
}
