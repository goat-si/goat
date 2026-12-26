package si.goat.mobile.features.library.projects

import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ModalBottomSheetProperties
import androidx.compose.material3.RadioButton
import androidx.compose.material3.RadioButtonDefaults
import androidx.compose.material3.SheetValue
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.activity.compose.BackHandler
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.launch
import si.goat.mobile.core.auth.Wave12GCloudCoreCalls
import si.goat.mobile.features.library.projects.signing.AndroidBiometricApprovalSigner
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.designsystem.components.GoatModalSheet
import si.goat.mobile.designsystem.components.GoatSheetBack
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.l10n.appCopy

/**
 * Public QR approval entry for lane A5 (pairing / in-app QR scanner).
 * Creates a scoped [CloudAndProjectsViewModel] backed by [AndroidBiometricApprovalSigner], parses
 * [scannedQrRaw], and displays [QrApprovalSheet] while active.
 *
 * RN truth: `apps/mobile/src/features/qr-approval/QrApprovalSheet.tsx:276-786`.
 */
@Composable
fun QrApprovalHost(
    scannedQrRaw: String?,
    coreClient: Wave12GCloudCoreCalls,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier,
    onApproved: ((ApproveQrPayload) -> Unit)? = null,
    signerOverride: ApprovalSigner? = null,
) {
    val context = LocalContext.current
    val viewModel = remember(coreClient, context, signerOverride) {
        CloudAndProjectsViewModel(
            repository = CoreCloudProjectsRepository(coreClient),
            signer = signerOverride ?: AndroidBiometricApprovalSigner(context),
        )
    }
    QrApprovalHost(
        scannedQrRaw = scannedQrRaw,
        viewModel = viewModel,
        onDismiss = onDismiss,
        modifier = modifier,
        onApproved = onApproved,
    )
}

/**
 * Public QR approval entry for lane A5 using an existing [CloudAndProjectsViewModel].
 * Calls [CloudAndProjectsViewModel.scanQr] whenever [scannedQrRaw] is non-null.
 */
@Composable
fun QrApprovalHost(
    scannedQrRaw: String?,
    viewModel: CloudAndProjectsViewModel,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier,
    onApproved: ((ApproveQrPayload) -> Unit)? = null,
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    var notifiedPayload by remember { mutableStateOf<ApproveQrPayload?>(null) }
    LaunchedEffect(viewModel, scannedQrRaw) {
        if (!scannedQrRaw.isNullOrBlank()) {
            notifiedPayload = null
            viewModel.scanQr(scannedQrRaw)
        }
    }
    val payload = state.qr.payload
    LaunchedEffect(state.qr.phase, payload) {
        if (state.qr.phase == QrApprovalPhase.SUCCESS && payload != null && notifiedPayload !== payload) {
            notifiedPayload = payload
            onApproved?.invoke(payload)
        }
    }
    if (state.qr.phase != QrApprovalPhase.IDLE) {
        QrApprovalSheet(
            state = state.qr,
            onCodeChange = viewModel::updateCode,
            onApprove = viewModel::approveQr,
            onClose = {
                viewModel.closeQr()
                onDismiss()
            },
            onRequestKeyBind = viewModel::requestApprovalKeyBinding,
            onSelectHost = viewModel::selectHost,
            modifier = modifier,
        )
    }
}

/**
 * QR approval sheet. QrApprovalSheet.tsx:481-777.
 * Approve stays disabled while loading, submitting, expired, missing a host, or missing a valid code.
 * Non-dismissible by back or backdrop while [QrApprovalPhase.SIGNING] is in flight.
 */
@Composable
fun QrApprovalSheet(
    state: QrApprovalUiState,
    onCodeChange: (String) -> Unit,
    onApprove: () -> Unit,
    onClose: () -> Unit,
    onRequestKeyBind: () -> Unit,
    onSelectHost: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val mesh = state.payload is ApproveQrPayload.MeshJoin
    val title = if (mesh || state.payload == null) tr("Approve new computer") else tr("Approve temporary web login")
    val dismissible = state.phase != QrApprovalPhase.SIGNING
    QrApprovalModalSheet(dismissible = dismissible, onClose = onClose) {
        Column(
            modifier = modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 16.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
        Text(title, color = colors.foreground, style = MaterialTheme.typography.titleMedium)
        if (state.phase == QrApprovalPhase.SUCCESS) {
            SuccessBlock(mesh = mesh, onClose = onClose)
        } else {
                ReviewBlock(
                    state = state,
                    mesh = mesh,
                    onCodeChange = onCodeChange,
                    onApprove = onApprove,
                    onClose = onClose,
                    onSelectHost = onSelectHost,
                    onRequestKeyBind = onRequestKeyBind,
                )
            }
        }
    }
}

