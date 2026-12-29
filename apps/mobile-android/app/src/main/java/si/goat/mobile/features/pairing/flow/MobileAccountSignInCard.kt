package si.goat.mobile.features.pairing.flow

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.AccountCircle
import androidx.compose.material.icons.rounded.Public
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.features.pairing.pairing.AccountBrowserFlow
import si.goat.mobile.features.pairing.pairing.AccountMachine
import si.goat.mobile.features.pairing.pairing.AccountPendingApproval
import si.goat.mobile.features.pairing.pairing.AccountRoomState
import si.goat.mobile.features.pairing.pairing.AccountSessionSnapshot
import si.goat.mobile.features.pairing.pairing.AccountSessionStatus
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.settings.about.LegalDocumentUrl
import si.goat.mobile.features.threads.openWebPage
import si.goat.mobile.designsystem.l10n.appCopy

private val InnerCardShape = RoundedCornerShape(16.dp)
private val ActionButtonShape = RoundedCornerShape(12.dp)
private val PrimarySignInShape = RoundedCornerShape(16.dp)
private val RoomPillShape = RoundedCornerShape(percent = 50)

private val RoomPillTextStyle = TextStyle(
    fontFamily = FontFamily.SansSerif,
    fontSize = 12.sp,
    lineHeight = 16.sp,
    fontWeight = FontWeight.Medium,
)

private val RelaxedCaptionStyle = PairingText.xs.copy(lineHeight = 20.sp)
private val ActionSemiboldStyle = PairingText.sm.copy(fontWeight = FontWeight.SemiBold)
private val SasCodeStyle = PairingText.codeSmall.copy(
    letterSpacing = 5.5.sp,
    textAlign = TextAlign.Center,
)

/**
 * Recessed Precision mobile sign-in & automatic Pen 2 machine discovery card.
 * Port of `apps/mobile/src/features/connection/MobileAccountSignInCard.tsx` (Android variant).
 */
@Composable
fun MobileAccountSignInCard(
    session: AccountSessionSnapshot,
    disabled: Boolean,
    onContinueWithGoogle: () -> Unit,
    onContinueSignIn: () -> Unit,
    onCancelSignIn: () -> Unit,
    onConnectMachine: (String) -> Unit,
    onSignOut: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    // RN `snap.account != null` (MobileAccountSignInCard.tsx:600).
    val hasAccount = session.accountId != null
    val pendingApproval = session.pendingApproval

    PairingCard(
        modifier = modifier.testTag("mobile-account-signin-card"),
        bordered = true,
        verticalSpacing = 14.dp,
    ) {
        AccountHeaderRow(
            hasAccount = hasAccount,
            identity = session.email?.takeIf { it.isNotBlank() } ?: session.accountId,
            roomState = session.roomState,
        )

        when {
            session.status == AccountSessionStatus.AWAITING_APPROVAL && pendingApproval != null -> {
                PendingApprovalSection(pending = pendingApproval, onCancelSignIn = onCancelSignIn)
            }

            session.browserFlow != AccountBrowserFlow.NONE -> {
                BrowserFlowSection(
                    paused = session.browserFlow == AccountBrowserFlow.PAUSED,
                    disabled = disabled,
                    onContinueSignIn = onContinueSignIn,
                    onTryAgain = onContinueWithGoogle,
                    onCancelSignIn = onCancelSignIn,
                )
            }

            hasAccount -> {
                SignedInMachinesSection(
                    machines = session.machines,
                    busyMachineId = session.busyMachineId,
                    onConnectMachine = onConnectMachine,
                    onSignOut = onSignOut,
                )
            }

            else -> {
                SignedOutSection(
                    isSigningIn = session.status == AccountSessionStatus.SIGNING_IN,
                    hasError = !session.error.isNullOrBlank(),
                    disabled = disabled,
                    onContinueWithGoogle = onContinueWithGoogle,
                    onCancelSignIn = onCancelSignIn,
                )
            }
        }

        val errorMessage = session.error?.takeIf { it.isNotBlank() }
        if (errorMessage != null) {
            Text(
                text = errorMessage,
                style = RelaxedCaptionStyle,
                color = colors.danger,
                modifier = Modifier
                    .testTag("mobile-account-error")
                    .semantics { liveRegion = LiveRegionMode.Polite },
            )
        }
    }
}

