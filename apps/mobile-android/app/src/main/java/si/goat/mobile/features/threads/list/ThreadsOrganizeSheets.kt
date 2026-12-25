package si.goat.mobile.features.threads.list

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.threads.ThreadsListActionsClient

/** What a row menu opened: the parent picker, the name of a new group, or the order of the pinned threads. */
internal class ThreadsOrganizeState {
    var choosingParentFor by mutableStateOf<ThreadListV2Entry.ThreadRow?>(null)
    var movingToProject by mutableStateOf<ThreadListV2Entry.ThreadRow?>(null)
    var namingGroupFor by mutableStateOf<NewGroupTarget?>(null)
    var isArranging by mutableStateOf(false)

    class NewGroupTarget(val row: ThreadListV2Entry.ThreadRow, val environmentId: String)

    /** Handles the menu entries that open something or change a group. False leaves the action to the row controller. */
    fun handle(action: ThreadRowAction, row: ThreadListV2Entry.ThreadRow, groups: ThreadsGroupsMount?, access: ThreadHostAccessSnapshot): Boolean {
        when (action) {
            ThreadRowAction.ChooseParent -> choosingParentFor = row
            ThreadRowAction.ChooseProject -> movingToProject = row
            ThreadRowAction.ArrangePinned -> isArranging = true
            is ThreadRowAction.NewGroupWithThread -> namingGroupFor = NewGroupTarget(row, action.environmentId)
            is ThreadRowAction.MoveToGroup, is ThreadRowAction.RemoveFromGroup -> groups?.perform(action, row.thread, access)
            else -> return false
        }
        return true
    }
}

@Composable
internal fun ThreadsOrganizeSheets(
    organize: ThreadsOrganizeState,
    state: ThreadsUiState,
    groups: ThreadsGroupsMount?,
    access: ThreadHostAccessSnapshot,
    coreClient: GoatCoreClient,
    viewModel: ThreadsViewModel,
) {
    ThreadParentPicker(
        source = organize.choosingParentFor,
        threads = state.allThreads,
        metadataByThreadId = state.metadataByThreadId,
        bots = { coreClient.workspace.value.bots },
        showBotThreads = state.showGoatBotThreads,
        onDismiss = { organize.choosingParentFor = null },
        onPick = { source, parentId ->
            organize.choosingParentFor = null
            viewModel.performRowAction(ThreadRowAction.SetParent(parentId), source)
        },
    )
    organize.movingToProject?.let { row ->
        val metadata = state.metadataByThreadId[row.thread.id]
        ThreadProjectMoveSheet(
            row, metadata?.projectId, ThreadProjectMove.blockedReason(row.thread, metadata), access, coreClient,
            onMoved = viewModel::noteInteraction, onDismiss = { organize.movingToProject = null },
        )
    }
    organize.namingGroupFor?.let { target ->
        GroupTitleInputDialog(
            title = stringResource(R.string.b22_list_new_group_with_thread),
            initialValue = "",
            confirmLabel = stringResource(R.string.b22_list_create),
            cancelLabel = stringResource(R.string.action_cancel),
            placeholder = stringResource(R.string.b22_list_group_title),
            onDismiss = { organize.namingGroupFor = null },
            onConfirm = { title ->
                organize.namingGroupFor = null
                val thread = target.row.thread
                groups?.createGroupWith(title, target.environmentId, thread, state.metadataByThreadId[thread.id]?.projectId, access)
            },
        )
    }
    val actions = coreClient as? ThreadsListActionsClient
    if (organize.isArranging && actions != null) {
        val rows = remember(state.allThreads, state.metadataByThreadId, access, state.showGoatBotThreads) {
            arrangeThreadsRows(
                state.allThreads, state.metadataByThreadId, access, coreClient.workspace.value.bots, viewModel.currentClockEpochMs(),
                state.showGoatBotThreads,
            )
        }
        ArrangeThreadsSheet(actions, rows, onChange = viewModel::noteInteraction, onDismiss = { organize.isArranging = false })
    }
}

/** Groups stay reachable above the message of an empty list. */
@Composable
internal fun ThreadsEmptyWithGroups(
    groups: ThreadsGroupsMount?,
    onOpenThreadByRef: (String, String) -> Unit,
    modifier: Modifier = Modifier,
    message: @Composable (Modifier) -> Unit,
) {
    if (groups?.hasContent != true) {
        message(modifier)
        return
    }
    LazyColumn(modifier.fillMaxSize()) {
        with(groups) { sections(onOpenThreadByRef) }
        item(key = "threads-empty-message") {
            Box(Modifier.fillParentMaxHeight(EMPTY_MESSAGE_HEIGHT)) { message(Modifier.fillMaxSize()) }
        }
    }
}

/** How much of the screen the message of an empty list takes when something stands above it. */
internal const val EMPTY_MESSAGE_HEIGHT = 0.6f
