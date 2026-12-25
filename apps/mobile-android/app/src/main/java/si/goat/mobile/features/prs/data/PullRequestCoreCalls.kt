package si.goat.mobile.features.prs.data

import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONObject
import si.goat.mobile.core.ffi.RustCardQueryCursor
import si.goat.mobile.core.ffi.RustRootCardsPageQuery
import si.goat.mobile.core.ffi.RustShellCardsPage
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.prs.list.PullRequestListDiskCache
import si.goat.mobile.features.settings.LiveSettingsSuiteRuntimeBindings

/**
 * A paired environment as the pull request screens see it. [canWriteSourceControl] is AuthSourceControlWriteScope
 * and [canOperate] is AuthOrchestrationOperateScope (packages/contracts/src/clientRpcPermissions.ts:138-150).
 * [canWatch] is the environment capability threadPullRequestWatch (usePullRequestThreads.ts), [linksThreads] is
 * threadPullRequestLinkMode "multiple", and [reviewGuidesEnabled] is the server setting reviewGuidesEnabled
 * (guide/useReviewGuide.ts:14-19).
 */
data class PullRequestEnvironment(
    val id: String,
    val name: String,
    val connected: Boolean,
    val canWriteSourceControl: Boolean,
    val canOperate: Boolean,
    val canWatch: Boolean,
    val linksThreads: Boolean,
    val reviewGuidesEnabled: Boolean,
    val canManageThreadLinks: Boolean = true,
    /** The paired machine that carries this one; a machine reached through another belongs to that pairing. */
    val pairedEnvironmentId: String = id,
)

/** A pull request snapshot a thread link carries (thread link snapshot read by LinkedPullRequestList.tsx:64-80). */
data class ThreadPullRequestSnapshot(
    val title: String,
    val state: PullRequestState,
    val isDraft: Boolean,
    val author: PullRequestActor? = null,
    val additions: Int = 0,
    val deletions: Int = 0,
    val updatedAt: String? = null,
    val checksState: PullRequestChecksState? = null,
    val reviewDecision: PullRequestReviewDecision? = null,
    val mergeability: PullRequestMergeability = PullRequestMergeability.UNKNOWN,
    val stack: PullRequestStackMembership? = null,
)

enum class ThreadPullRequestLinkSource { MANUAL, STACK, DETECTED }

/** One pull request linked to a thread. A null [snapshot] means the host has not reported its state yet. */
data class ThreadPullRequestLink(
    val url: String,
    val provider: String,
    val repository: String,
    val number: Int,
    val projectId: String?,
    val source: ThreadPullRequestLinkSource,
    val watching: Boolean,
    val snapshot: ThreadPullRequestSnapshot?,
)

/**
 * Host calls behind the pull request routes, one per pullRequests.* method in
 * packages/contracts/src/pullRequestMethods.ts plus the thread link commands (threadEnvironment.linkPullRequest,
 * unlinkPullRequest, watchPullRequest in useLinkedPullRequestActions.ts:48-50). Every default fails as not attached;
 * the live client (M3-INT) overrides them and the Preview client serves demo data.
 */
interface PullRequestCoreCalls {
    /** Whether a pull request of one computer may be opened on another one, which then reads and writes it as its own. */
    fun mayMovePullRequest(fromEnvironmentId: String, toEnvironmentId: String): Boolean = false

    suspend fun loadPullRequestEnvironments(): CoreValueResult<List<PullRequestEnvironment>> =
        pullRequestsNotAttached("pull request environments")

    suspend fun listPullRequests(environmentId: String, input: PullRequestListInput): CoreValueResult<PullRequestListResult> =
        pullRequestsNotAttached("pullRequests.list")

    suspend fun loadPullRequestListStats(environmentId: String, refs: List<PullRequestRef>): CoreValueResult<List<PullRequestDiffStat>> =
        pullRequestsNotAttached("pullRequests.listStats")

    suspend fun loadPullRequestFilterOptions(
        environmentId: String,
        input: PullRequestFilterOptionsInput,
    ): CoreValueResult<PullRequestFilterOptions> = pullRequestsNotAttached("pullRequests.filterOptions")

    suspend fun loadPullRequestDetail(ref: PullRequestRef): CoreValueResult<PullRequestDetail> =
        pullRequestsNotAttached("pullRequests.detail")

