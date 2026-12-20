package si.goat.mobile.features.devtools

import org.json.JSONObject
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevParsers.parseDiffFileDetail
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevParsers.parseDiffSnapshot
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevParsers.parseFilePreview
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevParsers.parseFileSearchMatches
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevParsers.parseFilesSnapshot
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevParsers.parsePrDetail
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevParsers.parsePrSnapshot
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevParsers.parsePrSummary
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevParsers.parseReviewComments
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevParsers.parseTerminalSession
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevParsers.parseTerminalSnapshot
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevParsers.parseVcsCommits
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.threads.ThreadsTerminalSummary
import si.goat.mobile.core.models.WorkspaceSnapshot

/**
 * M4-A Developer Surface RPC bridge for [LiveGoatCoreClient].
 *
 * Conforms strictly to `packages/contracts-rs/schema/ClientFrame.schema.json` including closed
 * `additionalProperties = false` frames, required `clientRequestId`, canonical `DiffScope`
 * (`uncommitted`/`staged`/`branch`/`turn`/`commit`), issued `(from, to)` commit OIDs for
 * `vcs_diff_file_contents`, resolved workspace roots with fleet `machine` routing, `cols`/`rows`,
 * `PullRequestRef`, and fire-and-forget `terminal_input` chunked to 65,536 UTF-16 units.
 */