@Composable
private fun AccountHeaderRow(
    hasAccount: Boolean,
    identity: String?,
    roomState: AccountRoomState,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val subtitle = if (hasAccount) {
        identity
    } else {
        tr("Find your signed-in machines automatically")
    }

    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Row(
            modifier = Modifier.weight(1f),
            horizontalArrangement = Arrangement.spacedBy(10.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(
                modifier = Modifier
                    .size(34.dp)
                    .clip(CircleShape)
                    .background(colors.groupedCard)
                    .border(GoatTokens.BorderWidth, colors.border, CircleShape),
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    imageVector = Icons.Outlined.AccountCircle,
                    contentDescription = null,
                    tint = colors.foreground,
                    modifier = Modifier.size(18.dp),
                )
            }
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = if (hasAccount) "GOAT Account" else tr("Connect with Google"),
                    style = PairingText.baseSemibold,
                    color = colors.foreground,
                    modifier = Modifier.semantics { heading() },
                )
                if (subtitle != null) {
                    Text(
                        text = subtitle,
                        style = PairingText.xs,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
        Box(
            modifier = Modifier
                .clip(RoomPillShape)
                .background(colors.groupedCard)
                .border(GoatTokens.BorderWidth, colors.border, RoomPillShape)
                .padding(horizontal = 10.dp, vertical = 4.dp),
        ) {
            Text(
                text = tr(roomPillLabel(roomState)),
                style = RoomPillTextStyle,
                color = colors.foregroundMuted,
                maxLines = 1,
            )
        }
    }
}

@Composable
private fun PendingApprovalSection(
    pending: AccountPendingApproval,
    onCancelSignIn: () -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .testTag("mobile-account-pending-approval")
            .clip(InnerCardShape)
            .background(colors.groupedCard)
            .border(GoatTokens.BorderWidth, colors.border, InnerCardShape)
            .padding(14.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text(
            text = tr("Approve on ${pending.machineName}"),
            style = PairingText.smMedium,
            color = colors.foreground,
        )
        Text(
            text = tr("Match this 6-digit code on your computer and click Approve."),
            style = RelaxedCaptionStyle,
            color = colors.foregroundMuted,
        )
        Text(
            text = formatSasCode(pending.code),
            style = SasCodeStyle,
            color = colors.foreground,
            modifier = Modifier
                .fillMaxWidth()
                .testTag("mobile-account-sas-code")
                .padding(vertical = 4.dp),
        )
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget)
                .testTag("mobile-account-approval-cancel")
                .clip(ActionButtonShape)
                .border(GoatTokens.BorderWidth, colors.border, ActionButtonShape)
                .clickable(role = Role.Button, onClick = onCancelSignIn)
                .padding(horizontal = 14.dp, vertical = 10.dp),
            contentAlignment = Alignment.Center,
        ) {
            Text(
                text = tr("Cancel"),
                style = PairingText.smMedium,
                color = colors.foregroundMuted,
            )
        }
    }
}