    suspend fun loadPullRequestActivity(ref: PullRequestRef): CoreValueResult<PullRequestActivity> =
        pullRequestsNotAttached("pullRequests.activity")

    suspend fun loadPullRequestChecks(ref: PullRequestRef): CoreValueResult<List<PullRequestCheck>> =
        pullRequestsNotAttached("pullRequests.checks")

    /** Null when the host says the pull request is in no stack. */
    suspend fun loadPullRequestStack(ref: PullRequestRef): CoreValueResult<PullRequestStack?> =
        pullRequestsNotAttached("pullRequests.stack")

    suspend fun loadPullRequestReviewGuide(ref: PullRequestRef): CoreValueResult<PullRequestReviewGuideResult> =
        pullRequestsNotAttached("pullRequests.reviewGuide")

    suspend fun generatePullRequestReviewGuide(ref: PullRequestRef): CoreValueResult<PullRequestReviewGuideResult> =
        pullRequestsNotAttached("pullRequests.generateReviewGuide")

    suspend fun loadPullRequestThreadComments(
        ref: PullRequestRef,
        threadId: String,
        cursor: String,
    ): CoreValueResult<PullRequestThreadCommentsResult> = pullRequestsNotAttached("pullRequests.threadComments")

    suspend fun loadPullRequestDiff(input: PullRequestDiffInput): CoreValueResult<PullRequestDiffResult> =
        pullRequestsNotAttached("pullRequests.diff")

    /** Full old/new file contents for one changed file (`pull_request_diff_file_contents`, PAR-13). */
    suspend fun loadPullRequestDiffFileContents(
        input: PullRequestDiffFileContentsInput,
    ): CoreValueResult<PullRequestDiffFileContentsResult> =
        pullRequestsNotAttached("pull_request_diff_file_contents")

    suspend fun loadPullRequestFilesViewed(ref: PullRequestRef): CoreValueResult<PullRequestFilesViewedResult> =
        pullRequestsNotAttached("pullRequests.filesViewed")

    suspend fun setPullRequestFilesViewed(
        ref: PullRequestRef,
        files: List<PullRequestFileViewedChange>,
    ): CoreValueResult<Unit> = pullRequestsNotAttached("pullRequests.setFilesViewed")

    /** Null when the host gives no per-file counts. */
    suspend fun loadPullRequestChangeBreakdown(ref: PullRequestRef): CoreValueResult<PullRequestChangeBreakdown?> =
        pullRequestsNotAttached("pullRequests.changeBreakdown")

    suspend fun runPullRequestAction(input: PullRequestActionInput): CoreValueResult<Unit> =
        pullRequestsNotAttached("pullRequests.runAction")

    suspend fun updatePullRequest(input: PullRequestUpdateInput): CoreValueResult<Unit> =
        pullRequestsNotAttached("pullRequests.update")

    suspend fun commentOnPullRequest(ref: PullRequestRef, body: String): CoreValueResult<Unit> =
        pullRequestsNotAttached("pullRequests.comment")

    suspend fun updatePullRequestComment(
        ref: PullRequestRef,
        commentId: String,
        kind: PullRequestEditableCommentKind,
        body: String,
    ): CoreValueResult<Unit> = pullRequestsNotAttached("pullRequests.updateComment")

    suspend fun submitPullRequestReview(input: PullRequestSubmitReviewInput): CoreValueResult<Unit> =
        pullRequestsNotAttached("pullRequests.submitReview")

    suspend fun replyToPullRequestThread(ref: PullRequestRef, threadId: String, body: String): CoreValueResult<Unit> =
        pullRequestsNotAttached("pullRequests.replyToThread")

    suspend fun setPullRequestThreadResolution(
        ref: PullRequestRef,
        threadId: String,
        resolved: Boolean,
    ): CoreValueResult<Unit> = pullRequestsNotAttached("pullRequests.setThreadResolution")

    suspend fun setPullRequestReaction(input: PullRequestReactionInput): CoreValueResult<Unit> =
        pullRequestsNotAttached("pullRequests.setReaction")

    /** The explicit refresh one person presses (pullRequest.ts PullRequestInvalidateInput); null ref = the list. */
    suspend fun invalidatePullRequests(environmentId: String, ref: PullRequestRef?): CoreValueResult<Unit> =
        pullRequestsNotAttached("pullRequests.invalidate")

