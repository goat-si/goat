package si.goat.mobile.ui.features.threads

import si.goat.mobile.core.CoreConnectionState
import si.goat.mobile.core.HostConnectionSummary
import si.goat.mobile.core.InboxBucket
import si.goat.mobile.core.InboxItem
import si.goat.mobile.core.InboxItemKind
import si.goat.mobile.core.ThreadSummary
import si.goat.mobile.ui.components.GoatProviderKind

internal const val NO_PROJECT_FILTER_KEY: String = "__no_project__"

enum class ThreadGroupingMode(val label: String) {
    BY_PROJECT("Grouped"),
    FLAT("Flat"),
}

enum class ThreadStatusFilter(val label: String) {
    ACTIVE("Active"),
    RUNNING("Running"),
    NEEDS_ATTENTION("Needs you"),
    ARCHIVED("Archived"),
}

/**
 * Right-hand row status mirroring RN `STATUS_LABEL_BY_STATUS` (`thread-list-v2-row-meta.tsx`):
 * - `INPUT`: blue (`focus`) "Input" + question bubble
 * - `APPROVAL`: amber (`warning`) "Approval" + shield exclamation
 * - `WORKING`: muted "Working" + spinner (row receded to 0.55 alpha)
 * - `IDLE`: quiet tabular relative time, zero status word (`INV-08`, `PHIL-02`)
 */
enum class ThreadRowVisualStatus {
    INPUT,
    APPROVAL,
    WORKING,
    IDLE,
}

enum class ThreadSnoozePreset(
    val id: String,
    val label: String,
    val subtitle: String,
    val durationLabel: String,
) {
    ONE_HOUR("1h", "In 1 hour", "Wake in 60 minutes", "1h"),
    LATER_TODAY("later", "Later today", "In 3 hours", "3h"),
    TOMORROW_MORNING("tomorrow", "Tomorrow morning", "09:00 tomorrow", "tomorrow"),
    NEXT_WEEK("next_week", "Next week", "Monday 09:00", "7d"),
}

enum class ThreadRowContextMenuItemId {
    COPY_THREAD,
    FORK_THREAD,
    COPY_THREAD_ID,
    SETTLE_OR_RESTORE,
    SNOOZE,
    PIN_OR_UNPIN,
    MORE,
}

data class ThreadRowContextMenuItemSpec(
    val id: ThreadRowContextMenuItemId,
    val title: String,
    val subtitle: String? = null,
    val enabled: Boolean = true,
    val hasSubmenu: Boolean = false,
)

data class ThreadProjectGroup(
    val projectName: String,
    val threads: List<ThreadSummary>,
)

data class UndoArchiveState(
    val threadId: String,
    val title: String,
    val wasArchived: Boolean,
    val wasPinnedBeforeChange: Boolean = false,
)

data class UndoSnoozeState(
    val threadId: String,
    val title: String,
    val durationLabel: String,
    val linkedInboxItemId: String? = null,
)

data class ThreadsEmptyPresentation(
    val headline: String,
    val detail: String,
    val isLoading: Boolean = false,
    val isError: Boolean = false,
    val showRetry: Boolean = false,
    val showPairing: Boolean = false,
    val retryIsPrimary: Boolean = false,
)

data class ThreadsConnectionBanner(
    val message: String,
    val isDanger: Boolean,
    val isWarning: Boolean,
    val actionLabel: String = "Retry",
)

