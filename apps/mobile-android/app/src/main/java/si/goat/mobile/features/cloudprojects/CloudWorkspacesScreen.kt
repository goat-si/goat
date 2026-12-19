package si.goat.mobile.features.cloudprojects

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

data class GoatAccountCallbacks(
    val onSignIn: () -> Unit,
    val onSignOut: () -> Unit,
    val onRequestMachine: (String) -> Unit,
    val onContinueSignIn: () -> Unit,
    val onTryAgain: () -> Unit,
    val onCancelSignIn: () -> Unit,
)

/**
 * Standalone GOAT Account card mounted on the Connections surface (lane A1/A5).
 * RN truth: `apps/mobile/src/features/connection/MobileAccountSignInCard.tsx:570-770` (no Apple sign-in on Android).
 */
@Composable
fun GoatAccountCard(
    viewModel: CloudAndProjectsViewModel,
    modifier: Modifier = Modifier,
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    LaunchedEffect(viewModel) { viewModel.refreshAccount() }
    GoatAccountCard(
        snapshot = state.account,
        callbacks = GoatAccountCallbacks(
            onSignIn = viewModel::signIn,
            onSignOut = viewModel::signOut,
            onRequestMachine = viewModel::requestMachineApproval,
            onContinueSignIn = viewModel::continueSignIn,
            onTryAgain = viewModel::signIn,
            onCancelSignIn = viewModel::cancelSignIn,
        ),
        modifier = modifier,
    )
}

/** GOAT Account card. MobileAccountSignInCard.tsx:570-770. No Apple sign-in on Android. */
@Composable
fun GoatAccountCard(
    snapshot: CloudAccountSnapshot,
    callbacks: GoatAccountCallbacks,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val shape = RoundedCornerShape(GoatTokens.CardRadius)
    Column(
        modifier = modifier
            .fillMaxWidth()
            .background(colors.groupedCard, shape)
            .border(GoatTokens.BorderWidth, colors.border, shape)
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    CloudAccountFormat.title(snapshot),
                    color = colors.foreground,
                    style = MaterialTheme.typography.titleMedium,
                )
                Text(
                    CloudAccountFormat.subtitle(snapshot),
                    color = colors.foregroundMuted,
                    style = MaterialTheme.typography.bodySmall,
                )
            }
            Text(
                CloudAccountFormat.roomLabel(snapshot.roomState),
                color = colors.foreground,
                style = MaterialTheme.typography.labelMedium,
                modifier = Modifier
                    .background(colors.card, RoundedCornerShape(GoatTokens.CardRadius))
                    .border(GoatTokens.BorderWidth, colors.border, RoundedCornerShape(GoatTokens.CardRadius))
                    .padding(horizontal = 10.dp, vertical = 6.dp),
            )
        }
        val approval = snapshot.pendingApproval
        val browser = snapshot.browserFlow
        val account = snapshot.account
        when {
            snapshot.status == CloudAccountStatus.AWAITING_APPROVAL && approval != null -> {
                ApprovalPanel(approval)
            }
            browser != null -> {
                BrowserPanel(browser, callbacks)
            }
            account != null -> {
                AccountPanel(snapshot, callbacks)
            }
            else -> {
                SignInPanel(snapshot, callbacks)
            }
        }
        val error = snapshot.error
        if (!error.isNullOrBlank()) {
            Text(
                error,
                color = colors.danger,
                style = MaterialTheme.typography.bodySmall,
                modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
            )
        }
    }
}

@Composable
private fun ApprovalPanel(approval: PendingMachineApproval) {
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(
            CloudAccountFormat.approvalTitle(approval.machineName),
            color = colors.foreground,
            style = MaterialTheme.typography.bodyMedium,
        )
        Text(
            CloudAccountFormat.APPROVAL_INSTRUCTIONS,
            color = colors.foregroundMuted,
            style = MaterialTheme.typography.bodySmall,
        )
        Text(
            CloudAccountFormat.formatSasCode(approval.code),
            color = colors.foreground,
            fontSize = 24.sp,
            textAlign = TextAlign.Center,
            modifier = Modifier.fillMaxWidth(),
        )
    }
}

