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
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.RadioButton
import androidx.compose.material3.RadioButtonDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.core.AppThemeMode
import si.goat.mobile.core.NotificationPrivacyMode
import si.goat.mobile.ui.components.GoatFilterPill
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

@Composable
internal fun SettingsAppearanceCard(
    selected: AppThemeMode,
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
            Text("Appearance", style = MaterialTheme.typography.titleMedium, color = colors.foreground)
            Text(
                text = "Theme applies across light (#FFFFFF) and dark (#181818) surfaces.",
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                AppThemeMode.entries.forEach { mode ->
                    GoatFilterPill(
                        label = mode.label,
                        selected = selected == mode,
                        onClick = { onSelect(mode) },
                    )
                }
            }
        }
    }
}

@Composable
internal fun SettingsNotificationPrefsCard(
    snapshot: SettingsSnapshot,
    onTogglePush: (Boolean) -> Unit,
    onToggleQuietHours: (Boolean) -> Unit,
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
            modifier = Modifier.padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text("Notification Preferences", style = MaterialTheme.typography.titleMedium, color = colors.foreground)

            SettingsToggleRow(
                title = "Push notifications",
                subtitle = "Deliver approval requests and @mentions to this device.",
                checked = snapshot.pushNotificationsEnabled,
                onCheckedChange = onTogglePush,
            )
            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
            SettingsToggleRow(
                title = "Quiet hours",
                subtitle = "Silence non-critical alerts during ${snapshot.quietHoursSummary}.",
                checked = snapshot.quietHoursEnabled,
                onCheckedChange = onToggleQuietHours,
            )
            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)

            Text("Lock-screen privacy", style = MaterialTheme.typography.labelLarge, color = colors.foreground)
            NotificationPrivacyMode.entries.forEach { mode ->
                Surface(
                    onClick = { onSelectPrivacy(mode) },
                    shape = RoundedCornerShape(12.dp),
                    color = colors.groupedCard,
                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Row(
                        modifier = Modifier.padding(horizontal = 10.dp, vertical = 8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        RadioButton(
                            selected = snapshot.notificationPrivacy == mode,
                            onClick = { onSelectPrivacy(mode) },
                            colors = RadioButtonDefaults.colors(
                                selectedColor = colors.primary,
                                unselectedColor = colors.foregroundMuted,
                            ),
                        )
                        Column(modifier = Modifier.weight(1f)) {
                            Text(mode.title, style = MaterialTheme.typography.labelLarge, color = colors.foreground)
                            Text(mode.description, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                        }
                    }
                }
            }
        }
    }
}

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
                Text("Privacy & Security", style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                Text(
                    text = "${snapshot.protectedAppCount}/${snapshot.protectedApps.size} protected",
                    style = GoatTokens.TabularNumericStyle,
                    color = colors.foregroundMuted,
                )
            }

            SettingsToggleRow(
                title = "Show agent cursor",
                subtitle = "Display live cursor indicator when an agent controls screen UI.",
                checked = snapshot.showAgentCursor,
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

            Text("Protected apps", style = MaterialTheme.typography.labelLarge, color = colors.foreground)
            Text(
                text = "Shielded apps block agent observation and synthetic input.",
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )

            if (snapshot.protectedApps.isEmpty()) {
                Surface(
                    shape = RoundedCornerShape(12.dp),
                    color = colors.groupedCard,
                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text(
                        text = "No protected apps configured yet.",
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        modifier = Modifier.padding(12.dp),
                    )
                }
            } else {
                snapshot.protectedApps.forEach { app ->
                    Surface(
                        shape = RoundedCornerShape(12.dp),
                        color = colors.groupedCard,
                        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Row(
                            modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            Icon(
                                imageVector = if (app.isProtected) Icons.Rounded.Lock else Icons.Rounded.Shield,
                                contentDescription = null,
                                tint = if (app.isProtected) colors.statusOnline else colors.foregroundMuted,
                                modifier = Modifier.size(18.dp),
                            )
                            Column(modifier = Modifier.weight(1f)) {
                                Text(app.name, style = MaterialTheme.typography.bodyMedium, color = colors.foreground)
                                Text(
                                    text = "${app.categoryLabel} · ${app.packageName}",
                                    style = MaterialTheme.typography.bodySmall,
                                    color = colors.foregroundMuted,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                            OutlinedButton(
                                onClick = { onToggleProtectedApp(app.id) },
                                shape = RoundedCornerShape(10.dp),
                                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                            ) {
                                Text(
                                    text = if (app.isProtected) "Protected" else "Allow",
                                    style = MaterialTheme.typography.labelMedium,
                                    color = colors.foreground,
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
            Text("Account", style = MaterialTheme.typography.titleMedium, color = colors.foreground)
            when (account) {
                is AccountSessionState.SignedIn -> {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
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
                    OutlinedButton(
                        onClick = onRequestSignOut,
                        enabled = !isBusy,
                        shape = RoundedCornerShape(GoatTokens.CardRadius),
                        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                        modifier = Modifier
                            .fillMaxWidth()
                            .height(GoatTokens.MinTouchTarget),
                    ) {
                        Text(
                            text = "Sign Out",
                            style = MaterialTheme.typography.labelLarge,
                            color = if (!isBusy) colors.danger else colors.danger.copy(alpha = 0.45f),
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
                            .height(GoatTokens.MinTouchTarget),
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
            .heightIn(min = GoatTokens.MinTouchTarget),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Column(modifier = Modifier.weight(1f)) {
            Text(title, style = MaterialTheme.typography.labelLarge, color = colors.foreground)
            Text(subtitle, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
        }
        Switch(
            checked = checked,
            onCheckedChange = onCheckedChange,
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
