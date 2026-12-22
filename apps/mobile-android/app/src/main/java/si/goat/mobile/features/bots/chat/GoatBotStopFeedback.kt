package si.goat.mobile.features.bots.chat

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.bots.BotPill

/** Most turns end within this time, so a normal stop shows nothing. */
private const val QUIET_MS = 1_500L
private const val SILENT_MS = 10_000L

private enum class StopWait { NONE, ASKED, SILENT }

/** What became of a Stop the bot has not acted on: the computer was asked, and later that it does not respond. */
@Composable
internal fun GoatBotStopFeedback(state: GoatBotFullUiState, onStopAgain: () -> Unit) {
    val snapshot = state.snapshot ?: return
    val runId = snapshot.activeRunId?.takeIf { it.isNotBlank() }
    // Counted in the state, because a stop call can be over before the screen draws once.
    val before = remember(runId) { state.stopRequests }
    val presses = state.stopRequests - before
    var wait by remember(runId) { mutableStateOf(StopWait.NONE) }
    LaunchedEffect(runId, presses) {
        if (runId == null || presses == 0) return@LaunchedEffect
        wait = StopWait.NONE
        delay(QUIET_MS)
        wait = StopWait.ASKED
        delay(SILENT_MS - QUIET_MS)
        wait = StopWait.SILENT
    }
    // A stop call that failed says so in the error banner.
    if (runId == null || wait == StopWait.NONE || state.actionErrorMessage != null) return
    val silent = wait == StopWait.SILENT
    val colors = GoatTheme.colors
    Row(
        Modifier.fillMaxWidth().padding(horizontal = 16.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text(
            stringResource(if (silent) R.string.b22_bot_stop_silent else R.string.b22_bot_stop_waiting, snapshot.machineName),
            style = MaterialTheme.typography.bodySmall,
            color = if (silent) colors.danger else colors.foregroundMuted,
            modifier = Modifier.weight(1f).semantics { liveRegion = LiveRegionMode.Polite },
        )
        if (silent) BotPill(stringResource(R.string.b22_bot_stop_again), onStopAgain, enabled = !state.isStoppingRun)
    }
}
