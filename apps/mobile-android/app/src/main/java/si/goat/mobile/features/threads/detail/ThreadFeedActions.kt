package si.goat.mobile.features.threads.detail

import androidx.compose.runtime.Immutable
import kotlinx.coroutines.flow.StateFlow
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.QuotedMessage
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.liveview.overlay.Wave11FBoardBinding
import si.goat.mobile.features.threads.ThreadFeedCheckpoint
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadListItemMetadata

/** Everything the feed can do; null actions are hidden (lane rule: unregistered destinations stay hidden). */
@Immutable
data class ThreadFeedActions(
    val onToggleRunFold: (runId: String) -> Unit,
    val onToggleWorkGroup: (groupId: String) -> Unit,
    val onToggleWorkRow: (rowId: String, standInGroupId: String?) -> Unit,
    val onCopy: (String) -> Unit,
    val onRetryLoad: (() -> Unit)?,
    val onRetryPending: (outboxId: String) -> Unit,
    val onCancelPending: (outboxId: String) -> Unit,
    val onEditPending: (outboxId: String) -> Unit,
    val onPromoteToSteer: ((outboxId: String) -> Unit)? = null,
    val onMoveQueuedUp: ((outboxId: String) -> Unit)? = null,
    val onMoveQueuedDown: ((outboxId: String) -> Unit)? = null,
    /** Forks at the end of a run: the host looks the id up among run ids, so a feed item id is refused. */
    val onFork: ((runId: String) -> Unit)?,
    val onOpenThread: ((threadId: String) -> Unit)?,
    /** Opens the chat of a bot this phone holds. */
    val onOpenBot: ((CrossThreadBot) -> Unit)? = null,
    val onForkNewWorktree: ((runId: String) -> Unit)? = null,
    val onOpenTurnDiff: ((ThreadFeedCheckpoint) -> Unit)? = null,
    val onOpenBoard: (() -> Unit)? = null,
    val onOpenAutomation: ((scheduledTaskId: String) -> Unit)? = null,
    val onApprovePlan: (suspend (itemId: String) -> CoreActionResult)? = null,
    val onRevisePlan: (suspend (itemId: String, feedback: String) -> CoreActionResult)? = null,
    val onSavePlanToWorkspace: (suspend (relativePath: String, markdown: String) -> CoreActionResult)? = null,
    val onRevertCheckpoint: ((runId: String, turnIndex: Int) -> Unit)? = null,
    val checkpointTurnByRunId: Map<String, Int> = emptyMap(),
    val canOperateThread: Boolean = true,
    val workspaceRoot: String? = null,
    val boardFlow: StateFlow<Wave11FBoardBinding?>? = null,
    val workspaceFlow: StateFlow<WorkspaceSnapshot>? = null,
    val metadataFlow: StateFlow<Map<String, ThreadListItemMetadata>>? = null,
    val currentEnvironmentId: String? = null,
    /** The computer the thread runs on, when the paired one only relays it. */
    val currentMachine: String? = null,
    val resolveDeliverySource: ((threadId: String?, machine: String?) -> ThreadDeliverySourceResolution?)? = null,
    val onRetryFileChangeDiff: ((rowId: String) -> Unit)? = null,
    val onRetryTurnItemDetail: ((rowId: String) -> Unit)? = null,
    /** Quotes a message with the words its row shows, or with those selected in it. */
    val onQuoteReply: ((item: ThreadFeedItem, words: String, selected: String?) -> Unit)? = null,
    /** Goes from a quote to its original. */
    val onOpenQuote: ((QuotedMessage) -> Unit)? = null,
    val onEditAndResend: ((targetRunId: String, newText: String) -> Unit)? = null,
    val onSwitchBranch: ((targetRunId: String) -> Unit)? = null,
    val onPreCompactFork: (() -> Unit)? = null,
    val siblingBranches: List<ThreadSiblingBranchOption> = emptyList(),
    /** The versions of one turn, for "Switch branch" on its message. */
    val branchOptions: ((runId: String?) -> List<ThreadSiblingBranchOption>)? = null,
    val pendingMessages: ThreadPendingMessageActions? = null,
    val controlCoordinator: ThreadControlCoordinator? = null,
    val onLoadOlder: (() -> Unit)? = null,
)

/**
 * Guarantees strictly unique `LazyColumn` item keys across multi-page history loads so Compose
 * never throws `IllegalArgumentException: Key "..." was already used` while scrolling up.
 */
internal fun deduplicateFeedRowKeys(rows: List<ThreadFeedRow>): List<Pair<String, ThreadFeedRow>> {
    if (rows.isEmpty()) return emptyList()
    val seen = HashMap<String, Int>(rows.size)
    return rows.map { row ->
        val base = row.key
        val count = seen[base] ?: 0
        seen[base] = count + 1
        val uniqueKey = if (count == 0) base else "$base#$count"
        uniqueKey to row
    }
}
