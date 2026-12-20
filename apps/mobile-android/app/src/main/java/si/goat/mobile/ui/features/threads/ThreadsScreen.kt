package si.goat.mobile.ui.features.threads

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ErrorOutline
import androidx.compose.material.icons.outlined.Forum
import androidx.compose.material.icons.outlined.Terminal
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import si.goat.mobile.R
import si.goat.mobile.core.CoreConnectionState
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.ThreadSummary
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.ui.adaptive.ThreadCopyTarget
import si.goat.mobile.ui.adaptive.threadChipClipHtml
import si.goat.mobile.ui.adaptive.threadChipReference
import si.goat.mobile.ui.adaptive.writeThreadCopyTarget
import si.goat.mobile.ui.components.GoatFeedbackBanner
import si.goat.mobile.ui.components.GoatStateCard
import si.goat.mobile.ui.theme.GoatTheme

@Composable
fun ThreadsScreen(
    coreClient: GoatCoreClient,
    onOpenPairing: () -> Unit,
    onOpenThread: (String) -> Unit,
    viewModel: ThreadsViewModel? = null,
    bottomContentPadding: Dp = 16.dp,
    modifier: Modifier = Modifier,
) {
    val activeViewModel = viewModel ?: rememberLocalThreadsViewModel(coreClient)
    val state by activeViewModel.uiState.collectAsStateWithLifecycle()
    val colors = GoatTheme.colors
    val context = LocalContext.current
    var openSwipeThreadId by remember { mutableStateOf<String?>(null) }

    if (state.allThreads.isEmpty()) {
        ThreadsEmptyState(
            connectionState = state.connectionState,
            isLoading = state.isLoading,
            feedbackMessage = state.feedbackMessage,
            onDismissFeedback = activeViewModel::dismissFeedback,
            onOpenPairing = onOpenPairing,
            onRetry = activeViewModel::refresh,
            modifier = modifier,
        )
        return
    }

    val copyThreadReference: (ThreadSummary) -> Unit = { thread ->
        val ref = GoatThreadRef(environmentId = thread.environmentId, threadId = thread.id)
        val target = ThreadCopyTarget.ThreadChip(
            text = threadChipReference(ref, thread.title),
            html = threadChipClipHtml(ref, thread.title),
        )
        val copied = writeThreadCopyTarget(context, target)
        activeViewModel.notifyCopied(if (copied) "Copied thread." else "Unable to copy thread.")
    }

    val copyThreadId: (ThreadSummary) -> Unit = { thread ->
        val copied = copyPlainTextToClipboard(context, label = "Thread ID", value = thread.id)
        activeViewModel.notifyCopied(if (copied) "Copied thread ID." else "Unable to copy thread ID.")
    }

    LazyColumn(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen),
        contentPadding = PaddingValues(top = 2.dp, bottom = bottomContentPadding + 16.dp),
    ) {
        item(key = "threads-filters", contentType = "filters") {
            ThreadsFilterHeader(
                state = state,
                onSearchChange = activeViewModel::updateSearchQuery,
                onSelectMachine = activeViewModel::selectMachine,
                onSelectProject = activeViewModel::selectProject,
                onToggleTerminals = activeViewModel::toggleTerminalsFilter,
                onResetFilters = activeViewModel::resetFilters,
                onOpenPairing = onOpenPairing,
            )
        }

        val connectionBanner = resolveThreadsConnectionBanner(state.connectionState)
        if (connectionBanner != null) {
            item(key = "threads-connection-banner", contentType = "connection-banner") {
                Box(modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp)) {
                    GoatFeedbackBanner(
                        message = connectionBanner.message,
                        isWarning = connectionBanner.isWarning,
                        isDanger = connectionBanner.isDanger,
                        actionLabel = connectionBanner.actionLabel,
                        onAction = activeViewModel::refresh,
                    )
                }
            }
        }

        val undo = state.undoArchive
        if (undo != null) {
            item(key = "threads-undo-archive", contentType = "undo-banner") {
                val verb = if (undo.wasArchived) "Settled" else "Restored"
                Box(modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp)) {
                    GoatFeedbackBanner(
                        message = "$verb \"${undo.title}\".",
                        actionLabel = "Undo",
                        onAction = activeViewModel::undoLastArchiveChange,
                        onDismiss = activeViewModel::dismissUndoArchive,
                    )
                }
            }
        }

        val undoSnooze = state.undoSnooze
        if (undoSnooze != null) {
            item(key = "threads-undo-snooze", contentType = "undo-snooze-banner") {
                Box(modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp)) {
                    GoatFeedbackBanner(
                        message = "Snoozed \"${undoSnooze.title}\" (${undoSnooze.durationLabel}).",
                        actionLabel = "Undo",
                        onAction = activeViewModel::undoLastSnooze,
                        onDismiss = activeViewModel::dismissUndoSnooze,
                    )
                }
            }
        }

        if (state.feedbackMessage != null) {
            item(key = "threads-feedback", contentType = "feedback") {
                Box(modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp)) {
                    GoatFeedbackBanner(
                        message = state.feedbackMessage.orEmpty(),
                        isWarning = false,
                        onDismiss = activeViewModel::dismissFeedback,
                    )
                }
            }
        }

        if (state.terminalsFilterSelected) {
            item(key = "threads-terminals-empty", contentType = "terminals-empty") {
                Box(modifier = Modifier.padding(16.dp)) {
                    GoatStateCard(
                        icon = Icons.Outlined.Terminal,
                        headline = "No active terminals",
                        detail = "Open a thread and launch a terminal session to view live terminals here.",
                        primaryLabel = "Show threads",
                        onPrimaryClick = activeViewModel::toggleTerminalsFilter,
                    )
                }
            }
        } else if (state.flatThreads.isEmpty()) {
            item(key = "threads-filtered-empty", contentType = "empty") {
                Box(modifier = Modifier.padding(16.dp)) {
                    GoatStateCard(
                        icon = Icons.Outlined.Forum,
                        headline = if (state.statusFilter == ThreadStatusFilter.ARCHIVED) {
                            "No archived threads"
                        } else {
                            "No matching threads"
                        },
                        detail = "Adjust search terms, machine selection, or project filters to see other threads.",
                        primaryLabel = if (state.hasActiveFilters) "Reset filters" else null,
                        onPrimaryClick = if (state.hasActiveFilters) activeViewModel::resetFilters else null,
                    )
                }
            }
        } else {
            val sectionTitle = when (state.statusFilter) {
                ThreadStatusFilter.ARCHIVED -> "Archived (${state.flatThreads.size})"
                else -> "Priority (${state.flatThreads.size})"
            }
            item(key = "threads-priority-header", contentType = "priority-header") {
                ThreadPrioritySectionHeader(
                    label = sectionTitle,
                    showProjectSections = state.showProjectSections,
                    showingArchived = state.statusFilter == ThreadStatusFilter.ARCHIVED,
                    onMarkAllRead = activeViewModel::markAllRead,
                    onToggleProjectSections = {
                        activeViewModel.setShowProjectSections(!state.showProjectSections)
                    },
                    onToggleArchivedView = {
                        if (state.statusFilter == ThreadStatusFilter.ARCHIVED) {
                            activeViewModel.setStatusFilter(ThreadStatusFilter.ACTIVE)
                        } else {
                            activeViewModel.openArchivedView()
                        }
                    },
                )
            }

            if (state.showProjectSections) {
                state.projectGroups.forEach { group ->
                    item(key = "project:${group.projectName}", contentType = "project-header") {
                        ThreadProjectHeader(
                            projectName = group.projectName,
                            count = group.threads.size,
                        )
                    }
                    itemsIndexed(
                        items = group.threads,
                        key = { _, thread -> "thread:${thread.id}" },
                        contentType = { _, _ -> "thread-row" },
                    ) { index, thread ->
                        ThreadRowCard(
                            thread = thread,
                            pendingInboxKind = state.pendingInboxKindByThreadId[thread.id],
                            isSwipeOpen = openSwipeThreadId == thread.id,
                            showBottomDivider = index < group.threads.lastIndex,
                            onSwipeDragStart = {
                                if (openSwipeThreadId != thread.id) {
                                    openSwipeThreadId = null
                                }
                            },
                            onSwipeOpenChange = { open ->
                                openSwipeThreadId = if (open) thread.id else {
                                    if (openSwipeThreadId == thread.id) null else openSwipeThreadId
                                }
                            },
                            onClick = { onOpenThread(thread.id) },
                            onTogglePin = { activeViewModel.togglePin(thread.id) },
                            onSetArchived = { archived -> activeViewModel.setArchived(thread, archived) },
                            onSnooze = { preset -> activeViewModel.snoozeThread(thread, preset) },
                            onCopyThread = { copyThreadReference(thread) },
                            onCopyThreadId = { copyThreadId(thread) },
                            onToggleOwnedOnly = activeViewModel::toggleOwnedAgentsOnly,
                        )
                    }
                }
            } else {
                itemsIndexed(
                    items = state.flatThreads,
                    key = { _, thread -> "thread:${thread.id}" },
                    contentType = { _, _ -> "thread-row" },
                ) { index, thread ->
                    ThreadRowCard(
                        thread = thread,
                        pendingInboxKind = state.pendingInboxKindByThreadId[thread.id],
                        isSwipeOpen = openSwipeThreadId == thread.id,
                        showBottomDivider = index < state.flatThreads.lastIndex,
                        onSwipeDragStart = {
                            if (openSwipeThreadId != thread.id) {
                                openSwipeThreadId = null
                            }
                        },
                        onSwipeOpenChange = { open ->
                            openSwipeThreadId = if (open) thread.id else {
                                if (openSwipeThreadId == thread.id) null else openSwipeThreadId
                            }
                        },
                        onClick = { onOpenThread(thread.id) },
                        onTogglePin = { activeViewModel.togglePin(thread.id) },
                        onSetArchived = { archived -> activeViewModel.setArchived(thread, archived) },
                        onSnooze = { preset -> activeViewModel.snoozeThread(thread, preset) },
                        onCopyThread = { copyThreadReference(thread) },
                        onCopyThreadId = { copyThreadId(thread) },
                        onToggleOwnedOnly = activeViewModel::toggleOwnedAgentsOnly,
                    )
                }
            }
        }

        if (state.hasMorePages && !state.terminalsFilterSelected) {
            item(key = "threads-load-more", contentType = "load-more") {
                LoadMoreThreadsButton(
                    isLoading = state.isLoadingMore,
                    onClick = activeViewModel::loadMore,
                )
            }
        }
    }
}