data class ThreadsUiState(
    val connectionState: CoreConnectionState = CoreConnectionState.Disconnected,
    val isLoading: Boolean = false,
    val isSearchOpen: Boolean = false,
    val searchQuery: String = "",
    val groupingMode: ThreadGroupingMode = ThreadGroupingMode.BY_PROJECT,
    val showProjectSections: Boolean = false,
    val statusFilter: ThreadStatusFilter = ThreadStatusFilter.ACTIVE,
    val selectedMachine: String? = null,
    val selectedProject: String? = null,
    val ownedAgentsOnly: Boolean = false,
    val terminalsFilterSelected: Boolean = false,
    val activeTerminalCount: Int = 0,
    val availableMachines: List<String> = emptyList(),
    val availableProjects: List<String> = emptyList(),
    val hosts: List<HostConnectionSummary> = emptyList(),
    val needsYouCount: Int = 0,
    val allThreads: List<ThreadSummary> = emptyList(),
    val flatThreads: List<ThreadSummary> = emptyList(),
    val projectGroups: List<ThreadProjectGroup> = emptyList(),
    val pendingInboxKindByThreadId: Map<String, InboxItemKind> = emptyMap(),
    val hasMorePages: Boolean = false,
    val isLoadingMore: Boolean = false,
    val undoArchive: UndoArchiveState? = null,
    val undoSnooze: UndoSnoozeState? = null,
    val feedbackMessage: String? = null,
) {
    val hasActiveFilters: Boolean
        get() = searchQuery.isNotBlank() ||
            selectedMachine != null ||
            selectedProject != null ||
            ownedAgentsOnly ||
            statusFilter != ThreadStatusFilter.ACTIVE

    val selectedProjectDisplayLabel: String
        get() = when (selectedProject) {
            null -> "All projects"
            NO_PROJECT_FILTER_KEY -> "No project"
            else -> selectedProject
        }
}

/**
 * Resolves the RN-parity right-hand row status from thread state + actionable inbox items
 * (`Home--threads-paired-default.png`, `thread-list-v2-row-meta.tsx`).
 */
internal fun resolveThreadRowVisualStatus(
    thread: ThreadSummary,
    pendingInboxKind: InboxItemKind? = null,
): ThreadRowVisualStatus = when {
    pendingInboxKind == InboxItemKind.QUESTION -> ThreadRowVisualStatus.INPUT
    pendingInboxKind == InboxItemKind.APPROVAL || pendingInboxKind == InboxItemKind.DECISION ->
        ThreadRowVisualStatus.APPROVAL
    thread.needsAttention -> ThreadRowVisualStatus.APPROVAL
    thread.isRunning -> ThreadRowVisualStatus.WORKING
    else -> ThreadRowVisualStatus.IDLE
}

/**
 * Matches RN `shouldRecedeThreadRow`: actively running (`WORKING`) rows dim to 0.55 alpha so
 * actionable (`Input`/`Approval`) and ready rows lead visually (`Home--threads-paired-default.png`).
 */
internal fun shouldRecedeThreadRow(status: ThreadRowVisualStatus): Boolean =
    status == ThreadRowVisualStatus.WORKING

/**
 * Maps thread metadata to a monochrome [GoatProviderKind] for the leading row icon.
 */
internal fun resolveThreadProviderKind(thread: ThreadSummary): GoatProviderKind {
    val botHint = thread.botId?.lowercase().orEmpty()
    val titleHint = thread.title.lowercase()
    return when {
        botHint.contains("claude") || botHint.contains("anthropic") -> GoatProviderKind.CLAUDE
        botHint.contains("gemini") || botHint.contains("docs") || botHint.contains("antigravity") ->
            GoatProviderKind.ANTIGRAVITY
        botHint.contains("cursor") -> GoatProviderKind.CURSOR
        botHint.contains("grok") -> GoatProviderKind.GROK
        botHint.contains("triage") || botHint.contains("codex") || botHint.contains("openai") ->
            GoatProviderKind.CODEX
        titleHint.contains("gemini") || titleHint.contains("release readiness") ||
            titleHint.contains("lane results") || titleHint.contains("pairing report") ->
            GoatProviderKind.ANTIGRAVITY
        else -> GoatProviderKind.CODEX
    }
}

/**
 * Pure RN-parity long-press context menu model (`Home--thread-row-long-press-menu.png`,
 * `thread-row-menu-layout.ts` + `thread-list-v2-items.tsx`).
 */