@Composable
private fun BrowserFlowSection(
    paused: Boolean,
    disabled: Boolean,
    onContinueSignIn: () -> Unit,
    onTryAgain: () -> Unit,
    onCancelSignIn: () -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .testTag("mobile-account-device-code")
            .clip(InnerCardShape)
            .background(colors.groupedCard)
            .border(GoatTokens.BorderWidth, colors.border, InnerCardShape)
            .padding(14.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = if (paused) tr("Sign-in isn't finished") else tr("Finish sign-in in your browser"),
                style = PairingText.smMedium,
                color = colors.foreground,
                modifier = Modifier.weight(1f),
            )
            if (!paused) {
                CircularProgressIndicator(
                    modifier = Modifier.size(16.dp),
                    strokeWidth = 2.dp,
                    color = colors.foregroundMuted,
                )
            }
        }
        if (paused) {
            Text(
                text = tr("You came back to GOAT before sign-in finished. Continue where you left off, or cancel."),
                style = RelaxedCaptionStyle,
                color = colors.foregroundMuted,
            )
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .testTag("mobile-account-continue-signin")
                    .clip(ActionButtonShape)
                    .background(colors.foreground)
                    .semantics { contentDescription = tr("Continue signing in") }
                    .clickable(role = Role.Button, onClick = onContinueSignIn)
                    .padding(horizontal = 16.dp, vertical = 10.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = tr("Continue signing in"),
                    style = ActionSemiboldStyle,
                    color = colors.screen,
                )
            }
        }
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Box(
                modifier = Modifier
                    .weight(1f)
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .alpha(if (disabled) 0.5f else 1f)
                    .clip(ActionButtonShape)
                    .background(colors.card)
                    .border(GoatTokens.BorderWidth, colors.border, ActionButtonShape)
                    .clickable(enabled = !disabled, role = Role.Button, onClick = onTryAgain)
                    .padding(horizontal = 14.dp, vertical = 10.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = stringResource(R.string.action_try_again),
                    style = PairingText.smMedium,
                    color = colors.foreground,
                )
            }
            Box(
                modifier = Modifier
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .clip(ActionButtonShape)
                    .border(GoatTokens.BorderWidth, colors.border, ActionButtonShape)
                    .clickable(role = Role.Button, onClick = onCancelSignIn)
                    .padding(horizontal = 14.dp, vertical = 10.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = tr("Cancel"),
                    style = PairingText.smMedium,
                    color = colors.foregroundMuted,
                )
            }
        }
    }
}

@Composable
private fun SignedInMachinesSection(
    machines: List<AccountMachine>,
    busyMachineId: String?,
    onConnectMachine: (String) -> Unit,
    onSignOut: () -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val browser = LocalUriHandler.current
    var asksToSignOut by rememberSaveable { mutableStateOf(false) }
    if (asksToSignOut) AccountSignOutDialog(onDismiss = { asksToSignOut = false }, onSignOut = onSignOut)
    Column(
        modifier = Modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        if (machines.isNotEmpty()) {
            machines.forEach { machine ->
                key(machine.nodeId) {
                    AccountMachineRow(
                        machine = machine,
                        busyMachineId = busyMachineId,
                        onConnect = { onConnectMachine(machine.nodeId) },
                    )
                }
            }
        } else {
            Text(
                text = tr("No online machines found on this account yet. Sign into GOAT Desktop with the same account or scan a QR code below."),
                style = RelaxedCaptionStyle,
                color = colors.foregroundMuted,
            )
        }
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget)
                .testTag("mobile-account-signout")
                .clip(ActionButtonShape)
                .border(GoatTokens.BorderWidth, colors.border, ActionButtonShape)
                .clickable(role = Role.Button) { asksToSignOut = true }
                .padding(horizontal = 14.dp, vertical = 8.dp),
            contentAlignment = Alignment.Center,
        ) {
            Text(
                text = tr("Sign out"),
                style = PairingText.xsMedium,
                color = colors.foregroundMuted,
            )
        }
        // Settings deletes an account through a paired computer. This way is open without one.
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget)
                .testTag("mobile-account-delete")
                .clip(ActionButtonShape)
                .clickable(role = Role.Button) { openWebPage(context, browser, LegalDocumentUrl.ACCOUNT_DELETION_URL) }
                .padding(horizontal = 14.dp, vertical = 8.dp),
            contentAlignment = Alignment.Center,
        ) {
            Text(
                text = stringResource(R.string.settings_suite_route_account_delete),
                style = PairingText.xsMedium,
                color = colors.danger,
            )
        }
    }
}

