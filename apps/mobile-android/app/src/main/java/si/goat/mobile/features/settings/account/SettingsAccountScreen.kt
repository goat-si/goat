package si.goat.mobile.features.settings.account

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material.icons.outlined.Computer
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.Visibility
import androidx.compose.material.icons.outlined.VisibilityOff
import androidx.compose.material.icons.outlined.WarningAmber
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.delay
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.settings.bot.AutomationPillButton
import si.goat.mobile.features.settings.SettingsAccountDeletion
import si.goat.mobile.features.settings.SettingsAccountState
import si.goat.mobile.features.settings.SettingsActions
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.SettingsSuiteLoadState
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.SettingsTarget

/**
 * Settings > Account screen matching RN SettingsAccount--default-anonymous.png,
 * SettingsAccountRouteScreen.tsx:269-554, ActiveWebSessionsSection.tsx:210-355,
 * and MeshDevicesRevokeSection.tsx:154-257.
 */
@Composable
internal fun SettingsAccountScreen(
    viewModel: SettingsSuiteViewModel,
    actions: SettingsActions,
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val snapshot = (state.loadState as? SettingsSuiteLoadState.Loaded)?.snapshot ?: return
    val primaryEnv = SettingsAccountDeletion.primaryEnvironment(snapshot.environments)
    val account = snapshot.account

    LaunchedEffect(primaryEnv?.id) {
        if (primaryEnv != null && account.statusLoaded && !account.statusLoading) {
            viewModel.refreshAccountStatus()
        }
    }

    LazyColumn(
        contentPadding = PaddingValues(horizontal = 20.dp, vertical = 16.dp),
        verticalArrangement = Arrangement.spacedBy(20.dp),
    ) {
        if (primaryEnv == null) {
            item { AccountUnpairedCard(actions) }
            return@LazyColumn
        }

        val machineLabel = primaryEnv.label.ifBlank { account.machineName }
        if (account.statusLoading && !account.statusLoaded) {
            item { AccountLoadingSkeleton() }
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
    Surface(
        color = colors.card,
        shape = RoundedCornerShape(GoatRadius.InsetSection),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(Modifier.fillMaxWidth().padding(20.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Icon(
                    imageVector = Icons.Outlined.Computer,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(20.dp),
                )
                Text(
                    stringResource(R.string.settings_suite_account_no_machine_title),
                    style = MaterialTheme.typography.titleMedium.copy(fontSize = 18.sp, fontWeight = FontWeight.SemiBold),
                    color = colors.foreground,
                )
            }
            Text(
                stringResource(R.string.settings_suite_account_no_machine_detail),
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
            )
            if (actions.canOpen(target)) {
                Button(
                    onClick = { actions.open(target) },
                    colors = ButtonDefaults.buttonColors(containerColor = colors.primary, contentColor = colors.onPrimary),
                    shape = RoundedCornerShape(999.dp),
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text(stringResource(R.string.settings_suite_account_pair_machine))
                }
            }
        }
    }
}

@Composable
private fun AccountLoadingSkeleton() {
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(
            stringResource(R.string.settings_suite_route_account),
            style = MaterialTheme.typography.labelLarge,
            color = colors.foregroundMuted,
            modifier = Modifier.padding(horizontal = 8.dp),
        )
        Surface(
            color = colors.card,
            shape = RoundedCornerShape(GoatRadius.InsetSection),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Column {
                repeat(3) { index ->
                    if (index > 0) HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                    Row(
                        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 16.dp),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Box(
                            Modifier
                                .width(if (index == 0) 140.dp else 110.dp)
                                .height(14.dp)
                                .clip(RoundedCornerShape(6.dp))
                                .background(colors.groupedCard),
                        )
                        Box(
                            Modifier
                                .width(72.dp)
                                .height(12.dp)
                                .clip(RoundedCornerShape(6.dp))
                                .background(colors.groupedCard),
                        )
                    }
                }
            }
        }
        Text(
            stringResource(R.string.settings_suite_account_checking),
            style = MaterialTheme.typography.bodySmall,
            color = colors.foregroundMuted,
            modifier = Modifier.padding(horizontal = 8.dp),
        )
    }
}

@Composable
private fun AccountErrorCard(message: String, loading: Boolean, onRetry: () -> Unit) {
    val colors = GoatTheme.colors
    val shape = RoundedCornerShape(GoatRadius.Card)
    Surface(
        color = colors.dangerSurface,
        shape = shape,
        modifier = Modifier
            .fillMaxWidth()
            .border(GoatLayout.BorderWidth, colors.dangerBorder, shape),
    ) {
        Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 14.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Icon(Icons.Outlined.WarningAmber, contentDescription = null, tint = colors.danger, modifier = Modifier.size(16.dp))
                SelectionContainer {
                    Text(
                        message,
                        style = MaterialTheme.typography.bodyMedium.copy(fontWeight = FontWeight.Medium),
                        color = colors.danger,
                    )
                }
            }
            AutomationPillButton(label = "Retry", enabled = !loading, onClick = onRetry)
        }
    }
}

