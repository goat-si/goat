package si.goat.mobile.features.settings

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Lock
import androidx.compose.material.icons.rounded.Shield
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.core.AppThemeMode
import si.goat.mobile.core.NotificationPrivacyMode
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

@Composable
internal fun SettingsAppearanceCard(
    selected: AppThemeMode,
    isBusy: Boolean = false,
    onSelect: (AppThemeMode) -> Unit,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Text(
                text = "Appearance",
                style = MaterialTheme.typography.titleMedium,
                color = colors.foreground,
                modifier = Modifier.semantics { heading() },
            )
            Text(
                text = "Theme applies across light (#F1F2F4) and dark (#0B0B0D) surfaces.",
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )
            // PHIL-01/PHIL-03/PHIL-04: single borderless recessed track with full-bodied ink active segment.
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(12.dp))
                    .background(colors.groupedCard)
                    .padding(4.dp)
                    .selectableGroup(),
                horizontalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                AppThemeMode.entries.forEach { mode ->
                    val isSelected = selected == mode
                    Box(
                        modifier = Modifier
                            .weight(1f)
                            .heightIn(min = GoatTokens.MinTouchTarget)
                            .clip(RoundedCornerShape(8.dp))
                            .background(if (isSelected) colors.primary else Color.Transparent)
                            .selectable(
                                selected = isSelected,
                                enabled = !isBusy,
                                role = Role.RadioButton,
                                onClick = { onSelect(mode) },
                            )
                            .semantics {
                                contentDescription = "Appearance theme: ${mode.label}"
                                stateDescription = if (isSelected) "Selected" else "Not selected"
                            },
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(
                            text = mode.label,
                            style = MaterialTheme.typography.labelLarge,
                            color = if (isSelected) colors.onPrimary else colors.foreground,
                            maxLines = 1,
                        )
                    }
                }
            }
        }
    }
}

/**
 * Pure yes/no switch surface for notification toggles (PHIL-05: one control grammar per card).
 */
@Composable
internal fun SettingsNotificationPrefsCard(
    snapshot: SettingsSnapshot,
    isBusy: Boolean = false,
    onTogglePush: (Boolean) -> Unit,
    onToggleQuietHours: (Boolean) -> Unit,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text(
                text = "Notification Preferences",
                style = MaterialTheme.typography.titleMedium,
                color = colors.foreground,
                modifier = Modifier.semantics { heading() },
            )

            SettingsToggleRow(
                title = "Push notifications",
                subtitle = "Deliver approval requests and @mentions to this device.",
                checked = snapshot.pushNotificationsEnabled,
                enabled = !isBusy,
                onCheckedChange = onTogglePush,
            )
            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
            SettingsToggleRow(
                title = "Quiet hours",
                subtitle = "Silence non-critical alerts during ${snapshot.quietHoursSummary}.",
                checked = snapshot.quietHoursEnabled,
                enabled = !isBusy,
                onCheckedChange = onToggleQuietHours,
            )
        }
    }
}

/**
 * Pure single-choice surface for lock-screen notification privacy (PHIL-01 & PHIL-05:
 * flat borderless rows inside one card, chosen row marked once via tonal fill only).
 */
@Composable
internal fun SettingsLockScreenPrivacyCard(
    selected: NotificationPrivacyMode,
    isBusy: Boolean = false,
    onSelectPrivacy: (NotificationPrivacyMode) -> Unit,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier
                .padding(14.dp)
                .selectableGroup(),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                text = "Lock-Screen Privacy",
                style = MaterialTheme.typography.titleMedium,
                color = colors.foreground,
                modifier = Modifier.semantics { heading() },
            )
            NotificationPrivacyMode.entries.forEach { mode ->
                val isSelected = selected == mode
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .clip(RoundedCornerShape(10.dp))
                        .background(if (isSelected) colors.navSelectedIndicator else Color.Transparent)
                        .selectable(
                            selected = isSelected,
                            enabled = !isBusy,
                            role = Role.RadioButton,
                            onClick = { onSelectPrivacy(mode) },
                        )
                        .padding(horizontal = 12.dp, vertical = 10.dp)
                        .semantics(mergeDescendants = true) {
                            stateDescription = if (isSelected) "Selected" else "Not selected"
                        },
                    verticalArrangement = Arrangement.spacedBy(2.dp),
                ) {
                    Text(mode.title, style = MaterialTheme.typography.labelLarge, color = colors.foreground)
                    Text(mode.description, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                }
            }
        }
    }
}

