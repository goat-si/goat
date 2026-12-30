package si.goat.mobile.features.prs.thread

import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.WorkspaceSnapshot
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.prs.data.ChangeRequestTerminology
import si.goat.mobile.features.prs.data.PullRequestEnvironment
import si.goat.mobile.features.prs.data.PullRequestStackMembership
import si.goat.mobile.features.prs.data.PullRequestState
import si.goat.mobile.features.prs.data.ThreadPullRequestLink
import si.goat.mobile.features.prs.data.ThreadPullRequestLinkSource
import si.goat.mobile.features.prs.ui.PullRequestMenuItem
import si.goat.mobile.navigation.GoatThreadRef

/**
 * State and logic for `ThreadPullRequestsSheet` (apps/mobile/src/features/threads/ThreadPullRequestsSheet.tsx,
 * LinkedPullRequestList.tsx, and useLinkedPullRequestActions.ts).
 */

data class ThreadPullRequestLine(
    val link: ThreadPullRequestLink,
    val depth: Int = 0,
    val stack: PullRequestStackMembership? = null,
) {
    val key: String get() = "${link.repository}:${link.number}:${link.url}"
}

data class ThreadPullRequestAlert(
    val title: String,
    val message: String,
)

data class ThreadPullRequestsUiState(
    val ref: GoatThreadRef,
    val environment: PullRequestEnvironment? = null,
    val lines: List<ThreadPullRequestLine> = emptyList(),
    val terminology: ChangeRequestTerminology = ChangeRequestTerminology.forProvider("github"),
    val isLoading: Boolean = true,
    val error: String? = null,
    val isUnavailable: Boolean = false,
    val isMutating: Boolean = false,
    val alert: ThreadPullRequestAlert? = null,
) {
    val openCount: Int
        get() = lines.count { isOpenLink(it.link) }

    /** ThreadPullRequestsSheet.tsx:49: `Linked ${actions.terminology.plural}`. */
    val title: String
        get() = "Linked ${terminology.plural}"

    /** ThreadPullRequestsSheet.tsx:78: `${openCount} open · ${lines.length} linked`. */
    val headerCountLabel: String?
        get() = if (lines.isNotEmpty()) "$openCount open · ${lines.size} linked" else null

    /** ThreadPullRequestsSheet.tsx:85: `No linked ${actions.terminology.plural}.`. */
    val emptyMessage: String
        get() = "No linked ${terminology.plural}."

    /**
     * Gated on connected environment + canOperate + linksThreads
     * (useLinkedPullRequestActions.ts:44, WORKER-BRIEF & SLICE-files).
     */
    val canLink: Boolean
        get() = environment?.connected == true &&
            environment.canOperate &&
            environment.linksThreads &&
            environment.canManageThreadLinks

    val canWatch: Boolean
        get() = environment?.connected == true && environment.canOperate && environment.canWatch
}

internal fun isOpenLink(link: ThreadPullRequestLink): Boolean =
    link.snapshot == null || link.snapshot.state == PullRequestState.OPEN

/**
 * Groups stacked pull requests into chains by stack number (ordered by stack position) with depth indentation,
 * and orders open chains before done chains (LinkedPullRequestList.tsx:33-51).
 */
fun orderThreadPullRequestLines(links: List<ThreadPullRequestLink>): List<ThreadPullRequestLine> {
    if (links.isEmpty()) return emptyList()
    val chains = mutableListOf<List<ThreadPullRequestLink>>()
    val byStack = linkedMapOf<Pair<String, Int>, MutableList<ThreadPullRequestLink>>()
    val singles = mutableListOf<ThreadPullRequestLink>()

    for (link in links) {
        val stack = link.snapshot?.stack
        if (stack != null) {
            byStack.getOrPut(link.repository to stack.number) { mutableListOf() } += link
        } else {
            singles += link
        }
    }

    val emittedStacks = mutableSetOf<Pair<String, Int>>()
    for (link in links) {
        val stack = link.snapshot?.stack
        if (stack != null) {
            val key = link.repository to stack.number
            if (emittedStacks.add(key)) {
                chains += byStack.getValue(key).sortedBy { it.snapshot?.stack?.position ?: 0 }
            }
        } else {
            chains += listOf(link)
        }
    }

    val (openChains, doneChains) = chains.partition { chain -> chain.any(::isOpenLink) }
    return (openChains + doneChains).flatMap { chain ->
        val stackMeta = if (chain.size > 1) chain.firstOrNull()?.snapshot?.stack else chain.firstOrNull()?.snapshot?.stack
        chain.mapIndexed { index, link ->
            ThreadPullRequestLine(
                link = link,
                depth = minOf(index, 3),
                stack = if (index == 0) stackMeta else null,
            )
        }
    }
}

