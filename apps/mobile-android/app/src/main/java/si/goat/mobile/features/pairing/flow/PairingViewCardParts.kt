package si.goat.mobile.features.pairing.flow

import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

import android.app.Activity
import android.content.Context
import android.content.ContextWrapper
import android.view.Window
import android.view.WindowManager
import androidx.compose.foundation.BorderStroke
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
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Cancel
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalInspectionMode
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import si.goat.mobile.features.pairing.pairing.NotificationStatus
import si.goat.mobile.features.pairing.pairing.PenIdentityState
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import java.util.WeakHashMap

/** Stands in for the verification code until Android confirms `FLAG_SECURE` is active (#5667). */
internal const val MASKED_PAIRING_CODE = "••• •••"

/**
 * Formats a 6-digit SAS verification code as `"123 456"`, or returns other strings trimmed.
 * Ports `formatPairingCode` from `apps/mobile/src/features/connection/PairingViewCard.tsx`.
 */
fun formatPairingCode(code: String): String {
    val compact = code.replace(Regex("\\s+"), "")
    return if (compact.length == 6 && compact.all { it in '0'..'9' }) {
        "${compact.substring(0, 3)} ${compact.substring(3)}"
    } else {
        code.trim()
    }
}

internal fun formatRefusalReason(reason: String): String = when (reason) {
    "mismatch" -> "Verification codes did not match."
    "declined" -> "Pairing was declined on the machine."
    "expired" -> "This pairing code expired. Show a new QR on your machine."
    "full" -> "This machine already has the maximum number of paired phones."
    else -> reason
}

internal fun formatIdentityStatus(identityState: PenIdentityState): String? = when (identityState) {
    PenIdentityState.IDENTIFYING -> "Finishing machine setup…"
    PenIdentityState.COMPLETED -> "Ready to connect"
    PenIdentityState.PENDING -> "Paired. Will finish naming on next connection."
    PenIdentityState.REFUSED -> "Machine refused this key. Scan the QR code again."
    PenIdentityState.IDLE -> null
}

private tailrec fun Context.findActivity(): Activity? = when (this) {
    is Activity -> this
    is ContextWrapper -> baseContext.findActivity()
    else -> null
}

private object WindowCaptureGuard {
    private val refCounts = WeakHashMap<Window, Int>()
    private val hadPriorFlag = WeakHashMap<Window, Boolean>()

    fun acquire(window: Window) {
        val count = refCounts[window] ?: 0
        if (count == 0) {
            val alreadySecure =
                (window.attributes.flags and WindowManager.LayoutParams.FLAG_SECURE) != 0
            hadPriorFlag[window] = alreadySecure
            if (!alreadySecure) {
                window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
            }
        }
        refCounts[window] = count + 1
    }

    fun release(window: Window) {
        val count = refCounts[window] ?: return
        if (count <= 1) {
            refCounts.remove(window)
            val hadPrior = hadPriorFlag.remove(window) ?: false
            if (!hadPrior) {
                window.clearFlags(WindowManager.LayoutParams.FLAG_SECURE)
            }
        } else {
            refCounts[window] = count - 1
        }
    }
}

/**
 * Holds `FLAG_SECURE` while [active] so the 6-digit SAS code never appears in Android Recents or
 * screenshots (#5667). Returns `true` only once the window flag is confirmed (or in preview mode).
 */
@Composable
internal fun rememberCaptureProtected(active: Boolean): Boolean {
    if (LocalInspectionMode.current) return true
    val context = LocalContext.current
    val lifecycleOwner = LocalLifecycleOwner.current
    var attempt by remember { mutableIntStateOf(0) }
    val window = remember(context, attempt) { context.findActivity()?.window }
    var secured by remember { mutableStateOf(false) }

    DisposableEffect(active, window, attempt) {
        if (!active) {
            secured = false
            onDispose { }
        } else if (window != null) {
            WindowCaptureGuard.acquire(window)
            secured = true
            onDispose {
                WindowCaptureGuard.release(window)
                secured = false
            }
        } else {
            secured = false
            val observer = LifecycleEventObserver { _, event ->
                if (event == Lifecycle.Event.ON_RESUME) {
                    attempt += 1
                }
            }
            lifecycleOwner.lifecycle.addObserver(observer)
            onDispose {
                lifecycleOwner.lifecycle.removeObserver(observer)
                secured = false
            }
        }
    }
    return !active || secured
}

