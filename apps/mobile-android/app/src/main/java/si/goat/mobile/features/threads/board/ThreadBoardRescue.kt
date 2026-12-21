package si.goat.mobile.features.threads.board

import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.features.liveview.overlay.Wave11FText
import si.goat.mobile.features.liveview.overlay.resolve
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/** Result of a Stop or Force stop host call (RN MobileBoardRescue.tsx:75-78,100-108). */
sealed interface BoardRescueResult {
    data object Ok : BoardRescueResult
    data class Failure(val message: String) : BoardRescueResult
}

/**
 * Host calls for Manage live work (RN MobileBoardRescue.tsx:31-34):
 * - [stop] calls `threadEnvironment.interruptTurn({ environmentId, input: { threadId, runId } })`.
 * - [forceStop] calls `orchestrationEnvironment.forceStopThread({ environmentId, input: { threadId, runId } })`.
 *
 * No fake implementation lives in main code; the host screen supplies the real implementation.
 */
interface BoardRescueClient {
    suspend fun stop(threadId: String, runId: String): BoardRescueResult
    suspend fun forceStop(threadId: String, runId: String): BoardRescueResult
}

enum class BoardRescueAction {
    STOP,
    FORCE_STOP,
}

/** Pending Force stop confirmation dialog (RN MobileBoardRescue.tsx:94-110). */
data class BoardRescueForceStopConfirmation(
    val memberId: String,
    val threadId: String,
    val runId: String,
)

/** Failure alert raised when Stop or Force stop fails (RN MobileBoardRescue.tsx:77,103-106). */
data class BoardRescueAlert(
    val action: BoardRescueAction,
    val message: Wave11FText,
) {
    val title: Wave11FText
        get() = when (action) {
            BoardRescueAction.STOP -> Wave11FText.Res(R.string.w11f_board_stop)
            BoardRescueAction.FORCE_STOP -> Wave11FText.Res(R.string.w11f_board_force_stop)
        }
}

/** Projected row for one active member in Manage live work (RN MobileBoardRescue.tsx:38-118). */
data class BoardRescueMemberRow(
    val memberId: String,
    val threadId: String,
    val displayName: String,
    val activeRunId: String?,
    val canStop: Boolean,
    val canForceStop: Boolean,
    val inFlightAction: BoardRescueAction? = null,
) {
    val isInFlight: Boolean get() = inFlightAction != null
    val isStopping: Boolean get() = inFlightAction == BoardRescueAction.STOP
    val isForceStopping: Boolean get() = inFlightAction == BoardRescueAction.FORCE_STOP
}

/** Rescue footer UI state (RN MobileBoardHost.tsx:149-151, MobileBoardRescue.tsx:15-121). */
data class BoardRescueState(
    val inFlightActions: Map<String, BoardRescueAction> = emptyMap(),
    val pendingForceStop: BoardRescueForceStopConfirmation? = null,
    val alert: BoardRescueAlert? = null,
)

/** Matches RN MobileBoardHost.tsx:62-64 remote thread key encoding for board members. */
fun resolveBoardMemberThreadId(threadKey: String, remoteNodeId: String?): String =
    if (remoteNodeId != null && !threadKey.startsWith(REMOTE_MACHINE_ID_PREFIX)) {
        encodeRemoteMachineThreadId(remoteNodeId, threadKey)
    } else {
        threadKey
    }

/**
 * Projects active board members into Manage live work rows (RN MobileBoardRescue.tsx:38-52).
 * - Filters to active members (`member.active`), deduplicated by `memberId`.
 * - `canStop` requires a non-empty `activeRunId` and no in-flight action for that member.
 * - `canForceStop` requires `forceStopAllowed && threadForceStopSupported && activeRunId != null` and no in-flight action.
 */
fun projectBoardRescueRows(
    memberships: List<BoardMembership>,
    remoteNodeId: String?,
    threadTitles: Map<String, String>,
    activeRunIds: Map<String, String>,
    forceStopAllowed: Boolean,
    threadForceStopSupported: Boolean,
    inFlightActions: Map<String, BoardRescueAction>,
): List<BoardRescueMemberRow> {
    return memberships
        .filter { it.active }
        .distinctBy { it.memberId }
        .map { member ->
            val threadId = resolveBoardMemberThreadId(member.threadKey, remoteNodeId)
            val title = threadTitles[threadId] ?: threadTitles[member.threadKey]
            val runId = (activeRunIds[threadId] ?: activeRunIds[member.threadKey])?.takeIf { it.isNotEmpty() }
            val inFlight = inFlightActions[member.memberId]
            val hasRun = runId != null
            BoardRescueMemberRow(
                memberId = member.memberId,
                threadId = threadId,
                displayName = boardMemberDisplay(member.memberId, title),
                activeRunId = runId,
                canStop = hasRun && inFlight == null,
                canForceStop = forceStopAllowed && threadForceStopSupported && hasRun && inFlight == null,
                inFlightAction = inFlight,
            )
        }
}