@Composable
private fun AccountMachineRow(
    machine: AccountMachine,
    busyMachineId: String?,
    onConnect: () -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val isBusy = busyMachineId == machine.nodeId
    val connectEnabled = busyMachineId == null && machine.online && !machine.revoked
    val statusLabel = when {
        machine.revoked -> tr("Removed from machine")
        machine.online -> tr("Online on your account")
        else -> tr("Offline")
    }

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .testTag("mobile-account-machine-${machine.nodeId}")
            .clip(InnerCardShape)
            .background(colors.groupedCard)
            .border(GoatTokens.BorderWidth, colors.border, InnerCardShape)
            .padding(horizontal = 14.dp, vertical = 10.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(
            modifier = Modifier.weight(1f),
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            Text(
                text = machine.name,
                style = PairingText.smMedium,
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Text(
                text = statusLabel,
                style = PairingText.xs,
                color = colors.foregroundMuted,
            )
        }
        Box(
            modifier = Modifier
                .heightIn(min = GoatTokens.MinTouchTarget)
                .alpha(if (connectEnabled) 1f else 0.5f)
                .clip(ActionButtonShape)
                .background(colors.foreground)
                .clickable(enabled = connectEnabled, role = Role.Button, onClick = onConnect)
                .padding(horizontal = 12.dp, vertical = 8.dp),
            contentAlignment = Alignment.Center,
        ) {
            Text(
                text = if (isBusy) tr("Requesting\u2026") else tr("Connect"),
                style = PairingText.xsMedium,
                color = colors.screen,
            )
        }
    }
}

@Composable
private fun SignedOutSection(
    isSigningIn: Boolean,
    hasError: Boolean,
    disabled: Boolean,
    onContinueWithGoogle: () -> Unit,
    onCancelSignIn: () -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val effectiveSigningIn = isSigningIn && !hasError
    val buttonEnabled = !disabled && !effectiveSigningIn

    Column(
        modifier = Modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget)
                .testTag("mobile-account-google-signin")
                .alpha(if (buttonEnabled) 1f else 0.6f)
                .clip(PrimarySignInShape)
                .background(colors.foreground)
                .semantics { contentDescription = tr("Continue with Google") }
                .clickable(enabled = buttonEnabled, role = Role.Button, onClick = onContinueWithGoogle)
                .padding(horizontal = 16.dp, vertical = 10.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (effectiveSigningIn) {
                CircularProgressIndicator(
                    modifier = Modifier.size(16.dp),
                    strokeWidth = 2.dp,
                    color = colors.screen,
                )
            } else {
                Icon(
                    imageVector = Icons.Rounded.Public,
                    contentDescription = null,
                    tint = colors.screen,
                    modifier = Modifier.size(16.dp),
                )
            }
            Text(
                text = if (effectiveSigningIn) tr("Opening browser\u2026") else tr("Continue with Google"),
                style = ActionSemiboldStyle,
                color = colors.screen,
            )
        }
        if (effectiveSigningIn || hasError) {
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .testTag("mobile-account-cancel-signin")
                    .clip(ActionButtonShape)
                    .border(GoatTokens.BorderWidth, colors.border, ActionButtonShape)
                    .clickable(role = Role.Button, onClick = onCancelSignIn)
                    .padding(horizontal = 14.dp, vertical = 10.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = tr("Cancel"),
                    style = PairingText.smMedium,
                    color = colors.foregroundMuted,
                )
            }
        }
        Text(
            text = tr("Opens a secure browser sign-in and returns you to GOAT when it finishes. New phones require 1-click approval on Desktop. QR pairing below always works without an account."),
            style = RelaxedCaptionStyle,
            color = colors.foregroundMuted,
        )
    }
}

private fun roomPillLabel(roomState: AccountRoomState): String = when (roomState) {
    AccountRoomState.CONNECTED -> "Live"
    AccountRoomState.CONNECTING -> "Connecting"
    AccountRoomState.PAUSED -> "Paused"
    AccountRoomState.DISCONNECTED,
    AccountRoomState.ERROR,
    -> "Pen 2 E2EE"
}

private fun formatSasCode(code: String): String {
    val digits = code.replace(Regex("\\s+"), "")
    return if (digits.length == 6) "${digits.substring(0, 3)} ${digits.substring(3)}" else code
}
