package si.goat.mobile.features.secrets

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import si.goat.mobile.designsystem.components.GoatPrimaryButton
import si.goat.mobile.designsystem.components.GoatSecondaryButton
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme

private val SafetyNumberStyle = TextStyle(
    fontSize = 28.sp,
    lineHeight = 38.sp,
    fontWeight = FontWeight.SemiBold,
    fontFeatureSettings = "tnum",
    letterSpacing = 1.sp,
)

/** Room for the longest message, so that the buttons stay where they are while the check moves on. */
private val MessageMinHeight = 148.dp

/** Compares six digits with the ones in the computer's own window. A match confirms the computer on this phone. */
@Composable
fun DirectHostSasPinSheet(session: MachineCheckSession, onDismiss: () -> Unit) {
    val text = rememberSecretVaultText()
    val scope = rememberCoroutineScope()
    LaunchedEffect(session) { session.start() }
    val state = session.state
    LaunchedEffect(session, state) {
        if (state is MachineCheckState.Compare) {
            delay((state.endsAtMs - System.currentTimeMillis()).coerceIn(0L, MACHINE_CHECK_TTL_MS))
            session.expire()
        }
    }
    val close: () -> Unit = {
        // The digits have to leave the computer's screen, although this sheet is going away.
        scope.launch(NonCancellable, CoroutineStart.UNDISPATCHED) { session.end() }
        onDismiss()
    }
    SecretModalSheet(title = text.sasTitle, onDismiss = close) {
        DirectHostSasPinContent(
            machineName = session.machineName,
            state = state,
            onMatch = { scope.launch { session.confirm() } },
            onDiffer = { scope.launch { session.differ() } },
            onRetry = { scope.launch { session.start() } },
            onDismiss = close,
        )
    }
}

@Composable
internal fun DirectHostSasPinContent(
    machineName: String,
    state: MachineCheckState,
    onMatch: () -> Unit,
    onDiffer: () -> Unit,
    onRetry: () -> Unit,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val text = rememberSecretVaultText()
    val colors = GoatTheme.colors
    val body = GoatTheme.type.body
    Column(
        modifier = modifier
            .fillMaxWidth()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = GoatLayout.ScreenHorizontalPadding)
            .padding(bottom = 20.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        Column(
            Modifier.fillMaxWidth().heightIn(min = MessageMinHeight).semantics { liveRegion = LiveRegionMode.Polite },
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            when (state) {
                MachineCheckState.Starting -> Text(text.sasStarting(machineName), style = body, color = colors.foregroundMuted)
                is MachineCheckState.Compare -> {
                    Text(text.sasBody(machineName), style = body, color = colors.foregroundMuted)
                    Text(
                        text = state.digits.take(3) + " " + state.digits.drop(3),
                        style = SafetyNumberStyle,
                        color = colors.foreground,
                        modifier = Modifier
                            .align(Alignment.CenterHorizontally)
                            .padding(vertical = 8.dp)
                            .semantics { contentDescription = state.digits.toList().joinToString(" ") },
                    )
                    Text(text.sasTimeLimit, style = GoatTheme.type.caption, color = colors.foregroundMuted)
                }
                is MachineCheckState.Stopped -> Text(text.sasProblem(state.problem, machineName), style = body, color = colors.danger)
                MachineCheckState.Confirmed -> Text(text.sasConfirmed(machineName), style = body, color = colors.foreground)
            }
        }
        val retry = state is MachineCheckState.Stopped && state.problem.canRetry
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            GoatPrimaryButton(
                text = when {
                    state == MachineCheckState.Confirmed -> text.sasDone
                    retry -> text.sasRetry
                    else -> text.sasMatch
                },
                enabled = state is MachineCheckState.Compare || state == MachineCheckState.Confirmed || retry,
                fullWidth = true,
                onClick = when {
                    state == MachineCheckState.Confirmed -> onDismiss
                    retry -> onRetry
                    else -> onMatch
                },
            )
            GoatSecondaryButton(
                text = if (state is MachineCheckState.Compare) text.sasDiffer else text.close,
                fullWidth = true,
                enabled = state != MachineCheckState.Confirmed,
                onClick = if (state is MachineCheckState.Compare) onDiffer else onDismiss,
            )
        }
    }
}
