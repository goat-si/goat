package si.goat.mobile.ui.features.pairing

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.outlined.Key
import androidx.compose.material.icons.outlined.Link
import androidx.compose.material.icons.outlined.QrCodeScanner
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.StateFlow
import si.goat.mobile.BuildConfig
import si.goat.mobile.CutoverMigrationState
import si.goat.mobile.R
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.PairingInputMode
import si.goat.mobile.core.PairingState
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

@Composable
fun PairingScreen(
    coreClient: GoatCoreClient,
    cutoverStateFlow: StateFlow<CutoverMigrationState>,
    onRetryCutover: () -> Unit,
    onNavigateBack: () -> Unit,
    isPreviewDemoActive: Boolean = false,
    onTogglePreviewDemo: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val vmScope = remember(coreClient, cutoverStateFlow, isPreviewDemoActive) {
        CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    }
    DisposableEffect(vmScope) {
        onDispose { vmScope.cancel() }
    }
    val viewModel = remember(coreClient, cutoverStateFlow, isPreviewDemoActive, vmScope) {
        PairingViewModel(
            coreClient = coreClient,
            cutoverStateFlow = cutoverStateFlow,
            onRetryCutover = onRetryCutover,
            isPreviewDemoActive = isPreviewDemoActive,
            scope = vmScope,
        )
    }
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val colors = GoatTheme.colors

    if (state.showHostSwitcherSheet) {
        HostSwitcherBottomSheet(
            hosts = state.hosts,
            onSelectHost = viewModel::switchHost,
            onDismiss = viewModel::dismissHostSwitcher,
        )
    }

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .windowInsetsPadding(WindowInsets.statusBars)
            .imePadding(),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .height(GoatTokens.HeaderRowHeight)
                .padding(horizontal = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            IconButton(
                onClick = onNavigateBack,
                modifier = Modifier.size(GoatTokens.MinTouchTarget),
            ) {
                Icon(
                    imageVector = Icons.AutoMirrored.Rounded.ArrowBack,
                    contentDescription = stringResource(R.string.action_back),
                    tint = colors.foreground,
                )
            }
            Text(
                text = "Connections & pairing",
                style = MaterialTheme.typography.titleLarge,
                color = colors.foreground,
            )
        }

        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)

        Column(
            modifier = Modifier
                .fillMaxSize()
                .verticalScroll(rememberScrollState())
                .padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            if (state.showsCutoverBanner) {
                CutoverMigrationBanner(
                    cutoverState = state.cutoverState,
                    onRetry = viewModel::retryCutoverMigration,
                )
            }

            HostRouteStatusCard(
                state = state,
                onOpenHostSwitcher = viewModel::openHostSwitcher,
                onReconnect = viewModel::reconnectActiveHost,
            )

            PairingEntryCard(
                state = state,
                onSelectMode = viewModel::selectInputMode,
                onInputChange = viewModel::updateRawInput,
                onSubmit = { viewModel.submitPairingPayload() },
                onDismissFeedback = viewModel::dismissFeedback,
            )

            BuildIdentityCard(
                penChannelName = state.penChannel.wireName,
                isPreviewDemoActive = state.isPreviewDemoActive,
                onTogglePreviewDemo = onTogglePreviewDemo,
            )

            Spacer(modifier = Modifier.height(8.dp))
        }
    }
}