    suspend fun loadPullRequestReviewerCandidates(
        ref: PullRequestRef,
        query: String?,
    ): CoreValueResult<PullRequestReviewerCandidateList> = pullRequestsNotAttached("pullRequests.reviewerCandidates")

    suspend fun requestPullRequestReviewers(
        ref: PullRequestRef,
        reviewers: List<PullRequestReviewerCandidate>,
        requested: Boolean,
    ): CoreValueResult<Unit> = pullRequestsNotAttached("pullRequests.requestReviewers")

    suspend fun loadPullRequestLabelCandidates(ref: PullRequestRef): CoreValueResult<PullRequestLabelCandidateList> =
        pullRequestsNotAttached("pullRequests.labelCandidates")

    suspend fun setPullRequestLabels(ref: PullRequestRef, labels: List<String>, applied: Boolean): CoreValueResult<Unit> =
        pullRequestsNotAttached("pullRequests.setLabels")

    suspend fun loadPullRequestLinkedThreads(ref: PullRequestRef): CoreValueResult<List<PullRequestLinkedThread>> =
        pullRequestsNotAttached("pullRequests.linkedThreads")

    suspend fun loadThreadPullRequests(environmentId: String, threadId: String): CoreValueResult<List<ThreadPullRequestLink>> =
        pullRequestsNotAttached("thread pull request links")

    /** [input] is a pull request URL or a number for the thread's repository (pullRequestLinkInput.ts). */
    suspend fun linkThreadPullRequest(environmentId: String, threadId: String, input: String): CoreValueResult<Unit> =
        pullRequestsNotAttached("threadEnvironment.linkPullRequest")

    suspend fun unlinkThreadPullRequest(environmentId: String, threadId: String, url: String): CoreValueResult<Unit> =
        pullRequestsNotAttached("threadEnvironment.unlinkPullRequest")

    suspend fun setThreadPullRequestWatch(
        environmentId: String,
        threadId: String,
        url: String,
        watching: Boolean,
    ): CoreValueResult<Unit> = pullRequestsNotAttached("threadEnvironment.watchPullRequest")
}

/** One pull request; [of] ignores the letter case of its host and repository (V1ThreadPrWatchButton.tsx:21-28). */
internal data class PullRequestIdentity(val host: String, val repository: String, val number: Int) {
    companion object {
        fun of(host: String?, repository: String, number: Int): PullRequestIdentity =
            PullRequestIdentity(host?.trim().orEmpty().ifEmpty { "github.com" }.lowercase(), repository.trim().lowercase(), number)
    }
}

/** The pull requests a thread card lists and whether the person watches each (ThreadCardPullRequest.watching, absent when false). */
internal fun cardPullRequestWatches(card: JSONObject): Map<PullRequestIdentity, Boolean> {
    val rows = card.optJSONArray("pullRequests") ?: return emptyMap()
    return (0 until rows.length()).mapNotNull(rows::optJSONObject).associate { row ->
        PullRequestIdentity.of(row.optString("host"), row.optString("repository"), row.optInt("number")) to row.optBoolean("watching", false)
    }
}

/**
 * Decides whether a linked pull request is watched. The host's own answer wins when it carries the field, then the thread
 * card. A watch change the host just accepted holds until the card reports it, because the card arrives a moment later.
 */
internal class ThreadPullRequestWatchStates(private val clockMs: () -> Long) {
    private data class Accepted(val watching: Boolean, val atMs: Long)

    private val accepted = ConcurrentHashMap<Pair<String, PullRequestIdentity>, Accepted>()

    fun accept(threadKey: String, pullRequest: PullRequestIdentity, watching: Boolean) {
        accepted[threadKey to pullRequest] = Accepted(watching, clockMs())
    }

    fun resolve(threadKey: String, pullRequest: PullRequestIdentity, answered: Boolean?, card: Map<PullRequestIdentity, Boolean>): Boolean {
        val reported = answered ?: card[pullRequest] ?: false
        val key = threadKey to pullRequest
        val change = accepted[key] ?: return reported
        if (change.watching != reported && clockMs() - change.atMs <= CARD_LAG_MS) return change.watching
        accepted.remove(key, change)
        return reported
    }

    private companion object {
        const val CARD_LAG_MS = 30_000L
    }
}

