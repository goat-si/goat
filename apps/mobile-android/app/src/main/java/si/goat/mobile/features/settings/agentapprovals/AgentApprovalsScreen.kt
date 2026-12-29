package si.goat.mobile.features.settings.agentapprovals

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.LineBreak
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.delay
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.settings.SettingsActions
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.SettingsSuiteUiState
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.SettingsTarget
import si.goat.mobile.features.settings.bot.SettingsGoatBotLogic

/**
 * Resolves the standing approvals load status from the snapshot so the UI never claims
 * "No active approvals" while connectors are unreachable or failed to load.
 */
internal fun resolveStandingApprovalsStatus(snapshot: SettingsSuiteSnapshot): StandingApprovalsLoadStatus = when {
    !snapshot.connectorsReachable || snapshot.connectorsLoadFailed -> StandingApprovalsLoadStatus.ERROR
    else -> StandingApprovalsLoadStatus.READY
}

/**
 * Live Settings -> Agent approvals page wired to the existing connectors snapshot,
 * standing grant / bot read-only allow revoke routes, and live inbox waiting count.
 */
@Composable
internal fun SettingsAgentApprovalsScreen(
    snapshot: SettingsSuiteSnapshot,
    suiteState: SettingsSuiteUiState,
    viewModel: SettingsSuiteViewModel,
    actions: SettingsActions,
    waitingCount: Int = 0,
    activeLeases: List<ScopedTaskLeaseView> = emptyList(),
    receipts: List<ApprovalReceiptView> = emptyList(),
    onRevokeLease: (suspend (String) -> Boolean)? = null,
    onUndoReceipt: (suspend (String) -> Boolean)? = null,
) {
    val scope = rememberCoroutineScope()
    val connectorNames = remember(snapshot.connectors) {
        snapshot.connectors.associate { it.id to it.name }
    }
    val botNames = remember(snapshot.goatBot) {
        SettingsGoatBotLogic.activeBots(snapshot.goatBot).associate { it.id to it.name }
    }
    val standing = remember(snapshot.connectorGrants, snapshot.connectorsEnvironmentId, connectorNames, botNames) {
        snapshot.connectorGrants.map { grant ->
            val app = connectorNames[grant.connectorId] ?: grant.connectorId
            val botName = grant.botId?.let { botNames[it] ?: it }
            val kind = if (grant.grantId != null) {
                StandingRevokeKind.STANDING_GRANT
            } else {
                StandingRevokeKind.BOT_READONLY_ALLOW
            }
            val grantId = grant.grantId ?: AgentApprovalsCore.botAllowGrantId(
                grant.botId.orEmpty(),
                grant.connectorId,
                grant.accountId,
                grant.action,
            )
            StandingPermissionView(
                grantId = grantId,
                app = app,
                account = grant.accountId,
                action = grant.action,
                target = grant.target,
                bot = botName,
                createdAtMs = grant.createdAtMs,
                revokeKind = kind,
                revokeBotAllow = grant.botId?.let {
                    BotReadOnlyAllowTarget(it, grant.connectorId, grant.accountId, grant.action)
                },
                canRevoke = true,
                localGrantKey = grant.key,
                environmentId = snapshot.connectorsEnvironmentId,
            )
        }
    }
    val standingStatus = resolveStandingApprovalsStatus(snapshot)

    val controller = remember(viewModel, onRevokeLease, onUndoReceipt) {
        AgentApprovalsController(
            initial = AgentApprovalsState(
                waitingCount = waitingCount,
                activeLeases = activeLeases,
                standing = standing,
                receipts = receipts,
                standingStatus = standingStatus,
                supportsLeaseRevoke = onRevokeLease != null,
                supportsReceiptUndo = onUndoReceipt != null,
            ),
            scope = scope,
            onRevokeLease = onRevokeLease,
            onRevokeStanding = { perm -> viewModel.revokeConnectorGrantResult(perm.localGrantKey, perm.environmentId) },
            onUndoReceipt = onUndoReceipt,
        )
    }

    LaunchedEffect(waitingCount, activeLeases, standing, receipts, standingStatus, suiteState.isMutating) {
        controller.updateSnapshot(
            waitingCount = waitingCount,
            activeLeases = activeLeases,
            standing = standing,
            receipts = receipts,
            standingStatus = standingStatus,
            remoteMachineId = null,
        )
    }

    val state by controller.state.collectAsStateWithLifecycle()
    val canOpenInbox = actions.canOpen(SettingsTarget.Inbox)
    AgentApprovalsContent(
        state = state,
        onOpenInbox = if (canOpenInbox) ({ actions.open(SettingsTarget.Inbox) }) else null,
        onRetry = { viewModel.load(preserveStatus = true) },
        onRevokeLease = if (onRevokeLease != null) controller::revokeLease else null,
        onRevokeStanding = controller::revokeStanding,
        onUndoReceipt = if (onUndoReceipt != null) controller::undoReceipt else null,
        onShowAllReceipts = controller::showAllReceipts,
    )
}

/**
 * Pure Recessed Precision view mirroring `AgentApprovalsSection.tsx` 1:1.
 * Runs a 1-second clock ONLY while `state.activeLeases` is non-empty AND lifecycle is STARTED (`INV-10`).
 */
