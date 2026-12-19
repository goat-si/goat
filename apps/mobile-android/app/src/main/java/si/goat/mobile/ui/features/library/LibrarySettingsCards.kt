package si.goat.mobile.ui.features.library

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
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
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.DeleteOutline
import androidx.compose.material.icons.outlined.Security
import androidx.compose.material.icons.outlined.Storage
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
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
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import si.goat.mobile.BuildConfig
import si.goat.mobile.core.AppThemeMode
import si.goat.mobile.core.NotificationPrivacyMode
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * Single-bordered container with flat divider-separated radio rows (`PHIL-01`: zero card-in-card
 * borders and single selection mark via `RadioButton` only).
 */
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
            modifier = Modifier
                .padding(16.dp)
                .selectableGroup(),
            verticalArrangement = Arrangement.spacedBy(8.dp),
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
            NotificationPrivacyMode.entries.forEachIndexed { index, mode ->
                if (index > 0) {
                    HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                }
                val isSelected = mode == selectedMode
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .selectable(
                            selected = isSelected,
                            role = Role.RadioButton,
                            onClick = { onSelectMode(mode) },
                        )
                        .padding(vertical = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    RadioButton(
                        selected = isSelected,
                        onClick = null,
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
            // Recessed borderless monochrome track (PHIL-01 / PHIL-03: no nested pill borders).
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(12.dp))
                    .background(colors.groupedCard)
                    .padding(4.dp),
                horizontalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                AppThemeMode.entries.forEach { mode ->
                    val isSelected = mode == themeMode
                    Box(
                        modifier = Modifier
                            .weight(1f)
                            .heightIn(min = GoatTokens.MinTouchTarget)
                            .clip(RoundedCornerShape(8.dp))
                            .background(if (isSelected) colors.primary else Color.Transparent)
                            .semantics { selected = isSelected }
                            .clickable(role = Role.Tab, onClick = { onSelectTheme(mode) }),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(
                            text = mode.label,
                            style = MaterialTheme.typography.labelMedium,
                            color = if (isSelected) colors.onPrimary else colors.foregroundMuted,
                            maxLines = 1,
                        )
                    }
                }
            }
            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .toggleable(
                        value = dynamicColorEnabled,
                        role = Role.Switch,
                        onValueChange = onToggleDynamicColor,
                    ),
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
                    onCheckedChange = null,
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

            Button(
                onClick = onRequestClearCache,
                shape = RoundedCornerShape(12.dp),
                colors = ButtonDefaults.buttonColors(
                    containerColor = colors.secondarySurface,
                    contentColor = colors.onSecondarySurface,
                ),
                elevation = ButtonDefaults.buttonElevation(0.dp, 0.dp),
                modifier = Modifier
                    .fillMaxWidth()
                    .height(GoatTokens.MinTouchTarget),
            ) {
                Icon(
                    imageVector = Icons.Outlined.DeleteOutline,
                    contentDescription = null,
                    tint = colors.onSecondarySurface,
                    modifier = Modifier.size(18.dp),
                )
                Text(
                    text = "Clear volatile cache",
                    color = colors.onSecondarySurface,
                    modifier = Modifier.padding(start = 6.dp),
                )
            }

            DiagRow("Version", "${BuildConfig.VERSION_NAME} (${BuildConfig.VERSION_CODE})")
            DiagRow("Flavor", BuildConfig.GOAT_APP_CHANNEL)
            DiagRow("Package", BuildConfig.APPLICATION_ID)
            DiagRow("Pen relay", state.penChannel.wireName)
            DiagRow("Cutover status", state.cutoverStatusLabel)

            if (state.cutoverCanRetry) {
                Button(
                    onClick = onRetryCutover,
                    shape = RoundedCornerShape(12.dp),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = colors.warningSurface,
                        contentColor = colors.warning,
                    ),
                    elevation = ButtonDefaults.buttonElevation(0.dp, 0.dp),
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(GoatTokens.MinTouchTarget),
                ) {
                    Text(text = "Retry cutover migration", color = colors.warning)
                }
            }

            if (onTogglePreviewDemo != null) {
                Button(
                    onClick = onTogglePreviewDemo,
                    shape = RoundedCornerShape(12.dp),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = colors.secondarySurface,
                        contentColor = colors.onSecondarySurface,
                    ),
                    elevation = ButtonDefaults.buttonElevation(0.dp, 0.dp),
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(GoatTokens.MinTouchTarget),
                ) {
                    Text(
                        text = if (state.isPreviewDemoActive) "Exit interactive preview mode" else "Enter interactive preview mode",
                        color = colors.onSecondarySurface,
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
            TextButton(
                onClick = onConfirm,
                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
            ) {
                Text("Clear cache", color = colors.danger)
            }
        },
        dismissButton = {
            TextButton(
                onClick = onDismiss,
                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
            ) {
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