@Composable
private fun SuccessBlock(mesh: Boolean, onClose: () -> Unit) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    Text(
        if (mesh) tr("Computer approved") else tr("Temporary web login approved"),
        color = colors.foreground,
        style = MaterialTheme.typography.titleMedium,
    )
    Text(
        if (mesh) {
            tr("The new computer can now join your GOAT2 mesh. You can revoke its access anytime in Settings > Account.")
        } else {
            tr("Read-only temporary access is active for up to 2 hours. You can revoke it anytime in Settings > Account.")
        },
        color = colors.foreground,
        style = MaterialTheme.typography.bodyMedium,
    )
    val doneLabel = stringResource(R.string.action_done)
    Button(
        onClick = onClose,
        modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp).semantics { contentDescription = doneLabel },
        colors = ButtonDefaults.buttonColors(containerColor = colors.foreground, contentColor = colors.screen),
    ) {
        Text(doneLabel, style = MaterialTheme.typography.labelMedium)
    }
}

@Composable
private fun ReviewBlock(
    state: QrApprovalUiState,
    mesh: Boolean,
    onCodeChange: (String) -> Unit,
    onApprove: () -> Unit,
    onClose: () -> Unit,
    onSelectHost: (String) -> Unit,
    onRequestKeyBind: () -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    WarningBlock(mesh)
    if (state.phase == QrApprovalPhase.LOADING) {
        Text(
            tr("Verifying QR request details\u2026"),
            color = colors.foregroundMuted,
            style = MaterialTheme.typography.bodyMedium,
        )
    }
    val meshInspect = state.mesh
    if (state.phase != QrApprovalPhase.LOADING && mesh && meshInspect != null) {
        MeshDetails(meshInspect, state.expiresLabel)
    }
    val web = state.web
    if (state.phase != QrApprovalPhase.LOADING && !mesh && web != null) {
        WebDetails(web, state.selectedHostId, state.expiresLabel, onSelectHost)
    }
    val detailsReady = (mesh && meshInspect != null) || (!mesh && web != null)
    if (state.phase != QrApprovalPhase.LOADING && detailsReady) {
        CodeField(mesh = mesh, code = state.code, onCodeChange = onCodeChange)
    }
    val bindHost = qrBindHost(state)
    if (state.needsSignKeyBind && bindHost != null && state.phase != QrApprovalPhase.LOADING) {
        BindKeyBlock(
            machine = bindHost.label,
            binding = state.bindingKey,
            pendingOnDesktop = state.bindPendingOnDesktop,
            submitting = state.phase == QrApprovalPhase.SIGNING,
            onRequest = onRequestKeyBind,
            onRetry = onApprove,
        )
    }
    val error = state.error
    if (!error.isNullOrBlank()) {
        Text(tr.message(error), color = colors.danger, style = MaterialTheme.typography.bodyMedium)
    }
    Row(horizontalArrangement = Arrangement.spacedBy(12.dp), modifier = Modifier.fillMaxWidth()) {
        // QrApprovalSheet.tsx:751-777
        val declineLabel = stringResource(R.string.inbox_queue_decline)
        TextButton(
            onClick = onClose,
            enabled = state.phase != QrApprovalPhase.SIGNING,
            modifier = Modifier.weight(1f).heightIn(min = 48.dp).semantics { contentDescription = declineLabel },
        ) {
            Text(declineLabel, color = colors.foreground, style = MaterialTheme.typography.labelMedium)
        }
        Button(
            onClick = onApprove,
            enabled = state.approveEnabled,
            modifier = Modifier.weight(1f).heightIn(min = 48.dp).semantics {
                contentDescription = if (mesh) tr("Approve with Biometrics") else tr("Approve Temporary Web Access")
            },
            colors = ButtonDefaults.buttonColors(containerColor = colors.foreground, contentColor = colors.screen),
        ) {
            Text(
                when {
                    state.phase == QrApprovalPhase.SIGNING -> tr("Confirming\u2026")
                    mesh -> tr("Approve with Biometrics")
                    else -> tr("Approve Temporary Web Access")
                },
                style = MaterialTheme.typography.labelMedium,
                textAlign = TextAlign.Center,
            )
        }
    }
}

