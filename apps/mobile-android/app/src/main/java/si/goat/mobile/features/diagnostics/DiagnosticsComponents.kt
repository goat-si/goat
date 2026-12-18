package si.goat.mobile.features.diagnostics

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
import androidx.compose.material.icons.rounded.VerifiedUser
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import si.goat.mobile.core.ConnectionRouteKind
import si.goat.mobile.ui.components.GoatSemanticBadge
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

@Composable
internal fun DiagnosticsRuntimeCard(snapshot: DiagnosticsBundleSnapshot) {
    val colors = GoatTheme.colors
    val healthColor = when (snapshot.connectionHealth) {
        DiagnosticsHealthLevel.HEALTHY -> colors.statusOnline
        DiagnosticsHealthLevel.DEGRADED -> colors.warning
        DiagnosticsHealthLevel.CRITICAL -> colors.danger
    }
    val routeColor = when (snapshot.activeRouteKind) {
        ConnectionRouteKind.DIRECT_LAN, ConnectionRouteKind.TAILSCALE -> colors.statusOnline
        ConnectionRouteKind.PEN_RELAY -> colors.focus
        ConnectionRouteKind.OFFLINE -> colors.foregroundMuted
    }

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
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text("Runtime & Connection Health", style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                Text(snapshot.connectionHealth.label, style = MaterialTheme.typography.labelSmall, color = healthColor)
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                val routeText = if (snapshot.activeLatencyMillis != null) {
                    "${snapshot.activeRouteKind.label} · ${snapshot.activeLatencyMillis}ms"
                } else {
                    snapshot.activeRouteKind.label
                }
                GoatSemanticBadge(
                    label = routeText,
                    containerColor = colors.groupedCard,
                    contentColor = colors.foreground,
                    dotColor = routeColor,
                )
                Text(
                    text = "v${snapshot.runtime.appVersion} (${snapshot.runtime.buildNumber})",
                    style = GoatTokens.TabularNumericStyle,
                    color = colors.foregroundMuted,
                )
            }

            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
            DiagnosticsDetailRow("Channel", "${snapshot.runtime.flavorLabel} · ${snapshot.runtime.penChannelLabel}")
            DiagnosticsDetailRow("Application ID", snapshot.runtime.applicationId)
            DiagnosticsDetailRow("Cutover Gate", snapshot.cutoverPhaseLabel)
            DiagnosticsDetailRow("SQLite Quiesce", snapshot.runtime.sqliteSuspensionSummary)
        }
    }
}

@Composable
internal fun DiagnosticsCacheHealthCard(
    storage: DiagnosticsStorageBreakdown,
    isBusy: Boolean,
    onRequestClearCache: () -> Unit,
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
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text("Volatile Cache & Storage", style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                Text(
                    text = storage.formattedTotalVolatile,
                    style = MaterialTheme.typography.titleMedium.copy(fontFeatureSettings = GoatTokens.TabularFontFeature),
                    color = colors.foreground,
                )
            }
            DiagnosticsDetailRow("Render cache", DiagnosticsStorageBreakdown.formatBytes(storage.volatileRenderCacheBytes))
            DiagnosticsDetailRow("Media thumbnails", DiagnosticsStorageBreakdown.formatBytes(storage.volatileMediaThumbnailBytes))
            DiagnosticsDetailRow("Offline threads", DiagnosticsStorageBreakdown.formatBytes(storage.volatileOfflineThreadsBytes))
            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
            DiagnosticsDetailRow("Preserved durable metadata", "${storage.durableMetadataCount} records")
            DiagnosticsDetailRow("Preserved paired credentials", "${storage.pairedMachineCredentialsCount} hosts")
            storage.lastClearedLabel?.let { lastCleared ->
                DiagnosticsDetailRow("Last cleared", lastCleared)
            }

            val canClear = !isBusy && storage.totalVolatileBytes > 0L
            OutlinedButton(
                onClick = onRequestClearCache,
                enabled = canClear,
                shape = RoundedCornerShape(GoatTokens.CardRadius),
                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                modifier = Modifier
                    .fillMaxWidth()
                    .height(GoatTokens.MinTouchTarget),
            ) {
                Text(
                    text = "Clear Volatile Cache",
                    style = MaterialTheme.typography.labelLarge,
                    color = if (canClear) colors.danger else colors.danger.copy(alpha = 0.45f),
                )
            }
        }
    }
}

@Composable
internal fun DiagnosticsExportCard(
    logs: List<DiagnosticsLogEntry>,
    lastExport: RedactedDiagnosticsExport?,
    isBusy: Boolean,
    onCopyBundle: () -> Unit,
    onExportBundle: () -> Unit,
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
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text("Redacted Diagnostics Bundle", style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                Icon(
                    imageVector = Icons.Rounded.VerifiedUser,
                    contentDescription = "Redaction active",
                    tint = colors.statusOnline,
                    modifier = Modifier.size(18.dp),
                )
            }
            Text(
                text = "All Bearer tokens, JWTs, cookies, API keys, and private keys are scrubbed before copy or export.",
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )

            Surface(
                shape = RoundedCornerShape(10.dp),
                color = colors.groupedCard,
                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Column(
                    modifier = Modifier.padding(10.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    if (logs.isEmpty()) {
                        Text(
                            text = "No recent diagnostic log entries.",
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foregroundMuted,
                        )
                    } else {
                        logs.forEach { entry ->
                            Text(
                                text = "[${entry.timestampLabel}] [${entry.subsystem}] ${entry.message}",
                                style = GoatTokens.MonoStyle,
                                color = colors.foreground,
                            )
                        }
                    }
                }
            }

            lastExport?.let { bundle ->
                Text(
                    text = "Ready: ${bundle.filename} (${bundle.lineCount} lines)",
                    style = GoatTokens.TabularNumericStyle,
                    color = colors.foregroundMuted,
                )
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Button(
                    onClick = onCopyBundle,
                    enabled = !isBusy,
                    shape = RoundedCornerShape(GoatTokens.CardRadius),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = colors.primary,
                        contentColor = colors.onPrimary,
                    ),
                    modifier = Modifier
                        .weight(1f)
                        .heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text("Copy Redacted", style = MaterialTheme.typography.labelLarge)
                }
                OutlinedButton(
                    onClick = onExportBundle,
                    enabled = !isBusy,
                    shape = RoundedCornerShape(GoatTokens.CardRadius),
                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                    modifier = Modifier
                        .weight(1f)
                        .heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text(
                        text = "Export Bundle",
                        style = MaterialTheme.typography.labelLarge,
                        color = if (!isBusy) colors.foreground else colors.foreground.copy(alpha = 0.45f),
                    )
                }
            }
        }
    }
}

@Composable
private fun DiagnosticsDetailRow(label: String, value: String) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(label, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
        Text(value, style = GoatTokens.TabularNumericStyle, color = colors.foreground)
    }
}
