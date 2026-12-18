package si.goat.mobile.ui.features.library

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.DeleteOutline
import androidx.compose.material.icons.outlined.Security
import androidx.compose.material.icons.outlined.Storage
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.RadioButton
import androidx.compose.material3.RadioButtonDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import si.goat.mobile.BuildConfig
import si.goat.mobile.core.AppThemeMode
import si.goat.mobile.core.NotificationPrivacyMode
import si.goat.mobile.ui.components.GoatFilterPill
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

@Composable
internal fun NotificationPrivacyCard(
    selectedMode: NotificationPrivacyMode,
    onSelectMode: (NotificationPrivacyMode) -> Unit,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(
                    imageVector = Icons.Outlined.Security,
                    contentDescription = null,
                    tint = colors.foreground,
                    modifier = Modifier.size(18.dp),
                )
                Text(
                    text = "Lock-screen notification privacy",
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                )
            }
            NotificationPrivacyMode.entries.forEach { mode ->
                Surface(
                    onClick = { onSelectMode(mode) },
                    shape = RoundedCornerShape(12.dp),
                    color = if (mode == selectedMode) colors.groupedCard else colors.card,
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
                            selected = mode == selectedMode,
                            onClick = { onSelectMode(mode) },
                            colors = RadioButtonDefaults.colors(
                                selectedColor = colors.primary,
                                unselectedColor = colors.foregroundMuted,
                            ),
                        )
                        Column(modifier = Modifier.weight(1f)) {
                            Text(
                                text = mode.title,
                                style = MaterialTheme.typography.labelLarge,
                                color = colors.foreground,
                            )
                            Text(
                                text = mode.description,
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.foregroundMuted,
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
internal fun AppearanceCard(
    themeMode: AppThemeMode,
    dynamicColorEnabled: Boolean,
    onSelectTheme: (AppThemeMode) -> Unit,
    onToggleDynamicColor: (Boolean) -> Unit,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text(
                text = "Theme",
                style = MaterialTheme.typography.titleMedium,
                color = colors.foreground,
            )
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                AppThemeMode.entries.forEach { mode ->
                    GoatFilterPill(
                        label = mode.label,
                        selected = mode == themeMode,
                        onClick = { onSelectTheme(mode) },
                    )
                }
            }
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatTokens.MinTouchTarget),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Column(modifier = Modifier.weight(1f).padding(end = 12.dp)) {
                    Text(
                        text = "Dynamic color (Android 12+)",
                        style = MaterialTheme.typography.labelLarge,
                        color = colors.foreground,
                    )
                    Text(
                        text = "Adapts subtle surface tones while preserving neutral ink controls.",
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                }
                Switch(
                    checked = dynamicColorEnabled,
                    onCheckedChange = onToggleDynamicColor,
                    colors = SwitchDefaults.colors(
                        checkedTrackColor = colors.switchActiveTrack,
                        checkedThumbColor = colors.switchActiveThumb,
                        uncheckedTrackColor = colors.switchInactiveTrack,
                        uncheckedThumbColor = colors.switchInactiveThumb,
                    ),
                )
            }
        }
    }
}

@Composable
internal fun StorageAndDiagnosticsCard(
    state: LibraryUiState,
    onRequestClearCache: () -> Unit,
    onRetryCutover: () -> Unit,
    onTogglePreviewDemo: (() -> Unit)?,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(
                    imageVector = Icons.Outlined.Storage,
                    contentDescription = null,
                    tint = colors.foreground,
                    modifier = Modifier.size(18.dp),
                )
                Text(
                    text = "Storage & diagnostics",
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                )
            }
            DiagRow("Volatile cache", state.formattedVolatileCacheSize)
            DiagRow("Cached threads", state.cacheSummary.cachedThreadsCount.toString())
            DiagRow("Cached messages", state.cacheSummary.cachedMessagesCount.toString())
            DiagRow(
                "Durable metadata",
                if (state.cacheSummary.durableMetadataPreserved) "Protected" else "Unavailable",
            )
            state.cacheSummary.lastClearedLabel?.let { cleared ->
                DiagRow("Last cleared", cleared)
            }

            OutlinedButton(
                onClick = onRequestClearCache,
                shape = RoundedCornerShape(12.dp),
                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                modifier = Modifier
                    .fillMaxWidth()
                    .height(GoatTokens.MinTouchTarget),
            ) {
                Icon(
                    imageVector = Icons.Outlined.DeleteOutline,
                    contentDescription = null,
                    tint = colors.foreground,
                    modifier = Modifier.size(18.dp),
                )
                Text(
                    text = "Clear volatile cache",
                    color = colors.foreground,
                    modifier = Modifier.padding(start = 6.dp),
                )
            }

            DiagRow("Version", "${BuildConfig.VERSION_NAME} (${BuildConfig.VERSION_CODE})")
            DiagRow("Flavor", BuildConfig.GOAT_APP_CHANNEL)
            DiagRow("Package", BuildConfig.APPLICATION_ID)
            DiagRow("Pen relay", state.penChannel.wireName)
            DiagRow("Cutover status", state.cutoverStatusLabel)

            if (state.cutoverCanRetry) {
                OutlinedButton(
                    onClick = onRetryCutover,
                    shape = RoundedCornerShape(12.dp),
                    border = BorderStroke(GoatTokens.BorderWidth, colors.warningBorder),
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(GoatTokens.MinTouchTarget),
                ) {
                    Text(text = "Retry cutover migration", color = colors.warning)
                }
            }

            if (onTogglePreviewDemo != null) {
                OutlinedButton(
                    onClick = onTogglePreviewDemo,
                    shape = RoundedCornerShape(12.dp),
                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(GoatTokens.MinTouchTarget),
                ) {
                    Text(
                        text = if (state.isPreviewDemoActive) "Exit interactive preview mode" else "Enter interactive preview mode",
                        color = colors.foreground,
                    )
                }
            }
        }
    }
}

@Composable
internal fun ConfirmClearCacheDialog(
    onConfirm: () -> Unit,
    onDismiss: () -> Unit,
) {
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = colors.card,
        title = { Text("Clear volatile cache?", color = colors.foreground) },
        text = {
            Text(
                text = "This removes cached messages and temporary previews on this device. Paired machines, credentials, and preferences stay intact.",
                color = colors.foregroundMuted,
            )
        },
        confirmButton = {
            TextButton(onClick = onConfirm) {
                Text("Clear cache", color = colors.danger)
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) {
                Text("Cancel", color = colors.foreground)
            }
        },
    )
}

@Composable
private fun DiagRow(label: String, value: String) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        Text(text = label, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
        Text(text = value, style = GoatTokens.TabularNumericStyle, color = colors.foreground)
    }
}
