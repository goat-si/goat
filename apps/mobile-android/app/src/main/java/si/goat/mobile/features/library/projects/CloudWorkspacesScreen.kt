package si.goat.mobile.features.library.projects

import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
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
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.l10n.appCopy
import si.goat.mobile.features.pairing.flow.AccountSignOutDialog

data class GoatAccountCallbacks(
    val onSignIn: () -> Unit,
    val onSignOut: () -> Unit,
    val onRequestMachine: (String) -> Unit,
    val onContinueSignIn: () -> Unit,
    val onTryAgain: () -> Unit,
    val onCancelSignIn: () -> Unit,
)

@Composable
fun CloudWorkspacesScreen(
    viewModel: CloudAndProjectsViewModel,
    onOpenUrl: (String) -> Unit,
    modifier: Modifier = Modifier,
    threadId: String = "",
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    LaunchedEffect(viewModel) { viewModel.refreshAccount() }
    LaunchedEffect(viewModel, state.account.status, state.account.pendingApproval?.nodeId) {
        if (state.account.status != CloudAccountStatus.AWAITING_APPROVAL) return@LaunchedEffect
        while (true) {
            kotlinx.coroutines.delay(2_500L)
            viewModel.refreshAccount()
        }
    }
    LaunchedEffect(viewModel, threadId) {
        if (threadId.isNotBlank()) viewModel.loadCloudRun(threadId)
    }
    Column(
        modifier = modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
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
        )
        val card = state.cloudRun?.takeIf { state.cloudThreadId == threadId }
        if (card != null) {
            CloudRunStatusCard(
                card = state.cloudRetryError?.let { card.copy(message = it) } ?: card,
                canRetry = state.canRetryCloudRun(threadId),
                onRetry = { viewModel.retryCloudRun(threadId) },
                onOpenUrl = onOpenUrl,
            )
        }
    }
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
                ApprovalPanel(approval, callbacks.onCancelSignIn)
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
private fun ApprovalPanel(approval: PendingMachineApproval, onCancel: () -> Unit) {
    val colors = GoatTheme.colors
    val cancelLabel = stringResource(R.string.action_cancel)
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
        TextButton(
            onClick = onCancel,
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 48.dp)
                .semantics { contentDescription = cancelLabel },
        ) {
            Text(cancelLabel, color = colors.foregroundMuted, style = MaterialTheme.typography.labelMedium)
        }
    }
}

@Composable
private fun BrowserPanel(state: BrowserFlowState, callbacks: GoatAccountCallbacks) {
    val tr = appCopy()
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
                    .semantics { contentDescription = tr("Continue signing in") },
                colors = ButtonDefaults.buttonColors(containerColor = colors.foreground, contentColor = colors.screen),
            ) {
                Text(tr("Continue signing in"), style = MaterialTheme.typography.labelMedium)
            }
        }
        val tryAgainLabel = stringResource(R.string.action_try_again)
        val cancelLabel = stringResource(R.string.action_cancel)
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            TextButton(
                onClick = callbacks.onTryAgain,
                modifier = Modifier
                    .heightIn(min = 48.dp)
                    .weight(1f)
                    .semantics { contentDescription = tryAgainLabel },
            ) {
                Text(tryAgainLabel, color = colors.foreground, style = MaterialTheme.typography.labelMedium)
            }
            TextButton(
                onClick = callbacks.onCancelSignIn,
                modifier = Modifier
                    .heightIn(min = 48.dp)
                    .semantics { contentDescription = cancelLabel },
            ) {
                Text(cancelLabel, color = colors.foregroundMuted, style = MaterialTheme.typography.labelMedium)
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
        val signOutLabel = stringResource(R.string.settings_suite_account_sign_out)
        var asksToSignOut by rememberSaveable { mutableStateOf(false) }
        if (asksToSignOut) AccountSignOutDialog(onDismiss = { asksToSignOut = false }, onSignOut = callbacks.onSignOut)
        TextButton(
            onClick = { asksToSignOut = true },
            modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp).semantics { contentDescription = signOutLabel },
        ) {
            Text(signOutLabel, color = colors.foregroundMuted, style = MaterialTheme.typography.labelMedium)
        }
    }
}

@Composable
private fun SignInPanel(snapshot: CloudAccountSnapshot, callbacks: GoatAccountCallbacks) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val hasError = !snapshot.error.isNullOrBlank()
    val signingIn = snapshot.status == CloudAccountStatus.SIGNING_IN && !hasError
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Button(
            onClick = callbacks.onSignIn,
            enabled = !signingIn,
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 48.dp)
                .semantics { contentDescription = tr("Continue with Google") },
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
        if (signingIn || hasError) {
            val cancelLabel = stringResource(R.string.action_cancel)
            TextButton(
                onClick = callbacks.onCancelSignIn,
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 48.dp)
                    .semantics { contentDescription = cancelLabel },
            ) {
                Text(cancelLabel, color = colors.foregroundMuted, style = MaterialTheme.typography.labelMedium)
            }
        }
        Text(
            CloudAccountFormat.SIGN_IN_HELPER,
            color = colors.foregroundMuted,
            style = MaterialTheme.typography.bodySmall,
        )
    }
}

/** Latest cloud run. CloudTaskStatus.tsx:8-61. No launch, stop, or archive controls. */
@Composable
fun CloudRunStatusCard(
    card: CloudRunCard,
    canRetry: Boolean,
    onRetry: () -> Unit,
    onOpenUrl: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val shape = RoundedCornerShape(GoatTokens.CardRadius)
    val description = card.provider + " run"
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
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                actions.forEach { action ->
                    TextButton(
                        onClick = {
                            if (action.kind == CloudRunActionKind.RETRY) {
                                onRetry()
                            } else {
                                val url = action.url
                                if (!url.isNullOrBlank()) onOpenUrl(url)
                            }
                        },
                        modifier = Modifier.heightIn(min = 48.dp).semantics { contentDescription = tr(action.label) },
                    ) {
                        Text(tr(action.label), color = colors.link, style = MaterialTheme.typography.labelMedium)
                    }
                }
            }
        }
    }
}