internal fun buildThreadRowContextMenuItems(
    thread: ThreadSummary,
    canFork: Boolean = false,
): List<ThreadRowContextMenuItemSpec> = buildList {
    add(
        ThreadRowContextMenuItemSpec(
            id = ThreadRowContextMenuItemId.COPY_THREAD,
            title = "Copy thread",
        ),
    )
    add(
        ThreadRowContextMenuItemSpec(
            id = ThreadRowContextMenuItemId.FORK_THREAD,
            title = "Fork thread",
            subtitle = if (canFork) null else "This thread has no turn to fork from yet.",
            enabled = canFork,
        ),
    )
    add(
        ThreadRowContextMenuItemSpec(
            id = ThreadRowContextMenuItemId.COPY_THREAD_ID,
            title = "Copy thread ID",
        ),
    )
    add(
        ThreadRowContextMenuItemSpec(
            id = ThreadRowContextMenuItemId.SETTLE_OR_RESTORE,
            title = if (thread.isArchived) "Restore" else "Settle",
        ),
    )
    if (!thread.isArchived) {
        add(
            ThreadRowContextMenuItemSpec(
                id = ThreadRowContextMenuItemId.SNOOZE,
                title = "Snooze",
                hasSubmenu = true,
            ),
        )
        add(
            ThreadRowContextMenuItemSpec(
                id = ThreadRowContextMenuItemId.PIN_OR_UNPIN,
                title = if (thread.isPinned) "Unpin" else "Pin",
            ),
        )
    }
    add(
        ThreadRowContextMenuItemSpec(
            id = ThreadRowContextMenuItemId.MORE,
            title = "More",
            hasSubmenu = true,
        ),
    )
}

internal fun mapPendingInboxKindByThread(inboxItems: List<InboxItem>): Map<String, InboxItemKind> {
    val result = LinkedHashMap<String, InboxItemKind>()
    inboxItems
        .filter { it.bucket == InboxBucket.NEEDS_YOU && it.requiresAction }
        .forEach { item ->
            val current = result[item.threadId]
            // Prioritize QUESTION ("Input") or APPROVAL ("Approval") deterministically.
            if (current == null || item.kind == InboxItemKind.QUESTION) {
                result[item.threadId] = item.kind
            }
        }
    return result
}

/**
 * Surfaces an inline cached-data warning + `"Retry"` action whenever Threads still holds cached
 * items while the underlying connection is `Error`, `AuthExpired`, `Disconnected`, or
 * `Reconnecting` (C-Gate R1 P1).
 */
internal fun resolveThreadsConnectionBanner(
    connectionState: CoreConnectionState,
): ThreadsConnectionBanner? = when (connectionState) {
    is CoreConnectionState.Error -> ThreadsConnectionBanner(
        message = "Connection interrupted · showing cached threads. ${connectionState.message}",
        isDanger = true,
        isWarning = false,
    )
    is CoreConnectionState.AuthExpired -> ThreadsConnectionBanner(
        message = "Session expired on ${connectionState.environmentName} · ${connectionState.message}",
        isDanger = true,
        isWarning = false,
    )
    CoreConnectionState.Disconnected -> ThreadsConnectionBanner(
        message = "Host disconnected · showing cached threads.",
        isDanger = false,
        isWarning = true,
    )
    is CoreConnectionState.Reconnecting -> ThreadsConnectionBanner(
        message = "Reconnecting to ${connectionState.targetLabel} (attempt ${connectionState.attempt})...",
        isDanger = false,
        isWarning = true,
    )
    is CoreConnectionState.Connected,
    is CoreConnectionState.Connecting,
    is CoreConnectionState.Unbound,
    -> null
}

/**
 * Pure presentation mapping for the empty/error Threads state (Audit-N1 P0-6).
 * Always surfaces `Error` / `AuthExpired` + `"Retry"` even when `isLoading == true`.
 */