/**
 * Finds the raw JSON of one thread card. The Rust shell store holds every card as the host sent it; without that store
 * the saved card baseline of the Kotlin feed is read. [cardsPage] queries the store and [savedCards] returns the baseline.
 */
internal class ThreadCardLookup(
    private val cardsPage: (RustRootCardsPageQuery) -> RustShellCardsPage?,
    private val savedCards: () -> String?,
) {
    fun find(machineIds: Set<String>, threadId: String, title: String?): JSONObject? {
        for (machineId in machineIds) {
            // The title search is indexed; a card renamed since then is found by reading the machine's newest cards.
            title?.trim()?.takeIf { it.isNotEmpty() }?.let { search -> fromStore(machineId, threadId, search, maxPages = 1)?.let { return it } }
            fromStore(machineId, threadId, search = null, maxPages = MAX_PAGES)?.let { return it }
        }
        val saved = savedCards()?.let(::parse)?.optJSONArray("cards") ?: return null
        return (0 until saved.length()).mapNotNull(saved::optJSONObject).firstOrNull { card ->
            val machine = card.optJSONObject("machine")?.optString("nodeId").orEmpty()
            card.optString("id") == threadId && (machine.isEmpty() || machine in machineIds)
        }
    }

    private fun fromStore(machineId: String, threadId: String, search: String?, maxPages: Int): JSONObject? {
        var cursor: RustCardQueryCursor? = null
        repeat(maxPages) {
            // rootOnly = null reads launcher roots and their children; false would skip every root card.
            val page = cardsPage(
                RustRootCardsPageQuery(
                    environmentId = machineId, rootOnly = null, archived = null, search = search, cursor = cursor, limit = PAGE_LIMIT,
                ),
            ) ?: return null
            page.cards.firstOrNull { it.threadId == threadId }?.let { return parse(it.payload.toString(Charsets.UTF_8)) }
            cursor = page.nextCursor?.takeIf { page.hasMore } ?: return null
        }
        return null
    }

    private fun parse(raw: String): JSONObject? = runCatching { JSONObject(raw) }.getOrNull()

    private companion object {
        const val PAGE_LIMIT = 256
        const val MAX_PAGES = 8
    }
}

/**
 * The permissions each host granted this phone, from the scopes in its phone_hello frame (AuthSourceControlWriteScope and
 * AuthOrchestrationOperateScope in RN). A host that sends no scopes is an older one that grants everything.
 */
internal class PullRequestPairingScopes {
    private val _byMachine = MutableStateFlow<Map<String, Set<String>>>(emptyMap())
    val byMachine: StateFlow<Map<String, Set<String>>> = _byMachine.asStateFlow()

    fun acceptHello(rawFrame: String) {
        val frame = runCatching { JSONObject(rawFrame) }.getOrNull() ?: return
        val machineId = frame.optString("environmentId").trim().ifEmpty { return }
        val scopes = frame.optJSONArray("scopes")?.let { list -> List(list.length()) { list.optString(it) }.toSet() }
        _byMachine.update { if (scopes == null) it - machineId else it + (machineId to scopes) }
    }

    /** Null when no host behind [machineIds] reported its scopes. */
    fun grants(machineIds: Set<String>, scope: String): Boolean? = machineIds.firstNotNullOfOrNull(_byMachine.value::get)?.contains(scope)

    companion object {
        const val SOURCE_CONTROL_WRITE = "source-control:write"
        const val ORCHESTRATION_OPERATE = "orchestration:operate"

        /** RN mergeUnavailableReason (pullRequestActions.ts:250). */
        const val READ_ONLY_MESSAGE = "This environment connection is read-only."
    }
}

/** Tells open pull request screens that a host changed what this phone may do, so they read the permissions again. */
internal object PullRequestPermissionSignals {
    private val _changes = MutableSharedFlow<Unit>(extraBufferCapacity = 1, onBufferOverflow = BufferOverflow.DROP_OLDEST)
    val changes: SharedFlow<Unit> = _changes.asSharedFlow()

    fun changed() {
        _changes.tryEmit(Unit)
    }
}

/** What the live connection already knows about a host: the permissions of this pairing and its thread cards. */
internal class PullRequestHostState(private val runtime: LiveGoatCoreClientRuntime) {
    private val scopes = PullRequestPairingScopes()
    private val silent = ConcurrentHashMap.newKeySet<String>()
    private val permissionInputs = combine(scopes.byMachine, runtime.frames.botRoster.machines) { byMachine, roster ->
        byMachine to roster.mapValues { (_, machine) -> machine.operate to (machine.subscription != null) }
    }.distinctUntilChanged()