/**
 * Pure switch grammar for Privacy & Security + Protected Apps (PHIL-01, PHIL-02, PHIL-05:
 * zero nested/triple-nested bordered boxes, zero mixed switch and button grammars).
 */
@Composable
internal fun SettingsPrivacySecurityCard(
    snapshot: SettingsSnapshot,
    isBusy: Boolean,
    onToggleAgentCursor: (Boolean) -> Unit,
    onToggleBiometricLock: (Boolean) -> Unit,
    onToggleProtectedApp: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = "Privacy & Security",
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                    modifier = Modifier.semantics { heading() },
                )
                Text(
                    text = "${snapshot.protectedAppCount}/${snapshot.protectedApps.size} shielded",
                    style = GoatTokens.TabularNumericStyle,
                    color = colors.foregroundMuted,
                )
            }

            SettingsToggleRow(
                title = "Show agent cursor",
                subtitle = "Display live cursor indicator when an agent controls screen UI.",
                checked = snapshot.showAgentCursor,
                enabled = !isBusy,
                onCheckedChange = onToggleAgentCursor,
            )
            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
            SettingsToggleRow(
                title = "Biometric lock & approvals",
                subtitle = "Require BiometricPrompt before unlocking protected sessions or approving actions.",
                checked = snapshot.requireBiometricLock,
                enabled = !isBusy,
                onCheckedChange = onToggleBiometricLock,
            )
            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)

            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(
                    text = "Protected apps",
                    style = MaterialTheme.typography.labelLarge,
                    color = colors.foreground,
                    modifier = Modifier.semantics { heading() },
                )
                Text(
                    text = "Shielded apps block agent observation and synthetic input. Unshielding requires confirmation and biometrics.",
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
            }

            if (snapshot.protectedApps.isEmpty()) {
                Text(
                    text = "No protected apps configured yet.",
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    modifier = Modifier.padding(vertical = 4.dp),
                )
            } else {
                snapshot.protectedApps.forEachIndexed { index, app ->
                    if (index > 0) {
                        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                    }
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(min = GoatTokens.MinTouchTarget)
                            .toggleable(
                                value = app.isProtected,
                                enabled = !isBusy,
                                role = Role.Switch,
                                onValueChange = { onToggleProtectedApp(app.id) },
                            )
                            .padding(vertical = 4.dp)
                            .semantics(mergeDescendants = true) {
                                contentDescription = if (app.isProtected) {
                                    "${app.name}, ${app.categoryLabel}, protected"
                                } else {
                                    "${app.name}, ${app.categoryLabel}, unshielded"
                                }
                                stateDescription = if (app.isProtected) "Protected" else "Unshielded"
                            },
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        Icon(
                            imageVector = if (app.isProtected) Icons.Rounded.Lock else Icons.Rounded.Shield,
                            contentDescription = null,
                            tint = if (app.isProtected) colors.foreground else colors.warning,
                            modifier = Modifier.size(18.dp),
                        )
                        Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                            ) {
                                Text(
                                    text = app.name,
                                    style = MaterialTheme.typography.bodyMedium,
                                    color = colors.foreground,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                                // PHIL-02: Default (protected) is silent; surface exception only when unshielded.
                                if (!app.isProtected) {
                                    Text(
                                        text = "Unshielded",
                                        style = MaterialTheme.typography.labelMedium,
                                        color = colors.warning,
                                    )
                                }
                            }
                            Text(
                                text = "${app.categoryLabel} · ${app.packageName}",
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.foregroundMuted,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                        Switch(
                            checked = app.isProtected,
                            onCheckedChange = null,
                            enabled = !isBusy,
                            colors = SwitchDefaults.colors(
                                checkedThumbColor = colors.switchActiveThumb,
                                checkedTrackColor = colors.switchActiveTrack,
                                uncheckedThumbColor = colors.switchInactiveThumb,
                                uncheckedTrackColor = colors.switchInactiveTrack,
                            ),
                        )
                    }
                }
            }
        }
    }
}

