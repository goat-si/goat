package si.goat.mobile.features.settingssuite

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.Visibility
import androidx.compose.material.icons.outlined.VisibilityOff
import androidx.compose.material.icons.outlined.WarningAmber
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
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
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.delay
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * Settings > Account screen matching RN SettingsAccountRouteScreen.tsx:269-554,
 * ActiveWebSessionsSection.tsx:210-355, and MeshDevicesRevokeSection.tsx:154-257.
 */
@Composable
internal fun SettingsAccountScreen(
    viewModel: SettingsSuiteViewModel,
    actions: SettingsActions,
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val snapshot = (state.loadState as? SettingsSuiteLoadState.Loaded)?.snapshot ?: return
    val colors = GoatTheme.colors
    val primaryEnv = SettingsAccountDeletion.primaryEnvironment(snapshot.environments)
    val account = snapshot.account

    LazyColumn(
        contentPadding = PaddingValues(16.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        if (primaryEnv == null) {
            item {
                AccountUnpairedCard(actions)
            }
            return@LazyColumn
        }

        val machineLabel = primaryEnv.label.ifBlank { account.machineName }
        if (account.statusLoading && !account.statusLoaded) {
            item { AccountLoadingCard() }
        }
        account.statusError?.let { errorMsg ->
            item {
                AccountErrorCard(
                    message = errorMsg.ifBlank { "Could not load account status." },
                    loading = account.statusLoading,
                    onRetry = viewModel::refreshAccountStatus,
                )
            }
        }
        if (account.statusLoaded && account.deletionPending) {
            item { AccountPendingDeletionCard(account, actions) }
        }
        if (account.deleted && !account.signedIn && !account.deletionPending) {
            item { AccountDeletedBannerCard(account) }
        }
        if (account.statusLoaded && account.signedIn && !account.deletionPending) {
            item {
                AccountSignedInIdentityCard(
                    account = account,
                    machineLabel = machineLabel,
                    revealed = state.revealAccountId,
                    onToggleReveal = { viewModel.setRevealAccountId(!state.revealAccountId) },
                )
            }
            item {
                AccountSessionCard(
                    account = account,
                    machineLabel = machineLabel,
                    busyAction = state.accountBusyAction,
                    viewModel = viewModel,
                )
            }
            item {
                ActiveWebSessionsCard(
                    snapshot = snapshot,
                    state = state,
                    viewModel = viewModel,
                )
            }
            item {
                MeshDevicesRevokeCard(
                    snapshot = snapshot,
                    state = state,
                    viewModel = viewModel,
                )
            }
        } else if (account.statusLoaded && !account.signedIn && !account.deletionPending) {
            item { AccountNotSignedInCard(account.deletionHold) }
        }

        if (account.statusLoaded && !account.deletionPending && (account.signedIn || account.meshBound)) {
            item {
                AccountDangerZoneCard(
                    account = account,
                    machineLabel = machineLabel,
                    busyAction = state.accountBusyAction,
                    viewModel = viewModel,
                    actions = actions,
                )
            }
        }
    }
}

@Composable
private fun AccountUnpairedCard(actions: SettingsActions) {
    val colors = GoatTheme.colors
    val target = SettingsTarget.Page(SettingsRoute.PAIRED_HOSTS)
    Surface(color = colors.card, shape = RoundedCornerShape(GoatTokens.SheetRadius)) {
        Column(Modifier.fillMaxWidth().padding(20.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Text("No paired machine connected", style = MaterialTheme.typography.titleMedium, color = colors.foreground)
            Text(
                "Pair a GOAT 2 computer first to view your account, manage mesh binding, or delete your account.",
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )
            if (actions.canOpen(target)) {
                Button(
                    onClick = { actions.open(target) },
                    colors = ButtonDefaults.buttonColors(containerColor = colors.primary, contentColor = colors.onPrimary),
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text("Pair a machine")
                }
            }
        }
    }
}

@Composable
private fun AccountLoadingCard() {
    val colors = GoatTheme.colors
    Surface(color = colors.card, shape = RoundedCornerShape(GoatTokens.SheetRadius)) {
        Row(
            Modifier.fillMaxWidth().padding(16.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            CircularProgressIndicator(modifier = Modifier.size(18.dp), strokeWidth = 2.dp, color = colors.foregroundMuted)
            Text("Checking account status\u2026", style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
        }
    }
}

@Composable
private fun AccountErrorCard(message: String, loading: Boolean, onRetry: () -> Unit) {
    val colors = GoatTheme.colors
    Surface(color = colors.dangerSurface, shape = RoundedCornerShape(GoatTokens.SheetRadius)) {
        Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(message, style = MaterialTheme.typography.bodyMedium, color = colors.danger)
            TextButton(onClick = onRetry, enabled = !loading) {
                Text("Retry", color = colors.foreground)
            }
        }
    }
}

@Composable
private fun AccountPendingDeletionCard(account: SettingsAccountState, actions: SettingsActions) {
    val colors = GoatTheme.colors
    val deleteTarget = SettingsTarget.Page(SettingsRoute.ACCOUNT_DELETE)
    Surface(color = colors.dangerSurface, shape = RoundedCornerShape(GoatTokens.SheetRadius)) {
        Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Icon(Icons.Outlined.WarningAmber, contentDescription = null, tint = colors.danger, modifier = Modifier.size(18.dp))
                Text("Account deletion pending", style = MaterialTheme.typography.titleMedium, color = colors.danger)
            }
            Text(
                "A previous account deletion did not finish remotely. Your local state was preserved so you can retry safely.",
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )
            val pendingEmail = account.pendingDeletionEmail?.takeIf { it.isNotBlank() }
            val pendingId = account.pendingDeletionAccountId?.takeIf { it.isNotBlank() }
            if (pendingEmail != null || pendingId != null) {
                HorizontalDivider(color = colors.divider)
                pendingEmail?.let { Text(it, style = MaterialTheme.typography.bodyMedium, color = colors.foreground) }
                pendingId?.let {
                    Text(
                        SettingsAccountState.maskAccountId(it),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                }
            }
            if (actions.canOpen(deleteTarget)) {
                Button(
                    onClick = { actions.open(deleteTarget) },
                    colors = ButtonDefaults.buttonColors(containerColor = colors.danger, contentColor = colors.onPrimary),
                    modifier = Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text("Retry completing deletion")
                }
            }
        }
    }
}

@Composable
private fun AccountDeletedBannerCard(account: SettingsAccountState) {
    val colors = GoatTheme.colors
    Surface(color = colors.card, shape = RoundedCornerShape(GoatTokens.SheetRadius)) {
        Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text("Account deleted", style = MaterialTheme.typography.titleMedium, color = colors.foreground)
            Text(
                "Your GOAT Cloud account has been permanently deleted. Local projects and threads on your computer were kept.",
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )
            if (account.partialWarnings.isNotEmpty()) {
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    account.partialWarnings.forEach { warn ->
                        Text(SettingsAccountFormat.warningLine(warn), style = MaterialTheme.typography.bodySmall, color = colors.danger)
                    }
                }
            }
        }
    }
}

