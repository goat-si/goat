package si.goat.mobile.core

import org.json.JSONObject
import si.goat.mobile.core.LiveGoatCoreClientDevParsers.parseDiffFileDetail
import si.goat.mobile.core.LiveGoatCoreClientDevParsers.parseDiffSnapshot
import si.goat.mobile.core.LiveGoatCoreClientDevParsers.parseFilePreview
import si.goat.mobile.core.LiveGoatCoreClientDevParsers.parseFileSearchMatches
import si.goat.mobile.core.LiveGoatCoreClientDevParsers.parseFilesSnapshot
import si.goat.mobile.core.LiveGoatCoreClientDevParsers.parsePrDetail
import si.goat.mobile.core.LiveGoatCoreClientDevParsers.parsePrSnapshot
import si.goat.mobile.core.LiveGoatCoreClientDevParsers.parsePrSummary
import si.goat.mobile.core.LiveGoatCoreClientDevParsers.parseReviewComments
import si.goat.mobile.core.LiveGoatCoreClientDevParsers.parseTerminalSession
import si.goat.mobile.core.LiveGoatCoreClientDevParsers.parseTerminalSnapshot
import java.util.UUID

/**
 * M4-A Developer Surface RPC bridge for [LiveGoatCoreClient].
 *
 * Conforms strictly to `packages/contracts-rs/schema/ClientFrame.schema.json` including closed
 * `additionalProperties = false` frames, required `clientRequestId`, canonical `DiffScope`
 * (`uncommitted`/`staged`/`branch`), `cols`/`rows`, `PullRequestRef`, and fire-and-forget
 * `terminal_input` (no `reqId`/response).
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
    private val terminalsStore: LiveThreadsTerminalsStore? = null,
) {
    private fun freshCid(): String = "crq-${UUID.randomUUID()}"

    // ---- Diff Viewer ----

    suspend fun loadDiffSnapshot(threadId: String?, scope: DiffScope): CoreValueResult<DiffSnapshot> {
        val parsed = threadId?.let { HostScopedThreadId.parse(it) }
        val rawTid = parsed?.threadId?.takeIf { it.isNotEmpty() }
            ?: return CoreValueResult.Failure("Thread ID is required for vcs_diff.")
        val params = JSONObject().apply {
            put("threadId", rawTid)
            put(
                "scope",
                when (scope) {
                    DiffScope.WORKING_TREE -> "uncommitted"
                    DiffScope.STAGED -> "staged"
                    DiffScope.BRANCH_BASE -> "branch"
                },
            )
        }
        return mapRpc(parsed.environmentId.ifBlank { null }, METHOD_VCS_DIFF, params, cid = null) {
            parseDiffSnapshot(it, scope)
        }
    }

    suspend fun loadDiffFile(threadId: String?, scope: DiffScope, path: String): CoreValueResult<DiffFileDetail> {
        val parsed = threadId?.let { HostScopedThreadId.parse(it) }
        val rawTid = parsed?.threadId?.takeIf { it.isNotEmpty() }
            ?: return CoreValueResult.Failure("Thread ID is required for vcs_diff_file_contents.")
        val (fromRef, toRef) = when (scope) {
            DiffScope.STAGED -> "HEAD" to "INDEX"
            DiffScope.BRANCH_BASE -> "MERGE_BASE" to "HEAD"
            DiffScope.WORKING_TREE -> "HEAD" to "WORKTREE"
        }
        val params = JSONObject().apply {
            put("threadId", rawTid)
            put("from", fromRef)
            put("to", toRef)
            put("oldPath", path)
            put("newPath", path)
            put("changeType", "change")
        }
        return mapRpc(parsed.environmentId.ifBlank { null }, METHOD_VCS_DIFF_FILE_CONTENTS, params, cid = null) {
            parseDiffFileDetail(it, path)
        }
    }

    suspend fun toggleDiffFileReviewed(threadId: String?, scope: DiffScope, path: String): CoreValueResult<Boolean> {
        val parsed = threadId?.let { HostScopedThreadId.parse(it) }
        val prRef = parsePullRequestRef(parsed?.threadId.orEmpty())
            ?: return CoreValueResult.Failure("Pull request reference (repo#number) is required to mark file viewed.")
        val params = JSONObject().apply {
            put("cwd", DEFAULT_WORKSPACE_CWD)
            put("pullRequest", prRef)
            put("input", JSONObject().apply {
                put("path", path)
                put("viewed", true)
            })
            parsed?.threadId?.takeIf { it.isNotEmpty() }?.let { put("threadId", it) }
        }
        return mapRpc(parsed?.environmentId?.ifBlank { null }, METHOD_PR_SET_FILE_VIEWED, params, cid = freshCid()) { raw ->
            runCatching { JSONObject(raw).optBoolean("viewed", true) }.getOrDefault(true)
        }
    }

    suspend fun loadDiffReviewComments(threadId: String?, path: String): CoreValueResult<List<PrReviewCommentItem>> {
        val parsed = threadId?.let { HostScopedThreadId.parse(it) }
        val prRef = parsePullRequestRef(parsed?.threadId.orEmpty())
            ?: return CoreValueResult.Success(emptyList())
        val params = JSONObject().apply {
            put("cwd", DEFAULT_WORKSPACE_CWD)
            put("pullRequest", prRef)
            put("includeDetail", true)
            parsed?.threadId?.takeIf { it.isNotEmpty() }?.let { put("threadId", it) }
        }
        return mapRpc(parsed?.environmentId?.ifBlank { null }, METHOD_PR_GET, params, cid = freshCid()) {
            parseReviewComments(it, path)
        }
    }

    // ---- Files Browser ----

    suspend fun loadFilesSnapshot(threadId: String?, dirPath: String): CoreValueResult<FilesSnapshot> {
        val parsed = threadId?.let { HostScopedThreadId.parse(it) }
        val params = JSONObject().apply {
            put("cwd", DEFAULT_WORKSPACE_CWD)
            put("directoryPath", dirPath.ifBlank { "." })
            parsed?.threadId?.takeIf { it.isNotEmpty() }?.let { put("threadId", it) }
        }
        return mapRpc(parsed?.environmentId?.ifBlank { null }, METHOD_WORKSPACE_LIST_ENTRIES, params, cid = freshCid()) {
            parseFilesSnapshot(it)
        }
    }

    suspend fun loadFilePreview(
        threadId: String?,
        path: String,
        startLine: Int,
        endLine: Int,
    ): CoreValueResult<FilePreviewResult> {
        val parsed = threadId?.let { HostScopedThreadId.parse(it) }
        val params = JSONObject().apply {
            put("cwd", DEFAULT_WORKSPACE_CWD)
            put("relativePath", path)
            parsed?.threadId?.takeIf { it.isNotEmpty() }?.let { put("threadId", it) }
        }
        return mapRpc(parsed?.environmentId?.ifBlank { null }, METHOD_WORKSPACE_READ_FILE, params, cid = freshCid()) {
            parseFilePreview(it, path, startLine, endLine)
        }
    }

    suspend fun searchFiles(
        threadId: String?,
        query: String,
        limit: Int,
    ): CoreValueResult<List<FileSearchMatchItem>> {
        val parsed = threadId?.let { HostScopedThreadId.parse(it) }
        val params = JSONObject().apply {
            put(
                "input",
                JSONObject().apply {
                    put("cwd", DEFAULT_WORKSPACE_CWD)
                    put("query", query.trim().take(256))
                    put("limit", limit.coerceIn(1, 200))
                },
            )
            parsed?.threadId?.takeIf { it.isNotEmpty() }?.let { put("threadId", it) }
        }
        return mapRpc(parsed?.environmentId?.ifBlank { null }, METHOD_WORKSPACE_SEARCH_ENTRIES, params, cid = freshCid()) {
            parseFileSearchMatches(it)
        }
    }

    // ---- Terminal ----

    suspend fun loadTerminalSnapshot(threadId: String?): CoreValueResult<TerminalSnapshot> {
        val parsed = threadId?.let { HostScopedThreadId.parse(it) }
        val rawTid = parsed?.threadId?.takeIf { it.isNotEmpty() }
            ?: return CoreValueResult.Failure("Thread ID is required for terminal_list.")
        val envId = parsed.environmentId.ifBlank { null }
        val params = JSONObject().apply { put("threadId", rawTid) }
        return mapRpc(envId, METHOD_TERMINAL_LIST, params, cid = freshCid()) { raw ->
            parseTerminalSnapshot(raw).also { snap ->
                terminalsStore?.recordListedForThread(envId.orEmpty(), rawTid, snap.sessions)
            }
        }
    }

    suspend fun selectTerminalSession(sessionId: String): CoreValueResult<TerminalSnapshot> {
        val subscribed = subscribeTopic(
            "terminal:$sessionId",
            null,
            TOPIC_SUBSCRIBE_TERMINAL,
            JSONObject().apply {
                put("terminalId", sessionId)
                put("cols", DEFAULT_TERMINAL_COLS)
                put("rows", DEFAULT_TERMINAL_ROWS)
            },
        )
        if (!subscribed) {
            return CoreValueResult.Failure("Host is not connected.", isUnavailable = true)
        }
        return CoreValueResult.Success(
            TerminalSnapshot(revision = 1L, activeSessionId = sessionId, sessions = emptyList()),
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
        val envId = parsed.environmentId.ifBlank { null }
        val params = JSONObject().apply {
            put("threadId", rawTid)
            put("cols", DEFAULT_TERMINAL_COLS)
            put("rows", DEFAULT_TERMINAL_ROWS)
            if (!cwd.isNullOrBlank()) put("cwd", cwd)
        }
        return mapRpc(envId, METHOD_TERMINAL_OPEN, params, cid = freshCid()) { raw ->
            parseTerminalSession(raw, cwd ?: "~", title ?: "Shell").also { item ->
                terminalsStore?.recordOpened(envId.orEmpty(), rawTid, item)
            }
        }
    }

    suspend fun sendTerminalInput(sessionId: String, input: String): CoreValueResult<TerminalSessionItem> {
        // ClientFrame::TerminalInput is fire-and-forget (no reqId/response on goat2-host-ws).
        val frame = JSONObject().apply {
            put("type", METHOD_TERMINAL_INPUT)
            put("terminalId", sessionId)
            put("data", input)
        }
        val sent = sendFireAndForget(null, frame)
        if (!sent) {
            return CoreValueResult.Failure("Host is not connected.", isUnavailable = true)
        }
        return CoreValueResult.Success(
            TerminalSessionItem(
                sessionId = sessionId,
                environmentId = "",
                threadId = "",
                cwd = "~",
                status = TerminalStatus.RUNNING,
                metadata = TerminalMetadata(title = sessionId, scrollbackLines = 0),
            ),
        )
    }

    suspend fun clearTerminalScrollback(sessionId: String): CoreValueResult<TerminalSessionItem> {
        val params = JSONObject().apply { put("terminalId", sessionId) }
        return mapRpc(null, METHOD_TERMINAL_CLEAR, params, cid = freshCid()) {
            parseTerminalSession(it, "~", sessionId)
        }
    }

    suspend fun reconnectTerminalSession(sessionId: String): CoreValueResult<TerminalSessionItem> {
        val params = JSONObject().apply {
            put("terminalId", sessionId)
            put("cols", DEFAULT_TERMINAL_COLS)
            put("rows", DEFAULT_TERMINAL_ROWS)
        }
        return mapRpc(null, METHOD_TERMINAL_RESTART, params, cid = freshCid()) { raw ->
            parseTerminalSession(raw, "~", sessionId).also { item ->
                if (item.sessionId != sessionId) terminalsStore?.recordClosed(null, sessionId)
                terminalsStore?.recordOpened(item.environmentId, item.threadId, item)
            }
        }
    }

    suspend fun closeTerminalSession(sessionId: String): CoreValueResult<TerminalSnapshot> {
        val params = JSONObject().apply { put("terminalId", sessionId) }
        return mapRpc(null, METHOD_TERMINAL_CLOSE, params, cid = freshCid()) {
            terminalsStore?.recordClosed(null, sessionId)
            TerminalSnapshot(revision = 1L, activeSessionId = null, sessions = emptyList())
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
            put("cwd", DEFAULT_WORKSPACE_CWD)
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
            put("cwd", DEFAULT_WORKSPACE_CWD)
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
            put("cwd", DEFAULT_WORKSPACE_CWD)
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

        const val METHOD_VCS_DIFF: String = "vcs_diff"
        const val METHOD_VCS_DIFF_FILE_CONTENTS: String = "vcs_diff_file_contents"
        const val METHOD_PR_SET_FILE_VIEWED: String = "pull_request_set_file_viewed"
        const val METHOD_WORKSPACE_LIST_ENTRIES: String = "workspace_list_entries"
        const val METHOD_WORKSPACE_READ_FILE: String = "workspace_read_file"
        const val METHOD_WORKSPACE_SEARCH_ENTRIES: String = "workspace_search_entries"
        const val METHOD_TERMINAL_LIST: String = "terminal_list"
        const val TOPIC_SUBSCRIBE_TERMINAL: String = "subscribe_terminal"
        const val METHOD_TERMINAL_OPEN: String = "terminal_open"
        const val METHOD_TERMINAL_INPUT: String = "terminal_input"
        const val METHOD_TERMINAL_CLEAR: String = "terminal_clear"
        const val METHOD_TERMINAL_RESTART: String = "terminal_restart"
        const val METHOD_TERMINAL_CLOSE: String = "terminal_close"
        const val METHOD_PR_LIST: String = "pull_request_list"
        const val METHOD_PR_GET: String = "pull_request_get"
        const val METHOD_PR_WATCH: String = "watch_thread_pull_request"
        const val METHOD_PR_RUN_ACTION: String = "pull_request_run_action"
    }
}