internal class LiveGoatCoreClientDevSurfaces(
    private val performRpc: suspend (
        environmentId: String?,
        method: String,
        params: JSONObject,
        clientRequestId: String?,
    ) -> CoreValueResult<String>,
    private val subscribeTopic: (
        scopeId: String,
        environmentId: String?,
        topic: String,
        params: JSONObject?,
    ) -> Boolean,
    private val sendFireAndForget: (
        environmentId: String?,
        frame: JSONObject,
    ) -> Boolean,
    private val terminalState: LiveTerminalFrameState,
    private val terminalsStore: LiveThreadsTerminalsStore? = null,
    private val runtime: LiveGoatCoreClientRuntime? = null,
    private val subscribeTopicWithId: ((
        scopeId: String,
        environmentId: String?,
        topic: String,
        params: JSONObject?,
    ) -> String?)? = null,
    private val unsubscribeTopic: ((
        environmentId: String?,
        subId: String,
    ) -> Unit)? = null,
) {
    private data class DiffRangeKey(
        val environmentId: String,
        val threadId: String,
        val scope: DiffScope,
        val runId: String?,
        val commitSha: String?,
    )

    private data class IssuedDiffRange(
        val from: String,
        val to: String,
        val filesByPath: Map<String, DiffFileSummaryItem>,
    )

    private data class ActiveTerminalSub(
        val environmentId: String?,
        val subId: String,
    )

    private val issuedDiffRanges = ConcurrentHashMap<DiffRangeKey, IssuedDiffRange>()
    private val localReviewedFiles = ConcurrentHashMap<String, Boolean>()
    private val localReviewComments = ConcurrentHashMap<String, MutableList<PrReviewCommentItem>>()
    private val activeTerminalSubs = ConcurrentHashMap<String, ActiveTerminalSub>()

    private fun freshCid(): String = "crq-${UUID.randomUUID()}"

    private fun resolveRoute(
        targetEnvironmentId: String?,
        machineId: String? = null,
    ): Pair<String?, JSONObject?> {
        val rt = runtime ?: return targetEnvironmentId?.ifBlank { null } to null
        return rt.resolveTransportAndMachine(
            targetEnvironmentId = targetEnvironmentId?.ifBlank { null },
            remoteMachineNodeId = machineId?.ifBlank { null },
        )
    }

    private fun resolveWorkspaceCwd(
        targetEnvironmentId: String?,
        rawThreadId: String?,
        projectId: String? = null,
        explicitCwd: String? = null,
    ): String {
        val cleanedExplicit = explicitCwd?.trim().orEmpty()
        if (cleanedExplicit.isNotEmpty() && cleanedExplicit != ".") {
            return cleanedExplicit
        }
        val rt = runtime ?: return DEFAULT_WORKSPACE_CWD
        val envId = targetEnvironmentId?.trim().orEmpty().ifEmpty { rt.activeEnvironmentId.orEmpty() }
        if (!rawThreadId.isNullOrBlank()) {
            val scoped = if (envId.isNotEmpty()) HostScopedThreadId.format(envId, rawThreadId) else rawThreadId
            val thread = rt.workspaceFlow.value.threads.firstOrNull { row ->
                row.id == scoped ||
                    (row.environmentId == envId && HostScopedThreadId.parse(row.id, row.environmentId).threadId == rawThreadId) ||
                    (envId.isEmpty() && HostScopedThreadId.parse(row.id, row.environmentId).threadId == rawThreadId)
            }
            thread?.threadCwd?.trim()?.takeIf { it.isNotEmpty() && it != "." }?.let { return it }
            thread?.workspaceRoot?.trim()?.takeIf { it.isNotEmpty() && it != "." }?.let { return it }
        }
        val projects = rt.frames.allNewTaskProjects()
        if (!projectId.isNullOrBlank()) {
            val match = projects.firstOrNull { proj ->
                proj.id == projectId && (envId.isEmpty() || proj.environmentId == envId)
            }
            match?.workspaceRoot?.trim()?.takeIf { it.isNotEmpty() && it != "." }?.let { return it }
        }
        if (envId.isNotEmpty()) {
            val envProjects = projects.filter { it.environmentId == envId && it.workspaceRoot.isNotBlank() }
            if (envProjects.size == 1) {
                return envProjects.first().workspaceRoot.trim()
            }
        }
        return DEFAULT_WORKSPACE_CWD
    }

    private fun wireDiffScope(scope: DiffScope): String = when (scope) {
        DiffScope.WORKING_TREE -> "uncommitted"
        DiffScope.STAGED -> "staged"
        DiffScope.BRANCH_BASE -> "branch"
        DiffScope.TURN -> "turn"
        DiffScope.COMMIT -> "commit"
    }

    private fun reviewedStorageKey(envId: String, rawTid: String, scope: DiffScope, path: String): String =
        "$envId::$rawTid::${scope.name}::$path"

    private fun commentStorageKey(envId: String, rawTid: String, path: String): String =
        "$envId::$rawTid::$path"

    private fun reviewedOverridesFor(envId: String, rawTid: String, scope: DiffScope): Map<String, Boolean> {
        val prefix = "$envId::$rawTid::${scope.name}::"
        val out = LinkedHashMap<String, Boolean>()
        for ((k, v) in localReviewedFiles) {
            if (k.startsWith(prefix)) {
                out[k.removePrefix(prefix)] = v
            }
        }
        return out
    }

    // ---- Diff Viewer ----

    suspend fun loadVcsCommits(
        threadId: String?,
        runId: String? = null,
    ): CoreValueResult<List<DiffCommitItem>> {
        val parsed = threadId?.let { HostScopedThreadId.parse(it) }
        val rawTid = parsed?.threadId?.takeIf { it.isNotEmpty() }
            ?: return CoreValueResult.Failure("Thread ID is required for vcs_commits.")
        val targetEnv = parsed.environmentId.ifBlank { null }
        val (transportEnv, machineRef) = resolveRoute(targetEnv)
        val params = JSONObject().apply {
            put("threadId", rawTid)
            runId?.trim()?.takeIf { it.isNotEmpty() }?.let { put("runId", it) }
            machineRef?.let { put("machine", it) }
        }
        return mapRpc(transportEnv, METHOD_VCS_COMMITS, params, cid = null) { raw ->
            parseVcsCommits(raw)
        }
    }

    suspend fun loadDiffSnapshot(
        threadId: String?,
        scope: DiffScope,
        runId: String? = null,
        commitSha: String? = null,
    ): CoreValueResult<DiffSnapshot> {
        val parsed = threadId?.let { HostScopedThreadId.parse(it) }
        val rawTid = parsed?.threadId?.takeIf { it.isNotEmpty() }
            ?: return CoreValueResult.Failure("Thread ID is required for vcs_diff.")
        val targetEnv = parsed.environmentId.ifBlank { null }
        val (transportEnv, machineRef) = resolveRoute(targetEnv)

        var effectiveCommitSha = commitSha?.trim()?.takeIf { isValidCommitSha(it) }
        if (scope == DiffScope.COMMIT && effectiveCommitSha == null) {
            when (val commitsRes = loadVcsCommits(threadId, runId)) {
                is CoreValueResult.Failure -> return commitsRes
                is CoreValueResult.Success -> {
                    effectiveCommitSha = commitsRes.value.firstOrNull { isValidCommitSha(it.sha) }?.sha
                    if (effectiveCommitSha == null) {
                        return CoreValueResult.Success(
                            DiffSnapshot(
                                scope = DiffScope.COMMIT,
                                revision = 1L,
                                totalFiles = 0,
                                reviewedFiles = 0,
                                totalAdditions = 0,
                                totalDeletions = 0,
                                files = emptyList(),
                                message = "No commits available to inspect.",
                            ),
                        )
                    }
                }
            }
        }

        val params = JSONObject().apply {
            put("threadId", rawTid)
            put("scope", wireDiffScope(scope))
            if (scope == DiffScope.TURN && !runId.isNullOrBlank()) put("runId", runId.trim())
            if (scope == DiffScope.COMMIT && effectiveCommitSha != null) put("commitSha", effectiveCommitSha)
            machineRef?.let { put("machine", it) }
        }
        val envKey = targetEnv.orEmpty()
        return mapRpc(transportEnv, METHOD_VCS_DIFF, params, cid = null) { raw ->
            val snapshot = parseDiffSnapshot(
                rawJson = raw,
                scope = scope,
                reviewedOverrides = reviewedOverridesFor(envKey, rawTid, scope),
                requestedCommitSha = effectiveCommitSha,
            )
            if (!snapshot.fromCommit.isNullOrBlank() && !snapshot.toCommit.isNullOrBlank()) {
                val range = IssuedDiffRange(
                    from = snapshot.fromCommit,
                    to = snapshot.toCommit,
                    filesByPath = snapshot.files.associateBy { it.path },
                )
                issuedDiffRanges[DiffRangeKey(envKey, rawTid, scope, runId, effectiveCommitSha)] = range
                if (snapshot.activeRunId != null && snapshot.activeRunId != runId) {
                    issuedDiffRanges[DiffRangeKey(envKey, rawTid, scope, snapshot.activeRunId, effectiveCommitSha)] = range
                }
                if (runId != null || effectiveCommitSha != null) {
                    issuedDiffRanges[DiffRangeKey(envKey, rawTid, scope, null, null)] = range
                }
            }
            snapshot
        }
    }

    suspend fun loadDiffFile(
        threadId: String?,
        scope: DiffScope,
        path: String,
        runId: String? = null,
        commitSha: String? = null,
    ): CoreValueResult<DiffFileDetail> {
        val parsed = threadId?.let { HostScopedThreadId.parse(it) }
        val rawTid = parsed?.threadId?.takeIf { it.isNotEmpty() }
            ?: return CoreValueResult.Failure("Thread ID is required for vcs_diff_file_contents.")
        val targetEnv = parsed.environmentId.ifBlank { null }
        val envKey = targetEnv.orEmpty()
        val key = DiffRangeKey(envKey, rawTid, scope, runId, commitSha)

        suspend fun resolveRange(forceRefresh: Boolean): CoreValueResult<IssuedDiffRange> {
            if (!forceRefresh) {
                issuedDiffRanges[key]?.let { return CoreValueResult.Success(it) }
            }
            return when (val snapRes = loadDiffSnapshot(threadId, scope, runId, commitSha)) {
                is CoreValueResult.Failure -> snapRes
                is CoreValueResult.Success -> {
                    val snap = snapRes.value
                    val from = snap.fromCommit?.takeIf { it.isNotBlank() }
                    val to = snap.toCommit?.takeIf { it.isNotBlank() }
                    if (from == null || to == null) {
                        CoreValueResult.Failure(
                            snap.message ?: "Diff commit range is unavailable for this comparison.",
                        )
                    } else {
                        CoreValueResult.Success(
                            IssuedDiffRange(from, to, snap.files.associateBy { it.path }),
                        )
                    }
                }
            }
        }

        suspend fun fetchContents(range: IssuedDiffRange): CoreValueResult<DiffFileDetail> {
            val fileMeta = range.filesByPath[path]
            if (fileMeta?.isBinary == true) {
                return CoreValueResult.Success(
                    DiffFileDetail(summary = fileMeta, hunks = emptyList()),
                )
            }
            val oldPath = fileMeta?.oldPath?.takeIf { it.isNotBlank() } ?: path
            val changeType = fileMeta?.resolvedWireChangeType ?: "change"
            val (transportEnv, machineRef) = resolveRoute(targetEnv)
            val params = JSONObject().apply {
                put("threadId", rawTid)
                put("from", range.from)
                put("to", range.to)
                put("oldPath", oldPath)
                put("newPath", path)
                put("changeType", changeType)
                machineRef?.let { put("machine", it) }
            }
            return mapRpc(transportEnv, METHOD_VCS_DIFF_FILE_CONTENTS, params, cid = null) { raw ->
                parseDiffFileDetail(
                    rawJson = raw,
                    path = path,
                    oldPath = oldPath.takeIf { it != path },
                    wireChangeType = changeType,
                )
            }
        }

        val initialRange = when (val r = resolveRange(forceRefresh = false)) {
            is CoreValueResult.Failure -> return r
            is CoreValueResult.Success -> r.value
        }
        val firstAttempt = fetchContents(initialRange)
        if (firstAttempt is CoreValueResult.Failure && shouldReissueDiffRange(firstAttempt)) {
            val freshRange = when (val r = resolveRange(forceRefresh = true)) {
                is CoreValueResult.Failure -> return r
                is CoreValueResult.Success -> r.value
            }
            return fetchContents(freshRange)
        }
        return firstAttempt
    }

    private fun shouldReissueDiffRange(failure: CoreValueResult.Failure): Boolean {
        val msg = failure.message.lowercase()
        val code = failure.errorCode?.lowercase().orEmpty()
        return msg.contains("ask vcs_diff first") || code == "bad_frame"
    }

    suspend fun toggleDiffFileReviewed(threadId: String?, scope: DiffScope, path: String): CoreValueResult<Boolean> {
        val parsed = threadId?.let { HostScopedThreadId.parse(it) }
        val targetEnv = parsed?.environmentId?.ifBlank { null }
        val rawTid = parsed?.threadId.orEmpty()
        val storageKey = reviewedStorageKey(targetEnv.orEmpty(), rawTid, scope, path)
        val cachedFileReviewed = issuedDiffRanges[DiffRangeKey(targetEnv.orEmpty(), rawTid, scope, null, null)]
            ?.filesByPath?.get(path)?.reviewed
        val currentReviewed = localReviewedFiles[storageKey] ?: cachedFileReviewed ?: false
        val nextReviewed = !currentReviewed

        val prRef = parsePullRequestRef(rawTid)
        if (prRef == null) {
            localReviewedFiles[storageKey] = nextReviewed
            return CoreValueResult.Success(nextReviewed)
        }
        val (transportEnv, machineRef) = resolveRoute(targetEnv)
        val cwd = resolveWorkspaceCwd(targetEnv, rawTid)
        val params = JSONObject().apply {
            put("cwd", cwd)
            put("pullRequest", prRef)
            put(
                "input",
                JSONObject().apply {
                    put("path", path)
                    put("viewed", nextReviewed)
                },
            )
            // Omit threadId when rawTid was parsed as a PR ref ("owner/repo#N"): Rust host's
            // require_local_thread_for_command rejects non-thread IDs with thread_not_found.
            machineRef?.let { put("machine", it) }
        }
        return mapRpc(transportEnv, METHOD_PR_SET_FILE_VIEWED, params, cid = freshCid()) { raw ->
            val confirmed = runCatching { JSONObject(raw).optBoolean("viewed", nextReviewed) }.getOrDefault(nextReviewed)
            localReviewedFiles[storageKey] = confirmed
            confirmed
        }
    }

    fun recordLocalReviewComment(threadId: String?, comment: PrReviewCommentItem) {
        val parsed = threadId?.let { HostScopedThreadId.parse(it) }
        val key = commentStorageKey(parsed?.environmentId.orEmpty(), parsed?.threadId.orEmpty(), comment.path.orEmpty())
        val list = localReviewComments.computeIfAbsent(key) { java.util.Collections.synchronizedList(mutableListOf()) }
        synchronized(list) {
            if (list.none { it.commentId == comment.commentId }) {
                list.add(comment)
            }
        }
    }

    suspend fun loadDiffReviewComments(threadId: String?, path: String): CoreValueResult<List<PrReviewCommentItem>> {
        val parsed = threadId?.let { HostScopedThreadId.parse(it) }
        val targetEnv = parsed?.environmentId?.ifBlank { null }
        val rawTid = parsed?.threadId.orEmpty()
        val localList = localReviewComments[commentStorageKey(targetEnv.orEmpty(), rawTid, path)]
            ?.let { list -> synchronized(list) { list.toList() } }
            .orEmpty()
        val prRef = parsePullRequestRef(rawTid)
            ?: return CoreValueResult.Success(localList)
        val (transportEnv, machineRef) = resolveRoute(targetEnv)
        val cwd = resolveWorkspaceCwd(targetEnv, rawTid)
        val params = JSONObject().apply {
            put("cwd", cwd)
            put("pullRequest", prRef)
            put("includeDetail", true)
            // Omit threadId when rawTid was parsed as a PR ref ("owner/repo#N"): Rust host's
            // require_local_thread_for_command rejects non-thread IDs with thread_not_found.
            machineRef?.let { put("machine", it) }
        }
        return mapRpc(transportEnv, METHOD_PR_GET, params, cid = freshCid()) { raw ->
            val remote = parseReviewComments(raw, path)
            val seen = remote.mapTo(HashSet()) { it.commentId }
            remote + localList.filter { it.commentId !in seen }
        }
    }

    // ---- Files Browser ----

    suspend fun loadFilesSnapshot(
        threadId: String?,
        dirPath: String,
        environmentId: String? = null,
        projectId: String? = null,
        explicitCwd: String? = null,
        machineId: String? = null,
    ): CoreValueResult<FilesSnapshot> {
        val parsed = threadId?.let { HostScopedThreadId.parse(it) }
        val targetEnv = environmentId?.takeIf { it.isNotBlank() } ?: parsed?.environmentId?.ifBlank { null }
        val rawTid = parsed?.threadId?.takeIf { it.isNotEmpty() }
        val (transportEnv, machineRef) = resolveRoute(targetEnv, machineId)
        val cwd = resolveWorkspaceCwd(targetEnv, rawTid, projectId = projectId, explicitCwd = explicitCwd)
        val params = JSONObject().apply {
            put("cwd", cwd)
            put("directoryPath", normalizeWorkspaceDirectoryPath(dirPath))
            rawTid?.let { put("threadId", it) }
            machineRef?.let { put("machine", it) }
        }
        return mapRpc(transportEnv, METHOD_WORKSPACE_LIST_ENTRIES, params, cid = freshCid()) {
            parseFilesSnapshot(it)
        }
    }

    suspend fun loadFilePreview(
        threadId: String?,
        path: String,
        startLine: Int,
        endLine: Int,
        environmentId: String? = null,
        projectId: String? = null,
        explicitCwd: String? = null,
        machineId: String? = null,
    ): CoreValueResult<FilePreviewResult> {
        val parsed = threadId?.let { HostScopedThreadId.parse(it) }
        val targetEnv = environmentId?.takeIf { it.isNotBlank() } ?: parsed?.environmentId?.ifBlank { null }
        val rawTid = parsed?.threadId?.takeIf { it.isNotEmpty() }
        val (transportEnv, machineRef) = resolveRoute(targetEnv, machineId)
        val cwd = resolveWorkspaceCwd(targetEnv, rawTid, projectId = projectId, explicitCwd = explicitCwd)
        val params = JSONObject().apply {
            put("cwd", cwd)
            put("relativePath", path.trimStart('/'))
            rawTid?.let { put("threadId", it) }
            machineRef?.let { put("machine", it) }
        }
        return mapRpc(transportEnv, METHOD_WORKSPACE_READ_FILE, params, cid = freshCid()) {
            parseFilePreview(it, path, startLine, endLine)
        }
    }

    suspend fun searchFiles(
        threadId: String?,
        query: String,
        limit: Int,
        environmentId: String? = null,
        projectId: String? = null,
        explicitCwd: String? = null,
        machineId: String? = null,
    ): CoreValueResult<List<FileSearchMatchItem>> {
        val parsed = threadId?.let { HostScopedThreadId.parse(it) }
        val targetEnv = environmentId?.takeIf { it.isNotBlank() } ?: parsed?.environmentId?.ifBlank { null }
        val rawTid = parsed?.threadId?.takeIf { it.isNotEmpty() }
        val (transportEnv, machineRef) = resolveRoute(targetEnv, machineId)
        val cwd = resolveWorkspaceCwd(targetEnv, rawTid, projectId = projectId, explicitCwd = explicitCwd)
        val params = JSONObject().apply {
            put(
                "input",
                JSONObject().apply {
                    put("cwd", cwd)
                    put("query", query.trim().take(256))
                    put("limit", limit.coerceIn(1, 200))
                },
            )
            rawTid?.let { put("threadId", it) }
            machineRef?.let { put("machine", it) }
        }
        return mapRpc(transportEnv, METHOD_WORKSPACE_SEARCH_ENTRIES, params, cid = freshCid()) {
            parseFileSearchMatches(it)
        }
    }

    suspend fun createWorkspaceDirectory(
        threadId: String?,
        relativePath: String,
        environmentId: String? = null,
        projectId: String? = null,
        explicitCwd: String? = null,
        machineId: String? = null,
    ): CoreValueResult<String> {
        val cleanedPath = normalizeWorkspaceDirectoryPath(relativePath)
        if (cleanedPath.isEmpty()) {
            return CoreValueResult.Failure("Folder path cannot be empty.")
        }
        val parsed = threadId?.let { HostScopedThreadId.parse(it) }
        val targetEnv = environmentId?.takeIf { it.isNotBlank() } ?: parsed?.environmentId?.ifBlank { null }
        val rawTid = parsed?.threadId?.takeIf { it.isNotEmpty() }
        val (transportEnv, machineRef) = resolveRoute(targetEnv, machineId)
        val cwd = resolveWorkspaceCwd(targetEnv, rawTid, projectId = projectId, explicitCwd = explicitCwd)
        if (rawTid != null) {
            val params = JSONObject().apply {
                put("cwd", cwd)
                put("threadId", rawTid)
                put("relativePath", cleanedPath)
                machineRef?.let { put("machine", it) }
            }
            return mapRpc(transportEnv, METHOD_WORKSPACE_CREATE_DIRECTORY, params, cid = freshCid()) { raw ->
                val created = runCatching {
                    JSONObject(raw).optJSONObject("workspaceDirectoryCreated")?.optString("relativePath")
                }.getOrNull()
                created?.takeIf { it.isNotBlank() } ?: cleanedPath
            }
        }
        val lastSlash = cleanedPath.lastIndexOf('/')
        val parentPath = if (lastSlash >= 0) {
            "${cwd.trimEnd('/')}/${cleanedPath.substring(0, lastSlash)}"
        } else {
            cwd
        }
        val leafName = if (lastSlash >= 0) cleanedPath.substring(lastSlash + 1) else cleanedPath
        val params = JSONObject().apply {
            put("parentPath", parentPath)
            put("name", leafName)
            machineRef?.let { put("machine", it) }
        }
        return mapRpc(transportEnv, METHOD_CREATE_DIRECTORY, params, cid = freshCid()) { cleanedPath }
    }

    // ---- Terminal ----

    suspend fun loadTerminalSnapshot(threadId: String?): CoreValueResult<TerminalSnapshot> {
        val parsed = threadId?.let { HostScopedThreadId.parse(it) }
        val rawTid = parsed?.threadId?.takeIf { it.isNotEmpty() }
            ?: return CoreValueResult.Failure("Thread ID is required for terminal_list.")
        val targetEnv = parsed.environmentId.ifBlank { null }
        val (transportEnv, machineRef) = resolveRoute(targetEnv)
        val params = JSONObject().apply {
            put("threadId", rawTid)
            machineRef?.let { put("machine", it) }
        }
        return mapRpc(transportEnv, METHOD_TERMINAL_LIST, params, cid = freshCid()) { raw ->
            val snapshot = parseTerminalSnapshot(raw)
            val normalized = snapshot.sessions.map { session ->
                session.copy(
                    environmentId = session.environmentId.ifBlank { targetEnv.orEmpty() },
                    threadId = session.threadId.ifBlank { rawTid },
                )
            }
            terminalState.seedSessions(targetEnv.orEmpty(), normalized)
            val merged = normalized.map { terminalState.getSession(it.sessionId) ?: it }
            terminalsStore?.recordListedForThread(targetEnv.orEmpty(), rawTid, merged)
            snapshot.copy(
                activeSessionId = snapshot.activeSessionId ?: merged.firstOrNull()?.sessionId,
                sessions = merged,
            )
        }
    }

    suspend fun loadThreadsTerminals(
        workspace: WorkspaceSnapshot,
        connectedEnvironments: List<String>,
    ): CoreValueResult<List<ThreadsTerminalSummary>> {
        val byKey = LinkedHashMap<Pair<String, String>, ThreadsTerminalSummary>()
        for (live in terminalState.liveThreadsTerminalSummaries()) {
            byKey[live.environmentId to live.sessionId] = live
        }
        if (connectedEnvironments.isEmpty()) {
            return CoreValueResult.Success(byKey.values.toList())
        }
        val candidateThreads = workspace.threads
            .filter { it.environmentId in connectedEnvironments }
            .sortedByDescending { it.canOpenTerminal }
            .take(MAX_THREADS_TERMINAL_QUERIES)
        for (thread in candidateThreads) {
            val parsed = HostScopedThreadId.parse(thread.id, thread.environmentId)
            val rawTid = parsed.threadId.ifBlank { continue }
            val envId = parsed.environmentId.ifBlank { thread.environmentId }
            val (transportEnv, machineRef) = resolveRoute(envId)
            val params = JSONObject().put("threadId", rawTid).apply {
                machineRef?.let { put("machine", it) }
            }
            val res = performRpc(
                transportEnv,
                METHOD_TERMINAL_LIST,
                params,
                freshCid(),
            )
            if (res is CoreValueResult.Success) {
                val parsedEntries = parseThreadsTerminalEntries(res.value, envId, rawTid)
                for (entry in parsedEntries) {
                    val liveExisting = byKey[envId to entry.sessionId]
                    byKey[envId to entry.sessionId] = if (liveExisting != null) {
                        entry.copy(
                            status = liveExisting.status,
                            needsYou = entry.needsYou || liveExisting.needsYou,
                            programState = liveExisting.programState ?: entry.programState,
                            programStateTitle = liveExisting.programStateTitle ?: entry.programStateTitle,
                            programStateMessage = liveExisting.programStateMessage ?: entry.programStateMessage,
                            hasRunningSubprocess = liveExisting.hasRunningSubprocess || entry.hasRunningSubprocess,
                        )
                    } else {
                        entry
                    }
                }
            }
        }
        return CoreValueResult.Success(byKey.values.toList())
    }

    private fun unsubscribeTerminalSubscription(sessionId: String) {
        val existing = activeTerminalSubs.remove(sessionId) ?: return
        val unsub = unsubscribeTopic
        if (unsub != null) {
            unsub(existing.environmentId, existing.subId)
        } else {
            runtime?.unsubscribeOnHost(existing.environmentId, existing.subId)
        }
    }

    private fun subscribeTerminalSessionOnHost(
        sessionId: String,
        targetEnv: String?,
        rawThreadId: String?,
        cols: Int,
        rows: Int,
    ): Boolean {
        unsubscribeTerminalSubscription(sessionId)
        val (transportEnv, machineRef) = resolveRoute(targetEnv)
        val params = JSONObject().apply {
            put("terminalId", sessionId)
            put("cols", cols.coerceIn(20, 500))
            put("rows", rows.coerceIn(5, 200))
            put("resizeNotifications", true)
            rawThreadId?.takeIf { it.isNotBlank() }?.let { put("threadId", it) }
            machineRef?.let { put("machine", it) }
        }
        val scopeId = "terminal:$sessionId"
        val withId = subscribeTopicWithId
        val subId = when {
            withId != null -> withId(scopeId, transportEnv, TOPIC_SUBSCRIBE_TERMINAL, params)
            runtime != null -> runtime.subscribeOnHostWithId(scopeId, transportEnv, TOPIC_SUBSCRIBE_TERMINAL, params)
            else -> if (subscribeTopic(scopeId, transportEnv, TOPIC_SUBSCRIBE_TERMINAL, params)) scopeId else null
        } ?: return false
        activeTerminalSubs[sessionId] = ActiveTerminalSub(transportEnv, subId)
        return true
    }

    suspend fun selectTerminalSession(
        sessionId: String,
        fallbackEnvironmentId: String? = null,
        fallbackThreadId: String? = null,
    ): CoreValueResult<TerminalSnapshot> {
        val existing = terminalState.getSession(sessionId)
        val targetEnv = existing?.environmentId?.ifBlank { null } ?: fallbackEnvironmentId?.ifBlank { null }
        val rawTid = existing?.threadId?.ifBlank { null }
            ?: fallbackThreadId?.let { HostScopedThreadId.parse(it).threadId }?.ifBlank { null }
        val cols = existing?.dimensions?.cols ?: DEFAULT_TERMINAL_COLS
        val rows = existing?.dimensions?.rows ?: DEFAULT_TERMINAL_ROWS
        // Release any other active terminal subscription belonging to the same thread so switching tabs does not leak.
        for (otherId in activeTerminalSubs.keys.toList()) {
            if (otherId != sessionId) {
                val otherSession = terminalState.getSession(otherId)
                val sameThread = rawTid == null || otherSession == null ||
                    otherSession.threadId.isBlank() || otherSession.threadId == rawTid
                if (sameThread) {
                    unsubscribeTerminalSubscription(otherId)
                }
            }
        }
        val subscribed = subscribeTerminalSessionOnHost(
            sessionId = sessionId,
            targetEnv = targetEnv,
            rawThreadId = rawTid,
            cols = cols,
            rows = rows,
        )
        if (!subscribed) {
            return CoreValueResult.Failure("Host is not connected.", isUnavailable = true)
        }
        return CoreValueResult.Success(
            terminalState.snapshotForThread(targetEnv, rawTid, preferredActiveId = sessionId),
        )
    }

    suspend fun createTerminalSession(
        threadId: String?,
        cwd: String?,
        title: String?,
    ): CoreValueResult<TerminalSessionItem> {
        val parsed = threadId?.let { HostScopedThreadId.parse(it) }
        val rawTid = parsed?.threadId?.takeIf { it.isNotEmpty() }
            ?: return CoreValueResult.Failure("Thread ID is required for terminal_open.")
        val targetEnv = parsed.environmentId.ifBlank { null }
        val (transportEnv, machineRef) = resolveRoute(targetEnv)
        val params = JSONObject().apply {
            put("threadId", rawTid)
            put("cols", DEFAULT_TERMINAL_COLS)
            put("rows", DEFAULT_TERMINAL_ROWS)
            if (!cwd.isNullOrBlank()) put("cwd", cwd)
            machineRef?.let { put("machine", it) }
        }
        return mapRpc(transportEnv, METHOD_TERMINAL_OPEN, params, cid = freshCid()) { raw ->
            val created = parseTerminalSession(raw, cwd ?: "~", title ?: "Shell").let { item ->
                item.copy(
                    environmentId = item.environmentId.ifBlank { targetEnv.orEmpty() },
                    threadId = item.threadId.ifBlank { rawTid },
                )
            }
            terminalState.seedSession(targetEnv.orEmpty(), created).also { seeded ->
                terminalsStore?.recordOpened(targetEnv.orEmpty(), rawTid, seeded)
            }
        }
    }

    suspend fun sendTerminalInput(sessionId: String, input: String): CoreValueResult<TerminalSessionItem> {
        // ClientFrame::TerminalInput is fire-and-forget (no reqId/response on goat2-host-ws) and
        // capped at TERMINAL_INPUT_MAX_UTF16 (65,536) UTF-16 code units per frame.
        val existing = terminalState.getSession(sessionId)
        val targetEnv = existing?.environmentId?.ifBlank { null }
        val (transportEnv, machineRef) = resolveRoute(targetEnv)
        val chunks = chunkTerminalInputUtf16(input)
        for (chunk in chunks) {
            if (chunk.isEmpty()) continue
            val frame = JSONObject().apply {
                put("type", METHOD_TERMINAL_INPUT)
                put("terminalId", sessionId)
                put("data", chunk)
                existing?.threadId?.takeIf { it.isNotBlank() }?.let { put("threadId", it) }
                machineRef?.let { put("machine", it) }
            }
            val sent = sendFireAndForget(transportEnv, frame)
            if (!sent) {
                return CoreValueResult.Failure("Host is not connected.", isUnavailable = true)
            }
        }
        val preserved = existing ?: TerminalSessionItem(
            sessionId = sessionId,
            environmentId = targetEnv.orEmpty(),
            threadId = "",
            cwd = "~",
            status = TerminalStatus.RUNNING,
            metadata = TerminalMetadata(title = sessionId, scrollbackLines = 0),
        )
        return CoreValueResult.Success(preserved)
    }

    suspend fun resizeTerminalSession(
        sessionId: String,
        cols: Int,
        rows: Int,
        threadId: String? = null,
    ): CoreValueResult<TerminalDimensions> {
        val clampedCols = cols.coerceIn(20, 500)
        val clampedRows = rows.coerceIn(5, 200)
        val existing = terminalState.getSession(sessionId)
        val parsed = threadId?.let { HostScopedThreadId.parse(it) }
        val targetEnv = existing?.environmentId?.ifBlank { null } ?: parsed?.environmentId?.ifBlank { null }
        val rawTid = existing?.threadId?.ifBlank { null } ?: parsed?.threadId?.ifBlank { null }
        val (transportEnv, machineRef) = resolveRoute(targetEnv)
        val frame = JSONObject().apply {
            put("type", METHOD_TERMINAL_RESIZE)
            put("terminalId", sessionId)
            put("cols", clampedCols)
            put("rows", clampedRows)
            rawTid?.let { put("threadId", it) }
            machineRef?.let { put("machine", it) }
        }
        val sent = sendFireAndForget(transportEnv, frame)
        if (!sent) {
            return CoreValueResult.Failure("Host is not connected.", isUnavailable = true)
        }
        terminalState.updateDimensions(sessionId, clampedCols, clampedRows)
        return CoreValueResult.Success(TerminalDimensions(cols = clampedCols, rows = clampedRows))
    }

    suspend fun clearTerminalScrollback(sessionId: String): CoreValueResult<TerminalSessionItem> {
        val existing = terminalState.getSession(sessionId)
        val targetEnv = existing?.environmentId?.ifBlank { null }
        val (transportEnv, machineRef) = resolveRoute(targetEnv)
        val params = JSONObject().apply {
            put("terminalId", sessionId)
            existing?.threadId?.takeIf { it.isNotBlank() }?.let { put("threadId", it) }
            machineRef?.let { put("machine", it) }
        }
        return mapRpc(transportEnv, METHOD_TERMINAL_CLEAR, params, cid = freshCid()) { raw ->
            terminalState.clearScrollback(sessionId)
                ?: parseTerminalSession(raw, existing?.cwd ?: "~", existing?.metadata?.title ?: sessionId)
        }
    }

    suspend fun reconnectTerminalSession(sessionId: String): CoreValueResult<TerminalSessionItem> {
        val existing = terminalState.getSession(sessionId)
        val targetEnv = existing?.environmentId?.ifBlank { null }
        val (transportEnv, machineRef) = resolveRoute(targetEnv)
        val cols = existing?.dimensions?.cols ?: DEFAULT_TERMINAL_COLS
        val rows = existing?.dimensions?.rows ?: DEFAULT_TERMINAL_ROWS
        val params = JSONObject().apply {
            put("terminalId", sessionId)
            put("cols", cols)
            put("rows", rows)
            existing?.threadId?.takeIf { it.isNotBlank() }?.let { put("threadId", it) }
            machineRef?.let { put("machine", it) }
        }
        return mapRpc(transportEnv, METHOD_TERMINAL_RESTART, params, cid = freshCid()) { raw ->
            unsubscribeTerminalSubscription(sessionId)
            val restarted = parseTerminalSession(raw, existing?.cwd ?: "~", existing?.metadata?.title ?: sessionId)
            val seeded = restarted.copy(
                environmentId = restarted.environmentId.ifBlank { targetEnv.orEmpty() },
                threadId = restarted.threadId.ifBlank { existing?.threadId.orEmpty() },
                dimensions = existing?.dimensions ?: restarted.dimensions,
                reconnectGeneration = (existing?.reconnectGeneration ?: 1L) + 1L,
            )
            if (seeded.sessionId != sessionId) {
                terminalState.removeSession(sessionId)
                terminalsStore?.recordClosed(targetEnv, sessionId)
            }
            val stored = terminalState.seedSession(targetEnv.orEmpty(), seeded).also { item ->
                terminalsStore?.recordOpened(item.environmentId, item.threadId, item)
            }
            // Do not auto-subscribe here (matching createTerminalSession): TerminalViewModel.observeLiveSession
            // owns the single subscribeLiveViewTopicWithId / unsubscribeLiveViewTopic lifecycle so
            // reconnect never double-subscribes or duplicates PTY output.
            stored
        }
    }

    suspend fun closeTerminalSession(sessionId: String): CoreValueResult<TerminalSnapshot> {
        val existing = terminalState.getSession(sessionId)
        val targetEnv = existing?.environmentId?.ifBlank { null }
        val (transportEnv, machineRef) = resolveRoute(targetEnv)
        val params = JSONObject().apply {
            put("terminalId", sessionId)
            existing?.threadId?.takeIf { it.isNotBlank() }?.let { put("threadId", it) }
            machineRef?.let { put("machine", it) }
        }
        return mapRpc(transportEnv, METHOD_TERMINAL_CLOSE, params, cid = freshCid()) {
            unsubscribeTerminalSubscription(sessionId)
            terminalState.removeSession(sessionId)
            terminalsStore?.recordClosed(targetEnv, sessionId)
            terminalState.snapshotForThread(targetEnv, existing?.threadId)
        }
    }

    private fun parseThreadsTerminalEntries(
        rawJson: String,
        environmentId: String,
        fallbackThreadId: String,
    ): List<ThreadsTerminalSummary> {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return emptyList()
        val arr = root.optJSONArray("terminals") ?: root.optJSONArray("sessions") ?: return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val t = arr.optJSONObject(i) ?: continue
                val sid = t.optString("terminalId", t.optString("id", "")).trim()
                if (sid.isEmpty()) continue
                val status = when (t.optString("status", "running").lowercase()) {
                    "starting" -> TerminalStatus.STARTING
                    "reconnecting" -> TerminalStatus.RECONNECTING
                    "exited" -> TerminalStatus.EXITED
                    "closed" -> TerminalStatus.CLOSED
                    "error", "disconnected" -> TerminalStatus.ERROR
                    else -> TerminalStatus.RUNNING
                }
                val psObj = t.optJSONObject("programState")
                val psState = psObj?.optString("state", psObj.optString("kind", ""))?.trim()?.ifEmpty { null }
                    ?: t.optString("programState", "").trim().ifEmpty { null }
                val psTitle = psObj?.optString("title", "")?.trim()?.ifEmpty { null }
                    ?: t.optString("programStateTitle", "").trim().ifEmpty { null }
                val psMessage = psObj?.optString("message", "")?.trim()?.ifEmpty { null }
                    ?: t.optString("programStateMessage", "").trim().ifEmpty { null }
                val needsYou = t.optBoolean("needsYou", psObj?.optBoolean("needsYou", false) == true) ||
                    psState == "blocked" || psState == "waiting_for_input"
                val hasSub = t.optBoolean(
                    "hasRunningSubprocess",
                    psObj?.optBoolean("hasRunningSubprocess", status == TerminalStatus.RUNNING) == true,
                )
                add(
                    ThreadsTerminalSummary(
                        sessionId = sid,
                        environmentId = t.optString("environmentId", "").ifBlank { environmentId },
                        threadId = t.optString("threadId", "").ifBlank { fallbackThreadId },
                        title = t.optString("title", "Shell").ifBlank { "Shell" },
                        cwd = t.optString("cwd", "~").ifBlank { "~" },
                        status = status,
                        needsYou = needsYou,
                        programState = psState,
                        hasRunningSubprocess = hasSub,
                        programStateTitle = psTitle,
                        programStateMessage = psMessage,
                    ),
                )
            }
        }
    }

    // ---- Pull Requests ----

    suspend fun loadPullRequests(filter: PrFilter): CoreValueResult<PrSnapshot> {
        val wireState = when (filter.state) {
            PrState.OPEN, PrState.DRAFT -> "open"
            PrState.CLOSED -> "closed"
            PrState.MERGED -> "merged"
            null -> "all"
        }
        val params = JSONObject().apply {
            put("cwd", resolveWorkspaceCwd(null, null))
            put("state", wireState)
            put("involvement", "all")
            put("limit", 50)
            filter.repo?.takeIf { it.contains('/') }?.let { put("repository", it) }
            if (filter.state == PrState.DRAFT) put("draft", true)
            filter.searchQuery?.takeIf { it.isNotBlank() }?.let { put("query", it.trim()) }
        }
        return mapRpc(null, METHOD_PR_LIST, params, cid = freshCid()) { parsePrSnapshot(it, filter) }
    }

    suspend fun loadPullRequestDetail(prId: String): CoreValueResult<PrDetailItem> {
        val prRef = parsePullRequestRef(prId)
            ?: return CoreValueResult.Failure("Pull request ID must include repository and number (owner/repo#123).")
        val params = JSONObject().apply {
            put("cwd", resolveWorkspaceCwd(null, null))
            put("pullRequest", prRef)
            put("includeDetail", true)
        }
        return mapRpc(null, METHOD_PR_GET, params, cid = freshCid()) { parsePrDetail(it, prId) }
    }

    suspend fun setPullRequestWatched(prId: String, watched: Boolean): CoreValueResult<PrSummaryItem> {
        val prRef = parsePullRequestRef(prId)
            ?: return CoreValueResult.Failure("Pull request ID must include repository and number (owner/repo#123).")
        val params = JSONObject().apply {
            put("threadId", prId)
            put("pullRequest", prRef)
            put("watching", watched)
        }
        return mapRpc(null, METHOD_PR_WATCH, params, cid = freshCid()) { parsePrSummary(it, prId, watched) }
    }

    suspend fun performPullRequestAction(prId: String, action: PrActionKind): CoreValueResult<PrDetailItem> {
        val prRef = parsePullRequestRef(prId)
            ?: return CoreValueResult.Failure("Pull request ID must include repository and number (owner/repo#123).")
        val actionInput = JSONObject().apply {
            if (action.expectedHeadSha.isNotBlank()) put("headSha", action.expectedHeadSha)
            when (action) {
                is PrActionKind.Merge -> {
                    put("action", "merge")
                    put("mergeMethod", action.method.name.lowercase())
                }
                is PrActionKind.Approve -> put("action", "approve")
                is PrActionKind.RequestChanges -> {
                    put("action", "request_changes")
                    put("message", action.body)
                }
                is PrActionKind.Close -> put("action", "close")
                is PrActionKind.Reopen -> put("action", "reopen")
            }
        }
        val params = JSONObject().apply {
            put("cwd", resolveWorkspaceCwd(null, null))
            put("pullRequest", prRef)
            put("input", actionInput)
        }
        return mapRpc(null, METHOD_PR_RUN_ACTION, params, cid = freshCid()) { parsePrDetail(it, prId) }
    }

    private fun parsePullRequestRef(raw: String): JSONObject? {
        val match = Regex("^([^#\\s/]+/[^#\\s/]+)#(\\d+)$").matchEntire(raw.trim()) ?: return null
        val number = match.groupValues[2].toLongOrNull()?.takeIf { it >= 1L } ?: return null
        return JSONObject().apply {
            put("host", DEFAULT_FORGE_HOST)
            put("repository", match.groupValues[1])
            put("number", number)
        }
    }

    private suspend inline fun <T> mapRpc(
        envId: String?,
        method: String,
        params: JSONObject,
        cid: String?,
        parse: (String) -> T,
    ): CoreValueResult<T> = when (val res = performRpc(envId, method, params, cid)) {
        is CoreValueResult.Failure -> res
        is CoreValueResult.Success -> CoreValueResult.Success(parse(res.value))
    }

    companion object {
        private const val DEFAULT_WORKSPACE_CWD: String = "."
        private const val DEFAULT_FORGE_HOST: String = "github.com"
        private const val DEFAULT_TERMINAL_COLS: Int = 80
        private const val DEFAULT_TERMINAL_ROWS: Int = 24
        private const val MAX_THREADS_TERMINAL_QUERIES: Int = 12

        /** `crates/goat2-contracts/src/limits.rs` `TERMINAL_INPUT_MAX_UTF16`. */
        const val TERMINAL_INPUT_MAX_UTF16: Int = 65_536

        const val METHOD_VCS_COMMITS: String = "vcs_commits"
        const val METHOD_VCS_DIFF: String = "vcs_diff"
        const val METHOD_VCS_DIFF_FILE_CONTENTS: String = "vcs_diff_file_contents"
        const val METHOD_PR_SET_FILE_VIEWED: String = "pull_request_set_file_viewed"
        const val METHOD_WORKSPACE_LIST_ENTRIES: String = "workspace_list_entries"
        const val METHOD_WORKSPACE_READ_FILE: String = "workspace_read_file"
        const val METHOD_WORKSPACE_SEARCH_ENTRIES: String = "workspace_search_entries"
        const val METHOD_WORKSPACE_CREATE_DIRECTORY: String = "workspace_create_directory"
        const val METHOD_CREATE_DIRECTORY: String = "create_directory"
        const val METHOD_TERMINAL_LIST: String = "terminal_list"
        const val TOPIC_SUBSCRIBE_TERMINAL: String = "subscribe_terminal"
        const val METHOD_TERMINAL_OPEN: String = "terminal_open"
        const val METHOD_TERMINAL_INPUT: String = "terminal_input"
        const val METHOD_TERMINAL_RESIZE: String = "terminal_resize"
        const val METHOD_TERMINAL_CLEAR: String = "terminal_clear"
        const val METHOD_TERMINAL_RESTART: String = "terminal_restart"
        const val METHOD_TERMINAL_CLOSE: String = "terminal_close"
        const val METHOD_PR_LIST: String = "pull_request_list"
        const val METHOD_PR_GET: String = "pull_request_get"
        const val METHOD_PR_WATCH: String = "watch_thread_pull_request"
        const val METHOD_PR_RUN_ACTION: String = "pull_request_run_action"

        /**
         * Normalizes a workspace-relative directory path for `workspace_list_entries` /
         * `workspace_create_directory`: root is always `""` (never `"."`).
         */
        fun normalizeWorkspaceDirectoryPath(raw: String): String {
            val trimmed = raw.trim().trim('/')
            return if (trimmed == ".") "" else trimmed
        }

        fun isValidCommitSha(raw: String?): Boolean {
            val s = raw?.trim() ?: return false
            if (s.length != 40 && s.length != 64) return false
            return s.all { ch -> ch in '0'..'9' || ch in 'a'..'f' || ch in 'A'..'F' }
        }

        /**
         * Splits terminal input into chunks of at most [maxUtf16Units] UTF-16 code units without
         * splitting UTF-16 surrogate pairs across frame boundaries.
         */
        fun chunkTerminalInputUtf16(
            data: String,
            maxUtf16Units: Int = TERMINAL_INPUT_MAX_UTF16,
        ): List<String> {
            val limit = maxUtf16Units.coerceAtLeast(2)
            if (data.length <= limit) return listOf(data)
            val chunks = ArrayList<String>((data.length / limit) + 1)
            var start = 0
            while (start < data.length) {
                var end = minOf(start + limit, data.length)
                if (end < data.length &&
                    end - 1 > start &&
                    Character.isHighSurrogate(data[end - 1]) &&
                    Character.isLowSurrogate(data[end])
                ) {
                    end -= 1
                }
                chunks.add(data.substring(start, end))
                start = end
            }
            return chunks
        }
    }
}
