package si.goat.mobile.features.devtools.diff

import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.viewModelScope
import java.util.UUID
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.transport.FleetHubClient
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.DiffCommitItem
import si.goat.mobile.features.devtools.DiffFileDetail
import si.goat.mobile.features.devtools.DiffFileSummaryItem
import si.goat.mobile.features.devtools.DiffHunkItem
import si.goat.mobile.features.devtools.DiffScope
import si.goat.mobile.features.devtools.DiffSnapshot
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevParsers
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces
import si.goat.mobile.features.devtools.PrReviewCommentItem
import si.goat.mobile.features.library.GoatRemoteMachinesSource
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.prs.data.PullRequestFileViewedChange
import si.goat.mobile.features.prs.data.PullRequestRef
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerSelection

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

    private data class IssuedDiffRange(val from: String, val to: String, val filesByPath: Map<String, DiffFileSummaryItem>)

    @Volatile
    private var activeClient: GoatCoreClient = coreClient
    private val activeScope: CoroutineScope get() = scope ?: viewModelScope

    private val _uiState = MutableStateFlow(
        DiffViewerUiState(
            selectedScope = initialScope,
            selectedRunId = initialRunId,
            selectedCommitSha = initialCommitSha,
            selectedFilePath = initialFilePath,
        ),
    )
    val uiState: StateFlow<DiffViewerUiState> = _uiState.asStateFlow()

    internal val diffReadStore: RustWave2DiffReadStoreAdapter = RustWave2DiffReadStoreAdapter.create()
    private var snapshotGeneration = 0L
    private var fileGeneration = 0L
    private val issuedRangeByScopeKey = mutableMapOf<String, IssuedDiffRange>()
    private val localReviewedByScopeAndPath = mutableMapOf<String, Boolean>()
    private val localCommentsByFile = mutableMapOf<String, MutableList<PrReviewCommentItem>>()
    private var cachedLinkedPrRef: PullRequestRef? = null
    private var linkedPrResolved = false

    suspend fun collectInlinePrOutcomes() {
        DiffReviewCommentDispatcher.outcomes.collect { event ->
            val expectedKey = scopedThreadKey() ?: return@collect
            if (event.threadKey != expectedKey) return@collect
            when (val outcome = event.outcome) {
                is DiffInlinePrCommentOutcome.Posted -> _uiState.update {
                    it.copy(actionBannerMessage = "Posted review comment & PR #${outcome.ref.number} inline comment.")
                }
                is DiffInlinePrCommentOutcome.Failed -> _uiState.update {
                    it.copy(actionBannerMessage = "Posted to thread; PR inline comment failed: ${outcome.message}")
                }
                is DiffInlinePrCommentOutcome.NoLinkedPr, is DiffInlinePrCommentOutcome.Skipped -> Unit
            }
        }
    }

    internal fun attachClient(client: GoatCoreClient) {
        if (client !== activeClient) {
            activeClient = client
            issuedRangeByScopeKey.clear()
            FfiDiffScope.entries.forEach { diffReadStore.clearScope(it) }
            cachedLinkedPrRef = null
            linkedPrResolved = false
        }
    }

    private fun resolvedEnvironmentId(): String? {
        environmentId?.trim()?.takeIf { it.isNotEmpty() }?.let { return it }
        threadId?.let { HostScopedThreadId.parse(it).environmentId }?.takeIf { it.isNotEmpty() }?.let { return it }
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

    private fun rawThreadId(): String? = threadId?.let { HostScopedThreadId.parse(it).threadId }?.takeIf { it.isNotBlank() }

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
            return fleet.transportEnvironmentId to JSONObject().put("nodeId", target).put("name", catalogEnv.label.ifBlank { target })
        }
        val remoteMachinesMap = (activeClient as? GoatRemoteMachinesSource)?.remoteMachines?.value.orEmpty()
        val peerName = remoteMachinesMap[target]
        if (!peerName.isNullOrBlank()) {
            val transportHub = (activeClient as? FleetHubClient)?.fleetHubId?.value
                ?.takeIf { it.isNotBlank() && it != target && it !in remoteMachinesMap }
                ?: activeClient.workspace.value.hosts.firstOrNull { it.isActive && it.id != target && it.id !in remoteMachinesMap }?.id
                ?: activeClient.workspace.value.hosts.firstOrNull { it.isOnline && it.id != target && it.id !in remoteMachinesMap }?.id
            return transportHub to JSONObject().put("nodeId", target).put("name", peerName)
        }
        return target to null
    }

    private fun rangeCacheKey(scope: DiffScope, runId: String?, commitSha: String?): String =
        "${scope.name}:${runId.orEmpty()}:${commitSha.orEmpty()}"

    private fun reviewedKey(scope: DiffScope, path: String): String = "${scope.name}::$path"

    private fun recordReviewed(scope: DiffScope, path: String, reviewed: Boolean) {
        localReviewedByScopeAndPath[reviewedKey(scope, path)] = reviewed
        diffReadStore.toFfiScope(scope)?.let { diffReadStore.setReviewed(it, path, reviewed) }
    }

    private fun reviewedOverridesFor(scope: DiffScope): Map<String, Boolean> {
        val merged = linkedMapOf<String, Boolean>()
        diffReadStore.toFfiScope(scope)?.let { ffiScope ->
            diffReadStore.fileTreeSummary(ffiScope).getOrNull()?.forEach { if (it.reviewed) merged[it.path] = true }
        }
        val prefix = "${scope.name}::"
        localReviewedByScopeAndPath.forEach { (k, v) -> if (k.startsWith(prefix)) merged[k.removePrefix(prefix)] = v }
        return merged
    }

    private fun wireScope(scope: DiffScope): String = when (scope) {
        DiffScope.WORKING_TREE -> "uncommitted"
        DiffScope.STAGED -> "staged"
        DiffScope.BRANCH_BASE -> "branch"
        DiffScope.TURN -> "turn"
        DiffScope.COMMIT -> "commit"
    }

    private suspend fun fetchVcsCommits(liveRpc: LiveViewHostRpc, rawTid: String, runId: String?): CoreValueResult<List<DiffCommitItem>> {
        val (transportEnv, machineRef) = resolveTransportAndMachine(resolvedEnvironmentId())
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

    private suspend fun fetchDiffSnapshot(scope: DiffScope, runId: String?, commitSha: String?): CoreValueResult<DiffSnapshot> {
        val liveRpc = activeClient as? LiveViewHostRpc
        val rawTid = rawThreadId()
        if (liveRpc == null || rawTid.isNullOrBlank()) return activeClient.loadDiffSnapshot(scopedThreadKey() ?: threadId, scope)

        var effectiveCommitSha = commitSha?.trim()?.takeIf { LiveGoatCoreClientDevSurfaces.isValidCommitSha(it) }
        if (scope == DiffScope.COMMIT && effectiveCommitSha == null) {
            when (val commitsRes = fetchVcsCommits(liveRpc, rawTid, runId)) {
                is CoreValueResult.Failure -> return commitsRes
                is CoreValueResult.Success -> {
                    _uiState.update { it.copy(commits = commitsRes.value) }
                    effectiveCommitSha = commitsRes.value.firstOrNull { LiveGoatCoreClientDevSurfaces.isValidCommitSha(it.sha) }?.sha
                        ?: return CoreValueResult.Success(DiffSnapshot(DiffScope.COMMIT, 1L, 0, 0, 0, 0, emptyList(), message = "No commits available to inspect."))
                }
            }
        }
        val (transportEnv, machineRef) = resolveTransportAndMachine(resolvedEnvironmentId())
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
                val parsed = LiveGoatCoreClientDevParsers.parseDiffSnapshot(res.value, scope, reviewedOverridesFor(scope), effectiveCommitSha)
                if (!parsed.fromCommit.isNullOrBlank() && !parsed.toCommit.isNullOrBlank()) {
                    val range = IssuedDiffRange(parsed.fromCommit, parsed.toCommit, parsed.files.associateBy { it.path })
                    issuedRangeByScopeKey[rangeCacheKey(scope, runId, effectiveCommitSha)] = range
                    if (parsed.activeRunId != null && parsed.activeRunId != runId) {
                        issuedRangeByScopeKey[rangeCacheKey(scope, parsed.activeRunId, effectiveCommitSha)] = range
                    }
                    if (effectiveCommitSha != commitSha) issuedRangeByScopeKey[rangeCacheKey(scope, runId, commitSha)] = range
                }
                CoreValueResult.Success(parsed)
            }
        }
    }

    private suspend fun fetchDiffFile(scope: DiffScope, path: String, runId: String?, commitSha: String?): CoreValueResult<DiffFileDetail> {
        val liveRpc = activeClient as? LiveViewHostRpc
        val rawTid = rawThreadId()
        if (liveRpc == null || rawTid.isNullOrBlank()) return activeClient.loadDiffFile(scopedThreadKey() ?: threadId, scope, path)
        val cacheKey = rangeCacheKey(scope, runId, commitSha)

        suspend fun resolveRange(forceRefresh: Boolean): CoreValueResult<IssuedDiffRange> {
            if (!forceRefresh) issuedRangeByScopeKey[cacheKey]?.let { return CoreValueResult.Success(it) }
            return when (val snapRes = fetchDiffSnapshot(scope, runId, commitSha)) {
                is CoreValueResult.Failure -> snapRes
                is CoreValueResult.Success -> {
                    val from = snapRes.value.fromCommit?.takeIf { it.isNotBlank() }
                    val to = snapRes.value.toCommit?.takeIf { it.isNotBlank() }
                    if (from == null || to == null) CoreValueResult.Failure(snapRes.value.message ?: "Diff commit range is unavailable for this scope.")
                    else IssuedDiffRange(from, to, snapRes.value.files.associateBy { it.path }).also { issuedRangeByScopeKey[cacheKey] = it }.let { CoreValueResult.Success(it) }
                }
            }
        }

        suspend fun requestContents(range: IssuedDiffRange): CoreValueResult<DiffFileDetail> {
            val fileMeta = range.filesByPath[path]
            if (fileMeta?.isBinary == true) return CoreValueResult.Success(DiffFileDetail(summary = fileMeta, hunks = emptyList()))
            val oldPath = fileMeta?.oldPath?.takeIf { it.isNotBlank() } ?: path
            val changeType = fileMeta?.resolvedWireChangeType ?: "change"
            val (transportEnv, machineRef) = resolveTransportAndMachine(resolvedEnvironmentId())
            val params = JSONObject().apply {
                put("threadId", rawTid); put("from", range.from); put("to", range.to)
                put("oldPath", oldPath); put("newPath", path); put("changeType", changeType)
                machineRef?.let { put("machine", it) }
            }
            return when (val res = liveRpc.performLiveViewRpc(transportEnv, LiveGoatCoreClientDevSurfaces.METHOD_VCS_DIFF_FILE_CONTENTS, params, null)) {
                is CoreValueResult.Failure -> res
                is CoreValueResult.Success -> CoreValueResult.Success(
                    LiveGoatCoreClientDevParsers.parseDiffFileDetail(res.value, path, oldPath.takeIf { it != path }, changeType),
                )
            }
        }

        val initialRange = when (val r = resolveRange(forceRefresh = false)) {
            is CoreValueResult.Failure -> return r
            is CoreValueResult.Success -> r.value
        }
        val firstAttempt = requestContents(initialRange)
        if (firstAttempt is CoreValueResult.Failure &&
            (firstAttempt.message.contains("ask vcs_diff first", ignoreCase = true) || firstAttempt.errorCode.equals("bad_frame", ignoreCase = true))
        ) {
            return when (val r = resolveRange(forceRefresh = true)) {
                is CoreValueResult.Failure -> r
                is CoreValueResult.Success -> requestContents(r.value)
            }
        }
        return firstAttempt
    }

    private suspend fun resolveLinkedPrRef(): PullRequestRef? {
        if (linkedPrResolved) return cachedLinkedPrRef
        val envId = resolvedEnvironmentId()?.takeIf { it.isNotBlank() } ?: return null
        val rawTid = rawThreadId()?.takeIf { it.isNotBlank() } ?: return null
        cachedLinkedPrRef = DiffReviewCommentDispatcher.resolveLinkedPrRef(activeClient, envId, rawTid)
        linkedPrResolved = true
        return cachedLinkedPrRef
    }

    private suspend fun fetchCommentsForFile(path: String): List<PrReviewCommentItem> {
        val remoteFromCore = (activeClient.loadDiffReviewComments(scopedThreadKey() ?: threadId, path) as? CoreValueResult.Success)?.value.orEmpty()
        val remoteFromPr = if (activeClient is LiveViewHostRpc && remoteFromCore.isEmpty()) {
            val activity = resolveLinkedPrRef()?.let { (runCatching { activeClient.loadPullRequestActivity(it) }.getOrNull() as? CoreValueResult.Success)?.value }
            activity?.conversationThreads.orEmpty().filter { it.path == path }.flatMap { t ->
                t.comments.map { c ->
                    PrReviewCommentItem(c.id, c.author?.login?.ifBlank { "Reviewer" } ?: "Reviewer", c.body, t.path ?: path, t.line ?: c.originalLine, t.isResolved)
                }
            }
        } else {
            emptyList()
        }
        val merged = LinkedHashMap<String, PrReviewCommentItem>()
        remoteFromCore.forEach { merged[it.commentId] = it }
        remoteFromPr.forEach { merged.putIfAbsent(it.commentId, it) }
        localCommentsByFile[path].orEmpty().forEach { merged[it.commentId] = it }
        return merged.values.toList()
    }

    fun load(isRefresh: Boolean = false) {
        val gen = ++snapshotGeneration
        val s = _uiState.value
        _uiState.update {
            if (isRefresh && it.snapshot != null) {
                it.copy(isRefreshing = true, actionBannerMessage = null)
            } else {
                it.copy(snapshotState = DiffViewerLoadState.Loading, isRefreshing = isRefresh, actionBannerMessage = null)
            }
        }
        activeScope.launch {
            try {
                when (val result = fetchDiffSnapshot(s.selectedScope, s.selectedRunId, s.selectedCommitSha)) {
                    is CoreValueResult.Failure -> if (gen == snapshotGeneration) {
                        _uiState.update {
                            if (isRefresh && it.snapshot != null) {
                                it.copy(isRefreshing = false, actionBannerMessage = result.message)
                            } else {
                                it.copy(snapshotState = DiffViewerLoadState.Failed(result.message), fileState = DiffFileLoadState.Idle, isRefreshing = false)
                            }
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
                                isRefreshing = false,
                            )
                        }
                        val existing = _uiState.value.selectedFilePath
                        val targetPath = when {
                            existing != null && snap.files.any { it.path == existing } -> existing
                            snap.files.isNotEmpty() -> snap.files.first().path
                            else -> null
                        }
                        if (targetPath != null) loadFile(targetPath) else {
                            ++fileGeneration
                            _uiState.update { it.copy(selectedFilePath = null, fileState = DiffFileLoadState.Idle, reviewComments = emptyList()) }
                        }
                    }
                }
            } finally {
                if (gen == snapshotGeneration) _uiState.update { if (it.isRefreshing) it.copy(isRefreshing = false) else it }
            }
        }
    }

    fun refresh() {
        if (_uiState.value.isRefreshing) return
        load(isRefresh = true)
    }

    fun toggleWordWrap() {
        _uiState.update { it.copy(wordWrap = !it.wordWrap) }
    }

    fun setWordWrap(enabled: Boolean) {
        _uiState.update { it.copy(wordWrap = enabled) }
    }

    fun selectScope(nextScope: DiffScope) {
        if (_uiState.value.selectedScope == nextScope && _uiState.value.snapshot != null) return
        ++fileGeneration
        _uiState.update { it.copy(selectedScope = nextScope, selectedFilePath = null, collapsedHunkIds = emptySet()) }
        load()
    }

    fun selectTurn(runId: String) {
        val trimmed = runId.trim(); if (trimmed.isEmpty()) return
        ++fileGeneration
        _uiState.update { it.copy(selectedScope = DiffScope.TURN, selectedRunId = trimmed, selectedFilePath = null, collapsedHunkIds = emptySet()) }
        load()
    }

    fun selectCommit(commitSha: String) {
        val trimmed = commitSha.trim(); if (trimmed.isEmpty()) return
        ++fileGeneration
        _uiState.update { it.copy(selectedScope = DiffScope.COMMIT, selectedCommitSha = trimmed, selectedFilePath = null, collapsedHunkIds = emptySet()) }
        load()
    }

    fun loadFile(path: String) {
        val gen = ++fileGeneration
        val s = _uiState.value
        _uiState.update { it.copy(selectedFilePath = path, collapsedHunkIds = emptySet(), fileState = DiffFileLoadState.Loading) }
        activeScope.launch {
            val fileResult = fetchDiffFile(s.selectedScope, path, s.selectedRunId, s.selectedCommitSha)
            val comments = fetchCommentsForFile(path)
            if (gen != fileGeneration) return@launch
            _uiState.update {
                it.copy(
                    fileState = when (fileResult) {
                        is CoreValueResult.Failure -> DiffFileLoadState.Failed(fileResult.message)
                        is CoreValueResult.Success -> DiffFileLoadState.Loaded(fileResult.value)
                    },
                    reviewComments = comments,
                )
            }
        }
    }

    fun toggleReviewed(path: String) {
        val s = _uiState.value
        val currentScope = s.selectedScope
        val gen = snapshotGeneration
        val currentlyReviewed = s.snapshot?.files?.firstOrNull { it.path == path }?.reviewed
            ?: localReviewedByScopeAndPath[reviewedKey(currentScope, path)] ?: false
        val desiredNext = !currentlyReviewed
        activeScope.launch {
            val toggled: CoreValueResult<Boolean> = if (activeClient is LiveViewHostRpc) {
                val prRef = resolveLinkedPrRef()
                if (prRef != null) {
                    when (val setRes = activeClient.setPullRequestFilesViewed(prRef, listOf(PullRequestFileViewedChange(path, desiredNext)))) {
                        is CoreValueResult.Failure -> setRes
                        is CoreValueResult.Success -> { recordReviewed(currentScope, path, desiredNext); CoreValueResult.Success(desiredNext) }
                    }
                } else {
                    recordReviewed(currentScope, path, desiredNext); CoreValueResult.Success(desiredNext)
                }
            } else {
                activeClient.toggleDiffFileReviewed(scopedThreadKey() ?: threadId, currentScope, path)
            }
            when (toggled) {
                is CoreValueResult.Failure -> if (gen == snapshotGeneration && _uiState.value.selectedScope == currentScope) {
                    _uiState.update { it.copy(actionBannerMessage = toggled.message) }
                }
                is CoreValueResult.Success -> {
                    recordReviewed(currentScope, path, toggled.value)
                    val snapRes = if (activeClient is LiveViewHostRpc) null else activeClient.loadDiffSnapshot(scopedThreadKey() ?: threadId, currentScope)
                    val fileRes = if (activeClient !is LiveViewHostRpc && _uiState.value.selectedFilePath == path) activeClient.loadDiffFile(scopedThreadKey() ?: threadId, currentScope, path) else null
                    if (gen != snapshotGeneration || _uiState.value.selectedScope != currentScope) return@launch
                    _uiState.update { cur ->
                        val nextSnap = when {
                            snapRes is CoreValueResult.Success -> DiffViewerLoadState.Loaded(snapRes.value)
                            cur.snapshot != null -> {
                                val updated = cur.snapshot!!.files.map { if (it.path == path) it.copy(reviewed = toggled.value) else it }
                                DiffViewerLoadState.Loaded(cur.snapshot!!.copy(reviewedFiles = updated.count { it.reviewed }, files = updated))
                            }
                            else -> cur.snapshotState
                        }
                        val nextFile = if (cur.selectedFilePath == path) {
                            when {
                                fileRes is CoreValueResult.Success -> DiffFileLoadState.Loaded(fileRes.value)
                                cur.selectedFileDetail != null -> DiffFileLoadState.Loaded(cur.selectedFileDetail!!.copy(summary = cur.selectedFileDetail!!.summary.copy(reviewed = toggled.value)))
                                else -> cur.fileState
                            }
                        } else cur.fileState
                        cur.copy(
                            snapshotState = nextSnap,
                            fileState = nextFile,
                            actionBannerMessage = if (toggled.value) "Marked ${shortFileName(path)} reviewed." else "Marked ${shortFileName(path)} unreviewed.",
                        )
                    }
                }
            }
        }
    }

    fun submitReviewComment(
        target: DiffLineCommentTarget?,
        commentBody: String,
        postToLinkedPr: Boolean = true,
        onAcceptedInlineComment: ((DiffLineCommentTarget, String) -> Unit)? = null,
        attachments: List<ReviewCommentImageAttachment> = emptyList(),
    ) {
        val trimmed = commentBody.trim()
        if (trimmed.isEmpty() && attachments.isEmpty()) return
        val threadKey = scopedThreadKey()
        if (threadKey.isNullOrBlank()) {
            _uiState.update { it.copy(actionBannerMessage = "Cannot submit review comment without an active thread.") }
            return
        }
        val s = _uiState.value
        val resolvedPath = target?.filePath?.takeIf { it.isNotBlank() } ?: s.selectedFilePath
        val effectiveBody = trimmed.ifEmpty { "Attached ${attachments.size} image(s)." }
        val formatted = ReviewCommentFormatter.format(wireScope(s.selectedScope), s.selectedScope.label, resolvedPath, target, effectiveBody)
        _uiState.update { it.copy(isSubmittingComment = true, actionBannerMessage = null) }
        activeScope.launch {
            val result = try {
                if (attachments.isEmpty()) {
                    activeClient.sendMessage(threadKey, formatted)
                } else {
                    val composerAttachments = attachments.map { att ->
                        ComposerAttachment(
                            id = att.id,
                            name = att.filename,
                            kind = AttachmentKind.IMAGE,
                            sizeLabel = att.sizeLabel,
                            uriString = att.uriString,
                            mimeType = att.mimeType,
                            sizeBytes = att.bytes.size.toLong(),
                        )
                    }
                    activeClient.sendMessageWithOptions(threadKey, formatted, ComposerSelection(), composerAttachments)
                }
            } catch (ex: Exception) {
                CoreActionResult.Unavailable(ex.message ?: "Failed to submit review comment.")
            }
            when (result) {
                is CoreActionResult.Accepted, is CoreActionResult.QueuedOffline -> {
                    val postedPath = resolvedPath.orEmpty()
                    val created = PrReviewCommentItem("local-${UUID.randomUUID()}", "You", effectiveBody, postedPath, target?.unifiedLineNumber, false)
                    if (postedPath.isNotEmpty()) localCommentsByFile.getOrPut(postedPath) { mutableListOf() }.add(created)
                    ReviewCommentSelectionStore.clear()
                    val delegated = target != null && onAcceptedInlineComment != null
                    val prOutcome = if (!delegated && postToLinkedPr && target != null) {
                        val envId = resolvedEnvironmentId().orEmpty()
                        val rawTid = rawThreadId().orEmpty()
                        if (envId.isNotEmpty() && rawTid.isNotEmpty()) {
                            DiffReviewCommentDispatcher.submitInlinePrReviewComment(
                                coreClient = activeClient,
                                environmentId = envId,
                                threadId = rawTid,
                                target = target,
                                commentBody = effectiveBody,
                                cachedPrRef = resolveLinkedPrRef(),
                            )
                        } else {
                            DiffInlinePrCommentOutcome.NoLinkedPr
                        }
                    } else {
                        DiffInlinePrCommentOutcome.NoLinkedPr
                    }
                    val banner = when (prOutcome) {
                        is DiffInlinePrCommentOutcome.Posted -> "Posted review comment & PR #${prOutcome.ref.number} inline comment."
                        is DiffInlinePrCommentOutcome.Failed -> "Posted to thread; PR inline comment failed: ${prOutcome.message}"
                        is DiffInlinePrCommentOutcome.NoLinkedPr, is DiffInlinePrCommentOutcome.Skipped ->
                            if (result is CoreActionResult.QueuedOffline) "Queued review comment for delivery." else "Posted review comment."
                    }
                    _uiState.update { cur ->
                        cur.copy(
                            isSubmittingComment = false,
                            reviewComments = if (postedPath.isNotEmpty() && cur.selectedFilePath == postedPath) cur.reviewComments + created else cur.reviewComments,
                            actionBannerMessage = banner,
                        )
                    }
                    // Dispatch delegated callback strictly AFTER sendMessage succeeds and banner is written
                    // so rejected thread sends never post to PR and PR outcomes are never overwritten.
                    if (delegated) {
                        onAcceptedInlineComment?.invoke(target!!, effectiveBody)
                    }
                }
                is CoreActionResult.Rejected -> _uiState.update { it.copy(isSubmittingComment = false, actionBannerMessage = result.message.ifBlank { result.reason ?: "Failed to submit review comment." }) }
                is CoreActionResult.Unavailable -> _uiState.update { it.copy(isSubmittingComment = false, actionBannerMessage = result.reason) }
            }
        }
    }

    fun updateSearchQuery(query: String) { _uiState.update { it.copy(searchQuery = query) } }
    fun selectReviewFilter(filter: DiffReviewFilter) { _uiState.update { it.copy(reviewFilter = filter) } }
    fun resetFilters() { _uiState.update { it.copy(searchQuery = "", reviewFilter = DiffReviewFilter.ALL) } }
    fun dismissActionBanner() { _uiState.update { it.copy(actionBannerMessage = null) } }

    fun toggleHunkExpanded(hunkId: String) {
        _uiState.update { cur -> cur.copy(collapsedHunkIds = if (hunkId in cur.collapsedHunkIds) cur.collapsedHunkIds - hunkId else cur.collapsedHunkIds + hunkId) }
    }

    fun setAllHunksExpanded(expanded: Boolean) {
        val hunks = _uiState.value.selectedFileDetail?.hunks ?: return
        _uiState.update { it.copy(collapsedHunkIds = if (expanded) emptySet() else hunks.mapTo(mutableSetOf()) { h -> h.id }) }
    }

    fun copySelectedFileDiff(): String? {
        val detail = _uiState.value.selectedFileDetail ?: return null
        return DiffClipboardFormatter.formatFile(detail).also { formatted ->
            _uiState.update { it.copy(lastCopiedText = formatted, actionBannerMessage = "Copied diff for ${shortFileName(detail.summary.path)}.") }
        }
    }

    fun copyHunk(hunk: DiffHunkItem): String = DiffClipboardFormatter.formatHunk(hunk).also { formatted ->
        _uiState.update { it.copy(lastCopiedText = formatted, actionBannerMessage = "Copied hunk ${hunk.oldStart}→${hunk.newStart}.") }
    }

    fun commentsFor(hunk: DiffHunkItem): List<PrReviewCommentItem> = _uiState.value.reviewComments.filter { c ->
        val line = c.line ?: return@filter false
        (hunk.newCount > 0 && line in hunk.newStart until hunk.newStart + hunk.newCount) ||
            (hunk.oldCount > 0 && line in hunk.oldStart until hunk.oldStart + hunk.oldCount)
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
                require(modelClass.isAssignableFrom(DiffViewerViewModel::class.java)) { "Unsupported ViewModel class: ${modelClass.name}" }
                return DiffViewerViewModel(threadId, initialScope, null, coreClient, null, environmentId, initialRunId, initialCommitSha) as T
            }
        }
    }
}
