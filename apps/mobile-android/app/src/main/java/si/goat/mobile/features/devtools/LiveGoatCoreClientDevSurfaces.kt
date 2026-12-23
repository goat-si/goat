package si.goat.mobile.features.devtools

import org.json.JSONObject
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevParsers.parseDiffFileDetail
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevParsers.parseDiffSnapshot
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevParsers.parseReviewComments
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevParsers.parseVcsCommits
import si.goat.mobile.features.threads.ThreadsTerminalSummary
import java.util.Collections
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap

/**
 * M4-A Developer Surface RPC bridge for [LiveGoatCoreClient].
 *
 * Conforms strictly to `packages/contracts-rs/schema/ClientFrame.schema.json`. Owns shared routing,
 * workspace cwd resolution, and Diff Viewer RPCs directly while delegating Files/PRs to
 * [LiveGoatCoreClientDevSurfacesFilesAndPrs] and Terminal operations to
 * [LiveGoatCoreClientDevSurfacesTerminal].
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

    internal data class WorkspaceContext(
        val rawTid: String?,
        val transportEnv: String?,
        val machineRef: JSONObject?,
        val cwd: String,
    )

    private val issuedDiffRanges = ConcurrentHashMap<DiffRangeKey, IssuedDiffRange>()
    private val localReviewedFiles = ConcurrentHashMap<String, Boolean>()
    private val localReviewComments = ConcurrentHashMap<String, MutableList<PrReviewCommentItem>>()

    private val filesAndPrs = LiveGoatCoreClientDevSurfacesFilesAndPrs(this)
    private val terminal = LiveGoatCoreClientDevSurfacesTerminal(
        owner = this,
        subscribeTopic = subscribeTopic,
        sendFireAndForget = sendFireAndForget,
        terminalState = terminalState,
        terminalsStore = terminalsStore,
        runtime = runtime,
        subscribeTopicWithId = subscribeTopicWithId,
        unsubscribeTopic = unsubscribeTopic,
    )

    internal fun freshCid(): String = "crq-${UUID.randomUUID()}"

    internal fun resolveRoute(
        targetEnvironmentId: String?,
        machineId: String? = null,
    ): Pair<String?, JSONObject?> {
        val rt = runtime ?: return targetEnvironmentId?.ifBlank { null } to null
        return rt.resolveTransportAndMachine(
            targetEnvironmentId = targetEnvironmentId?.ifBlank { null },
            remoteMachineNodeId = machineId?.ifBlank { null },
        )
    }

    internal fun resolveWorkspaceCwd(
        targetEnvironmentId: String?,
        rawThreadId: String?,
        projectId: String? = null,
        explicitCwd: String? = null,
    ): String {
        val cleanedExplicit = explicitCwd?.trim().orEmpty()
        if (cleanedExplicit.isNotEmpty() && cleanedExplicit != ".") return cleanedExplicit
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
            val match = projects.firstOrNull { proj -> proj.id == projectId && (envId.isEmpty() || proj.environmentId == envId) }
            match?.workspaceRoot?.trim()?.takeIf { it.isNotEmpty() && it != "." }?.let { return it }
        }
        if (envId.isNotEmpty()) {
            val envProjects = projects.filter { it.environmentId == envId && it.workspaceRoot.isNotBlank() }
            if (envProjects.size == 1) return envProjects.first().workspaceRoot.trim()
        }
        return DEFAULT_WORKSPACE_CWD
    }

    internal fun resolveWorkspaceContext(
        threadId: String?,
        environmentId: String?,
        projectId: String?,
        explicitCwd: String?,
        machineId: String?,
    ): WorkspaceContext {
        val parsed = threadId?.let { HostScopedThreadId.parse(it) }
        val targetEnv = environmentId?.takeIf { it.isNotBlank() } ?: parsed?.environmentId?.ifBlank { null }
        val rawTid = parsed?.threadId?.takeIf { it.isNotEmpty() }
        val (transportEnv, machineRef) = resolveRoute(targetEnv, machineId)
        val cwd = resolveWorkspaceCwd(targetEnv, rawTid, projectId = projectId, explicitCwd = explicitCwd)
        return WorkspaceContext(rawTid, transportEnv, machineRef, cwd)
    }

    internal suspend fun performRpcCall(
        envId: String?,
        method: String,
        params: JSONObject,
        cid: String?,
    ): CoreValueResult<String> = performRpc(envId, method, params, cid)

    internal suspend inline fun <T> mapRpc(
        envId: String?,
        method: String,
        params: JSONObject,
        cid: String?,
        parse: (String) -> T,
    ): CoreValueResult<T> = when (val res = performRpcCall(envId, method, params, cid)) {
        is CoreValueResult.Failure -> res
        is CoreValueResult.Success -> CoreValueResult.Success(parse(res.value))
    }

    internal fun parsePullRequestRef(raw: String): JSONObject? {
        val match = PR_REF_REGEX.matchEntire(raw.trim()) ?: return null
        val number = match.groupValues[2].toLongOrNull()?.takeIf { it >= 1L } ?: return null
        return JSONObject().apply {
            put("host", DEFAULT_FORGE_HOST)
            put("repository", match.groupValues[1])
            put("number", number)
        }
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
            if (k.startsWith(prefix)) out[k.removePrefix(prefix)] = v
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
        val (transportEnv, machineRef) = resolveRoute(parsed.environmentId.ifBlank { null })
        val params = JSONObject().apply {
            put("threadId", rawTid)
            runId?.trim()?.takeIf { it.isNotEmpty() }?.let { put("runId", it) }
            machineRef?.let { put("machine", it) }
        }
        return mapRpc(transportEnv, METHOD_VCS_COMMITS, params, cid = null) { parseVcsCommits(it) }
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
                val range = IssuedDiffRange(snapshot.fromCommit, snapshot.toCommit, snapshot.files.associateBy { it.path })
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
            if (!forceRefresh) issuedDiffRanges[key]?.let { return CoreValueResult.Success(it) }
            return when (val snapRes = loadDiffSnapshot(threadId, scope, runId, commitSha)) {
                is CoreValueResult.Failure -> snapRes
                is CoreValueResult.Success -> {
                    val snap = snapRes.value
                    val from = snap.fromCommit?.takeIf { it.isNotBlank() }
                    val to = snap.toCommit?.takeIf { it.isNotBlank() }
                    if (from == null || to == null) {
                        CoreValueResult.Failure(snap.message ?: "Diff commit range is unavailable for this comparison.")
                    } else {
                        CoreValueResult.Success(IssuedDiffRange(from, to, snap.files.associateBy { it.path }))
                    }
                }
            }
        }

        suspend fun fetchContents(range: IssuedDiffRange): CoreValueResult<DiffFileDetail> {
            val fileMeta = range.filesByPath[path]
            if (fileMeta?.isBinary == true) return CoreValueResult.Success(DiffFileDetail(summary = fileMeta, hunks = emptyList()))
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
                parseDiffFileDetail(raw, path, oldPath.takeIf { it != path }, changeType)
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

    private fun shouldReissueDiffRange(failure: CoreValueResult.Failure): Boolean =
        failure.message.lowercase().contains("ask vcs_diff first") || failure.errorCode?.lowercase() == "bad_frame"

    suspend fun toggleDiffFileReviewed(threadId: String?, scope: DiffScope, path: String): CoreValueResult<Boolean> {
        val parsed = threadId?.let { HostScopedThreadId.parse(it) }
        val targetEnv = parsed?.environmentId?.ifBlank { null }
        val rawTid = parsed?.threadId.orEmpty()
        val storageKey = reviewedStorageKey(targetEnv.orEmpty(), rawTid, scope, path)
        val cachedFileReviewed = issuedDiffRanges[DiffRangeKey(targetEnv.orEmpty(), rawTid, scope, null, null)]
            ?.filesByPath?.get(path)?.reviewed
        val nextReviewed = !(localReviewedFiles[storageKey] ?: cachedFileReviewed ?: false)
        val prRef = parsePullRequestRef(rawTid)
        if (prRef == null) {
            localReviewedFiles[storageKey] = nextReviewed
            return CoreValueResult.Success(nextReviewed)
        }
        val (transportEnv, machineRef) = resolveRoute(targetEnv)
        val params = JSONObject().apply {
            put("cwd", resolveWorkspaceCwd(targetEnv, rawTid))
            put("pullRequest", prRef)
            put("input", JSONObject().put("path", path).put("viewed", nextReviewed))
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
        val list = localReviewComments.computeIfAbsent(key) { Collections.synchronizedList(mutableListOf()) }
        synchronized(list) {
            if (list.none { it.commentId == comment.commentId }) list.add(comment)
        }
    }

    suspend fun loadDiffReviewComments(threadId: String?, path: String): CoreValueResult<List<PrReviewCommentItem>> {
        val parsed = threadId?.let { HostScopedThreadId.parse(it) }
        val targetEnv = parsed?.environmentId?.ifBlank { null }
        val rawTid = parsed?.threadId.orEmpty()
        val localList = localReviewComments[commentStorageKey(targetEnv.orEmpty(), rawTid, path)]
            ?.let { list -> synchronized(list) { list.toList() } }
            .orEmpty()
        val prRef = parsePullRequestRef(rawTid) ?: return CoreValueResult.Success(localList)
        val (transportEnv, machineRef) = resolveRoute(targetEnv)
        val params = JSONObject().apply {
            put("cwd", resolveWorkspaceCwd(targetEnv, rawTid))
            put("pullRequest", prRef)
            put("includeDetail", true)
            machineRef?.let { put("machine", it) }
        }
        return mapRpc(transportEnv, METHOD_PR_GET, params, cid = freshCid()) { raw ->
            val remote = parseReviewComments(raw, path)
            val seen = remote.mapTo(HashSet()) { it.commentId }
            remote + localList.filter { it.commentId !in seen }
        }
    }

    // ---- Files Browser & Pull Requests Delegates ----

    suspend fun loadFilesSnapshot(threadId: String?, dirPath: String, environmentId: String? = null, projectId: String? = null, explicitCwd: String? = null, machineId: String? = null) =
        filesAndPrs.loadFilesSnapshot(threadId, dirPath, environmentId, projectId, explicitCwd, machineId)
    suspend fun loadFilePreview(threadId: String?, path: String, startLine: Int, endLine: Int, environmentId: String? = null, projectId: String? = null, explicitCwd: String? = null, machineId: String? = null) =
        filesAndPrs.loadFilePreview(threadId, path, startLine, endLine, environmentId, projectId, explicitCwd, machineId)
    suspend fun searchFiles(threadId: String?, query: String, limit: Int, environmentId: String? = null, projectId: String? = null, explicitCwd: String? = null, machineId: String? = null) =
        filesAndPrs.searchFiles(threadId, query, limit, environmentId, projectId, explicitCwd, machineId)
    suspend fun createWorkspaceDirectory(threadId: String?, relativePath: String, environmentId: String? = null, projectId: String? = null, explicitCwd: String? = null, machineId: String? = null) =
        filesAndPrs.createWorkspaceDirectory(threadId, relativePath, environmentId, projectId, explicitCwd, machineId)
    suspend fun loadPullRequests(filter: PrFilter) = filesAndPrs.loadPullRequests(filter)
    suspend fun loadPullRequestDetail(prId: String) = filesAndPrs.loadPullRequestDetail(prId)
    suspend fun setPullRequestWatched(prId: String, watched: Boolean) = filesAndPrs.setPullRequestWatched(prId, watched)
    suspend fun performPullRequestAction(prId: String, action: PrActionKind) = filesAndPrs.performPullRequestAction(prId, action)

    // ---- Terminal Delegates ----

    suspend fun loadTerminalSnapshot(threadId: String?) = terminal.loadTerminalSnapshot(threadId)
    suspend fun loadThreadsTerminals(workspace: WorkspaceSnapshot, connectedEnvironments: List<String>): CoreValueResult<List<ThreadsTerminalSummary>> =
        terminal.loadThreadsTerminals(workspace, connectedEnvironments)
    suspend fun selectTerminalSession(sessionId: String, fallbackEnvironmentId: String? = null, fallbackThreadId: String? = null) =
        terminal.selectTerminalSession(sessionId, fallbackEnvironmentId, fallbackThreadId)
    suspend fun createTerminalSession(
        threadId: String?,
        cwd: String?,
        title: String?,
        worktreePath: String? = null,
        terminalId: String? = null,
        cols: Int = LiveGoatCoreClientDevSurfacesTerminal.DEFAULT_TERMINAL_COLS,
        rows: Int = LiveGoatCoreClientDevSurfacesTerminal.DEFAULT_TERMINAL_ROWS,
        threadDetailWorktreePath: String? = null,
        activeSessionLocation: TerminalLocationLike? = null,
        shell: List<String>? = null,
    ) = terminal.createTerminalSession(
        threadId = threadId,
        cwd = cwd,
        title = title,
        worktreePath = worktreePath,
        terminalId = terminalId,
        cols = cols,
        rows = rows,
        threadDetailWorktreePath = threadDetailWorktreePath,
        activeSessionLocation = activeSessionLocation,
        shell = shell,
    )
    suspend fun sendTerminalInput(sessionId: String, input: String) = terminal.sendTerminalInput(sessionId, input)
    suspend fun resizeTerminalSession(sessionId: String, cols: Int, rows: Int, threadId: String? = null) =
        terminal.resizeTerminalSession(sessionId, cols, rows, threadId)
    suspend fun clearTerminalScrollback(sessionId: String) = terminal.clearTerminalScrollback(sessionId)
    suspend fun reconnectTerminalSession(sessionId: String) = terminal.reconnectTerminalSession(sessionId)
    suspend fun closeTerminalSession(sessionId: String) = terminal.closeTerminalSession(sessionId)
    suspend fun closeTerminal(environmentId: String, threadId: String, terminalId: String) = terminal.closeTerminal(environmentId, threadId, terminalId)

    companion object {
        private const val DEFAULT_WORKSPACE_CWD: String = "."
        private const val DEFAULT_FORGE_HOST: String = "github.com"
        private val PR_REF_REGEX = Regex("^([^#\\s/]+/[^#\\s/]+)#(\\d+)$")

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

        fun normalizeWorkspaceDirectoryPath(raw: String): String {
            val trimmed = raw.trim().trim('/')
            return if (trimmed == ".") "" else trimmed
        }

        fun isValidCommitSha(raw: String?): Boolean {
            val s = raw?.trim() ?: return false
            if (s.length != 40 && s.length != 64) return false
            return s.all { ch -> ch in '0'..'9' || ch in 'a'..'f' || ch in 'A'..'F' }
        }

        fun chunkTerminalInputUtf16(data: String, maxUtf16Units: Int = TERMINAL_INPUT_MAX_UTF16): List<String> {
            val limit = maxUtf16Units.coerceAtLeast(2)
            if (data.length <= limit) return listOf(data)
            val chunks = ArrayList<String>((data.length / limit) + 1)
            var start = 0
            while (start < data.length) {
                var end = minOf(start + limit, data.length)
                if (end < data.length && end - 1 > start &&
                    Character.isHighSurrogate(data[end - 1]) && Character.isLowSurrogate(data[end])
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
