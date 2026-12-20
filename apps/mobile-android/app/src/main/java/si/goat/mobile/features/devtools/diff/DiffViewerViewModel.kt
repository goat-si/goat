package si.goat.mobile.features.devtools.diff

import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.DiffCommitItem
import si.goat.mobile.features.devtools.DiffFileDetail
import si.goat.mobile.features.devtools.DiffFileSummaryItem
import si.goat.mobile.features.devtools.DiffHunkItem
import si.goat.mobile.features.devtools.DiffScope
import si.goat.mobile.features.devtools.DiffSnapshot
import si.goat.mobile.core.transport.FleetHubClient
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.library.GoatRemoteMachinesSource
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevParsers
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.devtools.PrReviewCommentItem
import si.goat.mobile.features.prs.data.PullRequestFileViewedChange
import si.goat.mobile.features.prs.data.PullRequestRef
import java.util.UUID

class DiffViewerViewModel(
    private val threadId: String? = null,
    initialScope: DiffScope = DiffScope.WORKING_TREE,
    initialFilePath: String? = null,
    coreClient: GoatCoreClient,
    private val scope: CoroutineScope? = null,
    private val environmentId: String? = null,
    initialRunId: String? = null,
    initialCommitSha: String? = null,
) : ViewModel() {

    private data class IssuedDiffRange(
        val from: String,
        val to: String,
        val filesByPath: Map<String, DiffFileSummaryItem>,
    )

    @Volatile
    private var activeClient: GoatCoreClient = coreClient

    private val activeScope: CoroutineScope
        get() = scope ?: viewModelScope

    private val _uiState = MutableStateFlow(
        DiffViewerUiState(
            selectedScope = initialScope,
            selectedRunId = initialRunId,
            selectedCommitSha = initialCommitSha,
            selectedFilePath = initialFilePath,
        ),
    )
    val uiState: StateFlow<DiffViewerUiState> = _uiState.asStateFlow()

    private var snapshotGeneration = 0L
    private var fileGeneration = 0L
    private val issuedRangeByScopeKey = mutableMapOf<String, IssuedDiffRange>()
    private val localReviewedByScopeAndPath = mutableMapOf<String, Boolean>()
    private val localCommentsByFile = mutableMapOf<String, MutableList<PrReviewCommentItem>>()
    private var cachedLinkedPrRef: PullRequestRef? = null
    private var linkedPrResolved = false

    internal fun attachClient(client: GoatCoreClient) {
        if (client !== activeClient) {
            activeClient = client
            issuedRangeByScopeKey.clear()
            cachedLinkedPrRef = null
            linkedPrResolved = false
        }
    }

    private fun resolvedEnvironmentId(): String? {
        val explicit = environmentId?.trim().orEmpty()
        if (explicit.isNotEmpty()) return explicit
        val parsedEnv = threadId?.let { HostScopedThreadId.parse(it).environmentId }.orEmpty()
        if (parsedEnv.isNotEmpty()) return parsedEnv
        val rawTid = rawThreadId()
        if (!rawTid.isNullOrBlank()) {
            val match = activeClient.workspace.value.threads.firstOrNull {
                it.id == threadId || HostScopedThreadId.parse(it.id, it.environmentId).threadId == rawTid
            }
            if (match != null && match.environmentId.isNotBlank()) return match.environmentId
        }
        return activeClient.workspace.value.hosts.firstOrNull { it.isActive }?.id
            ?: activeClient.workspace.value.hosts.firstOrNull()?.id
    }

    private fun rawThreadId(): String? =
        threadId?.let { HostScopedThreadId.parse(it).threadId }?.takeIf { it.isNotBlank() }

    private fun scopedThreadKey(): String? {
        val raw = rawThreadId() ?: return null
        val env = resolvedEnvironmentId().orEmpty()
        return if (env.isNotEmpty()) activeClient.threadKey(env, raw) else raw
    }

    private fun resolveTransportAndMachine(targetEnvId: String?): Pair<String?, JSONObject?> {
        val target = targetEnvId?.trim().orEmpty()
        if (target.isEmpty()) return null to null
        val catalogEnv = activeClient.newTaskCatalog.value.environments.firstOrNull { it.environmentId == target }
        val fleet = catalogEnv?.fleet
        if (fleet != null && fleet.transportEnvironmentId.isNotBlank() && fleet.transportEnvironmentId != target) {
            val machine = JSONObject()
                .put("nodeId", target)
                .put("name", catalogEnv.label.ifBlank { target })
            return fleet.transportEnvironmentId to machine
        }
        val remoteMachinesMap = (activeClient as? GoatRemoteMachinesSource)?.remoteMachines?.value.orEmpty()
        val peerDisplayName = remoteMachinesMap[target]
        if (!peerDisplayName.isNullOrBlank()) {
            val transportHub = (activeClient as? FleetHubClient)?.fleetHubId?.value
                ?.takeIf { it.isNotBlank() && it != target && it !in remoteMachinesMap }
                ?: activeClient.workspace.value.hosts
                    .firstOrNull { it.isActive && it.id != target && it.id !in remoteMachinesMap }?.id
                ?: activeClient.workspace.value.hosts
                    .firstOrNull { it.isOnline && it.id != target && it.id !in remoteMachinesMap }?.id
            val machine = JSONObject()
                .put("nodeId", target)
                .put("name", peerDisplayName)
            return transportHub to machine
        }
        return target to null
    }

    private fun rangeCacheKey(scope: DiffScope, runId: String?, commitSha: String?): String =
        "${scope.name}:${runId.orEmpty()}:${commitSha.orEmpty()}"

    private fun reviewedKey(scope: DiffScope, path: String): String = "${scope.name}::$path"

    private fun reviewedOverridesFor(scope: DiffScope): Map<String, Boolean> {
        val prefix = "${scope.name}::"
        return localReviewedByScopeAndPath.entries
            .filter { it.key.startsWith(prefix) }
            .associate { it.key.removePrefix(prefix) to it.value }
    }

    private fun wireScope(scope: DiffScope): String = when (scope) {
        DiffScope.WORKING_TREE -> "uncommitted"
        DiffScope.STAGED -> "staged"
        DiffScope.BRANCH_BASE -> "branch"
        DiffScope.TURN -> "turn"
        DiffScope.COMMIT -> "commit"
    }

    private suspend fun fetchVcsCommits(
        liveRpc: LiveViewHostRpc,
        rawTid: String,
        runId: String?,
    ): CoreValueResult<List<DiffCommitItem>> {
        val envId = resolvedEnvironmentId()
        val (transportEnv, machineRef) = resolveTransportAndMachine(envId)
        val params = JSONObject().apply {
            put("threadId", rawTid)
            runId?.trim()?.takeIf { it.isNotEmpty() }?.let { put("runId", it) }
            machineRef?.let { put("machine", it) }
        }
        return when (val res = liveRpc.performLiveViewRpc(transportEnv, LiveGoatCoreClientDevSurfaces.METHOD_VCS_COMMITS, params, null)) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> CoreValueResult.Success(LiveGoatCoreClientDevParsers.parseVcsCommits(res.value))
        }
    }

    private suspend fun fetchDiffSnapshot(
        scope: DiffScope,
        runId: String?,
        commitSha: String?,
    ): CoreValueResult<DiffSnapshot> {
        val liveRpc = activeClient as? LiveViewHostRpc
        val rawTid = rawThreadId()
        if (liveRpc == null || rawTid.isNullOrBlank()) {
            return activeClient.loadDiffSnapshot(scopedThreadKey() ?: threadId, scope)
        }
        var effectiveCommitSha = commitSha?.trim()?.takeIf { LiveGoatCoreClientDevSurfaces.isValidCommitSha(it) }
        if (scope == DiffScope.COMMIT && effectiveCommitSha == null) {
            when (val commitsRes = fetchVcsCommits(liveRpc, rawTid, runId)) {
                is CoreValueResult.Failure -> return commitsRes
                is CoreValueResult.Success -> {
                    val commits = commitsRes.value
                    _uiState.update { it.copy(commits = commits) }
                    effectiveCommitSha = commits.firstOrNull { LiveGoatCoreClientDevSurfaces.isValidCommitSha(it.sha) }?.sha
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

        val envId = resolvedEnvironmentId()
        val (transportEnv, machineRef) = resolveTransportAndMachine(envId)
        val params = JSONObject().apply {
            put("threadId", rawTid)
            put("scope", wireScope(scope))
            if (scope == DiffScope.TURN && !runId.isNullOrBlank()) put("runId", runId.trim())
            if (scope == DiffScope.COMMIT && effectiveCommitSha != null) put("commitSha", effectiveCommitSha)
            machineRef?.let { put("machine", it) }
        }
        return when (val res = liveRpc.performLiveViewRpc(transportEnv, LiveGoatCoreClientDevSurfaces.METHOD_VCS_DIFF, params, null)) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> {
                val parsed = LiveGoatCoreClientDevParsers.parseDiffSnapshot(
                    rawJson = res.value,
                    scope = scope,
                    reviewedOverrides = reviewedOverridesFor(scope),
                    requestedCommitSha = effectiveCommitSha,
                )
                if (!parsed.fromCommit.isNullOrBlank() && !parsed.toCommit.isNullOrBlank()) {
                    val range = IssuedDiffRange(
                        from = parsed.fromCommit,
                        to = parsed.toCommit,
                        filesByPath = parsed.files.associateBy { it.path },
                    )
                    issuedRangeByScopeKey[rangeCacheKey(scope, runId, effectiveCommitSha)] = range
                    if (parsed.activeRunId != null && parsed.activeRunId != runId) {
                        issuedRangeByScopeKey[rangeCacheKey(scope, parsed.activeRunId, effectiveCommitSha)] = range
                    }
                    if (effectiveCommitSha != commitSha) {
                        issuedRangeByScopeKey[rangeCacheKey(scope, runId, commitSha)] = range
                    }
                }
                CoreValueResult.Success(parsed)
            }
        }
    }

    private suspend fun fetchDiffFile(
        scope: DiffScope,
        path: String,
        runId: String?,
        commitSha: String?,
    ): CoreValueResult<DiffFileDetail> {
        val liveRpc = activeClient as? LiveViewHostRpc
        val rawTid = rawThreadId()
        if (liveRpc == null || rawTid.isNullOrBlank()) {
            return activeClient.loadDiffFile(scopedThreadKey() ?: threadId, scope, path)
        }
        val cacheKey = rangeCacheKey(scope, runId, commitSha)

        suspend fun resolveRange(forceRefresh: Boolean): CoreValueResult<IssuedDiffRange> {
            if (!forceRefresh) {
                issuedRangeByScopeKey[cacheKey]?.let { return CoreValueResult.Success(it) }
            }
            return when (val snapRes = fetchDiffSnapshot(scope, runId, commitSha)) {
                is CoreValueResult.Failure -> snapRes
                is CoreValueResult.Success -> {
                    val snap = snapRes.value
                    val from = snap.fromCommit?.takeIf { it.isNotBlank() }
                    val to = snap.toCommit?.takeIf { it.isNotBlank() }
                    if (from == null || to == null) {
                        CoreValueResult.Failure(snap.message ?: "Diff commit range is unavailable for this scope.")
                    } else {
                        val range = IssuedDiffRange(from, to, snap.files.associateBy { it.path })
                        issuedRangeByScopeKey[cacheKey] = range
                        CoreValueResult.Success(range)
                    }
                }
            }
        }

        suspend fun requestContents(range: IssuedDiffRange): CoreValueResult<DiffFileDetail> {
            val fileMeta = range.filesByPath[path]
            if (fileMeta?.isBinary == true) {
                return CoreValueResult.Success(
                    DiffFileDetail(summary = fileMeta, hunks = emptyList()),
                )
            }
            val oldPath = fileMeta?.oldPath?.takeIf { it.isNotBlank() } ?: path
            val changeType = fileMeta?.resolvedWireChangeType ?: "change"
            val envId = resolvedEnvironmentId()
            val (transportEnv, machineRef) = resolveTransportAndMachine(envId)
            val params = JSONObject().apply {
                put("threadId", rawTid)
                put("from", range.from)
                put("to", range.to)
                put("oldPath", oldPath)
                put("newPath", path)
                put("changeType", changeType)
                machineRef?.let { put("machine", it) }
            }
            return when (val res = liveRpc.performLiveViewRpc(transportEnv, LiveGoatCoreClientDevSurfaces.METHOD_VCS_DIFF_FILE_CONTENTS, params, null)) {
                is CoreValueResult.Failure -> res
                is CoreValueResult.Success -> CoreValueResult.Success(
                    LiveGoatCoreClientDevParsers.parseDiffFileDetail(
                        rawJson = res.value,
                        path = path,
                        oldPath = oldPath.takeIf { it != path },
                        wireChangeType = changeType,
                    ),
                )
            }
        }

        val initialRange = when (val r = resolveRange(forceRefresh = false)) {
            is CoreValueResult.Failure -> return r
            is CoreValueResult.Success -> r.value
        }
        val firstAttempt = requestContents(initialRange)
        if (firstAttempt is CoreValueResult.Failure &&
            (firstAttempt.message.contains("ask vcs_diff first", ignoreCase = true) ||
                firstAttempt.errorCode.equals("bad_frame", ignoreCase = true))
        ) {
            val refreshed = when (val r = resolveRange(forceRefresh = true)) {
                is CoreValueResult.Failure -> return r
                is CoreValueResult.Success -> r.value
            }
            return requestContents(refreshed)
        }
        return firstAttempt
    }

    private suspend fun resolveLinkedPrRef(): PullRequestRef? {
        if (linkedPrResolved) return cachedLinkedPrRef
        val envId = resolvedEnvironmentId()?.takeIf { it.isNotBlank() } ?: return null
        val rawTid = rawThreadId()?.takeIf { it.isNotBlank() } ?: return null
        val linked = runCatching { activeClient.loadThreadPullRequests(envId, rawTid) }.getOrNull()
        if (linked !is CoreValueResult.Success) {
            return null
        }
        val first = linked.value.firstOrNull()
        if (first != null && first.repository.contains('/') && first.number > 0) {
            cachedLinkedPrRef = PullRequestRef(
                environmentId = envId,
                projectId = first.projectId.orEmpty(),
                repository = first.repository,
                number = first.number,
            )
            linkedPrResolved = true
            return cachedLinkedPrRef
        }
        linkedPrResolved = true
        return null
    }

    private suspend fun fetchCommentsForFile(path: String): List<PrReviewCommentItem> {
        val local = localCommentsByFile[path].orEmpty()
        val remoteFromCore = (activeClient.loadDiffReviewComments(scopedThreadKey() ?: threadId, path) as? CoreValueResult.Success)
            ?.value
            .orEmpty()
        val remoteFromPr = if (activeClient is LiveViewHostRpc && remoteFromCore.isEmpty()) {
            val prRef = resolveLinkedPrRef()
            val activity = prRef?.let { ref ->
                (runCatching { activeClient.loadPullRequestActivity(ref) }.getOrNull() as? CoreValueResult.Success)?.value
            }
            activity?.conversationThreads.orEmpty()
                .filter { it.path == path }
                .flatMap { thread ->
                    thread.comments.map { comment ->
                        PrReviewCommentItem(
                            commentId = comment.id,
                            author = comment.author?.login?.ifBlank { "Reviewer" } ?: "Reviewer",
                            body = comment.body,
                            path = thread.path ?: path,
                            line = thread.line ?: comment.originalLine,
                            resolved = thread.isResolved,
                        )
                    }
                }
        } else {
            emptyList()
        }
        val merged = LinkedHashMap<String, PrReviewCommentItem>()
        for (c in remoteFromCore) merged[c.commentId] = c
        for (c in remoteFromPr) merged.putIfAbsent(c.commentId, c)
        for (c in local) merged[c.commentId] = c
        return merged.values.toList()
    }

    fun load() {
        val gen = ++snapshotGeneration
        val currentState = _uiState.value
        val currentScope = currentState.selectedScope
        val runId = currentState.selectedRunId
        val commitSha = currentState.selectedCommitSha
        _uiState.update { it.copy(snapshotState = DiffViewerLoadState.Loading, actionBannerMessage = null) }
        activeScope.launch {
            when (val result = fetchDiffSnapshot(currentScope, runId, commitSha)) {
                is CoreValueResult.Failure -> {
                    if (gen != snapshotGeneration) return@launch
                    _uiState.update {
                        it.copy(
                            snapshotState = DiffViewerLoadState.Failed(result.message),
                            fileState = DiffFileLoadState.Idle,
                        )
                    }
                }
                is CoreValueResult.Success -> {
                    if (gen != snapshotGeneration) return@launch
                    val snap = result.value
                    _uiState.update {
                        it.copy(
                            snapshotState = DiffViewerLoadState.Loaded(snap),
                            selectedRunId = snap.activeRunId ?: it.selectedRunId,
                            selectedCommitSha = snap.activeCommitSha ?: it.selectedCommitSha,
                        )
                    }
                    val existing = _uiState.value.selectedFilePath
                    val targetPath = when {
                        existing != null && snap.files.any { it.path == existing } -> existing
                        snap.files.isNotEmpty() -> snap.files.first().path
                        else -> null
                    }
                    if (targetPath != null) {
                        loadFile(targetPath)
                    } else {
                        ++fileGeneration
                        _uiState.update {
                            it.copy(
                                selectedFilePath = null,
                                fileState = DiffFileLoadState.Idle,
                                reviewComments = emptyList(),
                            )
                        }
                    }
                }
            }
        }
    }

    fun selectScope(nextScope: DiffScope) {
        if (_uiState.value.selectedScope == nextScope && _uiState.value.snapshot != null) return
        ++fileGeneration
        _uiState.update {
            it.copy(
                selectedScope = nextScope,
                selectedFilePath = null,
                collapsedHunkIds = emptySet(),
            )
        }
        load()
    }

    fun selectTurn(runId: String) {
        val trimmed = runId.trim()
        if (trimmed.isEmpty()) return
        ++fileGeneration
        _uiState.update {
            it.copy(
                selectedScope = DiffScope.TURN,
                selectedRunId = trimmed,
                selectedFilePath = null,
                collapsedHunkIds = emptySet(),
            )
        }
        load()
    }

    fun selectCommit(commitSha: String) {
        val trimmed = commitSha.trim()
        if (trimmed.isEmpty()) return
        ++fileGeneration
        _uiState.update {
            it.copy(
                selectedScope = DiffScope.COMMIT,
                selectedCommitSha = trimmed,
                selectedFilePath = null,
                collapsedHunkIds = emptySet(),
            )
        }
        load()
    }

    fun loadFile(path: String) {
        val gen = ++fileGeneration
        val currentState = _uiState.value
        val currentScope = currentState.selectedScope
        _uiState.update {
            it.copy(
                selectedFilePath = path,
                collapsedHunkIds = emptySet(),
                fileState = DiffFileLoadState.Loading,
            )
        }
        activeScope.launch {
            val fileResult = fetchDiffFile(
                scope = currentScope,
                path = path,
                runId = currentState.selectedRunId,
                commitSha = currentState.selectedCommitSha,
            )
            val comments = fetchCommentsForFile(path)
            if (gen != fileGeneration) return@launch
            when (fileResult) {
                is CoreValueResult.Failure -> {
                    _uiState.update {
                        it.copy(
                            fileState = DiffFileLoadState.Failed(fileResult.message),
                            reviewComments = comments,
                        )
                    }
                }
                is CoreValueResult.Success -> {
                    _uiState.update {
                        it.copy(
                            fileState = DiffFileLoadState.Loaded(fileResult.value),
                            reviewComments = comments,
                        )
                    }
                }
            }
        }
    }

    fun toggleReviewed(path: String) {
        val currentState = _uiState.value
        val currentScope = currentState.selectedScope
        val gen = snapshotGeneration
        val currentlyReviewed = currentState.snapshot?.files?.firstOrNull { it.path == path }?.reviewed
            ?: localReviewedByScopeAndPath[reviewedKey(currentScope, path)]
            ?: false
        val desiredNext = !currentlyReviewed
        activeScope.launch {
            val toggled: CoreValueResult<Boolean> = if (activeClient is LiveViewHostRpc) {
                val prRef = resolveLinkedPrRef()
                if (prRef != null) {
                    when (val setRes = activeClient.setPullRequestFilesViewed(prRef, listOf(PullRequestFileViewedChange(path, desiredNext)))) {
                        is CoreValueResult.Failure -> setRes
                        is CoreValueResult.Success -> {
                            localReviewedByScopeAndPath[reviewedKey(currentScope, path)] = desiredNext
                            CoreValueResult.Success(desiredNext)
                        }
                    }
                } else {
                    localReviewedByScopeAndPath[reviewedKey(currentScope, path)] = desiredNext
                    CoreValueResult.Success(desiredNext)
                }
            } else {
                activeClient.toggleDiffFileReviewed(scopedThreadKey() ?: threadId, currentScope, path)
            }
            when (toggled) {
                is CoreValueResult.Failure -> {
                    if (gen != snapshotGeneration || _uiState.value.selectedScope != currentScope) return@launch
                    _uiState.update { it.copy(actionBannerMessage = toggled.message) }
                }
                is CoreValueResult.Success -> {
                    localReviewedByScopeAndPath[reviewedKey(currentScope, path)] = toggled.value
                    val snapRes = if (activeClient is LiveViewHostRpc) {
                        null
                    } else {
                        activeClient.loadDiffSnapshot(scopedThreadKey() ?: threadId, currentScope)
                    }
                    val fileRes = if (activeClient !is LiveViewHostRpc && _uiState.value.selectedFilePath == path) {
                        activeClient.loadDiffFile(scopedThreadKey() ?: threadId, currentScope, path)
                    } else {
                        null
                    }
                    if (gen != snapshotGeneration || _uiState.value.selectedScope != currentScope) return@launch
                    _uiState.update { current ->
                        val nextSnapshotState = when {
                            snapRes is CoreValueResult.Success -> DiffViewerLoadState.Loaded(snapRes.value)
                            current.snapshot != null -> {
                                val updatedFiles = current.snapshot!!.files.map { file ->
                                    if (file.path == path) file.copy(reviewed = toggled.value) else file
                                }
                                DiffViewerLoadState.Loaded(
                                    current.snapshot!!.copy(
                                        reviewedFiles = updatedFiles.count { it.reviewed },
                                        files = updatedFiles,
                                    ),
                                )
                            }
                            else -> current.snapshotState
                        }
                        val updatedFileState = if (current.selectedFilePath == path) {
                            when {
                                fileRes is CoreValueResult.Success -> DiffFileLoadState.Loaded(fileRes.value)
                                current.selectedFileDetail != null -> DiffFileLoadState.Loaded(
                                    current.selectedFileDetail!!.copy(
                                        summary = current.selectedFileDetail!!.summary.copy(reviewed = toggled.value),
                                    ),
                                )
                                else -> current.fileState
                            }
                        } else {
                            current.fileState
                        }
                        current.copy(
                            snapshotState = nextSnapshotState,
                            fileState = updatedFileState,
                            actionBannerMessage = if (toggled.value) {
                                "Marked ${shortFileName(path)} reviewed."
                            } else {
                                "Marked ${shortFileName(path)} unreviewed."
                            },
                        )
                    }
                }
            }
        }
    }

    /**
     * Submits a header or line review comment into the thread with real file/line `<review_comment>`
     * context (S6-05), surfacing host refusals instead of silently dropping or clipboard-only fallback.
     */
    fun submitReviewComment(target: DiffLineCommentTarget?, commentBody: String) {
        val trimmed = commentBody.trim()
        if (trimmed.isEmpty()) return
        val threadKey = scopedThreadKey()
        if (threadKey.isNullOrBlank()) {
            _uiState.update {
                it.copy(actionBannerMessage = "Cannot submit review comment without an active thread.")
            }
            return
        }
        val state = _uiState.value
        val scopeId = wireScope(state.selectedScope)
        val scopeTitle = state.selectedScope.label
        val resolvedPath = target?.filePath?.takeIf { it.isNotBlank() } ?: state.selectedFilePath
        val formatted = ReviewCommentFormatter.format(
            scopeId = scopeId,
            scopeTitle = scopeTitle,
            filePath = resolvedPath,
            target = target,
            commentBody = trimmed,
        )
        _uiState.update { it.copy(isSubmittingComment = true, actionBannerMessage = null) }
        activeScope.launch {
            val result = try {
                activeClient.sendMessage(threadKey, formatted)
            } catch (ex: Exception) {
                CoreActionResult.Unavailable(ex.message ?: "Failed to submit review comment.")
            }
            when (result) {
                is CoreActionResult.Accepted, is CoreActionResult.QueuedOffline -> {
                    val postedPath = resolvedPath.orEmpty()
                    val created = PrReviewCommentItem(
                        commentId = "local-${UUID.randomUUID()}",
                        author = "You",
                        body = trimmed,
                        path = postedPath,
                        line = target?.unifiedLineNumber,
                        resolved = false,
                    )
                    if (postedPath.isNotEmpty()) {
                        localCommentsByFile.getOrPut(postedPath) { mutableListOf() }.add(created)
                    }
                    ReviewCommentSelectionStore.clear()
                    val banner = if (result is CoreActionResult.QueuedOffline) {
                        "Queued review comment for delivery."
                    } else {
                        "Posted review comment."
                    }
                    _uiState.update { current ->
                        val nextComments = if (postedPath.isNotEmpty() && current.selectedFilePath == postedPath) {
                            current.reviewComments + created
                        } else {
                            current.reviewComments
                        }
                        current.copy(
                            isSubmittingComment = false,
                            reviewComments = nextComments,
                            actionBannerMessage = banner,
                        )
                    }
                }
                is CoreActionResult.Rejected -> {
                    _uiState.update {
                        it.copy(
                            isSubmittingComment = false,
                            actionBannerMessage = result.message.ifBlank {
                                result.reason ?: "Failed to submit review comment."
                            },
                        )
                    }
                }
                is CoreActionResult.Unavailable -> {
                    _uiState.update {
                        it.copy(isSubmittingComment = false, actionBannerMessage = result.reason)
                    }
                }
            }
        }
    }

    fun updateSearchQuery(query: String) {
        _uiState.update { it.copy(searchQuery = query) }
    }

    fun selectReviewFilter(filter: DiffReviewFilter) {
        _uiState.update { it.copy(reviewFilter = filter) }
    }

    fun resetFilters() {
        _uiState.update { it.copy(searchQuery = "", reviewFilter = DiffReviewFilter.ALL) }
    }

    fun dismissActionBanner() {
        _uiState.update { it.copy(actionBannerMessage = null) }
    }

    fun toggleHunkExpanded(hunkId: String) {
        _uiState.update { current ->
            val next = if (hunkId in current.collapsedHunkIds) {
                current.collapsedHunkIds - hunkId
            } else {
                current.collapsedHunkIds + hunkId
            }
            current.copy(collapsedHunkIds = next)
        }
    }

    fun setAllHunksExpanded(expanded: Boolean) {
        val hunks = _uiState.value.selectedFileDetail?.hunks ?: return
        _uiState.update {
            it.copy(collapsedHunkIds = if (expanded) emptySet() else hunks.mapTo(mutableSetOf()) { h -> h.id })
        }
    }

    fun copySelectedFileDiff(): String? {
        val detail = _uiState.value.selectedFileDetail ?: return null
        val formatted = DiffClipboardFormatter.formatFile(detail)
        _uiState.update {
            it.copy(
                lastCopiedText = formatted,
                actionBannerMessage = "Copied diff for ${shortFileName(detail.summary.path)}.",
            )
        }
        return formatted
    }

    fun copyHunk(hunk: DiffHunkItem): String {
        val formatted = DiffClipboardFormatter.formatHunk(hunk)
        _uiState.update {
            it.copy(
                lastCopiedText = formatted,
                actionBannerMessage = "Copied hunk ${hunk.oldStart}→${hunk.newStart}.",
            )
        }
        return formatted
    }

    fun commentsFor(hunk: DiffHunkItem): List<PrReviewCommentItem> {
        return _uiState.value.reviewComments.filter { comment ->
            val line = comment.line ?: return@filter false
            val matchesNew = hunk.newCount > 0 && line in hunk.newStart..(hunk.newStart + hunk.newCount - 1)
            val matchesOld = hunk.oldCount > 0 && line in hunk.oldStart..(hunk.oldStart + hunk.oldCount - 1)
            matchesNew || matchesOld
        }
    }

    private fun shortFileName(path: String): String = path.substringAfterLast('/')

    companion object {
        fun factory(
            threadId: String?,
            initialScope: DiffScope = DiffScope.WORKING_TREE,
            coreClient: GoatCoreClient,
            environmentId: String? = null,
            initialRunId: String? = null,
            initialCommitSha: String? = null,
        ): ViewModelProvider.Factory = object : ViewModelProvider.Factory {
            @Suppress("UNCHECKED_CAST")
            override fun <T : ViewModel> create(modelClass: Class<T>): T {
                require(modelClass.isAssignableFrom(DiffViewerViewModel::class.java)) {
                    "Unsupported ViewModel class: ${modelClass.name}"
                }
                return DiffViewerViewModel(
                    threadId = threadId,
                    initialScope = initialScope,
                    coreClient = coreClient,
                    environmentId = environmentId,
                    initialRunId = initialRunId,
                    initialCommitSha = initialCommitSha,
                ) as T
            }
        }
    }
}