@Composable
internal fun PairingVerificationCodeText(
    formattedCode: String,
    codeVisible: Boolean,
    style: TextStyle,
) {
    val colors = GoatTheme.colors
    val label = if (codeVisible) stringResource(R.string.b23_pair_code_a11y, formattedCode) else stringResource(R.string.b23_pair_code_label)
    val displayed = if (codeVisible) formattedCode else MASKED_PAIRING_CODE
    if (codeVisible) {
        SelectionContainer {
            Text(
                text = displayed,
                style = style,
                color = colors.foreground,
                modifier = Modifier.semantics { contentDescription = label },
            )
        }
    } else {
        Text(
            text = displayed,
            style = style,
            color = colors.foreground,
            modifier = Modifier.semantics { contentDescription = label },
        )
    }
}

@Composable
internal fun PairingCodeContent(
    code: String,
    codeVisible: Boolean,
    codeInput: String,
    confirmedMachine: String?,
    networkNotice: String?,
    onChangeCodeInput: (String) -> Unit,
    onCancelPairing: () -> Unit,
) {
    val colors = GoatTheme.colors
    val formattedCode = formatPairingCode(code)
    val expectedDigits = code.filter { it in '0'..'9' }
    val enteredDigits = codeInput.filter { it in '0'..'9' }
    val hasSixDigits = enteredDigits.length == 6
    val codesMatch = hasSixDigits && enteredDigits == expectedDigits
    val enterCode = stringResource(R.string.b23_pair_enter_code)

    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(
                text = stringResource(R.string.b23_pair_code_label),
                style = PairingText.xsMedium,
                color = colors.foregroundMuted,
            )
            PairingVerificationCodeText(
                formattedCode = formattedCode,
                codeVisible = codeVisible,
                style = PairingText.code,
            )
            Text(
                text = if (!confirmedMachine.isNullOrEmpty()) {
                    stringResource(R.string.b23_pair_confirm_code_named, confirmedMachine)
                } else {
                    stringResource(R.string.b23_pair_confirm_code)
                },
                style = PairingText.sm,
                color = colors.foregroundMuted,
            )
        }
        if (!networkNotice.isNullOrEmpty()) {
            Text(
                text = networkNotice,
                style = PairingText.sm,
                color = colors.foregroundMuted,
            )
        }
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            OutlinedTextField(
                value = codeInput,
                onValueChange = { text ->
                    onChangeCodeInput(text.filter { it in '0'..'9' }.take(6))
                },
                placeholder = {
                    Text(
                        text = enterCode,
                        style = PairingText.base,
                        color = colors.foregroundTertiary,
                    )
                },
                singleLine = true,
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                textStyle = PairingText.base.copy(color = colors.foreground),
                shape = RoundedCornerShape(12.dp),
                colors = OutlinedTextFieldDefaults.colors(
                    focusedBorderColor = colors.focus,
                    unfocusedBorderColor = colors.border,
                    focusedContainerColor = colors.groupedCard,
                    unfocusedContainerColor = colors.groupedCard,
                    focusedTextColor = colors.foreground,
                    unfocusedTextColor = colors.foreground,
                    cursorColor = colors.focus,
                ),
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 54.dp)
                    .semantics { contentDescription = enterCode },
            )
            if (hasSixDigits) {
                Column(
                    modifier = Modifier.semantics { liveRegion = LiveRegionMode.Assertive },
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Icon(
                            imageVector = if (codesMatch) Icons.Rounded.CheckCircle else Icons.Rounded.Cancel,
                            contentDescription = null,
                            tint = if (codesMatch) colors.foreground else colors.danger,
                            modifier = Modifier.size(18.dp),
                        )
                        Text(
                            text = if (codesMatch) {
                                stringResource(R.string.b23_pair_codes_match)
                            } else {
                                stringResource(R.string.b23_pair_codes_differ)
                            },
                            style = PairingText.sm,
                            color = if (codesMatch) colors.foreground else colors.danger,
                            modifier = Modifier.weight(1f),
                        )
                    }
                    if (!codesMatch) {
                        PairingPill(
                            label = stringResource(R.string.pairing_cancel),
                            onClick = onCancelPairing,
                        )
                    }
                }
            }
        }
        if (!(hasSixDigits && !codesMatch)) {
            PairingPill(
                label = stringResource(R.string.action_cancel),
                onClick = onCancelPairing,
            )
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun PairingCheckingContent(
    lastPairingCode: String?,
    codeVisible: Boolean,
    networkNotice: String?,
    showsSpinner: Boolean,
    onCancelPairing: () -> Unit,
    onScanAgain: () -> Unit,
) {
    val colors = GoatTheme.colors
    val preservedCode = lastPairingCode?.takeIf { it.isNotEmpty() }?.let(::formatPairingCode)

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
                text = stringResource(R.string.pairing_checking_status),
                style = PairingText.baseMedium,
                color = colors.foreground,
                modifier = Modifier.weight(1f),
            )
        }
        if (preservedCode != null) {
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(
                    text = stringResource(R.string.b23_pair_code_label),
                    style = PairingText.xsMedium,
                    color = colors.foregroundMuted,
                )
                PairingVerificationCodeText(
                    formattedCode = preservedCode,
                    codeVisible = codeVisible,
                    style = PairingText.codeSmall,
                )
            }
        }
        Text(
            text = networkNotice?.takeIf { it.isNotEmpty() }
                ?: stringResource(R.string.b23_pair_verifying_approval),
            style = PairingText.sm,
            color = colors.foregroundMuted,
        )
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            PairingPill(
                label = stringResource(R.string.pairing_cancel),
                onClick = onCancelPairing,
            )
            PairingPill(
                label = stringResource(R.string.b23_pair_scan_again),
                onClick = onScanAgain,
            )
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun PairingPairedContent(
    identityState: PenIdentityState,
    notificationStatus: NotificationStatus,
    onEnableNotifications: () -> Unit,
    onDone: (() -> Unit)?,
    onScanAgain: () -> Unit,
) {
    val colors = GoatTheme.colors
    val statusCopy = formatIdentityStatus(identityState)
    val showNotificationRecovery =
        notificationStatus == NotificationStatus.DISABLED ||
            notificationStatus == NotificationStatus.UNDETERMINED

    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Row(
            verticalAlignment = Alignment.Top,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Icon(
                imageVector = Icons.Rounded.CheckCircle,
                contentDescription = null,
                tint = colors.foreground,
                modifier = Modifier.size(22.dp),
            )
            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Text(
                    text = stringResource(R.string.b23_pair_machine_paired),
                    style = PairingText.baseMedium,
                    color = colors.foreground,
                )
                if (statusCopy != null) {
                    Text(
                        text = localizedPairingReason(statusCopy),
                        style = PairingText.sm,
                        color = if (identityState == PenIdentityState.REFUSED) {
                            colors.danger
                        } else {
                            colors.foregroundMuted
                        },
                    )
                }
            }
        }
        if (showNotificationRecovery) {
            val recoveryShape = RoundedCornerShape(16.dp)
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(recoveryShape)
                    .background(colors.groupedCard)
                    .border(BorderStroke(GoatTokens.BorderWidth, colors.divider), recoveryShape)
                    .padding(12.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    text = stringResource(R.string.b23_pair_notifications_off_title),
                    style = PairingText.smMedium,
                    color = colors.foreground,
                )
                Text(
                    text = stringResource(R.string.b23_pair_notifications_off_body),
                    style = PairingText.sm,
                    color = colors.foregroundMuted,
                )
                PairingPill(
                    label = stringResource(R.string.notifications_enable),
                    onClick = onEnableNotifications,
                )
            }
        }
        if (onDone != null || identityState == PenIdentityState.REFUSED) {
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (onDone != null) {
                    PairingPill(
                        label = stringResource(R.string.action_done),
                        onClick = onDone,
                        tone = PairingPillTone.Primary,
                    )
                }
                if (identityState == PenIdentityState.REFUSED) {
                    PairingPill(
                        label = stringResource(R.string.b23_pair_scan_again),
                        onClick = onScanAgain,
                    )
                }
            }
        }
    }
}
