package si.goat.mobile.features.settings.account

import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.Logout
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.outlined.DeleteOutline
import androidx.compose.material.icons.outlined.LinkOff
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.settings.SettingsAccountBusyAction
import si.goat.mobile.features.settings.SettingsAccountState
import si.goat.mobile.features.settings.SettingsActions
import si.goat.mobile.features.settings.SettingsConfirmation
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.SettingsTarget
import si.goat.mobile.features.settings.localizedSettingsText

/**
 * Extracted from SettingsAccountScreen.kt to stay under the 600-line file cap:
 * AccountSessionCard, AccountNotSignedInCard, AccountDangerZoneCard.
 */
@Composable
internal fun AccountSessionCard(
    account: SettingsAccountState,
    machineLabel: String,
    busyAction: SettingsAccountBusyAction?,
    viewModel: SettingsSuiteViewModel,
) {
    val colors = GoatTheme.colors
    val signOut = SettingsConfirmation.SignOut(account.displayName.ifBlank { account.email.ifBlank { "this account" } }, machineLabel)
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(
            stringResource(R.string.settings_suite_account_session),
            style = MaterialTheme.typography.labelLarge,
            color = colors.foregroundMuted,
            modifier = Modifier.padding(horizontal = 8.dp),
        )
        Surface(color = colors.card, shape = RoundedCornerShape(GoatRadius.InsetSection), modifier = Modifier.fillMaxWidth()) {
            Column {
                val signOutEnabled = busyAction == null
                Row(
                    Modifier
                        .fillMaxWidth()
                        .heightIn(min = 56.dp)
                        .alpha(if (signOutEnabled) 1f else 0.45f)
                        .clickable(enabled = signOutEnabled) { viewModel.request(signOut) }
                        .padding(horizontal = 16.dp, vertical = 12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    Icon(
                        imageVector = Icons.AutoMirrored.Outlined.Logout,
                        contentDescription = null,
                        tint = colors.foreground,
                        modifier = Modifier.size(20.dp),
                    )
                    Column(Modifier.weight(1f)) {
                        Text(
                            stringResource(
                                if (busyAction == SettingsAccountBusyAction.LOGOUT) R.string.settings_suite_account_signing_out
                                else R.string.settings_suite_account_sign_out,
                            ),
                            style = MaterialTheme.typography.bodyLarge,
                            color = colors.foreground,
                        )
                        Text(
                            stringResource(R.string.settings_suite_account_sign_out_subtitle),
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foregroundMuted,
                        )
                    }
                    Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, contentDescription = null, tint = colors.foregroundTertiary)
                }
                HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                val refreshEnabled = !account.statusLoading && busyAction == null
                Row(
                    Modifier
                        .fillMaxWidth()
                        .heightIn(min = 56.dp)
                        .alpha(if (refreshEnabled) 1f else 0.45f)
                        .clickable(enabled = refreshEnabled) { viewModel.refreshAccountStatus() }
                        .padding(horizontal = 16.dp, vertical = 12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.Refresh,
                        contentDescription = null,
                        tint = colors.foreground,
                        modifier = Modifier.size(20.dp),
                    )
                    Text(stringResource(R.string.settings_suite_account_refresh_status), style = MaterialTheme.typography.bodyLarge, color = colors.foreground, modifier = Modifier.weight(1f))
                    Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, contentDescription = null, tint = colors.foregroundTertiary)
                }
            }
        }
    }
}

/** Matches RN SettingsAccount--default-anonymous.png (bordered 16dp card, 16sp SemiBold title, 14sp muted body). */
@Composable
internal fun AccountNotSignedInCard(deletionHold: Boolean) {
    val colors = GoatTheme.colors
    val shape = RoundedCornerShape(GoatRadius.Card)
    Surface(
        color = colors.screen,
        shape = shape,
        modifier = Modifier
            .fillMaxWidth()
            .border(GoatLayout.BorderWidth, colors.border, shape),
    ) {
        Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(
                stringResource(R.string.settings_suite_account_not_signed_in),
                style = MaterialTheme.typography.titleMedium.copy(fontSize = 16.sp, fontWeight = FontWeight.SemiBold),
                color = colors.foreground,
            )
            Text(
                stringResource(R.string.settings_suite_account_not_signed_in_detail),
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
            )
            if (deletionHold) {
                Text(
                    localizedSettingsText("Cloud relay remains disconnected on this machine until you sign in again."),
                    style = MaterialTheme.typography.bodySmall.copy(fontSize = 13.sp),
                    color = colors.foregroundMuted,
                )
            }
        }
    }
}

@Composable
internal fun AccountDangerZoneCard(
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
        Text(
            stringResource(R.string.settings_suite_account_danger_zone),
            style = MaterialTheme.typography.labelLarge,
            color = colors.foregroundMuted,
            modifier = Modifier.padding(horizontal = 8.dp),
        )
        Surface(color = colors.card, shape = RoundedCornerShape(GoatRadius.InsetSection), modifier = Modifier.fillMaxWidth()) {
            Column {
                if (showUnbind) {
                    val unbindEnabled = busyAction == null
                    val label = when {
                        busyAction == SettingsAccountBusyAction.UNBIND -> stringResource(R.string.settings_suite_account_unbinding_mesh)
                        afterDeletionUnbindOnly -> localizedSettingsText("Finish unbinding mesh")
                        else -> stringResource(R.string.settings_suite_account_unbind_mesh)
                    }
                    val subtitle = localizedSettingsText(
                        if (afterDeletionUnbindOnly) {
                            "Your cloud account is deleted. Finish clearing the remaining mesh binding on this computer."
                        } else {
                            "Detaches your mesh from this cloud account and signs out this machine."
                        },
                    )
                    Row(
                        Modifier
                            .fillMaxWidth()
                            .heightIn(min = 56.dp)
                            .alpha(if (unbindEnabled) 1f else 0.45f)
                            .clickable(enabled = unbindEnabled) { viewModel.request(unbind) }
                            .padding(horizontal = 16.dp, vertical = 12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.LinkOff,
                            contentDescription = null,
                            tint = colors.foreground,
                            modifier = Modifier.size(20.dp),
                        )
                        Column(Modifier.weight(1f)) {
                            Text(label, style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
                            Text(subtitle, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                        }
                        Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, contentDescription = null, tint = colors.foregroundTertiary)
                    }
                }
                if (showUnbind && showDelete) {
                    HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                }
                if (showDelete) {
                    val deleteEnabled = busyAction == null
                    Row(
                        Modifier
                            .fillMaxWidth()
                            .heightIn(min = 56.dp)
                            .alpha(if (deleteEnabled) 1f else 0.45f)
                            .clickable(enabled = deleteEnabled) { actions.open(deleteTarget) }
                            .padding(horizontal = 16.dp, vertical = 12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.DeleteOutline,
                            contentDescription = null,
                            tint = colors.danger,
                            modifier = Modifier.size(20.dp),
                        )
                        Column(Modifier.weight(1f)) {
                            Text(
                                stringResource(R.string.settings_suite_route_account_delete),
                                style = MaterialTheme.typography.bodyLarge.copy(fontSize = 16.sp, fontWeight = FontWeight.SemiBold),
                                color = colors.danger,
                            )
                            Text(
                                stringResource(R.string.settings_suite_account_delete_subtitle),
                                style = MaterialTheme.typography.bodySmall.copy(fontSize = 13.sp),
                                color = colors.foregroundMuted,
                            )
                        }
                        Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, contentDescription = null, tint = colors.foregroundTertiary)
                    }
                }
            }
        }
    }
}