@Composable
private fun PairingEntryCard(
    state: PairingUiState,
    onSelectMode: (PairingInputMode) -> Unit,
    onInputChange: (String) -> Unit,
    onSubmit: () -> Unit,
    onDismissFeedback: () -> Unit,
) {
    val colors = GoatTheme.colors
    val modeIcon = when (state.inputMode) {
        PairingInputMode.QR_SCAN -> Icons.Outlined.QrCodeScanner
        PairingInputMode.PAIRING_URL -> Icons.Outlined.Link
        PairingInputMode.MANUAL_CODE -> Icons.Outlined.Key
    }
    val fieldLabel = when (state.inputMode) {
        PairingInputMode.QR_SCAN -> "Scanned QR payload"
        PairingInputMode.PAIRING_URL -> "GOAT 2 pairing URL"
        PairingInputMode.MANUAL_CODE -> "Manual pairing code"
    }

    Surface(
        shape = RoundedCornerShape(GoatTokens.PairingCardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(20.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Icon(
                    imageVector = modeIcon,
                    contentDescription = null,
                    tint = colors.foreground,
                    modifier = Modifier.size(24.dp),
                )
                Text(
                    text = "Pair a machine",
                    style = MaterialTheme.typography.titleLarge,
                    color = colors.foreground,
                )
            }

            // Recessed borderless monochrome segmented track (PHIL-01: zero nested pill borders).
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(12.dp))
                    .background(colors.groupedCard)
                    .padding(4.dp),
                horizontalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                PairingInputMode.entries.forEach { mode ->
                    val isSelected = state.inputMode == mode
                    Box(
                        modifier = Modifier
                            .weight(1f)
                            .heightIn(min = GoatTokens.MinTouchTarget)
                            .clip(RoundedCornerShape(8.dp))
                            .background(if (isSelected) colors.primary else Color.Transparent)
                            .semantics { selected = isSelected }
                            .clickable(role = Role.Tab, onClick = { onSelectMode(mode) }),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(
                            text = mode.label,
                            style = MaterialTheme.typography.labelMedium,
                            color = if (isSelected) colors.onPrimary else colors.foregroundMuted,
                            maxLines = 1,
                        )
                    }
                }
            }

            Text(
                text = when (state.inputMode) {
                    PairingInputMode.QR_SCAN ->
                        "Scan from your desktop GOAT 2 pairing dialog or paste a decoded QR payload below."
                    PairingInputMode.PAIRING_URL ->
                        "Paste a goat2-native://pair?pen=... link from your host machine. Values stay in memory only."
                    PairingInputMode.MANUAL_CODE ->
                        "Enter the short one-time pairing code generated by your host CLI or desktop app."
                },
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )

            OutlinedTextField(
                value = state.rawInput,
                onValueChange = onInputChange,
                label = { Text(fieldLabel) },
                singleLine = true,
                colors = OutlinedTextFieldDefaults.colors(
                    focusedBorderColor = colors.focus,
                    unfocusedBorderColor = colors.border,
                    focusedTextColor = colors.foreground,
                    unfocusedTextColor = colors.foreground,
                    focusedLabelColor = colors.focus,
                    unfocusedLabelColor = colors.foregroundMuted,
                ),
                modifier = Modifier.fillMaxWidth(),
            )

            Button(
                onClick = onSubmit,
                enabled = !state.isSubmitting,
                shape = RoundedCornerShape(GoatTokens.CardRadius),
                colors = ButtonDefaults.buttonColors(
                    containerColor = colors.primary,
                    contentColor = colors.onPrimary,
                ),
                modifier = Modifier
                    .fillMaxWidth()
                    .height(GoatTokens.MinTouchTarget),
            ) {
                Text(text = if (state.isSubmitting) "Connecting..." else "Continue")
            }

            val statusText = state.feedbackMessage ?: when (val pairing = state.pairingState) {
                is PairingState.Unbound -> pairing.reason
                is PairingState.Failed -> pairing.message
                is PairingState.AuthExpired -> pairing.message
                is PairingState.Submitting -> "Pairing with ${pairing.sourceLabel}..."
                is PairingState.Paired -> "Paired with ${pairing.environmentName} (${pairing.routeKind.label})."
                PairingState.Ready -> null
            }
            if (statusText != null) {
                val isErrorStatus = state.feedbackIsError ||
                    state.pairingState is PairingState.Failed ||
                    state.pairingState is PairingState.AuthExpired
                val statusContainer = if (isErrorStatus) colors.dangerSurface else colors.groupedCard
                val statusContent = if (isErrorStatus) colors.danger else colors.foreground
                // Borderless recessed inline status strip inside PairingEntryCard (PHIL-01).
                Surface(
                    shape = RoundedCornerShape(12.dp),
                    color = statusContainer,
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Row(
                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Text(
                            text = statusText,
                            style = MaterialTheme.typography.bodySmall,
                            color = statusContent,
                            modifier = Modifier.weight(1f),
                        )
                        if (state.feedbackMessage != null) {
                            IconButton(
                                onClick = onDismissFeedback,
                                modifier = Modifier.size(GoatTokens.MinTouchTarget),
                            ) {
                                Icon(
                                    imageVector = Icons.Rounded.Close,
                                    contentDescription = "Dismiss",
                                    tint = statusContent,
                                    modifier = Modifier.size(16.dp),
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun BuildIdentityCard(
    penChannelName: String,
    isPreviewDemoActive: Boolean,
    onTogglePreviewDemo: (() -> Unit)?,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.groupedCard,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                text = "Build identity",
                style = MaterialTheme.typography.titleMedium,
                color = colors.foreground,
            )
            IdentityRow("Package", BuildConfig.APPLICATION_ID)
            IdentityRow("Channel", BuildConfig.GOAT_APP_CHANNEL)
            IdentityRow("Pen relay", penChannelName)
            IdentityRow("Runtime", if (isPreviewDemoActive) "Interactive Preview Demo" else "Unbound core")

            if (onTogglePreviewDemo != null) {
                Button(
                    onClick = onTogglePreviewDemo,
                    shape = RoundedCornerShape(12.dp),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = colors.card,
                        contentColor = colors.foreground,
                    ),
                    elevation = ButtonDefaults.buttonElevation(0.dp, 0.dp),
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(GoatTokens.MinTouchTarget),
                ) {
                    Text(
                        text = if (isPreviewDemoActive) "Exit interactive preview mode" else "Enter interactive preview mode",
                        color = colors.foreground,
                    )
                }
            }
        }
    }
}

@Composable
private fun IdentityRow(label: String, value: String) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        Text(text = label, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
        Text(text = value, style = GoatTokens.TabularNumericStyle, color = colors.foreground)
    }
}