class ThreadPullRequestsStateHolder(
    private val ref: GoatThreadRef,
    private val coreClient: GoatCoreClient,
    private val scope: CoroutineScope,
    private val defaultProvider: String = "github",
) {
    private val _uiState = MutableStateFlow(
        ThreadPullRequestsUiState(
            ref = ref,
            terminology = ChangeRequestTerminology.forProvider(defaultProvider),
        ),
    )
    val uiState: StateFlow<ThreadPullRequestsUiState> = _uiState.asStateFlow()

    private var loadGeneration = 0

    fun load() {
        val gen = ++loadGeneration
        _uiState.update { it.copy(isLoading = true, error = null, isUnavailable = false) }
        scope.launch {
            val env = when (val envs = coreClient.loadPullRequestEnvironments()) {
                is CoreValueResult.Success -> envs.value.firstOrNull { it.id == ref.environmentId }
                is CoreValueResult.Failure -> null
            }
            if (gen != loadGeneration) return@launch
            _uiState.update { it.copy(environment = env) }

            when (val res = coreClient.loadThreadPullRequests(ref.environmentId, ref.threadId)) {
                is CoreValueResult.Success -> {
                    if (gen != loadGeneration) return@launch
                    val provider = res.value.firstOrNull()?.provider ?: defaultProvider
                    _uiState.update {
                        it.copy(
                            lines = orderThreadPullRequestLines(res.value),
                            terminology = ChangeRequestTerminology.forProvider(provider),
                            isLoading = false,
                            error = null,
                            isUnavailable = false,
                        )
                    }
                }
                is CoreValueResult.Failure -> {
                    if (gen != loadGeneration) return@launch
                    _uiState.update {
                        it.copy(
                            lines = emptyList(),
                            isLoading = false,
                            error = res.message,
                            isUnavailable = res.isUnavailable,
                        )
                    }
                }
            }
        }
    }

    /** menuActions (useLinkedPullRequestActions.ts:115-140). */
    fun menuActionsFor(link: ThreadPullRequestLink): List<PullRequestMenuItem> {
        val state = _uiState.value
        val open = isOpenLink(link)
        val watching = link.watching
        return buildList {
            add(PullRequestMenuItem(id = ACTION_COPY, title = "Copy link"))
            add(PullRequestMenuItem(id = ACTION_BROWSER, title = "Open in browser"))
            if (if (watching) state.canWatch else state.canWatch && open) {
                add(
                    PullRequestMenuItem(
                        id = ACTION_WATCH,
                        title = if (watching) "Stop watching" else "Watch for changes",
                    ),
                )
            }
            if (state.canLink) {
                add(
                    PullRequestMenuItem(
                        id = ACTION_UNLINK,
                        title = if (link.source == ThreadPullRequestLinkSource.STACK) {
                            "Dismiss from thread"
                        } else {
                            "Unlink from thread"
                        },
                        destructive = true,
                    ),
                )
            }
        }
    }

    fun linkPullRequest(rawInput: String) {
        val state = _uiState.value
        if (!state.canLink) return
        val singular = state.terminology.singular
        val trimmed = rawInput.trim()
        if (trimmed.isEmpty()) {
            _uiState.update {
                it.copy(
                    alert = ThreadPullRequestAlert(
                        title = "Couldn't link this $singular",
                        message = "Use a $singular URL, 123, or #123.",
                    ),
                )
            }
            return
        }
        _uiState.update { it.copy(isMutating = true) }
        scope.launch {
            when (val res = coreClient.linkThreadPullRequest(ref.environmentId, ref.threadId, trimmed)) {
                is CoreValueResult.Success -> {
                    _uiState.update { it.copy(isMutating = false) }
                    reloadLinksQuietly()
                }
                is CoreValueResult.Failure -> {
                    _uiState.update {
                        it.copy(
                            isMutating = false,
                            alert = ThreadPullRequestAlert(
                                title = "Couldn't link this $singular",
                                message = res.message.ifBlank { "Try again." },
                            ),
                        )
                    }
                }
            }
        }
    }

    fun unlinkPullRequest(link: ThreadPullRequestLink) {
        val state = _uiState.value
        if (!state.canLink) return
        val singular = state.terminology.singular
        _uiState.update { it.copy(isMutating = true) }
        scope.launch {
            when (val res = coreClient.unlinkThreadPullRequest(ref.environmentId, ref.threadId, link.url)) {
                is CoreValueResult.Success -> {
                    _uiState.update { it.copy(isMutating = false) }
                    reloadLinksQuietly()
                }
                is CoreValueResult.Failure -> {
                    _uiState.update {
                        it.copy(
                            isMutating = false,
                            alert = ThreadPullRequestAlert(
                                title = "Couldn't unlink this $singular",
                                message = res.message.ifBlank { "Try again." },
                            ),
                        )
                    }
                }
            }
        }
    }

    fun toggleWatch(link: ThreadPullRequestLink) {
        val state = _uiState.value
        if (!state.canWatch) return
        val nextWatching = !link.watching
        _uiState.update { it.copy(isMutating = true) }
        scope.launch {
            when (
                val res = coreClient.setThreadPullRequestWatch(
                    ref.environmentId,
                    ref.threadId,
                    link.url,
                    nextWatching,
                )
            ) {
                is CoreValueResult.Success -> {
                    _uiState.update { it.copy(isMutating = false) }
                    reloadLinksQuietly()
                }
                is CoreValueResult.Failure -> {
                    _uiState.update {
                        it.copy(
                            isMutating = false,
                            alert = ThreadPullRequestAlert(
                                title = "Couldn't change watching",
                                message = res.message.ifBlank { "Try again." },
                            ),
                        )
                    }
                }
            }
        }
    }

    fun showOpenError(link: ThreadPullRequestLink) {
        val term = ChangeRequestTerminology.forProvider(link.provider)
        _uiState.update {
            it.copy(
                alert = ThreadPullRequestAlert(
                    title = "Unable to open ${term.shortLabel}",
                    message = "The ${term.singular} could not be opened.",
                ),
            )
        }
    }

    fun dismissAlert() {
        _uiState.update { it.copy(alert = null) }
    }

    private suspend fun reloadLinksQuietly() {
        val res = coreClient.loadThreadPullRequests(ref.environmentId, ref.threadId)
        if (res is CoreValueResult.Success) {
            val provider = res.value.firstOrNull()?.provider ?: defaultProvider
            _uiState.update {
                it.copy(
                    lines = orderThreadPullRequestLines(res.value),
                    terminology = ChangeRequestTerminology.forProvider(provider),
                )
            }
        }
    }

    companion object {
        const val ACTION_COPY = "copy"
        const val ACTION_BROWSER = "browser"
        const val ACTION_WATCH = "watch"
        const val ACTION_UNLINK = "unlink"
    }
}

/**
 * The thread a split-pane PRs pill opens ThreadPullRequests for. The pane knows only the thread id, so the machine
 * is resolved as the thread screen does (ThreadDetailScreen): the thread's own machine from the workspace list, else
 * the connected machine (a thread opened from Inbox may be missing from the list). Null, and so no pill, while no
 * machine is known.
 */
internal fun threadPullRequestsRef(threadId: String, snapshot: WorkspaceSnapshot): GoatThreadRef? {
    val environmentId = snapshot.threads.firstOrNull { it.id == threadId }?.environmentId?.takeIf { it.isNotBlank() }
        ?: (snapshot.connectionState as? CoreConnectionState.Connected)?.environmentId?.takeIf { it.isNotBlank() }
        ?: return null
    return GoatThreadRef(environmentId = environmentId, threadId = threadId)
}
