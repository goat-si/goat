package si.goat.mobile.core.rpc

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import org.json.JSONObject
import si.goat.mobile.features.artifacts.ArtifactParityHost
import si.goat.mobile.features.artifacts.ArtifactSavedToWorkspace
import si.goat.mobile.features.library.projects.ApprovalKeyBindResult
import si.goat.mobile.features.library.projects.ApproveQrPayload
import si.goat.mobile.features.library.projects.BindApprovalKeyRequest
import si.goat.mobile.features.library.projects.CheckoutKey
import si.goat.mobile.features.library.projects.CloudAccountSnapshot
import si.goat.mobile.features.library.projects.CloudRunCard
import si.goat.mobile.features.library.projects.IncomingShareDraft
import si.goat.mobile.features.library.projects.IncomingShareIntentInbox
import si.goat.mobile.features.library.projects.MeshApprovalRequest
import si.goat.mobile.features.library.projects.MeshInspect
import si.goat.mobile.features.library.projects.PhoneApprovalContext
import si.goat.mobile.features.library.projects.ProjectGroup
import si.goat.mobile.features.library.projects.TempWebApprovalRequest
import si.goat.mobile.features.library.projects.WebInspect
import si.goat.mobile.features.prs.data.PullRequestActionInput
import si.goat.mobile.features.prs.data.PullRequestActivity
import si.goat.mobile.features.prs.data.PullRequestChangeBreakdown
import si.goat.mobile.features.prs.data.PullRequestCheck
import si.goat.mobile.features.prs.data.PullRequestCoreCalls
import si.goat.mobile.features.prs.data.PullRequestDetail
import si.goat.mobile.features.prs.data.PullRequestDiffFileContentsInput
import si.goat.mobile.features.prs.data.PullRequestDiffFileContentsResult
import si.goat.mobile.features.prs.data.PullRequestDiffInput
import si.goat.mobile.features.prs.data.PullRequestDiffResult
import si.goat.mobile.features.prs.data.PullRequestDiffStat
import si.goat.mobile.features.prs.data.PullRequestEditableCommentKind
import si.goat.mobile.features.prs.data.PullRequestEnvironment
import si.goat.mobile.features.prs.data.PullRequestFileViewedChange
import si.goat.mobile.features.prs.data.PullRequestFilesViewedResult
import si.goat.mobile.features.prs.data.PullRequestFilterOptions
import si.goat.mobile.features.prs.data.PullRequestFilterOptionsInput
import si.goat.mobile.features.prs.data.PullRequestLabelCandidateList
import si.goat.mobile.features.prs.data.PullRequestLinkedThread
import si.goat.mobile.features.prs.data.PullRequestListInput
import si.goat.mobile.features.prs.data.PullRequestListResult
import si.goat.mobile.features.prs.data.PullRequestReactionInput
import si.goat.mobile.features.prs.data.PullRequestRef
import si.goat.mobile.features.prs.data.PullRequestReviewGuideResult
import si.goat.mobile.features.prs.data.PullRequestReviewerCandidate
import si.goat.mobile.features.prs.data.PullRequestReviewerCandidateList
import si.goat.mobile.features.prs.data.PullRequestStack
import si.goat.mobile.features.prs.data.PullRequestSubmitReviewInput
import si.goat.mobile.features.prs.data.PullRequestThreadCommentsResult
import si.goat.mobile.features.prs.data.PullRequestUpdateInput
import si.goat.mobile.features.prs.data.ThreadPullRequestLink
import si.goat.mobile.core.media.ArtifactWrite
import si.goat.mobile.features.threads.ComposerAttachHostCalls
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.transport.FleetHubClient
import si.goat.mobile.features.git.GitHostCalls
import si.goat.mobile.features.git.GitPreparePullRequestThreadMode
import si.goat.mobile.features.git.GitRefKind
import si.goat.mobile.features.git.GitStackedActionRequest
import si.goat.mobile.features.threads.GoalControlAction
import si.goat.mobile.features.bots.GoatBotLibraryClient
import si.goat.mobile.features.library.GoatLibraryClient
import si.goat.mobile.features.library.GoatMemoryClient
import si.goat.mobile.features.library.GoatRemoteMachinesSource
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.inbox.InboxHandoffAction
import si.goat.mobile.features.inbox.InboxQuestionAnswer
import si.goat.mobile.features.inbox.InboxQueueClient
import si.goat.mobile.features.inbox.InboxQueueSnapshot
import si.goat.mobile.features.inbox.InboxRequestRef
import si.goat.mobile.features.inbox.InboxSecretReply
import si.goat.mobile.features.library.LibraryPhoneCapabilities
import si.goat.mobile.features.library.LibraryProject
import si.goat.mobile.core.auth.LiveCloudAndNewTaskCalls
import si.goat.mobile.features.git.LiveGitHostCalls
import si.goat.mobile.features.threads.LiveInboxAndThreadsActions
import si.goat.mobile.features.library.LiveLibraryAndMemoryClients
import si.goat.mobile.core.media.LiveMediaHostCalls
import si.goat.mobile.features.notes.LiveNotesHostCalls
import si.goat.mobile.features.prs.LivePullRequestCoreCalls
import si.goat.mobile.core.media.LiveRichContentHost
import si.goat.mobile.core.transport.LiveThreadsAndFleetClients
import si.goat.mobile.features.devtools.LiveThreadsTerminalsStore
import si.goat.mobile.features.threads.MachineInterestLevel
import si.goat.mobile.core.media.McpAppBridge
import si.goat.mobile.core.media.MediaEditImageArgs
import si.goat.mobile.core.media.MediaGenerateImageArgs
import si.goat.mobile.core.media.MediaGenerateVideoArgs
import si.goat.mobile.core.media.MediaHostCalls
import si.goat.mobile.core.media.MediaLibraryQuery
import si.goat.mobile.core.media.MediaLibraryUpdateArgs
import si.goat.mobile.features.notes.NoteDocumentItem
import si.goat.mobile.features.notes.NoteOutboxRow
import si.goat.mobile.features.notes.NoteRevocationReason
import si.goat.mobile.features.notes.NoteStartWorkRequest
import si.goat.mobile.features.notes.NoteStatus
import si.goat.mobile.features.notes.NoteWriteRequest
import si.goat.mobile.features.notes.NotesHostCalls
import si.goat.mobile.features.threads.NullableGuard
import si.goat.mobile.features.threads.PendingThreadDraft
import si.goat.mobile.features.threads.PersistenceControlAction
import si.goat.mobile.core.auth.ProjectMetadataUpdate
import si.goat.mobile.core.auth.ProjectThreadsSummary
import si.goat.mobile.features.threads.StopAgentTargetSpec
import si.goat.mobile.features.threads.ThreadControlOperationsClient
import si.goat.mobile.features.threads.ThreadListActionCall
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadMoveDirection
import si.goat.mobile.features.threads.ThreadWorkspaceStrategy
import si.goat.mobile.features.threads.ThreadsIndexPageRequest
import si.goat.mobile.features.threads.ThreadsListActionsClient
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.threads.ThreadsTerminalClient
import si.goat.mobile.features.threads.ThreadsTerminalSummary
import si.goat.mobile.core.ffi.UniFFINativeClientBridge
import si.goat.mobile.core.ffi.UniFFIReflectionSupport
import si.goat.mobile.core.auth.Wave12GCloudCoreCalls
import si.goat.mobile.features.threads.WorkspaceRestoreMode

