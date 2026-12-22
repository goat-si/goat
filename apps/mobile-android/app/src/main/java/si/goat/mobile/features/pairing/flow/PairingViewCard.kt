package si.goat.mobile.features.pairing.flow

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material.icons.rounded.Cancel
import androidx.compose.material.icons.rounded.ErrorOutline
import androidx.compose.material.icons.rounded.Schedule
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import si.goat.mobile.features.pairing.pairing.NotificationStatus
import si.goat.mobile.features.pairing.pairing.PenIdentityState
import si.goat.mobile.features.pairing.pairing.PenPairingView
import si.goat.mobile.designsystem.theme.GoatTheme

/**
 * Pen pairing status, SAS verification code, identity setup, and recovery card.
 *
 * Ports `PairingViewCard` from `apps/mobile/src/features/connection/PairingViewCard.tsx`
 * (Android branch). Stateless: the caller owns pairing state and actions.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun PairingViewCard(
    view: PenPairingView?,
    error: String?,
    identityState: PenIdentityState = PenIdentityState.IDLE,
    codeInput: String = "",
    lastPairingCode: String? = null,
    confirmedMachine: String? = null,
    networkNotice: String? = null,
    isOffline: Boolean = false,
    notificationStatus: NotificationStatus = NotificationStatus.CHECKING,
    onChangeCodeInput: (String) -> Unit,
    onScanAgain: () -> Unit,
    onCancelPairing: () -> Unit,
    onDiscardPending: () -> Unit,
    onResume: (() -> Unit)?,
    onOpenSettings: () -> Unit,
    onEnableNotifications: () -> Unit,
    onDone: (() -> Unit)?,
    modifier: Modifier = Modifier,
) {
    // Keep the verification code out of Android's Recents preview and screenshots (#5667).
    val showsCode = view is PenPairingView.Code ||
        (view is PenPairingView.Checking && !lastPairingCode.isNullOrEmpty())
    val codeVisible = rememberCaptureProtected(showsCode)

    if (view is PenPairingView.Superseded) {
        return
    }

    val colors = GoatTheme.colors
    if (view == null) {
        if (error.isNullOrEmpty()) return
        PairingCard(
            modifier = modifier.semantics { liveRegion = LiveRegionMode.Polite },
        ) {
            Row(
                verticalAlignment = Alignment.Top,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Icon(
                    imageVector = Icons.Rounded.ErrorOutline,
                    contentDescription = null,
                    tint = colors.danger,
                    modifier = Modifier.size(22.dp),
                )
                Column(
                    modifier = Modifier.weight(1f),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Text(
                        text = "Pairing failed",
                        style = PairingText.baseMedium,
                        color = colors.foreground,
                    )
                    Text(
                        text = localizedPairingFailure(error),
                        style = PairingText.sm,
                        color = colors.danger,
                    )
                }
            }
            PairingPill(
                label = "Scan again",
                onClick = onScanAgain,
            )
        }
        return
    }

    PairingCard(
        modifier = modifier.semantics { liveRegion = LiveRegionMode.Polite },
    ) {
        when (view) {
            is PenPairingView.Dialling -> {
                PairingProgressContent(
                    message = if (view.replacing) {
                        "Replacing existing phone key…"
                    } else {
                        "Connecting to machine…"
                    },
                    networkNotice = networkNotice,
                    onCancelPairing = onCancelPairing,
                )
            }
            PenPairingView.Requesting -> {
                PairingProgressContent(
                    message = "Sending pairing request…",
                    networkNotice = networkNotice,
                    onCancelPairing = onCancelPairing,
                )
            }
            is PenPairingView.Code -> {
                PairingCodeContent(
                    code = view.code,
                    codeVisible = codeVisible,
                    codeInput = codeInput,
                    confirmedMachine = confirmedMachine,
                    networkNotice = networkNotice,
                    onChangeCodeInput = onChangeCodeInput,
                    onCancelPairing = onCancelPairing,
                )
            }
            is PenPairingView.Checking -> {
                PairingCheckingContent(
                    lastPairingCode = lastPairingCode,
                    codeVisible = codeVisible,
                    networkNotice = networkNotice,
                    onCancelPairing = onCancelPairing,
                    onScanAgain = onScanAgain,
                )
            }
            is PenPairingView.Paired -> {
                PairingPairedContent(
                    identityState = identityState,
                    notificationStatus = notificationStatus,
                    onEnableNotifications = onEnableNotifications,
                    onDone = onDone,
                    onScanAgain = onScanAgain,
                )
            }
            is PenPairingView.Refused -> {
                Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    Row(
                        verticalAlignment = Alignment.Top,
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        Icon(
                            imageVector = Icons.Rounded.Cancel,
                            contentDescription = null,
                            tint = colors.danger,
                            modifier = Modifier.size(22.dp),
                        )
                        Column(
                            modifier = Modifier.weight(1f),
                            verticalArrangement = Arrangement.spacedBy(4.dp),
                        ) {
                            Text(
                                text = "Pairing refused",
                                style = PairingText.baseMedium,
                                color = colors.foreground,
                            )
                            Text(
                                text = formatRefusalReason(view.reason),
                                style = PairingText.sm,
                                color = colors.foregroundMuted,
                            )
                        }
                    }
                    PairingPill(
                        label = "Scan again",
                        onClick = onScanAgain,
                    )
                }
            }
            is PenPairingView.NotPaired -> {
                val formatted = formatNotPairedReason(view.reason, isOffline = isOffline)
                Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    Row(
                        verticalAlignment = Alignment.Top,
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        Icon(
                            imageVector = Icons.Rounded.ErrorOutline,
                            contentDescription = null,
                            tint = colors.danger,
                            modifier = Modifier.size(22.dp),
                        )
                        Column(
                            modifier = Modifier.weight(1f),
                            verticalArrangement = Arrangement.spacedBy(4.dp),
                        ) {
                            Text(
                                text = "Not paired",
                                style = PairingText.baseMedium,
                                color = colors.foreground,
                            )
                            Text(
                                text = formatted.message,
                                style = PairingText.sm,
                                color = colors.foregroundMuted,
                            )
                        }
                    }
                    FlowRow(
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        if (formatted.showLocalNetworkSettings) {
                            PairingPill(
                                label = "Open Settings",
                                onClick = onOpenSettings,
                                tone = PairingPillTone.Primary,
                            )
                        }
                        PairingPill(
                            label = "Scan again",
                            onClick = onScanAgain,
                        )
                    }
                }
            }
            PenPairingView.NotConfirmed -> {
                Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    Row(
                        verticalAlignment = Alignment.Top,
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        Icon(
                            imageVector = Icons.Rounded.Schedule,
                            contentDescription = null,
                            tint = colors.foregroundMuted,
                            modifier = Modifier.size(22.dp),
                        )
                        Column(
                            modifier = Modifier.weight(1f),
                            verticalArrangement = Arrangement.spacedBy(4.dp),
                        ) {
                            Text(
                                text = "Pairing not confirmed",
                                style = PairingText.baseMedium,
                                color = colors.foreground,
                            )
                            Text(
                                text = "Pairing was not confirmed in time.",
                                style = PairingText.sm,
                                color = colors.foregroundMuted,
                            )
                        }
                    }
                    PairingPill(
                        label = "Discard and scan again",
                        onClick = onDiscardPending,
                    )
                }
            }
            PenPairingView.ConnectOnce -> {
                PairingInfoRow(
                    message = "Open a connection to this machine once before pairing again.",
                )
            }
            is PenPairingView.PendingUnresolved -> {
                Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    PairingInfoRow(
                        message = "An earlier pairing attempt is still pending for this machine.",
                    )
                    FlowRow(
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        if (onResume != null) {
                            PairingPill(
                                label = "Resume pairing",
                                onClick = onResume,
                                tone = PairingPillTone.Primary,
                            )
                        }
                        PairingPill(
                            label = "Discard and scan again",
                            onClick = onDiscardPending,
                        )
                    }
                }
            }
            PenPairingView.ReplacementPending -> {
                PairingInfoRow(
                    message = "Connect once with your new phone key before replacing it again.",
                )
            }
            PenPairingView.Discarded -> {
                Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    PairingInfoRow(
                        message = "Pairing attempt was cancelled.",
                    )
                    PairingPill(
                        label = "Scan again",
                        onClick = onScanAgain,
                    )
                }
            }
            PenPairingView.Superseded -> Unit
        }

        if (!error.isNullOrEmpty()) {
            Text(
                text = localizedPairingFailure(error),
                style = PairingText.sm,
                color = colors.danger,
            )
        }
    }
}

@Composable
private fun PairingProgressContent(
    message: String,
    networkNotice: String?,
    onCancelPairing: () -> Unit,
) {
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            CircularProgressIndicator(
                strokeWidth = 2.dp,
                color = colors.foregroundMuted,
                modifier = Modifier.size(20.dp),
            )
            Text(
                text = message,
                style = PairingText.base,
                color = colors.foreground,
                modifier = Modifier.weight(1f),
            )
        }
        if (!networkNotice.isNullOrEmpty()) {
            Text(
                text = networkNotice,
                style = PairingText.sm,
                color = colors.foregroundMuted,
            )
        }
        PairingPill(
            label = "Cancel",
            onClick = onCancelPairing,
        )
    }
}

@Composable
private fun PairingInfoRow(message: String) {
    val colors = GoatTheme.colors
    Row(
        verticalAlignment = Alignment.Top,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Icon(
            imageVector = Icons.Outlined.Info,
            contentDescription = null,
            tint = colors.foregroundMuted,
            modifier = Modifier.size(22.dp),
        )
        Text(
            text = message,
            style = PairingText.sm,
            color = colors.foregroundMuted,
            modifier = Modifier.weight(1f),
        )
    }
}