    init {
        // Unconfined runs on the frame's own thread, before that connection reads its next frame.
        runtime.scope.launch(Dispatchers.Unconfined) {
            runtime.frames.lastRoutedHostFrame.collect { frame -> if (frame?.wireType == "phone_hello") scopes.acceptHello(frame.rawJson) }
        }
        runtime.scope.launch { permissionInputs.drop(1).collect { PullRequestPermissionSignals.changed() } }
        runtime.scope.launch {
            var before = emptySet<String>()
            combine(runtime.workspaceFlow.map { ws -> ws.hosts.map { it.id } }.distinctUntilChanged(), PullRequestListDiskCache.latest) { _, cache -> cache }
                .collect { opened ->
                    // Settings can remove a machine in a run of the app that never opened the list.
                    val cache = opened ?: LiveSettingsSuiteRuntimeBindings.appContext?.let(PullRequestListDiskCache::forContext)
                    val paired = runtime.allHostsProvider().mapTo(mutableSetOf()) { it.environmentId }
                    // An empty set right after launch means the pairings are not read yet, not that they are gone.
                    if (cache != null && (paired.isNotEmpty() || before.isNotEmpty())) cache.keepPairings(paired)
                    if (paired.isNotEmpty() || cache != null) before = paired
                }
        }
    }

    /** The paired machine that carries [environmentId]: itself, or the one it is reached through. */
    fun transportOf(environmentId: String): String = runtime.resolveTransportAndMachine(environmentId).first ?: environmentId

    /** Null while a connected host has not said yet what this pairing may do. */
    private fun permission(environmentId: String, scope: String): Boolean? {
        val transport = transportOf(environmentId)
        scopes.grants(runtime.frames.localNodeIdsFor(transport), scope)?.let { return it }
        // Without decoded scopes, the roster knows if this pairing may operate; a subscription is answered after the hello.
        val roster = runtime.frames.botRoster.machines.value[transport]
        return when {
            roster?.operate == true -> true
            roster?.subscription != null -> false
            else -> if (runtime.isConnected(environmentId)) null else true
        }
    }

    /**
     * Whether the pairing that carries [environmentId] grants [scope]; the host enforces the same rule (phone_policy.rs).
     * An offline host is not refused here, because its connection state already disables every write.
     */
    fun grants(environmentId: String, scope: String): Boolean = permission(environmentId, scope) ?: false

    /** Waits, for a short time, until each of [environmentIds] said what this pairing may do. */
    suspend fun awaitPermissions(environmentIds: Collection<String>) {
        fun waiting() = environmentIds.filter { it !in silent && permission(it, PullRequestPairingScopes.SOURCE_CONTROL_WRITE) == null }
        if (waiting().isEmpty()) return
        // A host that stayed silent once is not waited for again; the permission signal still reports a late hello.
        withTimeoutOrNull(HELLO_WAIT_MS) { permissionInputs.first { waiting().isEmpty() } } ?: silent.addAll(waiting())
    }

    /** The thread's live card as the host sent it, or null when this phone has not received it. */
    suspend fun threadCard(environmentId: String, rawThreadId: String): JSONObject? = withContext(runtime.ioDispatcher) {
        val scoped = HostScopedThreadId.format(environmentId, rawThreadId)
        ThreadCardLookup(
            cardsPage = { runtime.queryRootCardsPage(it) },
            savedCards = { runtime.frames.persistableCardsBaselineJson(transportOf(environmentId)) },
        ).find(
            machineIds = setOfNotNull(environmentId, runtime.frames.remoteCardWireNodeId(environmentId)),
            threadId = rawThreadId,
            title = runtime.workspaceFlow.value.threads.firstOrNull { it.id == scoped }?.title,
        )
    }

    private companion object {
        /** The hello is a connection's first frame, so this only runs out on a host that never sends one. */
        const val HELLO_WAIT_MS = 3_000L
    }
}

/** The failure every call returns until the live client attaches it. */
fun pullRequestsNotAttached(method: String): CoreValueResult.Failure =
    CoreValueResult.Failure("GOAT native core bridge is not attached for $method.", isUnavailable = true)