@Composable
internal fun SettingsAccountCard(
    account: AccountSessionState,
    isBusy: Boolean,
    onRequestSignOut: () -> Unit,
    onSignBackIn: () -> Unit,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text(
                text = "Account",
                style = MaterialTheme.typography.titleMedium,
                color = colors.foreground,
                modifier = Modifier.semantics { heading() },
            )
            when (account) {
                is AccountSessionState.SignedIn -> {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                        modifier = Modifier.semantics(mergeDescendants = true) {},
                    ) {
                        Box(
                            modifier = Modifier
                                .size(40.dp)
                                .clip(CircleShape)
                                .background(colors.primary),
                            contentAlignment = Alignment.Center,
                        ) {
                            Text(account.initials, style = MaterialTheme.typography.titleMedium, color = colors.onPrimary)
                        }
                        Column(modifier = Modifier.weight(1f)) {
                            Text(account.displayName, style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                            Text(
                                text = "${account.email} · ${account.workspaceLabel}",
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.foregroundMuted,
                            )
                        }
                    }
                    // PHIL-01: Borderless tonal destructive action inside bordered card (zero nested borders).
                    Button(
                        onClick = onRequestSignOut,
                        enabled = !isBusy,
                        shape = RoundedCornerShape(12.dp),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = colors.groupedCard,
                            contentColor = colors.danger,
                            disabledContainerColor = colors.groupedCard,
                            disabledContentColor = colors.foregroundMuted,
                        ),
                        elevation = ButtonDefaults.buttonElevation(defaultElevation = 0.dp, pressedElevation = 0.dp),
                        modifier = Modifier
                            .fillMaxWidth()
                            .height(GoatTokens.MinTouchTarget)
                            .semantics { contentDescription = "Sign out of ${account.email}" },
                    ) {
                        Text(
                            text = "Sign Out",
                            style = MaterialTheme.typography.labelLarge,
                        )
                    }
                }
                is AccountSessionState.SignedOut -> {
                    Text(
                        text = "Signed out (${account.lastEmail}). Re-authenticate to resume cloud sync and notifications.",
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                    Button(
                        onClick = onSignBackIn,
                        enabled = !isBusy,
                        shape = RoundedCornerShape(GoatTokens.CardRadius),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = colors.primary,
                            contentColor = colors.onPrimary,
                        ),
                        modifier = Modifier
                            .fillMaxWidth()
                            .height(GoatTokens.MinTouchTarget)
                            .semantics { contentDescription = "Sign back in as ${account.lastEmail}" },
                    ) {
                        Text("Sign Back In", style = MaterialTheme.typography.labelLarge)
                    }
                }
            }
        }
    }
}

@Composable
internal fun SettingsToggleRow(
    title: String,
    subtitle: String,
    checked: Boolean,
    enabled: Boolean = true,
    onCheckedChange: (Boolean) -> Unit,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .toggleable(
                value = checked,
                enabled = enabled,
                role = Role.Switch,
                onValueChange = onCheckedChange,
            )
            .semantics(mergeDescendants = true) {},
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Column(modifier = Modifier.weight(1f)) {
            Text(title, style = MaterialTheme.typography.labelLarge, color = colors.foreground)
            Text(subtitle, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
        }
        Switch(
            checked = checked,
            onCheckedChange = null,
            enabled = enabled,
            colors = SwitchDefaults.colors(
                checkedThumbColor = colors.switchActiveThumb,
                checkedTrackColor = colors.switchActiveTrack,
                uncheckedThumbColor = colors.switchInactiveThumb,
                uncheckedTrackColor = colors.switchInactiveTrack,
            ),
        )
    }
}
