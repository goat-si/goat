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
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.features.pairing.pairing.NotificationStatus
import si.goat.mobile.features.pairing.pairing.PenIdentityState
import si.goat.mobile.features.pairing.pairing.PenPairingView
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.l10n.appCopy

/** The pairing state keeps English sentences, and the card shows them in the person's language. */
private val PAIRING_REASON_TEXT: Map<String, Int> = mapOf(
    "Verification codes did not match." to R.string.b23_pair_refusal_mismatch,
    "Pairing was declined on the machine." to R.string.b23_pair_refusal_declined,
    "This pairing code expired. Show a new QR on your machine." to R.string.b23_pair_refusal_expired,
    "This machine already has the maximum number of paired phones." to R.string.b23_pair_refusal_full,
    LiveGoatCoreClientPairing.KEYS_CHANGED_REASON to R.string.b27_pair_keys_changed,
    "Finishing machine setup…" to R.string.b23_pair_identity_identifying,
    "Ready to connect" to R.string.b23_pair_identity_completed,
    "Paired. Will finish naming on next connection." to R.string.b23_pair_identity_pending,
    "Machine refused this key. Scan the QR code again." to R.string.b23_pair_identity_refused,
    "This phone is offline. Connect to Wi-Fi or cellular, then try again." to R.string.b23_pair_offline,
    "The machine refused this invite. It may already be used, expired, or from a different GOAT channel (Dev vs release). Show a new QR code on GOAT Desktop." to R.string.b23_pair_invite_refused,
    "Can't reach the machine over Tailscale. Open Tailscale on this phone, turn it on, and sign in to the same tailnet as the machine. If it is on, check the machine is awake." to R.string.b23_pair_tailnet_unreachable,
    "Can't reach this machine. Check the phone is on the same network as the machine, the machine is awake, or turn on Tailscale on both and pair again." to R.string.b23_pair_network_unreachable,
    "Could not reach the machine for pairing. Check that your phone is online and GOAT Desktop is awake, then try again." to R.string.b23_pair_server_unreachable,
    "Connection dropped before the machine answered. If your network switched, try scanning or pasting again." to R.string.b23_pair_connection_dropped,
)

@Composable
internal fun localizedPairingReason(message: String): String = PAIRING_REASON_TEXT[message]?.let { stringResource(it) } ?: appCopy().message(message)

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
    /** False while a face above says that the phone connects (docs/MOTION.md, no spinner beside a face). */
    showsSpinner: Boolean = true,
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
                        text = stringResource(R.string.b23_pair_failed_title),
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
                label = stringResource(R.string.b23_pair_scan_again),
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
                        stringResource(R.string.b23_pair_replacing_key)
                    } else {
                        stringResource(R.string.b23_pair_connecting_machine)
                    },
                    networkNotice = networkNotice,
                    showsSpinner = showsSpinner,
                    onCancelPairing = onCancelPairing,
                )
            }
            PenPairingView.Requesting -> {
                PairingProgressContent(
                    message = stringResource(R.string.b23_pair_sending_request),
                    networkNotice = networkNotice,
                    showsSpinner = showsSpinner,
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
                    showsSpinner = showsSpinner,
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
                                text = stringResource(R.string.b23_pair_refused_title),
                                style = PairingText.baseMedium,
                                color = colors.foreground,
                            )
                            Text(
                                text = localizedPairingReason(formatRefusalReason(view.reason)),
                                style = PairingText.sm,
                                color = colors.foregroundMuted,
                            )
                        }
                    }
                    PairingPill(
                        label = stringResource(R.string.b23_pair_scan_again),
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
                                text = stringResource(R.string.b23_pair_not_paired_title),
                                style = PairingText.baseMedium,
                                color = colors.foreground,
                            )
                            Text(
                                text = localizedPairingReason(formatted.message),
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
                                label = stringResource(R.string.b23_pair_open_settings),
                                onClick = onOpenSettings,
                                tone = PairingPillTone.Primary,
                            )
                        }
                        PairingPill(
                            label = stringResource(R.string.b23_pair_scan_again),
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
                                text = stringResource(R.string.b23_pair_not_confirmed_title),
                                style = PairingText.baseMedium,
                                color = colors.foreground,
                            )
                            Text(
                                text = stringResource(R.string.b23_pair_not_confirmed_body),
                                style = PairingText.sm,
                                color = colors.foregroundMuted,
                            )
                        }
                    }
                    PairingPill(
                        label = stringResource(R.string.b23_pair_discard_scan_again),
                        onClick = onDiscardPending,
                    )
                }
            }
            PenPairingView.ConnectOnce -> {
                PairingInfoRow(
                    message = stringResource(R.string.b23_pair_connect_once_first),
                )
            }
            is PenPairingView.PendingUnresolved -> {
                Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    PairingInfoRow(
                        message = stringResource(R.string.b23_pair_pending_attempt),
                    )
                    FlowRow(
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        if (onResume != null) {
                            PairingPill(
                                label = stringResource(R.string.b23_pair_resume),
                                onClick = onResume,
                                tone = PairingPillTone.Primary,
                            )
                        }
                        PairingPill(
                            label = stringResource(R.string.b23_pair_discard_scan_again),
                            onClick = onDiscardPending,
                        )
                    }
                }
            }
            PenPairingView.ReplacementPending -> {
                PairingInfoRow(
                    message = stringResource(R.string.b23_pair_replacement_pending),
                )
            }
            PenPairingView.Discarded -> {
                Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    PairingInfoRow(
                        message = stringResource(R.string.b23_pair_attempt_cancelled),
                    )
                    PairingPill(
                        label = stringResource(R.string.b23_pair_scan_again),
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
    showsSpinner: Boolean,
    onCancelPairing: () -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            if (showsSpinner) CircularProgressIndicator(
                strokeWidth = 2.dp,
                color = colors.foregroundMuted,
                modifier = Modifier.size(20.dp),
            )
            Text(
                text = tr.message(message),
                style = PairingText.base,
                color = colors.foreground,
                modifier = Modifier.weight(1f),
            )
        }
        if (!networkNotice.isNullOrEmpty()) {
            Text(
                text = tr.message(networkNotice),
                style = PairingText.sm,
                color = colors.foregroundMuted,
            )
        }
        PairingPill(
            label = stringResource(R.string.b23_pair_cancel),
            onClick = onCancelPairing,
        )
    }
}

@Composable
private fun PairingInfoRow(message: String) {
    val tr = appCopy()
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
            text = tr.message(message),
            style = PairingText.sm,
            color = colors.foregroundMuted,
            modifier = Modifier.weight(1f),
        )
    }
}