@Composable
private fun BrowserPanel(state: BrowserFlowState, callbacks: GoatAccountCallbacks) {
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(
            CloudAccountFormat.browserFlowTitle(state),
            color = colors.foreground,
            style = MaterialTheme.typography.bodyMedium,
        )
        if (state == BrowserFlowState.PAUSED) {
            Text(
                CloudAccountFormat.BROWSER_PAUSED_BODY,
                color = colors.foregroundMuted,
                style = MaterialTheme.typography.bodySmall,
            )
            Button(
                onClick = callbacks.onContinueSignIn,
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 48.dp)
                    .semantics { contentDescription = "Continue signing in" },
                colors = ButtonDefaults.buttonColors(containerColor = colors.foreground, contentColor = colors.screen),
            ) {
                Text("Continue signing in", style = MaterialTheme.typography.labelMedium)
            }
        }
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            TextButton(
                onClick = callbacks.onTryAgain,
                modifier = Modifier
                    .heightIn(min = 48.dp)
                    .weight(1f)
                    .semantics { contentDescription = "Try again" },
            ) {
                Text("Try again", color = colors.foreground, style = MaterialTheme.typography.labelMedium)
            }
            TextButton(
                onClick = callbacks.onCancelSignIn,
                modifier = Modifier
                    .heightIn(min = 48.dp)
                    .semantics { contentDescription = "Cancel" },
            ) {
                Text("Cancel", color = colors.foregroundMuted, style = MaterialTheme.typography.labelMedium)
            }
        }
    }
}

@Composable
private fun AccountPanel(snapshot: CloudAccountSnapshot, callbacks: GoatAccountCallbacks) {
    val colors = GoatTheme.colors
    val machines = snapshot.account?.machines.orEmpty()
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (machines.isEmpty()) {
            Text(
                CloudAccountFormat.EMPTY_MACHINES,
                color = colors.foregroundMuted,
                style = MaterialTheme.typography.bodySmall,
            )
        } else {
            machines.forEach { machine ->
                val busy = snapshot.busyMachineId == machine.nodeId
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text(machine.name, color = colors.foreground, style = MaterialTheme.typography.bodyMedium)
                        Text(
                            CloudAccountFormat.machineStatus(machine),
                            color = colors.foregroundMuted,
                            style = MaterialTheme.typography.bodySmall,
                        )
                    }
                    Button(
                        onClick = { callbacks.onRequestMachine(machine.nodeId) },
                        enabled = machine.online && snapshot.busyMachineId == null,
                        modifier = Modifier.heightIn(min = 48.dp),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = colors.foreground,
                            contentColor = colors.screen,
                        ),
                    ) {
                        Text(
                            CloudAccountFormat.machineButtonLabel(busy),
                            style = MaterialTheme.typography.labelMedium,
                        )
                    }
                }
            }
        }
        TextButton(
            onClick = callbacks.onSignOut,
            modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp).semantics { contentDescription = "Sign out" },
        ) {
            Text("Sign out", color = colors.foregroundMuted, style = MaterialTheme.typography.labelMedium)
        }
    }
}

@Composable
private fun SignInPanel(snapshot: CloudAccountSnapshot, callbacks: GoatAccountCallbacks) {
    val colors = GoatTheme.colors
    val signingIn = snapshot.status == CloudAccountStatus.SIGNING_IN
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Button(
            onClick = callbacks.onSignIn,
            enabled = !signingIn,
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 48.dp)
                .semantics { contentDescription = "Continue with Google" },
            colors = ButtonDefaults.buttonColors(
                containerColor = colors.foreground,
                contentColor = colors.screen,
                disabledContainerColor = colors.foreground,
                disabledContentColor = colors.screen,
            ),
        ) {
            Text(
                CloudAccountFormat.googleButtonLabel(signingIn),
                style = MaterialTheme.typography.labelMedium,
            )
        }
        Text(
            CloudAccountFormat.SIGN_IN_HELPER,
            color = colors.foregroundMuted,
            style = MaterialTheme.typography.bodySmall,
        )
    }
}