@Composable
fun AgentApprovalsContent(
    state: AgentApprovalsState,
    modifier: Modifier = Modifier,
    fixedNowMs: Long? = null,
    onOpenInbox: (() -> Unit)? = null,
    onRetry: (() -> Unit)? = null,
    onRevokeLease: ((String) -> Unit)? = null,
    onRevokeStanding: ((StandingPermissionView) -> Unit)? = null,
    onUndoReceipt: ((String) -> Unit)? = null,
    onShowAllReceipts: (() -> Unit)? = null,
) {
    val strings = rememberAgentApprovalsStrings()
    val colors = GoatTheme.colors
    val lifecycleOwner = LocalLifecycleOwner.current
    var liveNowMs by remember { mutableLongStateOf(fixedNowMs ?: System.currentTimeMillis()) }

    val hasLeases = state.activeLeases.isNotEmpty()
    LaunchedEffect(hasLeases, fixedNowMs, lifecycleOwner) {
        if (fixedNowMs != null) {
            liveNowMs = fixedNowMs
            return@LaunchedEffect
        }
        if (!hasLeases) return@LaunchedEffect
        lifecycleOwner.lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            while (true) {
                liveNowMs = System.currentTimeMillis()
                delay(1_000L)
            }
        }
    }

    val nowMs = fixedNowMs ?: liveNowMs
    val projection = remember(state, nowMs) { state.project(nowMs) }
    val shownReceipts = if (state.showAllReceipts) {
        projection.receipts
    } else {
        projection.receipts.take(projection.defaultReceiptsShown)
    }

    Column(
        modifier = modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 16.dp, vertical = 14.dp),
        verticalArrangement = Arrangement.spacedBy(18.dp),
    ) {
        Text(
            text = strings.description,
            style = MaterialTheme.typography.bodyMedium.copy(
                lineBreak = LineBreak.Heading.copy(wordBreak = LineBreak.WordBreak.Phrase),
            ),
            color = colors.foregroundMuted,
            modifier = Modifier.padding(horizontal = 4.dp),
        )

        if (projection.waitingCount > 0) {
            WaitingApprovalsBanner(
                count = projection.waitingCount,
                strings = strings,
                onOpenInbox = onOpenInbox,
            )
        }

        if (projection.activeLeases.isNotEmpty()) {
            ApprovalsSectionCard {
                Text(
                    text = strings.leasesTitle,
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                    color = colors.foreground,
                )
                projection.activeLeases.forEachIndexed { index, lease ->
                    if (index > 0) ApprovalsRowDivider()
                    ScopedTaskLeaseRow(
                        lease = lease,
                        actionStatus = state.leaseActions[lease.leaseId],
                        strings = strings,
                        onRevoke = onRevokeLease?.let { cb -> { cb(lease.leaseId) } },
                    )
                }
            }
        }

        if (projection.standing.isNotEmpty()) {
            ApprovalsSectionCard {
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(
                        text = strings.standingTitle,
                        style = MaterialTheme.typography.titleMedium,
                        fontWeight = FontWeight.SemiBold,
                        color = colors.foreground,
                    )
                    Text(
                        text = if (projection.isRemoteReadOnly) strings.remoteNote else strings.standingDescription,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                }
                projection.standing.forEachIndexed { index, grant ->
                    if (index > 0) ApprovalsRowDivider()
                    StandingPermissionRow(
                        grant = grant,
                        actionStatus = state.standingActions[grant.grantId],
                        strings = strings,
                        onRevoke = if (!projection.isRemoteReadOnly && onRevokeStanding != null) {
                            { onRevokeStanding(grant) }
                        } else null,
                    )
                }
            }
        }

        when {
            state.standingStatus == StandingApprovalsLoadStatus.LOADING && projection.standing.isEmpty() -> {
                ApprovalsSectionCard {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        CircularProgressIndicator(strokeWidth = 2.dp)
                        Text(
                            text = strings.loading,
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foregroundMuted,
                        )
                    }
                }
            }
            state.standingStatus == StandingApprovalsLoadStatus.ERROR -> {
                ApprovalsSectionCard {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        Text(
                            text = strings.loadFailed,
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foreground,
                            modifier = Modifier.weight(1f),
                        )
                        if (onRetry != null) {
                            ApprovalOutlineButton(label = strings.retry, enabled = true, onClick = onRetry)
                        }
                    }
                }
            }
            projection.isEmptyActive -> {
                ApprovalsSectionCard {
                    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        Text(
                            text = strings.emptyTitle,
                            style = MaterialTheme.typography.titleSmall,
                            fontWeight = FontWeight.SemiBold,
                            color = colors.foreground,
                        )
                        Text(
                            text = strings.emptyDetail,
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foregroundMuted,
                        )
                    }
                }
            }
        }

        if (projection.receipts.isNotEmpty()) {
            ApprovalsSectionCard {
                Text(
                    text = strings.receiptsTitle,
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                    color = colors.foreground,
                )
                shownReceipts.forEachIndexed { index, receipt ->
                    if (index > 0) ApprovalsRowDivider()
                    ApprovalReceiptRow(
                        receipt = receipt,
                        actionStatus = state.undoActions[receipt.receiptId],
                        strings = strings,
                        onUndo = onUndoReceipt?.let { cb -> { cb(receipt.receiptId) } },
                    )
                }
                if (projection.receipts.size > shownReceipts.size && onShowAllReceipts != null) {
                    ApprovalOutlineButton(
                        label = strings.showAll(projection.receipts.size),
                        enabled = true,
                        onClick = onShowAllReceipts,
                    )
                }
            }
        }
    }
}
