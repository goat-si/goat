package si.goat.mobile.features.library

import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.features.prs.data.PullRequestChangeType
import si.goat.mobile.features.prs.data.PullRequestDiffFileContentsResult
import si.goat.mobile.features.settings.AppEventAttemptRecord
import si.goat.mobile.features.settings.AppEventCatalogEntry
import si.goat.mobile.features.settings.AppearanceSettingsResult
import si.goat.mobile.features.settings.BotNotesWriteResult
import si.goat.mobile.features.settings.ComputerUseAppRecord
import si.goat.mobile.features.settings.ComputerUseAppsResult
import si.goat.mobile.features.settings.ComputerUseControlStateResult
import si.goat.mobile.features.settings.ComputerUsePermissionsResult
import si.goat.mobile.features.settings.DirectoryBrowseEntry
import si.goat.mobile.features.settings.DirectoryBrowseResult
import si.goat.mobile.features.settings.ForgeProviderStatusRecord
import si.goat.mobile.features.settings.GlobalSkillEntry
import si.goat.mobile.features.settings.GlobalSkillsInventoryResult
import si.goat.mobile.features.settings.PublishRepositoryResult
import si.goat.mobile.features.settings.VcsPatchResult
import si.goat.mobile.features.settings.WebhookDeliveryRecord
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import si.goat.mobile.features.bots.BotLibraryContent
import si.goat.mobile.features.bots.BotLibraryFile
import si.goat.mobile.features.bots.BotLibraryListing
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.git.GitBranchPrInfo
import si.goat.mobile.features.git.GitChangedFile
import si.goat.mobile.features.git.GitDeleteBranchOutcome
import si.goat.mobile.features.git.GitPreparePullRequestThreadMode
import si.goat.mobile.features.git.GitPreparePullRequestThreadOutcome
import si.goat.mobile.features.git.GitThreadStatusSnapshot
import si.goat.mobile.features.bots.GoatBotLibraryClient
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.media.LiveRichContentHost
import si.goat.mobile.features.git.WorkspaceGitStatusEntry
import si.goat.mobile.features.git.WorkspaceGitStatusResult
import si.goat.mobile.features.git.WorkspaceSearchContentsResult
import si.goat.mobile.features.git.WorkspaceSearchMatch
import si.goat.mobile.features.git.WorkspaceSearchMatchRange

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

    suspend fun memorySearch(
        environmentId: String,
        query: String,
        limit: Int = 20,
        scope: String? = null,
        projectKey: String? = null,
        threadId: String? = null,
    ): JSONObject {
        val envId = requireDirectMemoryEnv(environmentId)
        val cleanQuery = query.trim()
        if (cleanQuery.isEmpty()) {
            throw MemoryClientException(message = "Search query must not be empty.", code = "invalid_request")
        }
        val cleanScope = scope?.trim()?.takeIf { it.isNotEmpty() }
        if (cleanScope != null && cleanScope !in VALID_MEMORY_SCOPES) {
            throw MemoryClientException(message = "Unsupported memory scope '$cleanScope'.", code = "invalid_request")
        }
        val params = JSONObject()
            .put("query", cleanQuery)
            .put("limit", limit.coerceIn(1, 100))
            .apply {
                cleanScope?.let { put("scope", it) }
                projectKey?.trim()?.takeIf { it.isNotEmpty() }?.let { put("projectKey", it) }
                threadId?.trim()?.takeIf { it.isNotEmpty() }?.let { put("threadId", it) }
            }
        return runDirectMemoryRpc(envId, "memory_search", params)
    }

    suspend fun memoryListHistoryRuns(
        environmentId: String,
        limit: Int = 20,
        kind: String? = null,
    ): JSONObject {
        val envId = requireDirectMemoryEnv(environmentId)
        val cleanKind = kind?.trim()?.takeIf { it.isNotEmpty() }
        if (cleanKind != null && cleanKind !in VALID_MEMORY_HISTORY_KINDS) {
            throw MemoryClientException(message = "Unsupported memory history kind '$cleanKind'.", code = "invalid_request")
        }
        val params = JSONObject()
            .put("limit", limit.coerceIn(1, 100))
            .apply {
                cleanKind?.let { put("kind", it) }
            }
        return runDirectMemoryRpc(envId, "memory_list_history_runs", params)
    }

    suspend fun memoryEffectivePrompt(
        environmentId: String,
        botId: String? = null,
    ): JSONObject {
        val envId = requireDirectMemoryEnv(environmentId)
        val params = JSONObject().apply {
            botId?.trim()?.takeIf { it.isNotEmpty() }?.let { put("botId", it) }
        }
        return runDirectMemoryRpc(envId, "memory_effective_prompt", params)
    }

    suspend fun memoryExternalSources(environmentId: String): JSONObject {
        val envId = requireDirectMemoryEnv(environmentId)
        return runDirectMemoryRpc(envId, "memory_external_sources", JSONObject())
    }

    // ---- PAR-08: Proactive, Forge/VCS, Directory Browse, Appearance & Computer Use RPCs ----

    suspend fun proactiveAction(
        environmentId: String,
        action: JSONObject,
    ): CoreValueResult<JSONObject> =
        performDirectOneHopRpc(environmentId, "proactive_action", JSONObject().put("action", action)) { it }

    suspend fun listForgeProviders(
        environmentId: String,
        cwd: String? = null,
        threadId: String? = null,
    ): CoreValueResult<List<ForgeProviderStatusRecord>> {
        val cleanTid = threadId?.trim()?.takeIf { it.isNotEmpty() }
        val params = JSONObject().apply {
            cwd?.trim()?.takeIf { it.isNotEmpty() }?.let { put("cwd", it) }
            cleanTid?.let { put("threadId", it) }
        }
        val parser: (JSONObject) -> List<ForgeProviderStatusRecord> = { root ->
            val arr = root.optJSONArray("forgeProviders") ?: JSONArray()
            buildList(arr.length()) {
                for (i in 0 until arr.length()) {
                    val obj = arr.optJSONObject(i) ?: continue
                    val kind = obj.optNonNullString("kind").trim()
                        .ifEmpty { obj.optNonNullString("provider").trim() }
                    if (kind.isEmpty()) continue
                    val auth = obj.optJSONObject("auth")
                    val authStatus = auth?.optNonNullString("status").orEmpty().lowercase()
                    val status = obj.optNonNullString("status").lowercase()
                    val configured = when {
                        auth != null -> authStatus == "authenticated" || authStatus == "ready"
                        obj.has("configured") -> obj.optBoolean("configured", false)
                        else -> status == "ready" || status == "available"
                    }
                    add(
                        ForgeProviderStatusRecord(
                            provider = kind,
                            configured = configured,
                            account = auth?.optNonNullString("account").orEmpty()
                                .ifBlank { obj.optNonNullString("account") }
                                .ifBlank { null },
                            host = auth?.optNonNullString("host").orEmpty()
                                .ifBlank { obj.optNonNullString("host") }
                                .ifBlank { null },
                        ),
                    )
                }
            }
        }
        // phone_policy.rs:70-74: ForgeProviders { machine: Some(_), thread_id: None } is LocalUiOnly.
        return if (cleanTid == null) {
            performDirectOneHopRpc(environmentId, "forge_providers", params, parser)
        } else {
            performRoutedJsonRpc(environmentId, "forge_providers", params, parse = parser)
        }
    }

    suspend fun publishRepository(
        environmentId: String,
        cwd: String,
        provider: String,
        repository: String,
        expectedAccount: String,
        visibility: String,
        remoteName: String,
        protocol: String,
        threadId: String? = null,
    ): CoreValueResult<PublishRepositoryResult> {
        val cleanCwd = cwd.trim()
        val cleanProvider = provider.trim()
        val cleanRepo = repository.trim()
        val cleanAccount = expectedAccount.trim()
        val cleanVisibility = visibility.trim().lowercase()
        val cleanRemote = remoteName.trim()
        val cleanProtocol = protocol.trim().lowercase()
        if (cleanCwd.isEmpty() || cleanProvider.isEmpty() || cleanRepo.isEmpty() || cleanAccount.isEmpty() || cleanRemote.isEmpty()) {
            return CoreValueResult.Failure("Missing required publish_repository parameters.")
        }
        if (cleanVisibility !in VALID_PUBLISH_VISIBILITIES || cleanProtocol !in VALID_PUBLISH_PROTOCOLS) {
            return CoreValueResult.Failure("Invalid visibility or protocol for publish_repository.")
        }
        val params = JSONObject()
            .put("cwd", cleanCwd)
            .put("provider", cleanProvider)
            .put("repository", cleanRepo)
            .put("expectedAccount", cleanAccount)
            .put("visibility", cleanVisibility)
            .put("remoteName", cleanRemote)
            .put("protocol", cleanProtocol)
            .apply {
                threadId?.trim()?.takeIf { it.isNotEmpty() }?.let { put("threadId", it) }
            }
        return performRoutedJsonRpc(environmentId, "publish_repository", params) { root ->
            val obj = root.optJSONObject("publishRepository") ?: root
            val repoUrl = obj.optJSONObject("repository")?.optNonNullString("url").orEmpty()
                .ifBlank { obj.optNonNullString("remoteUrl") }
                .ifBlank { obj.optNonNullString("url") }
                .ifBlank { null }
            PublishRepositoryResult(
                url = repoUrl,
                remoteName = obj.optNonNullString("remoteName").ifBlank { cleanRemote },
                raw = obj,
            )
        }
    }

    suspend fun browseDirectory(
        environmentId: String,
        partialPath: String,
        cwd: String? = null,
    ): CoreValueResult<DirectoryBrowseResult> {
        val cleanPartial = partialPath.trim()
        if (cleanPartial.isEmpty()) {
            return CoreValueResult.Failure("partialPath must not be empty.")
        }
        val params = JSONObject()
            .put("partialPath", cleanPartial)
            .apply {
                cwd?.trim()?.takeIf { it.isNotEmpty() }?.let { put("cwd", it) }
            }
        return performDirectOneHopRpc(environmentId, "browse_directory", params) { root ->
            val obj = root.optJSONObject("directoryBrowse") ?: root
            val entriesArr = obj.optJSONArray("entries") ?: JSONArray()
            val entries = buildList(entriesArr.length()) {
                for (i in 0 until entriesArr.length()) {
                    val e = entriesArr.optJSONObject(i) ?: continue
                    val fullPath = e.optNonNullString("fullPath").trim()
                        .ifEmpty { e.optNonNullString("path").trim() }
                    if (fullPath.isEmpty()) continue
                    add(
                        DirectoryBrowseEntry(
                            name = e.optNonNullString("name").ifBlank { fullPath.substringAfterLast('/') },
                            path = fullPath,
                            isGitRepo = e.optBoolean("isGitRepo", false),
                        ),
                    )
                }
            }
            DirectoryBrowseResult(
                cwd = obj.optNonNullString("parentPath")
                    .ifBlank { obj.optNonNullString("cwd") }
                    .ifBlank { cwd.orEmpty() },
                entries = entries,
            )
        }
    }

    suspend fun vcsPatch(
        environmentId: String,
        threadId: String,
        from: String,
        to: String,
        paths: List<String>,
        ignoreWhitespace: Boolean = false,
    ): CoreValueResult<VcsPatchResult> {
        val cleanTid = threadId.trim()
        val cleanFrom = from.trim()
        val cleanTo = to.trim()
        if (cleanTid.isEmpty() || cleanFrom.isEmpty() || cleanTo.isEmpty()) {
            return CoreValueResult.Failure("threadId, from, and to are required for vcs_patch.")
        }
        val params = JSONObject()
            .put("threadId", cleanTid)
            .put("from", cleanFrom)
            .put("to", cleanTo)
            .put("paths", JSONArray(paths))
            .put("ignoreWhitespace", ignoreWhitespace)
        // ClientFrame::VcsPatch omits clientRequestId (`client_frame/vcs_patch.json`).
        return performRoutedJsonRpc(environmentId, "vcs_patch", params, includeClientRequestId = false) { root ->
            val obj = root.optJSONObject("patch") ?: root
            VcsPatchResult(
                patch = obj.optNonNullString("patch"),
                truncated = obj.optBoolean("truncated", false),
            )
        }
    }

    suspend fun readAppearance(environmentId: String): CoreValueResult<AppearanceSettingsResult> =
        performDirectOneHopRpc(environmentId, "read_appearance", JSONObject()) { root ->
            val obj = root.optJSONObject("appearance") ?: root
            AppearanceSettingsResult(
                theme = obj.optNonNullString("themeId").ifBlank { obj.optNonNullString("theme").ifBlank { null } },
                colorScheme = obj.optNonNullString("themeMode").ifBlank { obj.optNonNullString("colorScheme").ifBlank { null } },
                raw = obj,
            )
        }

    suspend fun stopComputerUse(
        environmentId: String,
        reason: String? = null,
    ): CoreValueResult<ComputerUseControlStateResult> {
        val sanitizedReason = reason
            ?.filter { !it.isISOControl() }
            ?.trim()
            ?.take(MAX_COMPUTER_USE_REASON_CHARS)
            ?.takeIf { it.isNotEmpty() }
        val params = JSONObject().apply {
            sanitizedReason?.let { put("reason", it) }
        }
        return performRoutedJsonRpc(environmentId, "stop_computer_use", params) { root ->
            val obj = root.optJSONObject("computerUseState") ?: root
            ComputerUseControlStateResult(
                emergencyStopped = obj.optBoolean("emergencyStopped", true),
                reason = obj.optNonNullString("reason").ifBlank { sanitizedReason },
                stoppedAt = if (obj.has("stoppedAt") && !obj.isNull("stoppedAt")) obj.optLong("stoppedAt") else null,
            )
        }
    }

    suspend fun computerUsePermissions(environmentId: String): CoreValueResult<ComputerUsePermissionsResult> =
        performDirectOneHopRpc(environmentId, "computer_use_permissions", JSONObject()) { root ->
            val obj = root.optJSONObject("computerUsePermissions") ?: root
            ComputerUsePermissionsResult(
                platform = obj.optNonNullString("platform"),
                state = obj.optNonNullString("state"),
                accessibility = obj.optNonNullString("accessibility").ifBlank { null },
                screenRecording = obj.optNonNullString("screenRecording").ifBlank { null },
                nextStep = obj.optNonNullString("nextStep").ifBlank { null },
                checkedAt = if (obj.has("checkedAt") && !obj.isNull("checkedAt")) obj.optLong("checkedAt") else null,
            )
        }

    // ---- PAR-11: Live Subscriptions (PR, PR Refreshes, VCS Branch, Workspace, Fleet Usage, Project Clones) ----

    fun subscribePullRequest(
        environmentId: String,
        cwd: String,
        host: String,
        repository: String,
        number: Int,
        threadId: String? = null,
    ): AutoCloseable? {
        val cleanCwd = cwd.trim()
        val cleanRepo = repository.trim()
        if (cleanCwd.isEmpty() || cleanRepo.isEmpty() || number <= 0) return null
        val params = JSONObject()
            .put("cwd", cleanCwd)
            .put(
                "pullRequest",
                JSONObject()
                    .put("host", host.trim().ifEmpty { "github.com" })
                    .put("repository", cleanRepo)
                    .put("number", number),
            )
            .apply {
                threadId?.trim()?.takeIf { it.isNotEmpty() }?.let { put("threadId", it) }
            }
        return openRoutedSubscription(
            environmentId = environmentId,
            scopeId = "pr:${environmentId.trim()}:$cleanRepo#$number",
            topic = "subscribe_pull_request",
            params = params,
        )
    }

    fun subscribePullRequestRefreshes(environmentId: String): AutoCloseable? =
        openDirectSubscription(
            environmentId = environmentId,
            scopeId = "pr-refreshes:${environmentId.trim()}",
            topic = "subscribe_pull_request_refreshes",
            params = null,
        )

    fun subscribeVcsBranch(
        environmentId: String,
        cwd: String,
        threadId: String? = null,
    ): AutoCloseable? {
        val cleanCwd = cwd.trim()
        if (cleanCwd.isEmpty()) return null
        val params = JSONObject()
            .put("cwd", cleanCwd)
            .apply {
                threadId?.trim()?.takeIf { it.isNotEmpty() }?.let { put("threadId", it) }
            }
        return openRoutedSubscription(
            environmentId = environmentId,
            scopeId = "vcs-branch:${environmentId.trim()}:${stableScopeHash(cleanCwd)}",
            topic = "subscribe_vcs_branch",
            params = params,
        )
    }

    fun subscribeWorkspace(
        environmentId: String,
        cwd: String,
        directories: List<String>,
        threadId: String? = null,
    ): AutoCloseable? {
        val cleanCwd = cwd.trim()
        if (cleanCwd.isEmpty()) return null
        val params = JSONObject()
            .put("cwd", cleanCwd)
            .put("directories", JSONArray(directories))
            .apply {
                threadId?.trim()?.takeIf { it.isNotEmpty() }?.let { put("threadId", it) }
            }
        return openRoutedSubscription(
            environmentId = environmentId,
            scopeId = "workspace:${environmentId.trim()}:${stableScopeHash(cleanCwd)}",
            topic = "subscribe_workspace",
            params = params,
        )
    }

    fun subscribeFleetUsage(environmentId: String): AutoCloseable? =
        openDirectSubscription(
            environmentId = environmentId,
            scopeId = "fleet-usage:${environmentId.trim()}",
            topic = "subscribe_fleet_usage",
            params = null,
        )

    fun subscribeProjectClones(environmentId: String): AutoCloseable? =
        openDirectSubscription(
            environmentId = environmentId,
            scopeId = "project-clones:${environmentId.trim()}",
            topic = "subscribe_project_clones",
            params = null,
        )

    // ---- PAR-12: Secondary Settings RPCs (Webhooks, App Events, Computer Use, Skills, Bot Notes) ----

    suspend fun listWebhookDeliveries(
        environmentId: String,
        scheduledTaskId: String,
        deliveryId: String? = null,
    ): CoreValueResult<List<WebhookDeliveryRecord>> {
        val taskId = scheduledTaskId.trim()
        if (taskId.isEmpty()) return CoreValueResult.Failure("scheduledTaskId is required.")
        val params = JSONObject()
            .put("scheduledTaskId", taskId)
            .apply {
                deliveryId?.trim()?.takeIf { it.isNotEmpty() }?.let { put("deliveryId", it) }
            }
        return performDirectOneHopRpc(environmentId, "list_webhook_deliveries", params) { root ->
            val arr = root.optJSONArray("webhookDeliveries") ?: JSONArray()
            buildList(arr.length()) {
                for (i in 0 until arr.length()) {
                    val obj = arr.optJSONObject(i) ?: continue
                    val id = obj.optNonNullString("id").trim()
                        .ifEmpty { obj.optNonNullString("deliveryId").trim() }
                    if (id.isEmpty()) continue
                    add(
                        WebhookDeliveryRecord(
                            deliveryId = id,
                            status = obj.optNonNullString("outcome")
                                .ifBlank { obj.optNonNullString("status") }
                                .ifBlank { "unknown" },
                            receivedAt = obj.optNonNullString("receivedAt").ifBlank { null },
                            error = obj.optNonNullString("error").ifBlank { null },
                            payloadPreview = obj.optNonNullString("body")
                                .ifBlank { obj.optNonNullString("payloadPreview") }
                                .ifBlank { null },
                        ),
                    )
                }
            }
        }
    }

    suspend fun replayWebhookDelivery(
        environmentId: String,
        scheduledTaskId: String,
        deliveryId: String,
    ): CoreValueResult<String> {
        val taskId = scheduledTaskId.trim()
        val delId = deliveryId.trim()
        if (taskId.isEmpty() || delId.isEmpty()) {
            return CoreValueResult.Failure("scheduledTaskId and deliveryId are required.")
        }
        val params = JSONObject().put("scheduledTaskId", taskId).put("deliveryId", delId)
        return performDirectOneHopRpc(environmentId, "replay_webhook_delivery", params) { root ->
            root.optNonNullString("webhookDeliveryId").ifBlank { delId }
        }
    }

    suspend fun testWebhookTask(
        environmentId: String,
        scheduledTaskId: String,
        body: String? = null,
    ): CoreValueResult<String> {
        val taskId = scheduledTaskId.trim()
        if (taskId.isEmpty()) return CoreValueResult.Failure("scheduledTaskId is required.")
        val params = JSONObject()
            .put("scheduledTaskId", taskId)
            .apply {
                body?.let { put("body", it) }
            }
        return performDirectOneHopRpc(environmentId, "test_webhook_task", params) { root ->
            root.optNonNullString("webhookDeliveryId")
                .ifBlank { root.optJSONObject("scheduledTaskRun")?.optNonNullString("runId").orEmpty() }
                .ifBlank { taskId }
        }
    }

    suspend fun listAppEventCatalog(environmentId: String): CoreValueResult<List<AppEventCatalogEntry>> =
        performDirectOneHopRpc(environmentId, "list_app_event_catalog", JSONObject()) { root ->
            val arr = root.optJSONArray("appEventCatalog") ?: JSONArray()
            buildList(arr.length()) {
                for (i in 0 until arr.length()) {
                    val obj = arr.optJSONObject(i) ?: continue
                    val id = obj.optNonNullString("connectionId").trim()
                        .ifEmpty { obj.optNonNullString("id").trim() }
                    if (id.isEmpty()) continue
                    add(
                        AppEventCatalogEntry(
                            id = id,
                            label = obj.optNonNullString("label").ifBlank { id },
                            description = obj.optNonNullString("unavailableReason")
                                .ifBlank { obj.optNonNullString("description") }
                                .ifBlank { null },
                        ),
                    )
                }
            }
        }

    suspend fun listAppEventAttempts(
        environmentId: String,
        scheduledTaskId: String,
    ): CoreValueResult<List<AppEventAttemptRecord>> {
        val taskId = scheduledTaskId.trim()
        if (taskId.isEmpty()) return CoreValueResult.Failure("scheduledTaskId is required.")
        val params = JSONObject().put("scheduledTaskId", taskId)
        return performDirectOneHopRpc(environmentId, "list_app_event_attempts", params) { root ->
            val arr = root.optJSONArray("appEventAttempts") ?: JSONArray()
            buildList(arr.length()) {
                for (i in 0 until arr.length()) {
                    val obj = arr.optJSONObject(i) ?: continue
                    val id = obj.optNonNullString("id").trim()
                        .ifEmpty { obj.optNonNullString("attemptId").trim() }
                    if (id.isEmpty()) continue
                    val outcome = obj.optNonNullString("outcome").ifBlank { obj.optNonNullString("status") }.ifBlank { null }
                    val matched = if (outcome != null) {
                        outcome.equals("started", ignoreCase = true) || outcome.equals("joined", ignoreCase = true)
                    } else {
                        obj.optBoolean("matched", false)
                    }
                    add(
                        AppEventAttemptRecord(
                            attemptId = id,
                            matched = matched,
                            status = outcome,
                            createdAt = obj.optNonNullString("receivedAt")
                                .ifBlank { obj.optNonNullString("createdAt") }
                                .ifBlank { null },
                        ),
                    )
                }
            }
        }
    }

    suspend fun testAppEventTask(
        environmentId: String,
        scheduledTaskId: String,
        text: String? = null,
    ): CoreValueResult<AppEventAttemptRecord> {
        val taskId = scheduledTaskId.trim()
        if (taskId.isEmpty()) return CoreValueResult.Failure("scheduledTaskId is required.")
        val params = JSONObject()
            .put("scheduledTaskId", taskId)
            .apply {
                text?.let { put("text", it) }
            }
        return performDirectOneHopRpc(environmentId, "test_app_event_task", params) { root ->
            val obj = root.optJSONObject("appEventAttempt") ?: root
            val outcome = obj.optNonNullString("outcome").ifBlank { obj.optNonNullString("status") }.ifBlank { null }
            val matched = if (outcome != null) {
                outcome.equals("started", ignoreCase = true) || outcome.equals("joined", ignoreCase = true)
            } else {
                obj.optBoolean("matched", false)
            }
            AppEventAttemptRecord(
                attemptId = obj.optNonNullString("id")
                    .ifBlank { obj.optNonNullString("attemptId") }
                    .ifBlank { taskId },
                matched = matched,
                status = outcome,
                createdAt = obj.optNonNullString("receivedAt")
                    .ifBlank { obj.optNonNullString("createdAt") }
                    .ifBlank { null },
            )
        }
    }

    suspend fun listComputerUseApps(
        environmentId: String,
        threadId: String,
    ): CoreValueResult<ComputerUseAppsResult> {
        val cleanTid = threadId.trim()
        if (cleanTid.isEmpty()) return CoreValueResult.Failure("threadId is required.")
        val params = JSONObject().put("threadId", cleanTid)
        return performDirectOneHopRpc(environmentId, "list_computer_use_apps", params) { root ->
            parseComputerUseApps(root, cleanTid)
        }
    }

    /** Strictly 1-hop (`phone_policy.rs:750`: never pivots via hub `machine`). */
    suspend fun resumeComputerUse(environmentId: String): CoreValueResult<ComputerUseControlStateResult> =
        performDirectOneHopRpc(environmentId, "resume_computer_use", JSONObject()) { root ->
            val obj = root.optJSONObject("computerUseState") ?: root
            ComputerUseControlStateResult(
                emergencyStopped = obj.optBoolean("emergencyStopped", false),
                reason = obj.optNonNullString("reason").ifBlank { null },
                stoppedAt = if (obj.has("stoppedAt") && !obj.isNull("stoppedAt")) obj.optLong("stoppedAt") else null,
            )
        }

    suspend fun revokeComputerUseApp(
        environmentId: String,
        threadId: String,
        app: String,
    ): CoreValueResult<ComputerUseAppsResult> {
        val cleanTid = threadId.trim()
        val cleanApp = app.trim()
        if (cleanTid.isEmpty() || cleanApp.isEmpty()) {
            return CoreValueResult.Failure("threadId and app are required.")
        }
        val params = JSONObject().put("threadId", cleanTid).put("app", cleanApp)
        return performDirectOneHopRpc(environmentId, "revoke_computer_use_app", params) { root ->
            parseComputerUseApps(root, cleanTid)
        }
    }

    suspend fun rescanGlobalSkills(
        environmentId: String,
        threadId: String? = null,
        cwd: String? = null,
        includeBuiltIn: Boolean? = null,
    ): CoreValueResult<GlobalSkillsInventoryResult> {
        val cleanTid = threadId?.trim()?.takeIf { it.isNotEmpty() }
        val isRemotePeer = runtime.resolveRouteTarget(environmentId)?.remoteMachine != null
        val params = JSONObject().apply {
            cleanTid?.let { put("threadId", it) }
            // client_frame_providers_bots.rs:107: never combine remote `machine` with local `cwd`.
            if (!isRemotePeer) {
                cwd?.trim()?.takeIf { it.isNotEmpty() }?.let { put("cwd", it) }
            }
            includeBuiltIn?.let { put("includeBuiltIn", it) }
        }
        val parser: (JSONObject) -> GlobalSkillsInventoryResult = { root ->
            val container = root.optJSONObject("globalSkills") ?: root
            val arr = container.optJSONArray("skills") ?: JSONArray()
            val skills = buildList(arr.length()) {
                for (i in 0 until arr.length()) {
                    val obj = arr.optJSONObject(i) ?: continue
                    val name = obj.optNonNullString("name").trim()
                    if (name.isEmpty()) continue
                    val scopeStr = obj.optNonNullString("scope").trim()
                    add(
                        GlobalSkillEntry(
                            name = name,
                            description = obj.optNonNullString("description").ifBlank { null },
                            path = obj.optNonNullString("path").ifBlank { null },
                            builtIn = scopeStr.equals("builtin", ignoreCase = true) || obj.optBoolean("builtIn", false),
                        ),
                    )
                }
            }
            GlobalSkillsInventoryResult(skills = skills)
        }
        // phone_policy.rs:465: rescan_global_skills with machine: Some(_) and thread_id: None is LocalUiOnly.
        return if (cleanTid == null) {
            performDirectOneHopRpc(environmentId, "rescan_global_skills", params, parser)
        } else {
            performRoutedJsonRpc(environmentId, "rescan_global_skills", params, parse = parser)
        }
    }

    suspend fun writeBotNotes(
        environmentId: String,
        botId: String,
        text: String,
        expectedRevision: String? = null,
    ): CoreValueResult<BotNotesWriteResult> {
        val cleanBot = botId.trim()
        if (cleanBot.isEmpty()) return CoreValueResult.Failure("botId is required.")
        val params = JSONObject()
            .put("botId", cleanBot)
            .put("text", text)
            .apply {
                expectedRevision?.trim()?.takeIf { it.isNotEmpty() }?.let { put("expectedRevision", it) }
            }
        return performDirectOneHopRpc(environmentId, "write_bot_notes", params) { root ->
            val obj = root.optJSONObject("notes") ?: root
            val arr = obj.optJSONArray("notes")
            BotNotesWriteResult(
                revision = obj.optNonNullString("revision").ifBlank { null },
                noteCount = arr?.length() ?: 0,
                truncated = obj.optBoolean("truncated", false),
            )
        }
    }

    // ---- PAR-13: Git Branch Delete, PR Prep, PR Diff File Contents, VCS Refresh Upstream, Workspace Git Status & Search ----

    suspend fun gitDeleteBranch(
        environmentId: String,
        cwd: String,
        branch: String,
        force: Boolean = false,
        threadId: String? = null,
    ): CoreValueResult<GitDeleteBranchOutcome> {
        val cleanCwd = cwd.trim()
        val cleanBranch = branch.trim()
        if (cleanCwd.isEmpty() || cleanBranch.isEmpty()) {
            return CoreValueResult.Failure("cwd and branch are required for git_delete_branch.")
        }
        val params = JSONObject()
            .put("cwd", cleanCwd)
            .put("branch", cleanBranch)
            .put("force", force)
            .apply {
                threadId?.trim()?.takeIf { it.isNotEmpty() }?.let { put("threadId", it) }
            }
        return performRoutedJsonRpc(environmentId, "git_delete_branch", params) { root ->
            val obj = root.optJSONObject("gitDeleteBranch") ?: root
            GitDeleteBranchOutcome(
                branch = obj.optNonNullString("branch").ifBlank { cleanBranch },
                deleted = obj.optBoolean("deleted", true),
            )
        }
    }

    suspend fun gitPreparePullRequestThread(
        environmentId: String,
        cwd: String,
        reference: String,
        mode: GitPreparePullRequestThreadMode = GitPreparePullRequestThreadMode.WORKTREE,
        threadId: String? = null,
    ): CoreValueResult<GitPreparePullRequestThreadOutcome> {
        val cleanCwd = cwd.trim()
        val cleanRef = reference.trim()
        if (cleanCwd.isEmpty() || cleanRef.isEmpty()) {
            return CoreValueResult.Failure("cwd and reference are required for git_prepare_pull_request_thread.")
        }
        val params = JSONObject()
            .put("cwd", cleanCwd)
            .put("reference", cleanRef)
            .put("mode", mode.wireValue)
            .apply {
                threadId?.trim()?.takeIf { it.isNotEmpty() }?.let { put("threadId", it) }
            }
        return performRoutedJsonRpc(environmentId, "git_prepare_pull_request_thread", params) { root ->
            val obj = root.optJSONObject("gitPreparePullRequestThread") ?: root
            val parsedMode = if (obj.optNonNullString("mode").equals("local", ignoreCase = true)) {
                GitPreparePullRequestThreadMode.LOCAL
            } else {
                mode
            }
            GitPreparePullRequestThreadOutcome(
                branch = obj.optNonNullString("branch").ifBlank { "pr/$cleanRef" },
                worktreePath = obj.optNonNullString("worktreePath").ifBlank { null },
                mode = parsedMode,
                cwd = obj.optNonNullString("cwd").ifBlank { cleanCwd },
            )
        }
    }

    suspend fun pullRequestDiffFileContents(
        environmentId: String,
        cwd: String,
        host: String,
        repository: String,
        number: Int,
        changeType: PullRequestChangeType,
        oldPath: String,
        newPath: String,
        commit: String? = null,
        threadId: String? = null,
    ): CoreValueResult<PullRequestDiffFileContentsResult> {
        val cleanCwd = cwd.trim()
        val cleanRepo = repository.trim()
        if (cleanCwd.isEmpty() || cleanRepo.isEmpty() || number <= 0 || oldPath.isBlank() || newPath.isBlank()) {
            return CoreValueResult.Failure("Valid cwd, repository, PR number, oldPath, and newPath are required.")
        }
        val params = JSONObject()
            .put("cwd", cleanCwd)
            .put(
                "pullRequest",
                JSONObject()
                    .put("host", host.trim().ifEmpty { "github.com" })
                    .put("repository", cleanRepo)
                    .put("number", number),
            )
            .put("changeType", changeType.wireValue)
            .put("oldPath", oldPath)
            .put("newPath", newPath)
            .apply {
                commit?.trim()?.takeIf { it.isNotEmpty() }?.let { put("commit", it) }
                threadId?.trim()?.takeIf { it.isNotEmpty() }?.let { put("threadId", it) }
            }
        return performRoutedJsonRpc(environmentId, "pull_request_diff_file_contents", params) { root ->
            val obj = root.optJSONObject("pullRequestDiffFileContents") ?: root
            val oldVal = when {
                obj.has("oldContents") && !obj.isNull("oldContents") -> obj.optString("oldContents")
                obj.has("oldContent") && !obj.isNull("oldContent") -> obj.optString("oldContent")
                else -> null
            }
            val newVal = when {
                obj.has("newContents") && !obj.isNull("newContents") -> obj.optString("newContents")
                obj.has("newContent") && !obj.isNull("newContent") -> obj.optString("newContent")
                else -> null
            }
            PullRequestDiffFileContentsResult(
                oldContent = oldVal,
                newContent = newVal,
                truncated = obj.optBoolean("truncated", false),
                binary = obj.optBoolean("binary", false),
            )
        }
    }

    suspend fun vcsRefreshUpstream(
        environmentId: String,
        cwd: String,
        threadId: String? = null,
        includePr: Boolean = false,
        includeBranchChanges: Boolean = true,
    ): CoreValueResult<GitThreadStatusSnapshot> {
        val cleanCwd = cwd.trim()
        if (cleanCwd.isEmpty()) return CoreValueResult.Failure("cwd is required for vcs_refresh_upstream.")
        val params = JSONObject()
            .put("cwd", cleanCwd)
            .put("includePr", includePr)
            .put("includeBranchChanges", includeBranchChanges)
            .apply {
                threadId?.trim()?.takeIf { it.isNotEmpty() }?.let { put("threadId", it) }
            }
        return performRoutedJsonRpc(environmentId, "vcs_refresh_upstream", params) { root ->
            parseFullGitStatusObject(root.optJSONObject("gitStatus") ?: root.optJSONObject("status") ?: root, cleanCwd)
        }
    }

    private fun parseFullGitStatusObject(obj: JSONObject, fallbackCwd: String): GitThreadStatusSnapshot {
        val wt = obj.optJSONObject("workingTree")
        val filesArr = wt?.optJSONArray("files") ?: obj.optJSONArray("files") ?: JSONArray()
        val files = buildList(filesArr.length()) {
            for (i in 0 until filesArr.length()) {
                val f = filesArr.optJSONObject(i) ?: continue
                val path = f.optNonNullString("path").ifBlank { continue }
                add(GitChangedFile(path, f.optInt("insertions", 0), f.optInt("deletions", 0)))
            }
        }
        val prObj = obj.optJSONObject("pr")
        val pr = prObj?.let {
            val number = it.optInt("number", 0)
            if (number > 0) {
                GitBranchPrInfo(
                    number = number,
                    state = it.optNonNullString("state").ifBlank { "open" },
                    url = it.optNonNullString("url").ifBlank { null },
                )
            } else {
                null
            }
        }
        val branch = obj.optNonNullString("refName").ifBlank { obj.optNonNullString("branch").ifBlank { null } }
        val scp = obj.optJSONObject("sourceControlProvider")
        val repoHost = obj.optNonNullString("repositoryHost").ifBlank {
            scp?.optNonNullString("host").orEmpty().ifBlank { null }
        }
        val repoName = obj.optNonNullString("repositoryName").ifBlank {
            scp?.optNonNullString("repository").orEmpty().ifBlank { null }
        }
        val aheadOfDefault = if (obj.has("aheadOfDefaultCount") && !obj.isNull("aheadOfDefaultCount")) {
            obj.optInt("aheadOfDefaultCount")
        } else {
            null
        }
        return GitThreadStatusSnapshot(
            isRepo = obj.optBoolean("isRepo", true),
            refName = branch,
            threadBranch = obj.optNonNullString("threadBranch").ifBlank { branch },
            isDefaultRef = obj.optBoolean("isDefaultRef", false),
            hasPrimaryRemote = obj.optBoolean("hasPrimaryRemote", false),
            hasUpstream = obj.optBoolean("hasUpstream", false),
            aheadCount = obj.optInt("aheadCount", 0),
            behindCount = obj.optInt("behindCount", 0),
            aheadOfDefaultCount = aheadOfDefault,
            hasWorkingTreeChanges = obj.optBoolean("hasWorkingTreeChanges", files.isNotEmpty()),
            workingTreeFiles = files,
            pr = pr,
            cwd = obj.optNonNullString("cwd").ifBlank { fallbackCwd },
            worktreePath = obj.optNonNullString("worktreePath").ifBlank { null },
            repositoryHost = repoHost,
            repositoryName = repoName,
        )
    }

    suspend fun workspaceGitStatus(
        environmentId: String,
        cwd: String,
        threadId: String? = null,
    ): CoreValueResult<WorkspaceGitStatusResult> {
        val cleanCwd = cwd.trim()
        if (cleanCwd.isEmpty()) return CoreValueResult.Failure("cwd is required for workspace_git_status.")
        val params = JSONObject()
            .put("cwd", cleanCwd)
            .apply {
                threadId?.trim()?.takeIf { it.isNotEmpty() }?.let { put("threadId", it) }
            }
        return performRoutedJsonRpc(environmentId, "workspace_git_status", params) { root ->
            val obj = root.optJSONObject("workspaceGitStatus") ?: root
            val arr = obj.optJSONArray("entries") ?: JSONArray()
            val entries = buildList(arr.length()) {
                for (i in 0 until arr.length()) {
                    val e = arr.optJSONObject(i) ?: continue
                    val path = e.optNonNullString("path").trim()
                    if (path.isEmpty()) continue
                    add(WorkspaceGitStatusEntry(path = path, status = e.optNonNullString("status").ifBlank { "modified" }))
                }
            }
            WorkspaceGitStatusResult(entries = entries, truncated = obj.optBoolean("truncated", false))
        }
    }

    suspend fun workspaceSearchContents(
        environmentId: String,
        cwd: String,
        query: String,
        limit: Int = 100,
        caseSensitive: Boolean = false,
        wholeWord: Boolean = false,
        useRegex: Boolean = false,
        threadId: String? = null,
    ): CoreValueResult<WorkspaceSearchContentsResult> {
        val cleanCwd = cwd.trim()
        // project_search.rs:106: preserve intentional whitespace in query; cap at 256 UTF-16 code units.
        if (cleanCwd.isEmpty() || query.isEmpty() || query.length > MAX_WORKSPACE_SEARCH_QUERY_CHARS) {
            return CoreValueResult.Failure("Valid cwd and non-empty query (<= 256 chars) are required for workspace_search_contents.")
        }
        val input = JSONObject()
            .put("cwd", cleanCwd)
            .put("query", query)
            .put("limit", limit.coerceIn(1, 500))
            .put("caseSensitive", caseSensitive)
            .put("wholeWord", wholeWord)
            .put("useRegex", useRegex)
        val params = JSONObject()
            .put("input", input)
            .apply {
                threadId?.trim()?.takeIf { it.isNotEmpty() }?.let { put("threadId", it) }
            }
        return performRoutedJsonRpc(environmentId, "workspace_search_contents", params) { root ->
            val obj = root.optJSONObject("workspaceSearchContents") ?: root
            val arr = obj.optJSONArray("matches") ?: JSONArray()
            val matches = buildList(arr.length()) {
                for (i in 0 until arr.length()) {
                    val m = arr.optJSONObject(i) ?: continue
                    val path = m.optNonNullString("path").trim()
                    if (path.isEmpty()) continue
                    val rangesArr = m.optJSONArray("matchRanges") ?: JSONArray()
                    val ranges = buildList(rangesArr.length()) {
                        for (j in 0 until rangesArr.length()) {
                            val r = rangesArr.optJSONObject(j) ?: continue
                            add(WorkspaceSearchMatchRange(start = r.optInt("start", 0), end = r.optInt("end", 0)))
                        }
                    }
                    add(
                        WorkspaceSearchMatch(
                            path = path,
                            lineNumber = m.optInt("lineNumber", 1),
                            lineContent = m.optNonNullString("lineContent"),
                            matchRanges = ranges,
                        ),
                    )
                }
            }
            WorkspaceSearchContentsResult(
                matches = matches,
                truncated = obj.optBoolean("truncated", false),
                regexFallbackError = obj.optNonNullString("regexFallbackError").ifBlank { null },
            )
        }
    }

    private fun parseComputerUseApps(root: JSONObject, fallbackThreadId: String): ComputerUseAppsResult {
        val container = root.optJSONObject("computerUseApps") ?: root
        val arr = container.optJSONArray("apps") ?: JSONArray()
        val apps = buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val obj = arr.optJSONObject(i) ?: continue
                val app = obj.optNonNullString("app").trim()
                if (app.isEmpty()) continue
                add(ComputerUseAppRecord(app = app, bundleId = obj.optNonNullString("bundleId").ifBlank { null }))
            }
        }
        return ComputerUseAppsResult(
            threadId = container.optNonNullString("threadId").ifBlank { fallbackThreadId },
            apps = apps,
        )
    }

    private fun openDirectSubscription(
        environmentId: String,
        scopeId: String,
        topic: String,
        params: JSONObject?,
    ): AutoCloseable? {
        val envId = environmentId.trim()
        if (envId.isEmpty() || runtime.resolveAttachedSocket(envId) == null) return null
        val subId = runtime.subscribeOnHostWithId(scopeId, envId, topic, params) ?: return null
        return AutoCloseable { runtime.unsubscribeOnHost(envId, subId) }
    }

    private fun openRoutedSubscription(
        environmentId: String,
        scopeId: String,
        topic: String,
        params: JSONObject,
    ): AutoCloseable? {
        val envId = environmentId.trim()
        if (envId.isEmpty()) return null
        val route = runtime.resolveRouteTarget(envId) ?: return null
        val transportEnv = route.transportEnvironmentId
        if (runtime.resolveAttachedSocket(transportEnv) == null) return null
        val wireParams = JSONObject(params.toString()).apply {
            if (!has("machine")) {
                route.remoteMachine?.let { (nodeId, name) ->
                    put("machine", JSONObject().put("nodeId", nodeId).put("name", name))
                }
            }
        }
        val subId = runtime.subscribeOnHostWithId(scopeId, transportEnv, topic, wireParams) ?: return null
        return AutoCloseable { runtime.unsubscribeOnHost(transportEnv, subId) }
    }

    private suspend fun <T> performDirectOneHopRpc(
        environmentId: String,
        method: String,
        params: JSONObject,
        parse: (JSONObject) -> T,
    ): CoreValueResult<T> {
        val envId = environmentId.trim()
        if (envId.isEmpty() || runtime.resolveAttachedSocket(envId) == null) {
            return CoreValueResult.Failure(
                message = "RPC '$method' requires a direct connection to this computer.",
                isUnavailable = true,
                errorCode = "not_available",
            )
        }
        return when (val res = runtime.performCanonicalRpc(envId, method, params, freshCid())) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> CoreValueResult.Success(
                parse(runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()),
            )
        }
    }

    private suspend fun <T> performRoutedJsonRpc(
        environmentId: String,
        method: String,
        params: JSONObject,
        includeClientRequestId: Boolean = true,
        parse: (JSONObject) -> T,
    ): CoreValueResult<T> {
        val cid = if (includeClientRequestId) freshCid() else null
        return when (val res = runtime.performRoutedRpc(environmentId.trim(), method, params, cid)) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> CoreValueResult.Success(
                parse(runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()),
            )
        }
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

    private fun stableScopeHash(raw: String): String =
        java.security.MessageDigest.getInstance("SHA-256")
            .digest(raw.toByteArray(Charsets.UTF_8))
            .take(8)
            .joinToString("") { "%02x".format(it) }

    companion object {
        // GOAT 2 names the host's main bot "goat" (packages/client-runtime/src/goat2/botMethods.ts:1278).
        private const val DEFAULT_MAIN_BOT_ID = "goat"
        private const val MEMORY_STATUS_AWAIT_MS: Long = 1_500L
        private const val MEMORY_STATUS_POLL_MS: Long = 25L
        private const val MAX_COMPUTER_USE_REASON_CHARS: Int = 512
        private const val MAX_WORKSPACE_SEARCH_QUERY_CHARS: Int = 256
        private val VALID_MEMORY_SCOPES = setOf("user", "project", "thread")
        private val VALID_MEMORY_HISTORY_KINDS = setOf("extraction", "dreaming", "edit", "remove", "revert")
        private val VALID_PUBLISH_VISIBILITIES = setOf("private", "public")
        private val VALID_PUBLISH_PROTOCOLS = setOf("auto", "ssh", "https")
    }
}