internal fun resolveThreadsEmptyPresentation(
    connectionState: CoreConnectionState,
    isLoading: Boolean,
): ThreadsEmptyPresentation = when (connectionState) {
    is CoreConnectionState.Error -> ThreadsEmptyPresentation(
        headline = "Connection interrupted",
        detail = connectionState.message,
        isLoading = isLoading,
        isError = true,
        showRetry = true,
        showPairing = true,
        retryIsPrimary = true,
    )
    is CoreConnectionState.AuthExpired -> ThreadsEmptyPresentation(
        headline = "Session expired on ${connectionState.environmentName}",
        detail = connectionState.message,
        isLoading = isLoading,
        isError = true,
        showRetry = true,
        showPairing = true,
        retryIsPrimary = false,
    )
    is CoreConnectionState.Unbound -> if (isLoading) {
        ThreadsEmptyPresentation(
            headline = "Loading threads",
            detail = "Fetching recent conversations across paired environments.",
            isLoading = true,
        )
    } else {
        ThreadsEmptyPresentation(
            headline = "No host connected",
            detail = connectionState.reason,
            showPairing = true,
        )
    }
    CoreConnectionState.Disconnected -> ThreadsEmptyPresentation(
        headline = "Connect a host to view threads",
        detail = "Pair a desktop machine or sign in to resume recent conversations and queued runs.",
        isLoading = isLoading,
        showRetry = true,
        showPairing = true,
        retryIsPrimary = false,
    )
    is CoreConnectionState.Connecting -> ThreadsEmptyPresentation(
        headline = "Connecting to ${connectionState.targetLabel}",
        detail = "Fetching recent conversations across paired environments.",
        isLoading = true,
    )
    is CoreConnectionState.Reconnecting -> ThreadsEmptyPresentation(
        headline = "Reconnecting to ${connectionState.targetLabel}",
        detail = "Restoring connection to sync recent conversations.",
        isLoading = true,
        showRetry = true,
        retryIsPrimary = true,
    )
    is CoreConnectionState.Connected -> if (isLoading) {
        ThreadsEmptyPresentation(
            headline = "Loading threads",
            detail = "Fetching recent conversations across paired environments.",
            isLoading = true,
        )
    } else {
        ThreadsEmptyPresentation(
            headline = "No threads in ${connectionState.environmentName}",
            detail = "Start a new thread to run tasks and stream live output.",
            showPairing = true,
        )
    }
}

internal fun projectThreads(
    threads: List<ThreadSummary>,
    query: String,
    statusFilter: ThreadStatusFilter,
    selectedMachine: String?,
    ownedAgentsOnly: Boolean,
    selectedProject: String? = null,
    snoozedThreadIds: Set<String> = emptySet(),
): List<ThreadSummary> {
    val normalized = query.trim().lowercase()
    return threads
        .filter { thread ->
            val matchesStatus = when (statusFilter) {
                ThreadStatusFilter.ACTIVE -> !thread.isArchived && thread.id !in snoozedThreadIds
                ThreadStatusFilter.RUNNING -> !thread.isArchived && thread.isRunning && thread.id !in snoozedThreadIds
                ThreadStatusFilter.NEEDS_ATTENTION -> !thread.isArchived && thread.needsAttention && thread.id !in snoozedThreadIds
                ThreadStatusFilter.ARCHIVED -> thread.isArchived
            }
            if (!matchesStatus) return@filter false
            if (selectedMachine != null && thread.environmentName != selectedMachine) return@filter false
            if (selectedProject != null) {
                val matchesProject = if (selectedProject == NO_PROJECT_FILTER_KEY) {
                    thread.projectName.isBlank()
                } else {
                    thread.projectName == selectedProject
                }
                if (!matchesProject) return@filter false
            }
            if (ownedAgentsOnly && !thread.isOwnedByMe) return@filter false
            if (normalized.isEmpty()) return@filter true
            thread.title.lowercase().contains(normalized) ||
                thread.projectName.lowercase().contains(normalized) ||
                thread.environmentName.lowercase().contains(normalized) ||
                thread.lastMessagePreview.lowercase().contains(normalized)
        }
        .sortedWith(
            compareByDescending<ThreadSummary> { it.isPinned }
                .thenByDescending { it.needsAttention }
                .thenByDescending { it.updatedEpochMs }
                .thenBy { it.title },
        )
}

internal fun groupThreadsByProject(threads: List<ThreadSummary>): List<ThreadProjectGroup> =
    threads
        .groupBy { it.projectName.ifBlank { "No project" } }
        .entries
        .sortedWith(
            compareByDescending<Map.Entry<String, List<ThreadSummary>>> { entry ->
                entry.value.any { it.isPinned }
            }.thenByDescending { entry ->
                entry.value.maxOfOrNull { it.updatedEpochMs } ?: 0L
            }.thenBy { it.key },
        )
        .map { (project, items) -> ThreadProjectGroup(projectName = project, threads = items) }