@Composable
private fun WarningBlock(mesh: Boolean) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val shape = RoundedCornerShape(GoatTokens.CardRadius)
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .background(colors.card, shape)
            .border(GoatTokens.BorderWidth, colors.danger, shape)
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Text(tr("Check before approving"), color = colors.danger, style = MaterialTheme.typography.bodyMedium)
        Text(
            if (mesh) {
                tr("Only approve if you just scanned this QR on your own computer right in front of you.")
            } else {
                tr("Never approve a code someone sent you by chat, email, or screenshot.")
            },
            color = colors.foreground,
            style = MaterialTheme.typography.bodySmall,
        )
    }
}

@Composable
private fun MeshDetails(mesh: MeshInspect, expiresLabel: String) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(tr("New computer details"), color = colors.foreground, style = MaterialTheme.typography.bodyMedium)
        MetaRow(tr("Device"), mesh.deviceName)
        val os = mesh.os
        if (!os.isNullOrBlank()) MetaRow("OS", os)
        val network = mesh.network
        if (!network.isNullOrBlank()) MetaRow(tr("Network"), network, mono = true)
        val account = mesh.account
        if (!account.isNullOrBlank()) MetaRow(tr("Account"), account)
        MetaRow(tr("Fingerprint"), mesh.hostFingerprint, mono = true)
        MetaRow(tr("Expires"), expiresLabel, mono = true)
    }
}

@Composable
private fun WebDetails(
    web: WebInspect,
    selectedHostId: String?,
    expiresLabel: String,
    onSelectHost: (String) -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val selected = web.computers.firstOrNull { it.environmentId == selectedHostId } ?: web.computers.firstOrNull()
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(tr("Verified website origin"), color = colors.foregroundMuted, style = MaterialTheme.typography.bodySmall)
        Text(web.origin, color = colors.foreground, style = GoatTokens.MonoStyle)
        Text(
            tr("Read-only temporary access \u00B7 2 hours max"),
            color = colors.foreground,
            style = MaterialTheme.typography.bodySmall,
        )
        val browser = web.browser
        if (!browser.isNullOrBlank()) MetaRow(tr("Browser"), browser)
        val network = web.network
        if (!network.isNullOrBlank()) MetaRow(tr("Network"), network, mono = true)
        if (selected != null) MetaRow(tr("Computer"), selected.label)
        MetaRow(tr("Expires"), expiresLabel, mono = true)
        if (web.computers.size > 1) {
            Text(tr("Grant access to computer"), color = colors.foregroundMuted, style = MaterialTheme.typography.bodySmall)
            web.computers.forEach { option ->
                val active = option.environmentId == selectedHostId
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = 48.dp)
                        .selectable(
                            selected = active,
                            onClick = { onSelectHost(option.environmentId) },
                            role = Role.RadioButton,
                        )
                        .semantics { contentDescription = option.label },
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    RadioButton(
                        selected = active,
                        onClick = null,
                        colors = RadioButtonDefaults.colors(
                            selectedColor = colors.foreground,
                            unselectedColor = colors.foregroundMuted,
                        ),
                    )
                    Text(
                        option.label,
                        color = if (active) colors.foreground else colors.foregroundMuted,
                        style = MaterialTheme.typography.bodyMedium,
                    )
                }
            }
        }
    }
}

@Composable
private fun MetaRow(label: String, value: String, mono: Boolean = false) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(label, color = colors.foregroundMuted, style = MaterialTheme.typography.bodySmall)
        Text(
            value,
            color = colors.foreground,
            style = if (mono) GoatTokens.MonoStyle else MaterialTheme.typography.labelMedium,
            textAlign = TextAlign.End,
        )
    }
}

