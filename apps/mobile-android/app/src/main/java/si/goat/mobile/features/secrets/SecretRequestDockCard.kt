package si.goat.mobile.features.secrets

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Lock
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlin.coroutines.CoroutineContext
import kotlin.coroutines.EmptyCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.designsystem.components.GoatCard
import si.goat.mobile.designsystem.components.GoatPrimaryButton
import si.goat.mobile.designsystem.components.GoatSecondaryButton
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.core.storage.BiometricAuthorizationResult
import si.goat.mobile.features.inbox.InboxSecretKind
import si.goat.mobile.features.inbox.InboxSecretReply
import si.goat.mobile.features.library.projects.ApprovalSigner

/** What the thread hands to the card besides the request. All of it is optional; a missing part hides what depends on it. */
data class SecretCardConnections(
    val context: SecretVaultContext = SecretVaultContext(),
    val calls: SecretVaultCalls? = null,
    val hostTrust: SecretHostTrust? = null,
    /** The request in the terms of a sealing offer. */
    val binding: SecretOfferBinding? = null,
    /** The way an answer takes right now. Asked again for every check. */
    val path: () -> SecretAnswerPath = { SecretAnswerPath() },
    /** Seals an answer that goes through a hub. A direct answer never uses it. */
    val envelopeSender: SecretEnvelopeSender? = null,
    val machineChecks: MachineChecks? = null,
    val sealingSetup: SealingSetupCalls? = null,
    val approvalSigner: ApprovalSigner? = null,
    /** Where the keys of an offer are checked. They are read from the keystore, which can be slow. */
    val sealingContext: CoroutineContext = EmptyCoroutineContext,
    /** Opens the camera page for the target of a way. */
    val onScanMachine: ((SecretAnswerPath) -> Unit)? = null,
    val onTakeOver: (() -> Unit)? = null,
    val onHandBack: (() -> Unit)? = null,
    val remoteVault: RemoteVaultCalls? = null,
    /** Asks for the fingerprint, face or screen lock, with a title, a subtitle and a description. Without it no saved card is used. */
    val confirmPerson: (suspend (String, String, String) -> BiometricAuthorizationResult)? = null,
)

data class SecretHub(val id: String, val name: String? = null)

/**
 * The way of an answer as this phone knows it from its own connections and pairing records. Nothing in here may come from a host's
 * reply, a hub's list of computers or a sealing offer: a hub could name itself as the target there.
 */
data class SecretAnswerPath(
    /** The connected hub that passes the answer on, or null on a direct connection. */
    val hub: SecretHub? = null,
    /** The computer that gets the answer, or null when this phone never paired with it. */
    val target: SecretPairedHost? = null,
    /** The connection and the `machine` value of a call. Every call about one answer uses the same two. */
    val transport: String? = null,
    val machine: String? = null,
    /** The keys at both ends of a way through a hub. Null on a direct connection. */
    val sealing: SealingRoute? = null,
)

/** [nodeId] is the id made from the computer's signing key, as saved when it was paired. */
data class SecretPairedHost(val nodeId: String, val name: String?)

/**
 * The request as it sits above the composer: what is asked, how it would travel, and one button that opens the sheet. Nothing is
 * typed here, so the thread behind it can still be read and captured.
 */
