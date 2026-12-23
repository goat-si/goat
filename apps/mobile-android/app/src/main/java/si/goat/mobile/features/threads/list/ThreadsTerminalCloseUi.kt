package si.goat.mobile.features.threads.list

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material3.Icon
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.flowOf
import si.goat.mobile.R
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.transport.FleetMachine
import si.goat.mobile.designsystem.components.GoatFeedbackBanner
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.devtools.terminal.ExitedTerminalsCloseDialog
import si.goat.mobile.features.devtools.terminal.TerminalCloseDialog
import si.goat.mobile.features.devtools.terminal.terminalAccess
import si.goat.mobile.features.threads.ThreadsTerminalSummary

/** What the terminal list needs to close its rows. */
internal class TerminalCloseActions(
    /** Computers where this phone may only look at terminals. Their buttons are dim, and a tap says why. */
    val readOnlyMachines: Set<String>,
    val notice: TerminalCloseNotice?,
    val onClose: (ThreadsTerminalSummary, name: String) -> Unit,
    val onCloseExited: () -> Unit,
    val onRetry: () -> Unit,
    val onDismissNotice: () -> Unit,
)

@Composable
internal fun rememberTerminalCloseActions(
    coreClient: GoatCoreClient,
    closer: ThreadsTerminalCloser,
    terminals: List<ThreadsTerminalSummary>,
): TerminalCloseActions {
    val state by closer.state.collectAsStateWithLifecycle()
    val machineIds = remember(terminals) { terminals.map { it.environmentId }.distinct() }
    val readOnly by remember(coreClient, machineIds) {
        if (machineIds.isEmpty()) flowOf(emptySet<String>()) else combine(machineIds.map(coreClient::terminalAccess)) { access ->
            machineIds.filterIndexedTo(LinkedHashSet()) { index, _ -> !access[index].canOperate }
        }
    }.collectAsState(emptySet())
    return TerminalCloseActions(
        readOnlyMachines = readOnly,
        notice = state.notice,
        onClose = { row, name -> closer.request(row.key, name) },
        onCloseExited = { closer.requestExited(terminals) },
        onRetry = closer::retry,
        onDismissNotice = closer::dismissNotice,
    )
}

@Composable
internal fun TerminalCloseQuestions(closer: ThreadsTerminalCloser, machines: List<FleetMachine>) {
    val state by closer.state.collectAsStateWithLifecycle()
    when (val question = state.question) {
        is TerminalCloseQuestion.Running -> TerminalCloseDialog(question.name, closer::confirm, closer::cancel)
        is TerminalCloseQuestion.Exited -> ExitedTerminalsCloseDialog(
            count = question.keys.size,
            machines = question.environmentIds.map { id -> machineName(id, machines) },
            onConfirm = closer::confirm,
            onDismiss = closer::cancel,
        )
        null -> Unit
    }
}

private fun machineName(environmentId: String, machines: List<FleetMachine>): String =
    machines.firstOrNull { it.id == environmentId }?.label ?: environmentId

@Composable
internal fun TerminalCloseNoticeBanner(notice: TerminalCloseNotice, machines: List<FleetMachine>, actions: TerminalCloseActions) {
    val message = when (notice) {
        is TerminalCloseNotice.NotAllowed -> stringResource(R.string.b26_terminal_close_not_allowed, machineName(notice.environmentId, machines))
        is TerminalCloseNotice.Failed -> stringResource(R.string.b26_terminal_close_failed, notice.name, notice.reason).trim()
        is TerminalCloseNotice.SomeFailed -> stringResource(R.string.b26_terminal_close_some_failed, notice.keys.size)
    }
    val canRetry = notice !is TerminalCloseNotice.NotAllowed
    GoatFeedbackBanner(
        message = message,
        isDanger = canRetry,
        actionLabel = if (canRetry) stringResource(R.string.library_rn_1c79d42e902ff431) else null,
        onAction = if (canRetry) actions.onRetry else null,
        onDismiss = actions.onDismissNotice,
    )
}

/** The visible close button at the end of a row. */
@Composable
internal fun TerminalRowCloseButton(name: String, allowed: Boolean, onClick: () -> Unit, modifier: Modifier = Modifier) {
    val colors = GoatTheme.colors
    val label = stringResource(R.string.b26_terminal_close_row_a11y, name)
    val tint: Color = if (allowed) colors.foregroundMuted else colors.foregroundMuted.copy(alpha = 0.38f)
    Box(
        modifier = modifier
            .size(GoatTokens.MinTouchTarget)
            .clip(CircleShape)
            .clickable(role = Role.Button, onClick = onClick)
            .semantics { contentDescription = label },
        contentAlignment = Alignment.Center,
    ) {
        Icon(Icons.Rounded.Close, contentDescription = null, tint = tint, modifier = Modifier.size(18.dp))
    }
}