/**
 * Late-bound surface bundle delegated via Kotlin `by` on [LiveGoatCoreClient], keeping
 * `LiveGoatCoreClient.kt` compact while guaranteeing compile-time coverage of all 15 superinterfaces.
 */
internal class LiveGoatCoreClientSurfaces :
    GitHostCalls,
    NotesHostCalls,
    MediaHostCalls,
    PullRequestCoreCalls,
    GoatRichContentHost,
    ArtifactParityHost,
    Wave12GCloudCoreCalls,
    ComposerAttachHostCalls,
    InboxQueueClient,
    ThreadsListActionsClient,
    ThreadControlOperationsClient,
    ThreadsTerminalClient,
    ThreadsListClient,
    FleetHubClient,
    GoatLibraryClient,
    GoatMemoryClient,
    GoatBotLibraryClient,
    GoatRemoteMachinesSource {

    lateinit var git: LiveGitHostCalls
    lateinit var notes: LiveNotesHostCalls
    lateinit var media: LiveMediaHostCalls
    lateinit var pullRequests: LivePullRequestCoreCalls
    lateinit var richContent: LiveRichContentHost
    lateinit var cloudAndNewTask: LiveCloudAndNewTaskCalls
    lateinit var inboxAndThreads: LiveInboxAndThreadsActions
    lateinit var terminals: LiveThreadsTerminalsStore
    lateinit var threadsAndFleet: LiveThreadsAndFleetClients
    lateinit var libraryAndMemory: LiveLibraryAndMemoryClients

    // LANE-RS-2: Rust ComposerOutboxHandle v2 drafts/sticky model & ConversationCache baseline LRU
    @Volatile private var rustComposerOverride: Any? = null
    @Volatile private var rustComposerDraftKeyFactory: ((String, String) -> Any)? = null
    @Volatile private var rustComposerModelSelectionFactory: ((String, String, String?, String) -> Any)? = null
    @Volatile private var rustConversationCacheOverride: Any? = null
    @Volatile private var rustCacheReadClassFactory: ((Boolean) -> Any)? = null
    @Volatile private var rustCacheWriteClassFactory: ((Boolean) -> Any)? = null
    @Volatile private var hasRustDraftSnapshot = false
    private val _rustPendingDrafts = MutableStateFlow<List<PendingThreadDraft>>(emptyList())
    private val rustPendingDrafts: StateFlow<List<PendingThreadDraft>> = _rustPendingDrafts.asStateFlow()

    internal fun attachRustComposerDraftsForTest(
        rawHandle: Any,
        modelSelectionFactory: ((provider: String, model: String, effort: String?, mode: String) -> Any)? = null,
        draftKeyFactory: ((environmentId: String, scopeId: String) -> Any)? = null,
    ) {
        rustComposerOverride = rawHandle
        rustComposerModelSelectionFactory = modelSelectionFactory
        rustComposerDraftKeyFactory = draftKeyFactory
    }

    internal fun attachRustConversationCacheForTest(
        rawHandle: Any,
        readClassFactory: ((required: Boolean) -> Any)? = null,
        writeClassFactory: ((essential: Boolean) -> Any)? = null,
    ) {
        rustConversationCacheOverride = rawHandle
        rustCacheReadClassFactory = readClassFactory
        rustCacheWriteClassFactory = writeClassFactory
    }

    private fun resolveRustComposerOutboxHandle(): Any? {
        rustComposerOverride?.let { return it }
        if (!::notes.isInitialized) return null
        return LiveGoatCoreClientProjections.resolveRustSubHandle(notes.runtime.bridge, "composerOutbox")
    }

    private fun resolveRustConversationCacheHandle(): Any? {
        rustConversationCacheOverride?.let { return it }
        if (!::notes.isInitialized) return null
        return LiveGoatCoreClientProjections.resolveRustSubHandle(notes.runtime.bridge, "conversationCache")
    }

    private fun currentHostsById(): Map<String, HostConnectionSummary> =
        if (::notes.isInitialized) {
            notes.runtime.workspaceFlow.value.hosts.associateBy { it.id }
        } else {
            emptyMap()
        }

    internal fun listComposerDrafts(): List<NativeComposerDraftRecord> {
        val handle = resolveRustComposerOutboxHandle() ?: return emptyList()
        return runCatching {
            val raw = UniFFIReflectionSupport.invokeInstance(handle, "listDrafts") as? List<*>
                ?: return emptyList()
            LiveGoatCoreClientProjections.projectComposerDrafts(raw)
        }.getOrDefault(emptyList())
    }

    internal fun refreshComposerDrafts(
        hostsById: Map<String, HostConnectionSummary> = currentHostsById(),
    ): List<PendingThreadDraft> {
        val projected = LiveGoatCoreClientProjections.projectPendingThreadDrafts(
            drafts = listComposerDrafts(),
            hostsById = hostsById,
        )
        hasRustDraftSnapshot = true
        _rustPendingDrafts.value = projected
        return projected
    }

    internal fun getStickyModelSelection(): ComposerSelection? {
        val handle = resolveRustComposerOutboxHandle() ?: return null
        return runCatching {
            val raw = UniFFIReflectionSupport.invokeInstance(handle, "getStickyModelSelection")
            LiveGoatCoreClientProjections.projectStickyModelSelection(raw)
        }.getOrNull()
    }

    internal fun setStickyModelSelection(selection: ComposerSelection?): CoreActionResult {
        val handle = resolveRustComposerOutboxHandle()
            ?: return CoreActionResult.Unavailable("Rust ComposerOutboxHandle is unavailable.")
        return runCatching {
            val ffiSelection = selection?.let { sel ->
                val factory = rustComposerModelSelectionFactory
                if (factory != null) {
                    factory(
                        sel.providerInstanceId?.trim()?.takeIf { it.isNotEmpty() } ?: "default",
                        sel.modelId.trim(),
                        LiveGoatCoreClientProjections.normalizeReasoningEffortEnumName(sel.effort),
                        LiveGoatCoreClientProjections.normalizeInteractionModeEnumName(sel.mode),
                    )
                } else {
                    LiveGoatCoreClientProjections.buildFfiComposerModelSelection(sel)
                }
            }
            UniFFIReflectionSupport.invokeInstance(handle, "setStickyModelSelection", ffiSelection)
            CoreActionResult.Accepted
        }.getOrElse { err ->
            CoreActionResult.Rejected(err.message ?: "Failed to update sticky model selection.")
        }
    }

    internal fun flushComposerDrafts(): CoreActionResult {
        val handle = resolveRustComposerOutboxHandle()
            ?: return CoreActionResult.Unavailable("Rust ComposerOutboxHandle is unavailable.")
        return runCatching {
            UniFFIReflectionSupport.invokeInstance(handle, "flushDrafts")
            CoreActionResult.Accepted
        }.getOrElse { err ->
            CoreActionResult.Rejected(err.message ?: "Failed to flush composer drafts.")
        }
    }

    internal fun loadThreadBaseline(
        environmentId: String,
        threadId: String,
        required: Boolean = true,
    ): NativeThreadBaselineRecord? {
        val cache = resolveRustConversationCacheHandle() ?: return null
        val env = environmentId.trim()
        val tid = threadId.trim()
        if (env.isEmpty() || tid.isEmpty()) return null
        return runCatching {
            val generation = UniFFIReflectionSupport.toLongOrNull(
                UniFFIReflectionSupport.invokeInstance(cache, "generation"),
            ) ?: return null
            val readClass = rustCacheReadClassFactory?.invoke(required)
                ?: UniFFIReflectionSupport.enumConstant(
                    "${UniFFINativeClientBridge.PKG}.CacheReadClass",
                    if (required) "REQUIRED" else "SPECULATIVE",
                )
            val raw = UniFFIReflectionSupport.invokeInstance(
                cache,
                "loadThreadBaseline",
                generation,
                readClass,
                env,
                tid,
            )
            LiveGoatCoreClientProjections.projectThreadBaseline(raw)
        }.getOrNull()
    }

    internal fun saveThreadBaseline(
        environmentId: String,
        threadId: String,
        seq: Long,
        payload: ByteArray,
        essential: Boolean = false,
    ): Long? {
        if (seq < 0L) return null
        val cache = resolveRustConversationCacheHandle() ?: return null
        val env = environmentId.trim()
        val tid = threadId.trim()
        if (env.isEmpty() || tid.isEmpty()) return null
        return runCatching {
            val generation = UniFFIReflectionSupport.toLongOrNull(
                UniFFIReflectionSupport.invokeInstance(cache, "generation"),
            ) ?: return null
            val writeClass = rustCacheWriteClassFactory?.invoke(essential)
                ?: UniFFIReflectionSupport.enumConstant(
                    "${UniFFINativeClientBridge.PKG}.CacheWriteClass",
                    if (essential) "ESSENTIAL" else "OPTIONAL",
                )
            val receipt = UniFFIReflectionSupport.invokeInstance(
                cache,
                "saveThreadBaseline",
                generation,
                writeClass,
                env,
                tid,
                seq,
                payload,
            ) ?: return null
            UniFFIReflectionSupport.readLong(receipt, "generation", generation)
        }.getOrNull()
    }

    internal fun loadThreadBaselinePage(
        environmentId: String,
        threadId: String,
        required: Boolean = true,
    ): ParsedThreadPage? {
        val baseline = loadThreadBaseline(environmentId, threadId, required) ?: return null
        val rawJson = baseline.baseline.toString(Charsets.UTF_8)
        if (rawJson.isBlank()) return null
        return LiveGoatCoreClientProjections.parseThreadPage(rawJson)
    }

    internal fun saveThreadBaselineJson(
        environmentId: String,
        threadId: String,
        seq: Long,
        rawPageJson: String,
        essential: Boolean = false,
    ): Long? = saveThreadBaseline(
        environmentId = environmentId,
        threadId = threadId,
        seq = seq,
        payload = rawPageJson.toByteArray(Charsets.UTF_8),
        essential = essential,
    )

    // GitHostCalls
    override suspend fun loadGitStatus(environmentId: String, threadId: String, refresh: Boolean) = git.loadGitStatus(environmentId, threadId, refresh)
    override suspend fun listGitBranches(environmentId: String, threadId: String, cursor: Int?, limit: Int, refKind: GitRefKind, refresh: Boolean) = git.listGitBranches(environmentId, threadId, cursor, limit, refKind, refresh)
    override suspend fun runGitStackedAction(environmentId: String, threadId: String, request: GitStackedActionRequest) = git.runGitStackedAction(environmentId, threadId, request)
    override suspend fun pullGitBranch(environmentId: String, threadId: String) = git.pullGitBranch(environmentId, threadId)
    override suspend fun switchGitBranch(environmentId: String, threadId: String, branchName: String) = git.switchGitBranch(environmentId, threadId, branchName)
    override suspend fun createGitBranch(environmentId: String, threadId: String, branchName: String, switchRef: Boolean) = git.createGitBranch(environmentId, threadId, branchName, switchRef)
    override suspend fun createGitWorktree(environmentId: String, threadId: String, baseBranch: String, newBranch: String) = git.createGitWorktree(environmentId, threadId, baseBranch, newBranch)
    override suspend fun deleteGitBranch(environmentId: String, threadId: String, branchName: String, force: Boolean) = git.deleteGitBranch(environmentId, threadId, branchName, force)
    override suspend fun preparePullRequestThread(environmentId: String, threadId: String, reference: String, mode: GitPreparePullRequestThreadMode) = git.preparePullRequestThread(environmentId, threadId, reference, mode)
    override suspend fun refreshVcsUpstream(environmentId: String, threadId: String, includePr: Boolean, includeBranchChanges: Boolean) = git.refreshVcsUpstream(environmentId, threadId, includePr, includeBranchChanges)
    override suspend fun loadWorkspaceGitStatus(environmentId: String, threadId: String) = git.loadWorkspaceGitStatus(environmentId, threadId)
    override suspend fun searchWorkspaceContents(environmentId: String, threadId: String, query: String, limit: Int, caseSensitive: Boolean, wholeWord: Boolean, useRegex: Boolean) =
        git.searchWorkspaceContents(environmentId, threadId, query, limit, caseSensitive, wholeWord, useRegex)

    // NotesHostCalls
    override suspend fun loadNotesEnvironmentAccess(environmentId: String) = notes.loadNotesEnvironmentAccess(environmentId)
    override suspend fun loadNotesFeed(environmentId: String) = notes.loadNotesFeed(environmentId)
    override suspend fun readNote(environmentId: String, path: String) = notes.readNote(environmentId, path)
    override suspend fun writeNote(environmentId: String, input: NoteWriteRequest) = notes.writeNote(environmentId, input)
    override suspend fun deleteNote(environmentId: String, path: String, baseRevision: String) = notes.deleteNote(environmentId, path, baseRevision)
    override suspend fun loadNoteWorkTargets(environmentId: String) = notes.loadNoteWorkTargets(environmentId)
    override suspend fun loadNoteWorkTargetProjects(environmentId: String, host: String) = notes.loadNoteWorkTargetProjects(environmentId, host)
    override suspend fun startNoteWork(environmentId: String, input: NoteStartWorkRequest) = notes.startNoteWork(environmentId, input)
    override suspend fun mintNoteFileUrl(environmentId: String, path: String, disposition: String?) = notes.mintNoteFileUrl(environmentId, path, disposition)
    override suspend fun loadNoteOutbox() = notes.loadNoteOutbox()
    override suspend fun saveNoteOutboxRow(row: NoteOutboxRow) = notes.saveNoteOutboxRow(row)
    override suspend fun removeNoteOutboxRow(environmentId: String, path: String) = notes.removeNoteOutboxRow(environmentId, path)
    override suspend fun enqueueNoteOutboxRow(
        environmentId: String,
        path: String,
        body: String,
        status: NoteStatus?,
        baseRevision: String?,
        nowMs: Long,
        title: String?,
        tags: List<String>,
    ) = notes.enqueueNoteOutboxRow(environmentId, path, body, status, baseRevision, nowMs, title, tags)
    override suspend fun listNoteOutboxRows(environmentId: String?) = notes.listNoteOutboxRows(environmentId)
    override suspend fun markNoteOutboxInFlight(environmentId: String, path: String) = notes.markNoteOutboxInFlight(environmentId, path)
    override suspend fun ackNoteOutboxRow(
        environmentId: String,
        path: String,
        sentUpdatedAtMs: Long,
        newRevision: String,
    ) = notes.ackNoteOutboxRow(environmentId, path, sentUpdatedAtMs, newRevision)
    override suspend fun markNoteOutboxConflict(
        environmentId: String,
        path: String,
        current: NoteDocumentItem,
    ) = notes.markNoteOutboxConflict(environmentId, path, current)
    override suspend fun resolveNoteOutboxConflict(
        environmentId: String,
        path: String,
        keepMine: Boolean,
        newBaseRevision: String?,
    ) = notes.resolveNoteOutboxConflict(environmentId, path, keepMine, newBaseRevision)
    override suspend fun clearNoteOutboxInFlight(environmentId: String, path: String) = notes.clearNoteOutboxInFlight(environmentId, path)
    override suspend fun revokeNotesEnvironment(
        environmentId: String,
        reason: NoteRevocationReason,
        nowMs: Long,
    ) = notes.revokeNotesEnvironment(environmentId, reason, nowMs)
    override suspend fun reinstateNotesEnvironment(environmentId: String) = notes.reinstateNotesEnvironment(environmentId)
    override suspend fun isNotesEnvironmentRevoked(environmentId: String) = notes.isNotesEnvironmentRevoked(environmentId)

    // MediaHostCalls
    override suspend fun fetchMediaLibrary(environmentId: String, query: MediaLibraryQuery) = media.fetchMediaLibrary(environmentId, query)
    override suspend fun updateMediaItem(environmentId: String, itemId: String, args: MediaLibraryUpdateArgs) = media.updateMediaItem(environmentId, itemId, args)
    override suspend fun deleteMediaItem(environmentId: String, itemId: String) = media.deleteMediaItem(environmentId, itemId)
    override suspend fun uploadMediaInput(environmentId: String, bytes: ByteArray, mimeType: String) = media.uploadMediaInput(environmentId, bytes, mimeType)
    override suspend fun fetchMediaCapabilities(environmentId: String) = media.fetchMediaCapabilities(environmentId)
    override suspend fun setMediaProviderEnabled(environmentId: String, provider: String, enabled: Boolean) = media.setMediaProviderEnabled(environmentId, provider, enabled)
    override suspend fun saveMediaProviderKey(environmentId: String, provider: String, apiKey: String) = media.saveMediaProviderKey(environmentId, provider, apiKey)
    override suspend fun deleteMediaProviderKey(environmentId: String, provider: String) = media.deleteMediaProviderKey(environmentId, provider)
    override suspend fun generateMediaImage(environmentId: String, args: MediaGenerateImageArgs) = media.generateMediaImage(environmentId, args)
    override suspend fun editMediaImage(environmentId: String, args: MediaEditImageArgs) = media.editMediaImage(environmentId, args)
    override suspend fun generateMediaVideo(environmentId: String, args: MediaGenerateVideoArgs) = media.generateMediaVideo(environmentId, args)
    override suspend fun fetchMediaBytes(environmentId: String, urlPath: String) = media.fetchMediaBytes(environmentId, urlPath)
    override suspend fun openMediaStream(environmentId: String, urlPath: String) = media.openMediaStream(environmentId, urlPath)

    // PullRequestCoreCalls
    override suspend fun loadPullRequestEnvironments(): CoreValueResult<List<PullRequestEnvironment>> = pullRequests.loadPullRequestEnvironments()
    override suspend fun listPullRequests(environmentId: String, input: PullRequestListInput): CoreValueResult<PullRequestListResult> = pullRequests.listPullRequests(environmentId, input)
    override suspend fun loadPullRequestListStats(environmentId: String, refs: List<PullRequestRef>): CoreValueResult<List<PullRequestDiffStat>> = pullRequests.loadPullRequestListStats(environmentId, refs)
    override suspend fun loadPullRequestFilterOptions(environmentId: String, input: PullRequestFilterOptionsInput): CoreValueResult<PullRequestFilterOptions> = pullRequests.loadPullRequestFilterOptions(environmentId, input)
    override suspend fun loadPullRequestDetail(ref: PullRequestRef): CoreValueResult<PullRequestDetail> = pullRequests.loadPullRequestDetail(ref)
    override suspend fun loadPullRequestActivity(ref: PullRequestRef): CoreValueResult<PullRequestActivity> = pullRequests.loadPullRequestActivity(ref)
    override suspend fun loadPullRequestChecks(ref: PullRequestRef): CoreValueResult<List<PullRequestCheck>> = pullRequests.loadPullRequestChecks(ref)
    override suspend fun loadPullRequestStack(ref: PullRequestRef): CoreValueResult<PullRequestStack?> = pullRequests.loadPullRequestStack(ref)
    override suspend fun loadPullRequestReviewGuide(ref: PullRequestRef): CoreValueResult<PullRequestReviewGuideResult> = pullRequests.loadPullRequestReviewGuide(ref)
    override suspend fun generatePullRequestReviewGuide(ref: PullRequestRef): CoreValueResult<PullRequestReviewGuideResult> = pullRequests.generatePullRequestReviewGuide(ref)
    override suspend fun loadPullRequestThreadComments(ref: PullRequestRef, threadId: String, cursor: String): CoreValueResult<PullRequestThreadCommentsResult> = pullRequests.loadPullRequestThreadComments(ref, threadId, cursor)
    override suspend fun loadPullRequestDiff(input: PullRequestDiffInput): CoreValueResult<PullRequestDiffResult> = pullRequests.loadPullRequestDiff(input)
    override suspend fun loadPullRequestDiffFileContents(input: PullRequestDiffFileContentsInput): CoreValueResult<PullRequestDiffFileContentsResult> = pullRequests.loadPullRequestDiffFileContents(input)
    override suspend fun loadPullRequestFilesViewed(ref: PullRequestRef): CoreValueResult<PullRequestFilesViewedResult> = pullRequests.loadPullRequestFilesViewed(ref)
    override suspend fun setPullRequestFilesViewed(ref: PullRequestRef, files: List<PullRequestFileViewedChange>): CoreValueResult<Unit> = pullRequests.setPullRequestFilesViewed(ref, files)
    override suspend fun loadPullRequestChangeBreakdown(ref: PullRequestRef): CoreValueResult<PullRequestChangeBreakdown?> = pullRequests.loadPullRequestChangeBreakdown(ref)
    override suspend fun runPullRequestAction(input: PullRequestActionInput): CoreValueResult<Unit> = pullRequests.runPullRequestAction(input)
    override suspend fun updatePullRequest(input: PullRequestUpdateInput): CoreValueResult<Unit> = pullRequests.updatePullRequest(input)
    override suspend fun commentOnPullRequest(ref: PullRequestRef, body: String): CoreValueResult<Unit> = pullRequests.commentOnPullRequest(ref, body)
    override suspend fun updatePullRequestComment(ref: PullRequestRef, commentId: String, kind: PullRequestEditableCommentKind, body: String): CoreValueResult<Unit> = pullRequests.updatePullRequestComment(ref, commentId, kind, body)
    override suspend fun submitPullRequestReview(input: PullRequestSubmitReviewInput): CoreValueResult<Unit> = pullRequests.submitPullRequestReview(input)
    override suspend fun replyToPullRequestThread(ref: PullRequestRef, threadId: String, body: String): CoreValueResult<Unit> = pullRequests.replyToPullRequestThread(ref, threadId, body)
    override suspend fun setPullRequestThreadResolution(ref: PullRequestRef, threadId: String, resolved: Boolean): CoreValueResult<Unit> = pullRequests.setPullRequestThreadResolution(ref, threadId, resolved)
    override suspend fun setPullRequestReaction(input: PullRequestReactionInput): CoreValueResult<Unit> = pullRequests.setPullRequestReaction(input)
    override suspend fun invalidatePullRequests(environmentId: String, ref: PullRequestRef?): CoreValueResult<Unit> = pullRequests.invalidatePullRequests(environmentId, ref)
    override suspend fun loadPullRequestReviewerCandidates(ref: PullRequestRef, query: String?): CoreValueResult<PullRequestReviewerCandidateList> = pullRequests.loadPullRequestReviewerCandidates(ref, query)
    override suspend fun requestPullRequestReviewers(ref: PullRequestRef, reviewers: List<PullRequestReviewerCandidate>, requested: Boolean): CoreValueResult<Unit> = pullRequests.requestPullRequestReviewers(ref, reviewers, requested)
    override suspend fun loadPullRequestLabelCandidates(ref: PullRequestRef): CoreValueResult<PullRequestLabelCandidateList> = pullRequests.loadPullRequestLabelCandidates(ref)
    override suspend fun setPullRequestLabels(ref: PullRequestRef, labels: List<String>, applied: Boolean): CoreValueResult<Unit> = pullRequests.setPullRequestLabels(ref, labels, applied)
    override suspend fun loadPullRequestLinkedThreads(ref: PullRequestRef): CoreValueResult<List<PullRequestLinkedThread>> = pullRequests.loadPullRequestLinkedThreads(ref)
    override suspend fun loadThreadPullRequests(environmentId: String, threadId: String): CoreValueResult<List<ThreadPullRequestLink>> = pullRequests.loadThreadPullRequests(environmentId, threadId)
    override suspend fun linkThreadPullRequest(environmentId: String, threadId: String, input: String): CoreValueResult<Unit> = pullRequests.linkThreadPullRequest(environmentId, threadId, input)
    override suspend fun unlinkThreadPullRequest(environmentId: String, threadId: String, url: String): CoreValueResult<Unit> = pullRequests.unlinkThreadPullRequest(environmentId, threadId, url)
    override suspend fun setThreadPullRequestWatch(environmentId: String, threadId: String, url: String, watching: Boolean): CoreValueResult<Unit> = pullRequests.setThreadPullRequestWatch(environmentId, threadId, url, watching)

    // GoatRichContentHost
    override fun observeEnvironmentLink(environmentId: String) = richContent.observeEnvironmentLink(environmentId)
    override suspend fun openArtifactCache(environmentId: String) = richContent.openArtifactCache(environmentId)
    override suspend fun listArtifacts(environmentId: String) = richContent.listArtifacts(environmentId)
    override suspend fun getArtifact(environmentId: String, artifactId: String) = richContent.getArtifact(environmentId, artifactId)
    override suspend fun readArtifactText(environmentId: String, artifactId: String, version: Int) = richContent.readArtifactText(environmentId, artifactId, version)
    override suspend fun setArtifactPinned(environmentId: String, artifactId: String, version: Int, pinned: Boolean) = richContent.setArtifactPinned(environmentId, artifactId, version, pinned)
    override suspend fun renameArtifact(environmentId: String, artifactId: String, title: String) = richContent.renameArtifact(environmentId, artifactId, title)
    override suspend fun setArtifactStarred(environmentId: String, artifactId: String, starred: Boolean) = richContent.setArtifactStarred(environmentId, artifactId, starred)
    override suspend fun deleteArtifact(environmentId: String, artifactId: String, expectedVersion: Int) = richContent.deleteArtifact(environmentId, artifactId, expectedVersion)
    override suspend fun restoreArtifactVersion(environmentId: String, artifactId: String, version: Int, expectedVersion: Int) = richContent.restoreArtifactVersion(environmentId, artifactId, version, expectedVersion)
    override suspend fun loadTurnArtifacts(environmentId: String, threadId: String) = richContent.loadTurnArtifacts(environmentId, threadId)
    override suspend fun loadThreadImage(environmentId: String, threadId: String?, source: String) = richContent.loadThreadImage(environmentId, threadId, source)
    override suspend fun loadThreadAttachment(environmentId: String, threadId: String?, attachmentId: String) = richContent.loadThreadAttachment(environmentId, threadId, attachmentId)
    override suspend fun resolveMcpApp(environmentId: String, threadId: String, itemId: String, revision: String?) = richContent.resolveMcpApp(environmentId, threadId, itemId, revision)
    override suspend fun openMcpAppSession(environmentId: String, threadId: String, conversationThreadId: String, itemId: String, bridge: McpAppBridge) = richContent.openMcpAppSession(environmentId, threadId, conversationThreadId, itemId, bridge)
    override fun conversationThreadFor(environmentId: String, threadId: String, requested: String?) = richContent.conversationThreadFor(environmentId, threadId, requested)
    override fun observeAwaitingUser(environmentId: String, threadId: String) = richContent.observeAwaitingUser(environmentId, threadId)
    override fun heldThreadRefs() = richContent.heldThreadRefs()

    // ArtifactParityHost
    override fun subscribeArtifacts(environmentId: String): String? = richContent.subscribeArtifacts(environmentId)
    override fun unsubscribeArtifacts(environmentId: String, subId: String) = richContent.unsubscribeArtifacts(environmentId, subId)
    override suspend fun createArtifact(environmentId: String, title: String, kind: String, text: String, threadId: String?, projectId: String?): HostCallResult<ArtifactWrite> =
        richContent.createArtifact(environmentId, title, kind, text, threadId, projectId)
    override suspend fun updateArtifact(environmentId: String, artifactId: String, expectedVersion: Int, text: String): HostCallResult<ArtifactWrite> =
        richContent.updateArtifact(environmentId, artifactId, expectedVersion, text)
    override suspend fun promoteArtifact(environmentId: String, threadId: String, path: String, title: String?, kind: String?): HostCallResult<ArtifactWrite> =
        richContent.promoteArtifact(environmentId, threadId, path, title, kind)
    override suspend fun saveArtifactToWorkspace(environmentId: String, artifactId: String, version: Int, threadId: String, path: String, overwrite: Boolean): HostCallResult<ArtifactSavedToWorkspace> =
        richContent.saveArtifactToWorkspace(environmentId, artifactId, version, threadId, path, overwrite)

    // Wave12GCloudCoreCalls
    override suspend fun refreshCloudAccount(): CoreValueResult<CloudAccountSnapshot> = cloudAndNewTask.refreshCloudAccount()
    override suspend fun signInCloudAccount(): CoreValueResult<CloudAccountSnapshot> = cloudAndNewTask.signInCloudAccount()
    override suspend fun cancelCloudSignIn(): CoreValueResult<CloudAccountSnapshot> = cloudAndNewTask.cancelCloudSignIn()
    override suspend fun continueCloudSignIn(): CoreValueResult<CloudAccountSnapshot> = cloudAndNewTask.continueCloudSignIn()
    override suspend fun signOutCloudAccount(): CoreActionResult = cloudAndNewTask.signOutCloudAccount()
    override suspend fun requestCloudMachineApproval(nodeId: String): CoreValueResult<CloudAccountSnapshot> = cloudAndNewTask.requestCloudMachineApproval(nodeId)
    override suspend fun loadLatestCloudRun(threadId: String): CoreValueResult<CloudRunCard?> = cloudAndNewTask.loadLatestCloudRun(threadId)
    override suspend fun retryCloudRun(threadId: String): CoreActionResult = cloudAndNewTask.retryCloudRun(threadId)
    override suspend fun loadManagedProjects(): CoreValueResult<List<ProjectGroup>> = cloudAndNewTask.loadManagedProjects()
    override suspend fun loadManagedProjectThreads(groupId: String, members: Set<CheckoutKey>): CoreValueResult<ProjectThreadsSummary> = cloudAndNewTask.loadManagedProjectThreads(groupId, members)
    override suspend fun deleteManagedProject(environmentId: String, projectId: String, force: Boolean): CoreActionResult = cloudAndNewTask.deleteManagedProject(environmentId, projectId, force)
    override suspend fun updateManagedProject(environmentId: String, projectId: String, update: ProjectMetadataUpdate): CoreActionResult = cloudAndNewTask.updateManagedProject(environmentId, projectId, update)
    override suspend fun setManagedProjectActionsEnabled(environmentId: String, projectId: String, enabled: Boolean): CoreActionResult = cloudAndNewTask.setManagedProjectActionsEnabled(environmentId, projectId, enabled)
    override suspend fun inspectMeshJoinQr(payload: ApproveQrPayload.MeshJoin): CoreValueResult<MeshInspect> = cloudAndNewTask.inspectMeshJoinQr(payload)
    override suspend fun inspectTempWebQr(payload: ApproveQrPayload.TempWeb): CoreValueResult<WebInspect> = cloudAndNewTask.inspectTempWebQr(payload)
    override suspend fun resolvePhoneApprovalContext(nodeId: String): CoreValueResult<PhoneApprovalContext> = cloudAndNewTask.resolvePhoneApprovalContext(nodeId)
    override suspend fun approveMeshJoinQr(nodeId: String, body: MeshApprovalRequest): CoreActionResult = cloudAndNewTask.approveMeshJoinQr(nodeId, body)
    override suspend fun approveTempWebQr(body: TempWebApprovalRequest): CoreActionResult = cloudAndNewTask.approveTempWebQr(body)
    override suspend fun requestApprovalKeyBinding(nodeId: String, body: BindApprovalKeyRequest): CoreValueResult<ApprovalKeyBindResult> = cloudAndNewTask.requestApprovalKeyBinding(nodeId, body)
    override suspend fun loadPendingIncomingShares(ingestNative: Boolean): CoreValueResult<List<IncomingShareDraft>> {
        val nativeShares = IncomingShareIntentInbox.pending()
        val base = (cloudAndNewTask.loadPendingIncomingShares(ingestNative) as? CoreValueResult.Success)?.value.orEmpty()
        return CoreValueResult.Success((nativeShares + base).distinctBy { it.id })
    }

    override suspend fun consumeIncomingShare(id: String): CoreActionResult {
        IncomingShareIntentInbox.consume(id)
        return cloudAndNewTask.consumeIncomingShare(id)
    }

    // ComposerAttachHostCalls
    override suspend fun getComposerFileAttachmentCapability(environmentId: String) = cloudAndNewTask.getComposerFileAttachmentCapability(environmentId)
    override suspend fun getQuestionAttachmentsCapability(environmentId: String) = cloudAndNewTask.getQuestionAttachmentsCapability(environmentId)
    override suspend fun getThreadPersistenceState(threadId: String) = cloudAndNewTask.getThreadPersistenceState(threadId)
    override suspend fun setThreadPersistenceEnabled(threadId: String, enabled: Boolean) = cloudAndNewTask.setThreadPersistenceEnabled(threadId, enabled)

    // InboxQueueClient
    override val inboxQueue: StateFlow<InboxQueueSnapshot> get() = inboxAndThreads.inboxQueue
    override suspend fun respondInboxApproval(ref: InboxRequestRef, decision: String) = inboxAndThreads.respondInboxApproval(ref, decision)
    override suspend fun answerInboxQuestions(ref: InboxRequestRef, answers: Map<String, InboxQuestionAnswer>) = inboxAndThreads.answerInboxQuestions(ref, answers)
    override suspend fun answerInboxDecision(ref: InboxRequestRef, optionId: String) = inboxAndThreads.answerInboxDecision(ref, optionId)
    override suspend fun respondInboxHandoff(ref: InboxRequestRef, action: InboxHandoffAction) = inboxAndThreads.respondInboxHandoff(ref, action)
    override suspend fun openInboxSecret(ref: InboxRequestRef) = inboxAndThreads.openInboxSecret(ref)
    override suspend fun answerInboxSecret(ref: InboxRequestRef, answer: InboxSecretReply) = inboxAndThreads.answerInboxSecret(ref, answer)

    // ThreadsListActionsClient
    override val supportedActionCalls: Set<ThreadListActionCall> get() = inboxAndThreads.supportedActionCalls
    override suspend fun settleThread(threadId: String) = inboxAndThreads.settleThread(threadId)
    override suspend fun unsettleThread(threadId: String) = inboxAndThreads.unsettleThread(threadId)
    override suspend fun snoozeThread(threadId: String, snoozedUntilEpochMs: Long, wakeLabel: String?) = inboxAndThreads.snoozeThread(threadId, snoozedUntilEpochMs, wakeLabel)
    override suspend fun unsnoozeThread(threadId: String) = inboxAndThreads.unsnoozeThread(threadId)
    override suspend fun stopThread(threadId: String) = inboxAndThreads.stopThread(threadId)
    override suspend fun markThreadRead(threadId: String, visitedAtEpochMs: Long) = inboxAndThreads.markThreadRead(threadId, visitedAtEpochMs)
    override suspend fun markThreadUnread(threadId: String) = inboxAndThreads.markThreadUnread(threadId)
    override suspend fun renameThread(threadId: String, title: String) = inboxAndThreads.renameThread(threadId, title)
    override suspend fun deleteThread(threadId: String) = inboxAndThreads.deleteThread(threadId)
    override suspend fun archiveThread(threadId: String) = inboxAndThreads.archiveThread(threadId)
    override suspend fun pinThread(threadId: String, restoreOrderKey: String?) = inboxAndThreads.pinThread(threadId, restoreOrderKey)
    override suspend fun unpinThread(threadId: String) = inboxAndThreads.unpinThread(threadId)
    override suspend fun moveThread(threadId: String, direction: ThreadMoveDirection) = inboxAndThreads.moveThread(threadId, direction)
    override suspend fun setThreadAutoSettle(threadId: String, enabled: Boolean) = inboxAndThreads.setThreadAutoSettle(threadId, enabled)
    override suspend fun turnThreadIntoProject(threadId: String) = inboxAndThreads.turnThreadIntoProject(threadId)
    override suspend fun regenerateThreadTitle(threadId: String) = inboxAndThreads.regenerateThreadTitle(threadId)
    override suspend fun forkThread(threadId: String, newWorktree: Boolean) = inboxAndThreads.forkThread(threadId, newWorktree)
    override suspend fun discardPendingDraft(draftKey: String): CoreActionResult {
        val handle = resolveRustComposerOutboxHandle()
        if (handle != null) {
            val parsed = HostScopedThreadId.parse(draftKey)
            if (parsed.environmentId.isNotBlank() && parsed.threadId.isNotBlank()) {
                val cleared = runCatching {
                    val ffiKey = rustComposerDraftKeyFactory?.invoke(parsed.environmentId, parsed.threadId)
                        ?: UniFFIReflectionSupport.constructRecord(
                            UniFFIReflectionSupport.requireClass(
                                "${UniFFINativeClientBridge.PKG}.FfiComposerDraftKey",
                            ),
                            parsed.environmentId,
                            parsed.threadId,
                        )
                    val nowMs = if (::notes.isInitialized) notes.runtime.clockMs() else System.currentTimeMillis()
                    UniFFIReflectionSupport.invokeInstance(handle, "clearDraft", ffiKey, false, nowMs)
                }
                if (cleared.isFailure) {
                    return CoreActionResult.Rejected(
                        cleared.exceptionOrNull()?.message ?: "Failed to discard composer draft.",
                    )
                }
            }
            val flushed = flushComposerDrafts()
            refreshComposerDrafts()
            if (flushed !is CoreActionResult.Accepted) return flushed
        }
        return if (::inboxAndThreads.isInitialized) {
            inboxAndThreads.discardPendingDraft(draftKey)
        } else {
            CoreActionResult.Accepted
        }
    }
    override suspend fun readSoftDeleteReceipts(environmentId: String) = inboxAndThreads.readSoftDeleteReceipts(environmentId)

    // ThreadControlOperationsClient (PAR-07: all 16 thread/worktree/goal/queue/resync RPCs)
    override suspend fun goalControl(threadId: String, action: GoalControlAction) = inboxAndThreads.goalControl(threadId, action)
    override suspend fun persistenceControl(threadId: String, action: PersistenceControlAction, expectedRunId: String) = inboxAndThreads.persistenceControl(threadId, action, expectedRunId)
    override suspend fun mergeBack(threadId: String, targetThreadId: String, runId: String?) = inboxAndThreads.mergeBack(threadId, targetThreadId, runId)
    override suspend fun restoreThreadWorkspace(threadId: String, mode: WorkspaceRestoreMode) = inboxAndThreads.restoreThreadWorkspace(threadId, mode)
    override suspend fun changeThreadWorkspace(threadId: String, workspaceStrategy: ThreadWorkspaceStrategy, expectedWorktreePath: NullableGuard<String>, expectedBranch: NullableGuard<String>) =
        inboxAndThreads.changeThreadWorkspace(threadId, workspaceStrategy, expectedWorktreePath, expectedBranch)
    override suspend fun reorderQueuedInputs(threadId: String, inputIds: List<String>, expectedQueueRevision: Long?) = inboxAndThreads.reorderQueuedInputs(threadId, inputIds, expectedQueueRevision)
    override suspend fun promoteQueuedToSteer(threadId: String, inputId: String) = inboxAndThreads.promoteQueuedToSteer(threadId, inputId)
    override suspend fun stopHeldTurn(threadId: String, nativeTurnId: String) = inboxAndThreads.stopHeldTurn(threadId, nativeTurnId)
    override suspend fun revertCheckpoint(threadId: String, restoreFiles: Boolean, turn: Int?, undo: Boolean) = inboxAndThreads.revertCheckpoint(threadId, restoreFiles, turn, undo)
    override suspend fun approveWorktreeScript(threadId: String, expectedRunId: String, expectedDigest: String) = inboxAndThreads.approveWorktreeScript(threadId, expectedRunId, expectedDigest)
    override suspend fun resyncItem(environmentId: String?, subId: String, itemId: String) = inboxAndThreads.resyncItem(environmentId, subId, itemId)
    override suspend fun editQueuedInput(threadId: String, inputId: String, text: String, expectedQueueRevision: Long?) = inboxAndThreads.editQueuedInput(threadId, inputId, text, expectedQueueRevision)
    override suspend fun resumeQueue(threadId: String, expectedQueueRevision: Long?) = inboxAndThreads.resumeQueue(threadId, expectedQueueRevision)
    override suspend fun stopAgents(threadId: String, targets: List<StopAgentTargetSpec>) = inboxAndThreads.stopAgents(threadId, targets)
    override suspend fun getTurnItem(threadId: String, itemId: String, runId: String?): CoreValueResult<JSONObject> = inboxAndThreads.getTurnItem(threadId, itemId, runId)
    override suspend fun setMachineInterest(environmentId: String?, machineNodeId: String, machineName: String, level: MachineInterestLevel) =
        inboxAndThreads.setMachineInterest(environmentId, machineNodeId, machineName, level)

    // ThreadsTerminalClient
    override val threadsTerminals: StateFlow<List<ThreadsTerminalSummary>> get() = terminals.threadsTerminals
    override suspend fun loadThreadsTerminals(): CoreValueResult<List<ThreadsTerminalSummary>> = terminals.loadThreadsTerminals()

    // ThreadsListClient
    override val threadsListMetadata: StateFlow<Map<String, ThreadListItemMetadata>> get() = threadsAndFleet.threadsListMetadata
    override val pendingThreadDrafts: StateFlow<List<PendingThreadDraft>>
        get() {
            if (!hasRustDraftSnapshot && resolveRustComposerOutboxHandle() != null) {
                refreshComposerDrafts()
            }
            return rustPendingDrafts
        }
    override suspend fun loadThreadsIndexPage(request: ThreadsIndexPageRequest) = threadsAndFleet.loadThreadsIndexPage(request)
    override suspend fun markThreadsRead(threadIds: List<String>, visitedAtEpochMs: Long) = threadsAndFleet.markThreadsRead(threadIds, visitedAtEpochMs)
    override suspend fun acknowledgeThreadWoke(threadId: String, visitedAtEpochMs: Long) = threadsAndFleet.acknowledgeThreadWoke(threadId, visitedAtEpochMs)
    override suspend fun loadShellSummaryCounts() = threadsAndFleet.loadShellSummaryCounts()

    // FleetHubClient
    override val fleetHubId: StateFlow<String?> get() = threadsAndFleet.fleetHubId
    override suspend fun setFleetHub(id: String) = threadsAndFleet.setFleetHub(id)

    // GoatRemoteMachinesSource
    override val remoteMachines: StateFlow<Map<String, String>> get() = threadsAndFleet.remoteMachines

    // GoatLibraryClient
    override val libraryProjects: StateFlow<List<LibraryProject>> get() = libraryAndMemory.libraryProjects
    override val libraryPhoneCapabilities: StateFlow<Map<String, LibraryPhoneCapabilities>> get() = libraryAndMemory.libraryPhoneCapabilities

    // GoatMemoryClient
    override suspend fun memoryStatus(environmentId: String) = libraryAndMemory.memoryStatus(environmentId)
    override suspend fun memoryListFiles(environmentId: String) = libraryAndMemory.memoryListFiles(environmentId)
    override suspend fun memoryReadFile(environmentId: String, path: String) = libraryAndMemory.memoryReadFile(environmentId, path)
    override suspend fun listBotNotes(environmentId: String) = libraryAndMemory.listBotNotes(environmentId)

    // GoatBotLibraryClient
    override suspend fun listBotLibraryFiles(environmentId: String) = libraryAndMemory.listBotLibraryFiles(environmentId)
    override suspend fun readBotLibraryFile(environmentId: String, relativePath: String) = libraryAndMemory.readBotLibraryFile(environmentId, relativePath)
}