@Composable
private fun CodeField(mesh: Boolean, code: String, onCodeChange: (String) -> Unit) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val label = if (mesh) tr("6-digit verification code") else tr("2-digit number match")
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        // QrApprovalSheet.tsx:661-662 and 692
        Text(
            if (mesh) tr("Enter 6-digit code from the new computer") else tr("Enter 2-digit number shown in the browser"),
            color = colors.foreground,
            style = MaterialTheme.typography.bodyMedium,
        )
        OutlinedTextField(
            value = code,
            onValueChange = { next ->
                val clamped = if (mesh) {
                    QrVerification.limitCodeInput(next, isMesh = true)
                } else {
                    next.filter { it in '0'..'9' }.take(2)
                }
                onCodeChange(clamped)
            },
            modifier = Modifier.fillMaxWidth().semantics { contentDescription = label },
            textStyle = GoatTokens.MonoStyle.copy(fontSize = 20.sp, textAlign = TextAlign.Center, color = colors.foreground),
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
            singleLine = true,
            placeholder = {
                Text(
                    if (mesh) "000 000" else "00",
                    color = colors.foregroundTertiary,
                    style = GoatTokens.MonoStyle.copy(fontSize = 20.sp),
                    modifier = Modifier.fillMaxWidth(),
                    textAlign = TextAlign.Center,
                )
            },
        )
        Text(
            tr("One wrong code cancels this QR challenge immediately."),
            color = colors.foregroundMuted,
            style = MaterialTheme.typography.bodySmall,
        )
    }
}

/**
 * The design-system [GoatModalSheet] (its keyboard insets, chrome and grabber),
 * fully open, that stays while [dismissible] is false (signing) and answers Back itself through [GoatSheetBack].
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun QrApprovalModalSheet(
    dismissible: Boolean,
    onClose: () -> Unit,
    content: @Composable () -> Unit,
) {
    val sheetState = rememberModalBottomSheetState(
        skipPartiallyExpanded = true,
        confirmValueChange = { target -> dismissible || target != SheetValue.Hidden },
    )
    val scope = rememberCoroutineScope()
    var closed by remember { mutableStateOf(false) }
    fun closeOnce() {
        if (closed) return
        closed = true
        onClose()
    }
    GoatModalSheet(
        onDismissRequest = { if (dismissible) closeOnce() },
        sheetState = sheetState,
        properties = ModalBottomSheetProperties(shouldDismissOnBackPress = false),
    ) {
        GoatSheetBack {
            BackHandler(enabled = true) {
                if (!dismissible) return@BackHandler
                scope.launch {
                    try {
                        sheetState.hide()
                    } finally {
                        closeOnce()
                    }
                }
            }
        }
        content()
    }
}

/** QrApprovalSheet.tsx:697-730. Shown after the computer asks for this phone's approval key. */
@Composable
private fun BindKeyBlock(
    machine: String,
    binding: Boolean,
    pendingOnDesktop: Boolean,
    submitting: Boolean,
    onRequest: () -> Unit,
    onRetry: () -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val shape = RoundedCornerShape(GoatTokens.CardRadius)
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .background(colors.card, shape)
            .border(GoatTokens.BorderWidth, colors.border, shape)
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text(tr(QrVerification.BIND_TITLE), color = colors.foreground, style = MaterialTheme.typography.bodyMedium)
        Text(
            QrVerification.bindBody(machine, pendingOnDesktop),
            color = colors.foregroundMuted,
            style = MaterialTheme.typography.bodySmall,
        )
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.fillMaxWidth()) {
            TextButton(
                onClick = onRequest,
                enabled = !binding,
                modifier = Modifier
                    .weight(1f)
                    .heightIn(min = 48.dp)
                    .semantics { contentDescription = tr(QrVerification.bindButtonLabel(binding)) },
            ) {
                Text(
                    QrVerification.bindButtonLabel(binding),
                    color = colors.foreground,
                    style = MaterialTheme.typography.labelMedium,
                )
            }
            if (pendingOnDesktop) {
                Button(
                    onClick = onRetry,
                    enabled = !submitting,
                    modifier = Modifier.heightIn(min = 48.dp).semantics { contentDescription = tr("Retry approval") },
                    colors = ButtonDefaults.buttonColors(containerColor = colors.foreground, contentColor = colors.screen),
                ) {
                    Text(tr("Retry approval"), style = MaterialTheme.typography.labelMedium)
                }
            }
        }
    }
}