/**
 * Standalone VM-wired latest cloud run card mounted on `ThreadDetailScreen` (lane A3).
 * RN truth: `apps/mobile/src/features/threads/CloudTaskStatus.tsx:7-61`.
 */
@Composable
fun ThreadCloudRunStatusCard(
    threadId: String,
    viewModel: CloudAndProjectsViewModel,
    onOpenUrl: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    LaunchedEffect(viewModel, threadId) {
        if (threadId.isNotBlank()) viewModel.loadCloudRun(threadId)
    }
    val card = state.cloudRun?.takeIf { state.cloudThreadId == threadId } ?: return
    CloudRunStatusCard(
        card = state.cloudRetryError?.let { card.copy(message = it) } ?: card,
        canRetry = state.canRetryCloudRun(threadId),
        onRetry = { viewModel.retryCloudRun(threadId) },
        onOpenUrl = onOpenUrl,
        modifier = modifier,
    )
}

/**
 * Latest cloud run card. Wraps actions in a [FlowRow] and shows RN's `"Could not open link"` alert
 * if opening a URL throws.
 *
 * RN truth: `apps/mobile/src/features/threads/CloudTaskStatus.tsx:7-61`. No launch, stop, or archive controls.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun CloudRunStatusCard(
    card: CloudRunCard,
    canRetry: Boolean,
    onRetry: () -> Unit,
    onOpenUrl: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val shape = RoundedCornerShape(GoatTokens.CardRadius)
    val description = card.provider + " run"
    var linkErrorVisible by remember { mutableStateOf(false) }

    if (linkErrorVisible) {
        AlertDialog(
            onDismissRequest = { linkErrorVisible = false },
            containerColor = colors.card,
            title = {
                Text("Could not open link", color = colors.foreground, style = MaterialTheme.typography.titleMedium)
            },
            text = {
                Text(
                    "Try opening the task from your browser.",
                    color = colors.foreground,
                    style = MaterialTheme.typography.bodyMedium,
                )
            },
            confirmButton = {
                TextButton(
                    onClick = { linkErrorVisible = false },
                    modifier = Modifier.heightIn(min = 48.dp).semantics { contentDescription = "OK" },
                ) {
                    Text("OK", color = colors.foreground, style = MaterialTheme.typography.labelMedium)
                }
            },
        )
    }

    Column(
        modifier = modifier
            .fillMaxWidth()
            .semantics {
                contentDescription = description
                liveRegion = LiveRegionMode.Polite
            }
            .background(colors.card, shape)
            .border(GoatTokens.BorderWidth, colors.border, shape)
            .padding(12.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text(
            CloudRunPresenter.titleLine(card),
            color = colors.foreground,
            style = MaterialTheme.typography.bodyMedium,
        )
        val stage = CloudRunPresenter.currentStageLine(card)
        if (stage != null) {
            Text(stage, color = colors.foregroundMuted, style = MaterialTheme.typography.bodySmall)
        }
        val message = card.message
        if (!message.isNullOrBlank()) {
            Text(
                message,
                color = if (card.phase == CloudRunPhase.FAILED) colors.danger else colors.foreground,
                style = MaterialTheme.typography.bodyMedium,
            )
        }
        val actions = CloudRunPresenter.actions(card, canRetry)
        if (actions.isNotEmpty()) {
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                actions.forEach { action ->
                    TextButton(
                        onClick = {
                            if (action.kind == CloudRunActionKind.RETRY) {
                                onRetry()
                            } else {
                                val url = action.url
                                if (!url.isNullOrBlank()) {
                                    try {
                                        onOpenUrl(url)
                                    } catch (_: Exception) {
                                        linkErrorVisible = true
                                    }
                                }
                            }
                        },
                        modifier = Modifier.heightIn(min = 48.dp).semantics { contentDescription = action.label },
                    ) {
                        Text(action.label, color = colors.link, style = MaterialTheme.typography.labelMedium)
                    }
                }
            }
        }
    }
}