@Composable
private fun AccountPendingDeletionCard(account: SettingsAccountState, actions: SettingsActions) {
    val colors = GoatTheme.colors
    val deleteTarget = SettingsTarget.Page(SettingsRoute.ACCOUNT_DELETE)
    val cardShape = RoundedCornerShape(GoatRadius.Card)
    val ctaShape = RoundedCornerShape(12.dp)
    Surface(
        color = colors.card,
        shape = cardShape,
        modifier = Modifier
            .fillMaxWidth()
            .border(GoatLayout.BorderWidth, colors.dangerBorder, cardShape),
    ) {
        Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Icon(Icons.Outlined.WarningAmber, contentDescription = null, tint = colors.danger, modifier = Modifier.size(18.dp))
                Text(
                    "Account deletion pending",
                    style = MaterialTheme.typography.titleMedium.copy(fontSize = 16.sp, fontWeight = FontWeight.SemiBold),
                    color = colors.danger,
                )
            }
            Text(
                "A previous account deletion did not finish remotely. Your local state was preserved so you can retry safely.",
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
            )
            val pendingEmail = account.pendingDeletionEmail?.takeIf { it.isNotBlank() }
            val pendingId = account.pendingDeletionAccountId?.takeIf { it.isNotBlank() }
            if (pendingEmail != null || pendingId != null) {
                HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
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
                Surface(
                    color = colors.dangerSurface,
                    shape = ctaShape,
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .border(GoatLayout.BorderWidth, colors.dangerBorder, ctaShape)
                        .clickable(role = Role.Button) { actions.open(deleteTarget) },
                ) {
                    Box(Modifier.padding(horizontal = 16.dp, vertical = 12.dp), contentAlignment = Alignment.Center) {
                        Text(
                            "Retry completing deletion",
                            style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.SemiBold),
                            color = colors.danger,
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun AccountDeletedBannerCard(account: SettingsAccountState) {
    val colors = GoatTheme.colors
    val shape = RoundedCornerShape(GoatRadius.Card)
    Surface(
        color = colors.card,
        shape = shape,
        modifier = Modifier
            .fillMaxWidth()
            .border(GoatLayout.BorderWidth, colors.border, shape),
    ) {
        Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(
                "Account deleted",
                style = MaterialTheme.typography.titleMedium.copy(fontSize = 16.sp, fontWeight = FontWeight.SemiBold),
                color = colors.foreground,
            )
            Text(
                "Your GOAT Cloud account has been permanently deleted. Local projects and threads on your computer were kept.",
                style = MaterialTheme.typography.bodyMedium,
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
    val shape = RoundedCornerShape(GoatRadius.Card)
    Surface(
        color = colors.card,
        shape = shape,
        modifier = Modifier
            .fillMaxWidth()
            .border(GoatLayout.BorderWidth, colors.border, shape),
    ) {
        Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                Box(
                    Modifier.size(44.dp).clip(CircleShape).background(colors.primary),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(initial, style = MaterialTheme.typography.titleMedium, color = colors.onPrimary)
                }
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(
                        account.displayName,
                        style = MaterialTheme.typography.titleMedium.copy(fontSize = 16.sp, fontWeight = FontWeight.SemiBold),
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    if (account.email.isNotBlank()) {
                        Text(
                            account.email,
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foregroundMuted,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
            }
            HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                    Text("Account ID", style = MaterialTheme.typography.bodySmall.copy(fontSize = 13.sp), color = colors.foregroundMuted)
                    Spacer(Modifier.width(8.dp))
                    Text(
                        account.maskedAccountId(revealed),
                        style = MaterialTheme.typography.bodySmall.copy(fontSize = 13.sp, fontWeight = FontWeight.Medium),
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f),
                    )
                    IconButton(onClick = onToggleReveal, modifier = Modifier.size(36.dp)) {
                        Icon(
                            imageVector = if (revealed) Icons.Outlined.VisibilityOff else Icons.Outlined.Visibility,
                            contentDescription = if (revealed) "Hide account ID" else "Show account ID",
                            tint = colors.foregroundMuted,
                            modifier = Modifier.size(18.dp),
                        )
                    }
                    IconButton(
                        onClick = {
                            val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
                            clipboard?.setPrimaryClip(ClipData.newPlainText("Account ID", account.accountId))
                            copied = true
                        },
                        modifier = Modifier.size(36.dp),
                    ) {
                        Icon(
                            imageVector = if (copied) Icons.Outlined.Check else Icons.Outlined.ContentCopy,
                            contentDescription = "Copy account ID",
                            tint = colors.foregroundMuted,
                            modifier = Modifier.size(18.dp),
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
}

@Composable
private fun AccountKeyValueRow(label: String, value: String) {
    val colors = GoatTheme.colors
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Text(label, style = MaterialTheme.typography.bodySmall.copy(fontSize = 13.sp), color = colors.foregroundMuted, modifier = Modifier.weight(1f))
        Text(
            value,
            style = MaterialTheme.typography.bodySmall.copy(fontSize = 13.sp, fontWeight = FontWeight.Medium),
            color = colors.foreground,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}