internal fun rescueFailureMessage(raw: String): Wave11FText =
    if (raw.isNotEmpty()) Wave11FText.Raw(raw) else Wave11FText.Res(R.string.w11f_board_unavailable)

internal fun pruneStaleForceStopConfirmation(
    rescue: BoardRescueState,
    rows: List<BoardRescueMemberRow>,
): BoardRescueState {
    val pending = rescue.pendingForceStop ?: return rescue
    val row = rows.firstOrNull { it.memberId == pending.memberId }
    val stillValid = row != null && row.canForceStop && row.activeRunId == pending.runId
    return if (stillValid) rescue else rescue.copy(pendingForceStop = null)
}

/**
 * Manage live work footer card below Quick steer (RN MobileBoardHost.tsx:149-151, MobileBoardRescue.tsx:15-121):
 * renders per-active-member Open thread, Stop, and confirmed Force stop actions plus failure alerts.
 */
@Composable
internal fun ThreadBoardRescueSection(
    state: ThreadBoardUiState,
    onOpenThread: (String) -> Unit,
    onStop: (String) -> Unit,
    onRequestForceStop: (String) -> Unit,
    onDismissForceStop: () -> Unit,
    onConfirmForceStop: () -> Unit,
    onDismissAlert: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val rows = state.rescueRows

    if (state.rescue.pendingForceStop != null) {
        AlertDialog(
            onDismissRequest = onDismissForceStop,
            containerColor = colors.card,
            titleContentColor = colors.foreground,
            textContentColor = colors.foregroundMuted,
            title = { BoardText(stringResource(R.string.w11f_board_force_stop), BoardType.SectionTitle) },
            dismissButton = {
                BoardTextButton(
                    label = stringResource(R.string.w11f_board_cancel),
                    muted = true,
                    onClick = onDismissForceStop,
                )
            },
            confirmButton = {
                BoardTextButton(
                    label = stringResource(R.string.w11f_board_force_stop),
                    danger = true,
                    onClick = onConfirmForceStop,
                )
            },
        )
    }

    state.rescue.alert?.let { alert ->
        AlertDialog(
            onDismissRequest = onDismissAlert,
            containerColor = colors.card,
            titleContentColor = colors.foreground,
            textContentColor = colors.foregroundMuted,
            title = { BoardText(alert.title.resolve(), BoardType.SectionTitle) },
            text = { BoardText(alert.message.resolve(), BoardType.Body, muted = true) },
            confirmButton = {
                BoardTextButton(
                    label = stringResource(R.string.w11f_board_dismiss),
                    onClick = onDismissAlert,
                )
            },
        )
    }

    Surface(
        modifier = modifier
            .fillMaxWidth()
            .background(colors.screen)
            .padding(start = GoatTokens.HeaderEdgePadding, end = GoatTokens.HeaderEdgePadding, bottom = 12.dp),
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = androidx.compose.foundation.BorderStroke(GoatTokens.BorderWidth, colors.border),
    ) {
        LazyColumn(
            modifier = Modifier.fillMaxWidth(),
            contentPadding = PaddingValues(14.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            item(key = "rescue-header") {
                BoardSectionLabel(stringResource(R.string.w11f_board_manage_live_work))
            }
            itemsIndexed(rows, key = { _, row -> "rescue:${row.memberId}" }) { index, row ->
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (index > 0) BoardHairline()
                    RescueMemberRow(
                        row = row,
                        onOpenThread = { onOpenThread(row.threadId) },
                        onStop = { onStop(row.memberId) },
                        onRequestForceStop = { onRequestForceStop(row.memberId) },
                    )
                }
            }
        }
    }
}

@Composable
private fun RescueMemberRow(
    row: BoardRescueMemberRow,
    onOpenThread: () -> Unit,
    onStop: () -> Unit,
    onRequestForceStop: () -> Unit,
) {
    val colors = GoatTheme.colors
    Column(
        modifier = Modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        BoardText(row.displayName, BoardType.Body, maxLines = 1)
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .horizontalScroll(rememberScrollState()),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            BoardTextButton(
                label = stringResource(R.string.w11f_board_open_thread),
                onClick = onOpenThread,
            )
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                BoardTextButton(
                    label = stringResource(R.string.w11f_board_stop),
                    enabled = row.canStop,
                    modifier = Modifier.alpha(if (row.canStop) 1f else 0.5f),
                    onClick = onStop,
                )
                if (row.isStopping) {
                    CircularProgressIndicator(
                        color = colors.foregroundMuted,
                        strokeWidth = 2.dp,
                        modifier = Modifier.size(14.dp),
                    )
                }
            }
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                BoardTextButton(
                    label = stringResource(R.string.w11f_board_force_stop),
                    enabled = row.canForceStop,
                    modifier = Modifier.alpha(if (row.canForceStop) 1f else 0.5f),
                    onClick = onRequestForceStop,
                )
                if (row.isForceStopping) {
                    CircularProgressIndicator(
                        color = colors.foregroundMuted,
                        strokeWidth = 2.dp,
                        modifier = Modifier.size(14.dp),
                    )
                }
            }
        }
    }
}