private fun copyPlainTextToClipboard(
    context: Context,
    label: String,
    value: String,
): Boolean {
    val manager = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager ?: return false
    return runCatching {
        manager.setPrimaryClip(ClipData.newPlainText(label, value))
        true
    }.getOrDefault(false)
}

@Composable
private fun rememberLocalThreadsViewModel(coreClient: GoatCoreClient): ThreadsViewModel {
    val vmScope = remember(coreClient) {
        CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    }
    DisposableEffect(vmScope) {
        onDispose { vmScope.cancel() }
    }
    return remember(coreClient, vmScope) {
        ThreadsViewModel(coreClient = coreClient, scope = vmScope)
    }
}

@Composable
private fun ThreadsEmptyState(
    connectionState: CoreConnectionState,
    isLoading: Boolean,
    feedbackMessage: String?,
    onDismissFeedback: () -> Unit,
    onOpenPairing: () -> Unit,
    onRetry: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val presentation = resolveThreadsEmptyPresentation(
        connectionState = connectionState,
        isLoading = isLoading,
    )
    val pairLabel = stringResource(R.string.action_pair_machine)
    val (primaryLabel, onPrimaryClick, secondaryLabel, onSecondaryClick) = when {
        presentation.showRetry && presentation.showPairing && presentation.retryIsPrimary ->
            ThreadsActionSlots("Retry", onRetry, pairLabel, onOpenPairing)
        presentation.showRetry && presentation.showPairing ->
            ThreadsActionSlots(pairLabel, onOpenPairing, "Retry", onRetry)
        presentation.showRetry ->
            ThreadsActionSlots("Retry", onRetry, null, null)
        presentation.showPairing ->
            ThreadsActionSlots(pairLabel, onOpenPairing, null, null)
        else -> ThreadsActionSlots(null, null, null, null)
    }

    Box(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .padding(24.dp),
        contentAlignment = Alignment.Center,
    ) {
        Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
            if (feedbackMessage != null) {
                GoatFeedbackBanner(
                    message = feedbackMessage,
                    isWarning = true,
                    onDismiss = onDismissFeedback,
                )
            }
            GoatStateCard(
                icon = if (presentation.isError) Icons.Outlined.ErrorOutline else Icons.Outlined.Forum,
                headline = presentation.headline,
                detail = presentation.detail,
                primaryLabel = primaryLabel,
                onPrimaryClick = onPrimaryClick,
                secondaryLabel = secondaryLabel,
                onSecondaryClick = onSecondaryClick,
                isLoading = presentation.isLoading,
            )
        }
    }
}

private data class ThreadsActionSlots(
    val primaryLabel: String?,
    val onPrimaryClick: (() -> Unit)?,
    val secondaryLabel: String?,
    val onSecondaryClick: (() -> Unit)?,
)