@Composable
private fun AccountSignedInIdentityCard(
    account: SettingsAccountState,
    machineLabel: String,
    revealed: Boolean,
    onToggleReveal: () -> Unit,
) {
    val colors = GoatTheme.colors
    val context = LocalContext.current
    var copied by remember { mutableStateOf(false) }
    LaunchedEffect(copied) {
        if (copied) {
            delay(1_800)
            copied = false
        }
    }
    val initial = (account.displayName.trim().firstOrNull() ?: 'G').uppercaseChar().toString()
    Surface(color = colors.card, shape = RoundedCornerShape(GoatTokens.SheetRadius)) {
        Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                Box(
                    Modifier.size(44.dp).clip(CircleShape).background(colors.primary),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(initial, style = MaterialTheme.typography.titleMedium, color = colors.onPrimary)
                }
                Column(Modifier.weight(1f)) {
                    Text(account.displayName, style = MaterialTheme.typography.titleMedium, color = colors.foreground, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    if (account.email.isNotBlank()) {
                        Text(account.email, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                }
            }
            HorizontalDivider(color = colors.divider)
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Text("Account ID", style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted, modifier = Modifier.weight(1f))
                Text(
                    account.maskedAccountId(revealed),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                IconButton(onClick = onToggleReveal) {
                    Icon(
                        imageVector = if (revealed) Icons.Outlined.VisibilityOff else Icons.Outlined.Visibility,
                        contentDescription = if (revealed) "Hide account ID" else "Show account ID",
                        tint = colors.foregroundMuted,
                    )
                }
                IconButton(onClick = {
                    val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
                    clipboard?.setPrimaryClip(ClipData.newPlainText("Account ID", account.accountId))
                    copied = true
                }) {
                    Icon(
                        imageVector = if (copied) Icons.Outlined.Check else Icons.Outlined.ContentCopy,
                        contentDescription = "Copy account ID",
                        tint = colors.foregroundMuted,
                    )
                }
            }
            AccountKeyValueRow("Provider", SettingsAccountFormat.providerLabel(account.providerLabel))
            if (account.hasEarlyAccess) {
                AccountKeyValueRow("Early access & relay", account.plan.label)
            }
            AccountKeyValueRow("Mesh binding", if (account.meshBound) "Bound to account" else "Not bound")
            AccountKeyValueRow("Paired machine", machineLabel)
        }
    }
}

@Composable
private fun AccountKeyValueRow(label: String, value: String) {
    val colors = GoatTheme.colors
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Text(label, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted, modifier = Modifier.weight(1f))
        Text(value, style = MaterialTheme.typography.bodySmall, color = colors.foreground, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

@Composable
private fun AccountSessionCard(
    account: SettingsAccountState,
    machineLabel: String,
    busyAction: SettingsAccountBusyAction?,
    viewModel: SettingsSuiteViewModel,
) {
    val colors = GoatTheme.colors
    val signOut = SettingsConfirmation.SignOut(account.displayName.ifBlank { account.email.ifBlank { "this account" } }, machineLabel)
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text("Session", style = MaterialTheme.typography.labelLarge, color = colors.foregroundMuted)
        Surface(color = colors.card, shape = RoundedCornerShape(GoatTokens.SheetRadius)) {
            Column {
                val signOutEnabled = busyAction == null
                Row(
                    Modifier
                        .fillMaxWidth()
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .alpha(if (signOutEnabled) 1f else 0.45f)
                        .clickable(enabled = signOutEnabled) { viewModel.request(signOut) }
                        .padding(horizontal = 16.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(Modifier.weight(1f)) {
                        Text(
                            if (busyAction == SettingsAccountBusyAction.LOGOUT) "Signing out\u2026" else "Sign out",
                            style = MaterialTheme.typography.bodyLarge,
                            color = colors.danger,
                        )
                        Text(
                            "Signs out this machine only; local projects and threads stay.",
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foregroundMuted,
                        )
                    }
                }
                HorizontalDivider(color = colors.divider)
                val refreshEnabled = !account.statusLoading && busyAction == null
                Row(
                    Modifier
                        .fillMaxWidth()
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .alpha(if (refreshEnabled) 1f else 0.45f)
                        .clickable(enabled = refreshEnabled) { viewModel.refreshAccountStatus() }
                        .padding(horizontal = 16.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text("Refresh status", style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
                }
            }
        }
    }
}

@Composable
private fun AccountNotSignedInCard(deletionHold: Boolean) {
    val colors = GoatTheme.colors
    Surface(color = colors.card, shape = RoundedCornerShape(GoatTokens.SheetRadius)) {
        Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text("Not signed in", style = MaterialTheme.typography.titleMedium, color = colors.foreground)
            Text(
                "Sign in on your GOAT desktop app to connect your cloud account and relay.",
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )
            if (deletionHold) {
                Text(
                    "Cloud relay remains disconnected on this machine until you sign in again.",
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
            }
        }
    }
}

@Composable
private fun AccountDangerZoneCard(
    account: SettingsAccountState,
    machineLabel: String,
    busyAction: SettingsAccountBusyAction?,
    viewModel: SettingsSuiteViewModel,
    actions: SettingsActions,
) {
    val colors = GoatTheme.colors
    val afterDeletionUnbindOnly = SettingsAccountFormat.afterDeletionUnbindOnly(account)
    val deleteTarget = SettingsTarget.Page(SettingsRoute.ACCOUNT_DELETE)
    val showUnbind = account.meshBound
    val showDelete = !afterDeletionUnbindOnly && actions.canOpen(deleteTarget)
    if (!showUnbind && !showDelete) return
    val unbind = SettingsConfirmation.UnbindMesh(machineLabel)

    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text("Danger zone", style = MaterialTheme.typography.labelLarge, color = colors.foregroundMuted)
        Surface(color = colors.card, shape = RoundedCornerShape(GoatTokens.SheetRadius)) {
            Column {
                if (showUnbind) {
                    val unbindEnabled = busyAction == null
                    val label = when {
                        busyAction == SettingsAccountBusyAction.UNBIND -> "Unbinding mesh\u2026"
                        afterDeletionUnbindOnly -> "Finish unbinding mesh"
                        else -> "Unbind mesh from account"
                    }
                    val subtitle = if (afterDeletionUnbindOnly) {
                        "Your cloud account is deleted. Finish clearing the remaining mesh binding on this computer."
                    } else {
                        "Detaches your mesh from this cloud account and signs out this machine."
                    }
                    Row(
                        Modifier
                            .fillMaxWidth()
                            .heightIn(min = GoatTokens.MinTouchTarget)
                            .alpha(if (unbindEnabled) 1f else 0.45f)
                            .clickable(enabled = unbindEnabled) { viewModel.request(unbind) }
                            .padding(horizontal = 16.dp, vertical = 10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Column(Modifier.weight(1f)) {
                            Text(label, style = MaterialTheme.typography.bodyLarge, color = colors.danger)
                            Text(subtitle, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                        }
                    }
                }
                if (showUnbind && showDelete) {
                    HorizontalDivider(color = colors.divider)
                }
                if (showDelete) {
                    val deleteEnabled = busyAction == null
                    Row(
                        Modifier
                            .fillMaxWidth()
                            .heightIn(min = GoatTokens.MinTouchTarget)
                            .alpha(if (deleteEnabled) 1f else 0.45f)
                            .clickable(enabled = deleteEnabled) { actions.open(deleteTarget) }
                            .padding(horizontal = 16.dp, vertical = 10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Column(Modifier.weight(1f)) {
                            Text("Delete account", style = MaterialTheme.typography.bodyLarge, color = colors.danger)
                            Text(
                                "Permanently delete your GOAT Cloud account, relay access, and bindings.",
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.foregroundMuted,
                            )
                        }
                        Spacer(Modifier.width(8.dp))
                        Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, contentDescription = null, tint = colors.foregroundMuted)
                    }
                }
            }
        }
    }
}