@Composable
internal fun SecretRequestDockCard(
    key: SecretRequestKey,
    kind: InboxSecretKind,
    request: SecretRequestDescription,
    canRespond: Boolean,
    canOperateThread: Boolean,
    responding: Boolean,
    errorMessage: String?,
    connections: SecretCardConnections,
    onSubmit: (InboxSecretReply, SecretAnswerPath?) -> Unit,
    onDecline: () -> Unit,
    onOpened: () -> Unit,
    modifier: Modifier = Modifier,
    gone: SecretRequestGone? = null,
) {
    val text = rememberSecretVaultText()
    val colors = GoatTheme.colors
    val type = GoatTheme.type
    val store = LocalPendingSecretsStore.current
    val scope = rememberCoroutineScope()
    val currentSubmit by rememberUpdatedState(onSubmit)
    val draft = remember(store, key, kind) { store.draft(key, kind) }
    // The callbacks for taking over may change on every recomposition; they are no reason to check the route again.
    val route = connections.copy(onTakeOver = null, onHandBack = null, onScanMachine = null)
    val flow = remember(draft, request.label, route) {
        SecretAnswerFlow(
            draft = draft,
            label = request.label,
            connections = route,
            send = { reply, path -> currentSubmit(reply, path) },
        )
    }
    val enabled = canOperateThread && canRespond && !responding && gone == null
    val acceptsPaste by rememberUpdatedState(enabled && !flow.context.inputLocked && !flow.context.oneTimeCode)
    val sheetOpen = store.openSheet == key
    var check by remember(key) { mutableStateOf<MachineCheckSession?>(null) }
    val setup = remember(flow) { connections.sealingSetup?.let { calls -> connections.approvalSigner?.let { SealingSetup(calls, it) } } }
    val phoneSecrets by remember(store, key.threadKey) { store.chips(key.threadKey) }.collectAsStateWithLifecycle()

    DisposableEffect(store, draft) {
        val open = store.openRequest(draft) { acceptsPaste }
        onDispose { open.close() }
    }
    DisposableEffect(flow) { onDispose { flow.retire() } }
    LaunchedEffect(flow, gone) { if (gone == null) flow.check() }
    LaunchedEffect(flow, flow.sealing) { if (flow.sealing == SealingState.NO_KEY) setup?.pairAgain() }
    LaunchedEffect(flow, setup?.state) { if (setup?.state == SealingSetupState.WAITS_FOR_APPROVAL) flow.watchForApproval() }
    // While the request is out of sight, the end of "responding" says nothing about the answer.
    LaunchedEffect(draft, responding, draft.submission, gone) { if (gone == null) draft.onResponding(responding) }
    LaunchedEffect(draft, draft.submission) {
        if (draft.submission == SecretSubmission.AWAITING) {
            delay(ANSWER_START_TIMEOUT_MS)
            draft.onAwaitTimeout()
        }
    }

    GoatCard(radius = GoatRadius.InboxCard, modifier = modifier.fillMaxWidth()) {
        Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                    SecretLineIcon(Icons.Outlined.Lock, colors.foregroundMuted)
                    Text(text.requestBadge, style = type.badge, color = colors.foregroundMuted, modifier = Modifier.semantics { heading() })
                }
                Text(displayLabel(request.label).orEmpty(), style = type.rowTitle, color = colors.foreground)
                displayLabel(request.reason, maxChars = 600)?.let {
                    Text(it, style = type.caption, color = colors.foregroundMuted, maxLines = 2, overflow = TextOverflow.Ellipsis)
                }
            }
            SecretRouteBadge(flow.context.route, showDetail = false)
            if (!canRespond) Text(text.requestUnavailable, style = type.caption, color = colors.foregroundMuted)
            if (!canOperateThread) Text(text.cannotAnswer, style = type.caption, color = colors.foregroundMuted)
            if (draft.submission == SecretSubmission.DELIVERED) {
                Text(text.sealedDelivered, style = type.caption, color = colors.foregroundMuted, modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite })
            }
            val problem = errorMessage?.takeIf { it.isNotBlank() } ?: when (draft.submission) {
                SecretSubmission.NOT_SENT -> text.notSent
                SecretSubmission.UNCLEAR -> text.sealedUnclear
                else -> null
            }
            if (problem != null) {
                Text(problem, style = type.caption, color = colors.danger, modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite })
            }
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                GoatPrimaryButton(
                    text = when {
                        draft.submission == SecretSubmission.DELIVERED -> text.sent
                        flow.busy || responding -> text.sending
                        draft.hasValue -> text.continueEntry
                        else -> text.enterSecurely
                    },
                    enabled = enabled && !flow.busy && !flow.isOver,
                    fullWidth = true,
                    onClick = { store.openSheet = key },
                    modifier = Modifier.weight(1f),
                )
                GoatSecondaryButton(
                    text = text.decline,
                    enabled = enabled && !flow.busy,
                    onClick = {
                        store.clearDraft(key)
                        onDecline()
                    },
                )
            }
        }
    }

    if (sheetOpen && canOperateThread && canRespond) {
        SecretRequestSheet(
            request = request,
            flow = flow,
            enabled = enabled,
            phoneSecrets = phoneSecrets,
            actions = SecretSheetActions(
                onSend = { scope.launch { flow.submitDraft() } },
                onChoose = { choice -> scope.launch { flow.submitChoice(choice) } },
                onUseFromPhone = { chip ->
                    store.value(key.threadKey, chip.id)?.let { value ->
                        draft.selectProvider(chip.providerId)
                        draft.fill(SecretRequestDraft.FIELD_SECRET, value)
                    }
                },
                onDecline = {
                    store.openSheet = null
                    store.clearDraft(key)
                    onDecline()
                },
                onRetryCheck = { scope.launch { flow.check() } },
                onCheckMachine = { check = flow.context.route.path?.let { connections.machineChecks?.session(it) } },
                onScanMachine = connections.onScanMachine?.let { scan ->
                    {
                        flow.context.route.path?.let { path ->
                            // The camera page would open behind the sheet.
                            store.openSheet = null
                            scan(path)
                        }
                    }
                },
                onSetUpSealing = { flow.context.route.hubId?.let { hub -> scope.launch { setup?.start(hub, text.sealingKeyReason) } } },
                onTakeOver = connections.onTakeOver,
                onHandBack = connections.onHandBack,
                onFieldFocused = onOpened,
            ),
            onDismiss = { store.openSheet = null },
            gone = gone,
            setup = setup?.state,
        )
        check?.let { session ->
            DirectHostSasPinSheet(session, onDismiss = {
                check = null
                scope.launch { flow.check() }
            })
        }
    }
}
