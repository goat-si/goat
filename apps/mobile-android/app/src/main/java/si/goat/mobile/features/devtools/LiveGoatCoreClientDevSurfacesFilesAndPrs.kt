package si.goat.mobile.features.devtools

import org.json.JSONObject
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevParsers.parseFilePreview
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevParsers.parseFileSearchMatches
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevParsers.parseFilesSnapshot
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevParsers.parsePrDetail
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevParsers.parsePrSnapshot
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevParsers.parsePrSummary
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces.Companion.METHOD_CREATE_DIRECTORY
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces.Companion.METHOD_PR_GET
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces.Companion.METHOD_PR_LIST
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces.Companion.METHOD_PR_RUN_ACTION
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces.Companion.METHOD_PR_WATCH
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces.Companion.METHOD_WORKSPACE_CREATE_DIRECTORY
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces.Companion.METHOD_WORKSPACE_LIST_ENTRIES
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces.Companion.METHOD_WORKSPACE_READ_FILE
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces.Companion.METHOD_WORKSPACE_SEARCH_ENTRIES
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces.Companion.normalizeWorkspaceDirectoryPath

/**
 * Cohesive Files Browser & Pull Request RPC operations backing [LiveGoatCoreClientDevSurfaces].
 */
internal class LiveGoatCoreClientDevSurfacesFilesAndPrs(
    private val owner: LiveGoatCoreClientDevSurfaces,
) {
    // ---- Files Browser ----

    suspend fun loadFilesSnapshot(
        threadId: String?,
        dirPath: String,
        environmentId: String? = null,
        projectId: String? = null,
        explicitCwd: String? = null,
        machineId: String? = null,
    ): CoreValueResult<FilesSnapshot> {
        val ctx = owner.resolveWorkspaceContext(threadId, environmentId, projectId, explicitCwd, machineId)
        val params = JSONObject().apply {
            put("cwd", ctx.cwd)
            put("directoryPath", normalizeWorkspaceDirectoryPath(dirPath))
            ctx.rawTid?.let { put("threadId", it) }
            ctx.machineRef?.let { put("machine", it) }
        }
        return owner.mapRpc(ctx.transportEnv, METHOD_WORKSPACE_LIST_ENTRIES, params, cid = owner.freshCid()) {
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
        val ctx = owner.resolveWorkspaceContext(threadId, environmentId, projectId, explicitCwd, machineId)
        val params = JSONObject().apply {
            put("cwd", ctx.cwd)
            put("relativePath", path.trimStart('/'))
            ctx.rawTid?.let { put("threadId", it) }
            ctx.machineRef?.let { put("machine", it) }
        }
        return owner.mapRpc(ctx.transportEnv, METHOD_WORKSPACE_READ_FILE, params, cid = owner.freshCid()) {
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
        val ctx = owner.resolveWorkspaceContext(threadId, environmentId, projectId, explicitCwd, machineId)
        val params = JSONObject().apply {
            put(
                "input",
                JSONObject().apply {
                    put("cwd", ctx.cwd)
                    put("query", query.trim().take(256))
                    put("limit", limit.coerceIn(1, 200))
                },
            )
            ctx.rawTid?.let { put("threadId", it) }
            ctx.machineRef?.let { put("machine", it) }
        }
        return owner.mapRpc(ctx.transportEnv, METHOD_WORKSPACE_SEARCH_ENTRIES, params, cid = owner.freshCid()) {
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
        if (cleanedPath.isEmpty()) return CoreValueResult.Failure("Folder path cannot be empty.")
        val ctx = owner.resolveWorkspaceContext(threadId, environmentId, projectId, explicitCwd, machineId)
        if (ctx.rawTid != null) {
            val params = JSONObject().apply {
                put("cwd", ctx.cwd)
                put("threadId", ctx.rawTid)
                put("relativePath", cleanedPath)
                ctx.machineRef?.let { put("machine", it) }
            }
            return owner.mapRpc(ctx.transportEnv, METHOD_WORKSPACE_CREATE_DIRECTORY, params, cid = owner.freshCid()) { raw ->
                val created = runCatching {
                    JSONObject(raw).optJSONObject("workspaceDirectoryCreated")?.optString("relativePath")
                }.getOrNull()
                created?.takeIf { it.isNotBlank() } ?: cleanedPath
            }
        }
        val lastSlash = cleanedPath.lastIndexOf('/')
        val parentPath = if (lastSlash >= 0) "${ctx.cwd.trimEnd('/')}/${cleanedPath.substring(0, lastSlash)}" else ctx.cwd
        val leafName = if (lastSlash >= 0) cleanedPath.substring(lastSlash + 1) else cleanedPath
        val params = JSONObject().apply {
            put("parentPath", parentPath)
            put("name", leafName)
            ctx.machineRef?.let { put("machine", it) }
        }
        return owner.mapRpc(ctx.transportEnv, METHOD_CREATE_DIRECTORY, params, cid = owner.freshCid()) { cleanedPath }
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
            put("cwd", owner.resolveWorkspaceCwd(null, null))
            put("state", wireState)
            put("involvement", "all")
            put("limit", 50)
            filter.repo?.takeIf { it.contains('/') }?.let { put("repository", it) }
            if (filter.state == PrState.DRAFT) put("draft", true)
            filter.searchQuery?.takeIf { it.isNotBlank() }?.let { put("query", it.trim()) }
        }
        return owner.mapRpc(null, METHOD_PR_LIST, params, cid = owner.freshCid()) { parsePrSnapshot(it, filter) }
    }

    private fun requirePrRef(prId: String): Pair<JSONObject?, CoreValueResult.Failure?> {
        val ref = owner.parsePullRequestRef(prId)
        return if (ref != null) ref to null
        else null to CoreValueResult.Failure("Pull request ID must include repository and number (owner/repo#123).")
    }

    suspend fun loadPullRequestDetail(prId: String): CoreValueResult<PrDetailItem> {
        val (prRef, err) = requirePrRef(prId)
        if (err != null) return err
        val params = JSONObject().apply {
            put("cwd", owner.resolveWorkspaceCwd(null, null))
            put("pullRequest", prRef!!)
            put("includeDetail", true)
        }
        return owner.mapRpc(null, METHOD_PR_GET, params, cid = owner.freshCid()) { parsePrDetail(it, prId) }
    }

    suspend fun setPullRequestWatched(prId: String, watched: Boolean): CoreValueResult<PrSummaryItem> {
        val (prRef, err) = requirePrRef(prId)
        if (err != null) return err
        val params = JSONObject().apply {
            put("threadId", prId)
            put("pullRequest", prRef!!)
            put("watching", watched)
        }
        return owner.mapRpc(null, METHOD_PR_WATCH, params, cid = owner.freshCid()) { parsePrSummary(it, prId, watched) }
    }

    suspend fun performPullRequestAction(prId: String, action: PrActionKind): CoreValueResult<PrDetailItem> {
        val (prRef, err) = requirePrRef(prId)
        if (err != null) return err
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
            put("cwd", owner.resolveWorkspaceCwd(null, null))
            put("pullRequest", prRef!!)
            put("input", actionInput)
        }
        return owner.mapRpc(null, METHOD_PR_RUN_ACTION, params, cid = owner.freshCid()) { parsePrDetail(it, prId) }
    }
}
