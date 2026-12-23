package si.goat.mobile.features.devtools

import org.json.JSONObject
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevParsers.parseFilePreview
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevParsers.parseFileSearchMatches
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevParsers.parseFilesSnapshot
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevParsers.parsePrDetail
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevParsers.parsePrSnapshot
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevParsers.parsePrSummary
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces.Companion.METHOD_PR_GET
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces.Companion.METHOD_PR_LIST
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces.Companion.METHOD_PR_RUN_ACTION
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces.Companion.METHOD_PR_WATCH
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces.Companion.METHOD_WORKSPACE_CREATE_DIRECTORY
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces.Companion.METHOD_WORKSPACE_LIST_ENTRIES
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces.Companion.METHOD_WORKSPACE_READ_FILE
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces.Companion.METHOD_WORKSPACE_SEARCH_ENTRIES
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces.Companion.normalizeWorkspaceDirectoryPath
import si.goat.mobile.features.devtools.files.WorkspaceFilePaths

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
            put("relativePath", WorkspaceFilePaths.inWorkspace(path, ctx.cwd))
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
        // P1-4 / RN useWorkspaceNewFolder.tsx:50 / iOS P1-23: `workspace_create_directory` requires a
        // thread workspace, and Add Project's `create_directory` is rejected with `protected_location`
        // inside Git repositories. Never fall back to `create_directory` on project-only Files scopes.
        val rawTid = ctx.rawTid?.trim()?.takeIf { it.isNotEmpty() }
            ?: return CoreValueResult.Failure(
                message = "Folders can only be created inside a thread workspace.",
                isUnavailable = true,
                errorCode = "not_available",
            )
        val params = JSONObject().apply {
            put("cwd", ctx.cwd)
            put("threadId", rawTid)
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

    // ---- Pull Requests ----

    private data class PrRpcTarget(
        val prRef: JSONObject?,
        val rawPrId: String?,
        val rawThreadId: String?,
        val transportEnv: String?,
        val machineRef: JSONObject?,
        val cwd: String,
    )

    private fun isAbsolutePath(path: String?): Boolean {
        val p = path?.trim().orEmpty()
        return p.isNotEmpty() && p != "." && p != "/" &&
            (p.startsWith("/") || (p.length >= 3 && p[0].isLetter() && p[1] == ':' && (p[2] == '\\' || p[2] == '/')))
    }

    private fun resolvePrRpcTarget(
        prId: String? = null,
        environmentId: String? = null,
        threadId: String? = null,
        projectId: String? = null,
        explicitCwd: String? = null,
        machineId: String? = null,
        requireThread: Boolean = false,
        requireAbsoluteRemoteCwd: Boolean = true,
    ): Pair<PrRpcTarget?, CoreValueResult.Failure?> {
        val parsedPr = prId?.trim()?.takeIf { it.isNotEmpty() }?.let { HostScopedThreadId.parse(it) }
        val rawPrId = parsedPr?.threadId?.trim()?.takeIf { it.isNotEmpty() }
        val prRef = if (prId != null) {
            val ref = rawPrId?.let { owner.parsePullRequestRef(it) }
            if (ref == null) {
                return null to CoreValueResult.Failure(
                    "Pull request ID must include repository and number (owner/repo#123).",
                )
            }
            ref
        } else {
            null
        }
        val parsedThread = threadId?.trim()?.takeIf { it.isNotEmpty() }?.let { HostScopedThreadId.parse(it) }
        val rawThreadId = parsedThread?.threadId?.trim()?.takeIf { it.isNotEmpty() }
        val explicitEnv = environmentId?.trim()?.takeIf { it.isNotEmpty() }
            ?: parsedThread?.environmentId?.trim()?.takeIf { it.isNotEmpty() }
            ?: parsedPr?.environmentId?.trim()?.takeIf { it.isNotEmpty() }
        val targetEnv = explicitEnv ?: owner.resolveRoute(null).first?.trim()?.takeIf { it.isNotEmpty() }
        val cleanMachineId = machineId?.trim()?.takeIf { it.isNotEmpty() }
        val (transportEnv, machineRef) = owner.resolveRoute(targetEnv, cleanMachineId)
        // Rust `remote_panel` (`unary.rs:31-45`, `remote_panel.rs:97-99`) unconditionally rejects
        // remote panel frames (`machine != null`) without a real `threadId`, and `watch_thread_pull_request`
        // (`forge_panel.rs:192-194`) always requires an actual thread ID (never a PR slug).
        if ((requireThread || machineRef != null) && rawThreadId == null) {
            return null to CoreValueResult.Failure(
                message = if (machineRef != null) {
                    "Remote pull request operations require a thread context on the target machine."
                } else {
                    "Watching a pull request requires a thread context."
                },
                isUnavailable = true,
                errorCode = "invalid_request",
            )
        }
        val cwdEnv = cleanMachineId ?: targetEnv
        val resolvedCwd = owner.resolveWorkspaceCwd(cwdEnv, rawThreadId, projectId = projectId, explicitCwd = explicitCwd)
        val cwd = if (resolvedCwd == "." && cwdEnv != targetEnv && targetEnv != null) {
            owner.resolveWorkspaceCwd(targetEnv, rawThreadId, projectId = projectId, explicitCwd = explicitCwd)
        } else {
            resolvedCwd
        }
        // `validate_peer_thread_cwd` (`validate.rs:124-129`) rejects non-absolute `cwd` on remote peers.
        if (machineRef != null && requireAbsoluteRemoteCwd && !isAbsolutePath(cwd)) {
            return null to CoreValueResult.Failure(
                message = "Remote pull request workspace path is unavailable.",
                isUnavailable = true,
                errorCode = "not_available",
            )
        }
        return PrRpcTarget(
            prRef = prRef,
            rawPrId = rawPrId,
            rawThreadId = rawThreadId,
            transportEnv = transportEnv,
            machineRef = machineRef,
            cwd = cwd,
        ) to null
    }

    suspend fun loadPullRequests(
        filter: PrFilter,
        environmentId: String? = null,
        threadId: String? = null,
        projectId: String? = null,
        explicitCwd: String? = null,
        machineId: String? = null,
    ): CoreValueResult<PrSnapshot> {
        val (target, err) = resolvePrRpcTarget(
            environmentId = environmentId,
            threadId = threadId,
            projectId = projectId,
            explicitCwd = explicitCwd,
            machineId = machineId,
        )
        if (err != null) return err
        val resolved = target!!
        val wireState = when (filter.state) {
            PrState.OPEN, PrState.DRAFT -> "open"
            PrState.CLOSED -> "closed"
            PrState.MERGED -> "merged"
            null -> "all"
        }
        val params = JSONObject().apply {
            put("cwd", resolved.cwd)
            put("state", wireState)
            put("involvement", "all")
            put("limit", 50)
            filter.repo?.takeIf { it.contains('/') }?.let { put("repository", it) }
            if (filter.state == PrState.DRAFT) put("draft", true)
            filter.searchQuery?.takeIf { it.isNotBlank() }?.let { put("query", it.trim()) }
            resolved.rawThreadId?.let { put("threadId", it) }
            resolved.machineRef?.let { put("machine", it) }
        }
        return owner.mapRpc(resolved.transportEnv, METHOD_PR_LIST, params, cid = owner.freshCid()) {
            parsePrSnapshot(it, filter)
        }
    }

    suspend fun loadPullRequestDetail(
        prId: String,
        environmentId: String? = null,
        threadId: String? = null,
        projectId: String? = null,
        explicitCwd: String? = null,
        machineId: String? = null,
    ): CoreValueResult<PrDetailItem> {
        val (target, err) = resolvePrRpcTarget(
            prId = prId,
            environmentId = environmentId,
            threadId = threadId,
            projectId = projectId,
            explicitCwd = explicitCwd,
            machineId = machineId,
        )
        if (err != null) return err
        val resolved = target!!
        val params = JSONObject().apply {
            put("cwd", resolved.cwd)
            put("pullRequest", resolved.prRef!!)
            put("includeDetail", true)
            resolved.rawThreadId?.let { put("threadId", it) }
            resolved.machineRef?.let { put("machine", it) }
        }
        return owner.mapRpc(resolved.transportEnv, METHOD_PR_GET, params, cid = owner.freshCid()) {
            parsePrDetail(it, resolved.rawPrId ?: prId)
        }
    }

    suspend fun setPullRequestWatched(
        prId: String,
        watched: Boolean,
        environmentId: String? = null,
        threadId: String? = null,
        machineId: String? = null,
    ): CoreValueResult<PrSummaryItem> {
        val (target, err) = resolvePrRpcTarget(
            prId = prId,
            environmentId = environmentId,
            threadId = threadId,
            machineId = machineId,
            requireThread = true,
            requireAbsoluteRemoteCwd = false,
        )
        if (err != null) return err
        val resolved = target!!
        val params = JSONObject().apply {
            put("threadId", resolved.rawThreadId!!)
            put("pullRequest", resolved.prRef!!)
            put("watching", watched)
            resolved.machineRef?.let { put("machine", it) }
        }
        return owner.mapRpc(resolved.transportEnv, METHOD_PR_WATCH, params, cid = owner.freshCid()) {
            parsePrSummary(it, resolved.rawPrId ?: prId, watched)
        }
    }

    suspend fun performPullRequestAction(
        prId: String,
        action: PrActionKind,
        environmentId: String? = null,
        threadId: String? = null,
        projectId: String? = null,
        explicitCwd: String? = null,
        machineId: String? = null,
    ): CoreValueResult<PrDetailItem> {
        val (target, err) = resolvePrRpcTarget(
            prId = prId,
            environmentId = environmentId,
            threadId = threadId,
            projectId = projectId,
            explicitCwd = explicitCwd,
            machineId = machineId,
        )
        if (err != null) return err
        val resolved = target!!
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
            put("cwd", resolved.cwd)
            put("pullRequest", resolved.prRef!!)
            put("input", actionInput)
            resolved.rawThreadId?.let { put("threadId", it) }
            resolved.machineRef?.let { put("machine", it) }
        }
        return owner.mapRpc(resolved.transportEnv, METHOD_PR_RUN_ACTION, params, cid = owner.freshCid()) {
            parsePrDetail(it, resolved.rawPrId ?: prId)
        }
    }
}
