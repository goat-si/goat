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
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

@Composable
internal fun DiagnosticsRuntimeCard(snapshot: DiagnosticsBundleSnapshot) {
    val colors = GoatTheme.colors
    // PHIL-02: Default is silent — surface only degraded/critical exceptions, never always-on green Healthy.
    val exceptionLabel: String? = when (snapshot.connectionHealth) {
        DiagnosticsHealthLevel.HEALTHY -> null
        DiagnosticsHealthLevel.DEGRADED -> snapshot.connectionHealth.label
        DiagnosticsHealthLevel.CRITICAL -> snapshot.connectionHealth.label
    }
    val exceptionColor = when (snapshot.connectionHealth) {
        DiagnosticsHealthLevel.DEGRADED -> colors.warning
        DiagnosticsHealthLevel.CRITICAL -> colors.danger
        DiagnosticsHealthLevel.HEALTHY -> colors.foregroundMuted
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
                Text(
                    text = "Runtime & Connection",
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                    modifier = Modifier.semantics { heading() },
                )
                if (exceptionLabel != null) {
                    Text(
                        text = exceptionLabel,
                        style = MaterialTheme.typography.labelMedium,
                        color = exceptionColor,
                        modifier = Modifier.semantics {
                            contentDescription = "Connection health: $exceptionLabel"
                        },
                    )
                }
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
                Text(
                    text = routeText,
                    style = GoatTokens.TabularNumericStyle,
                    color = colors.foreground,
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
                Text(
                    text = "Volatile Cache & Storage",
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                    modifier = Modifier.semantics { heading() },
                )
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
            // PHIL-01: Borderless tonal secondary action inside bordered card (zero nested borders).
            Button(
                onClick = onRequestClearCache,
                enabled = canClear,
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
                    .semantics {
                        contentDescription = when {
                            isBusy -> "Diagnostics action in progress"
                            storage.totalVolatileBytes <= 0L -> "Volatile cache is already empty"
                            else -> "Clear ${storage.formattedTotalVolatile} of volatile cache"
                        }
                    },
            ) {
                Text(
                    text = "Clear Volatile Cache",
                    style = MaterialTheme.typography.labelLarge,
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
                Text(
                    text = "Redacted Diagnostics Bundle",
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                    modifier = Modifier.semantics { heading() },
                )
                Icon(
                    imageVector = Icons.Rounded.VerifiedUser,
                    contentDescription = "Automatic secret redaction active",
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(18.dp),
                )
            }
            Text(
                text = "Tokens, pairing codes, cookies, URL credentials, API keys, and private keys are scrubbed before display, copy, or export.",
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )

            // Borderless concentric recessed well inside card (PHIL-01: no box-in-box borders)
            Surface(
                shape = RoundedCornerShape(10.dp),
                color = colors.groupedCard,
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
                    text = "Ready: ${bundle.safeFilename} (${bundle.lineCount} lines)",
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
                    shape = RoundedCornerShape(12.dp),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = colors.primary,
                        contentColor = colors.onPrimary,
                        disabledContainerColor = colors.groupedCard,
                        disabledContentColor = colors.foregroundMuted,
                    ),
                    elevation = ButtonDefaults.buttonElevation(defaultElevation = 0.dp, pressedElevation = 0.dp),
                    modifier = Modifier
                        .weight(1f)
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .semantics { contentDescription = "Copy redacted diagnostics bundle" },
                ) {
                    Text("Copy Redacted", style = MaterialTheme.typography.labelLarge)
                }
                // PHIL-01: Borderless tonal secondary action inside bordered card.
                Button(
                    onClick = onExportBundle,
                    enabled = !isBusy,
                    shape = RoundedCornerShape(12.dp),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = colors.groupedCard,
                        contentColor = colors.foreground,
                        disabledContainerColor = colors.groupedCard,
                        disabledContentColor = colors.foregroundMuted,
                    ),
                    elevation = ButtonDefaults.buttonElevation(defaultElevation = 0.dp, pressedElevation = 0.dp),
                    modifier = Modifier
                        .weight(1f)
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .semantics { contentDescription = "Export redacted diagnostics bundle" },
                ) {
                    Text(
                        text = "Export Bundle",
                        style = MaterialTheme.typography.labelLarge,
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
        modifier = Modifier
            .fillMaxWidth()
            .semantics(mergeDescendants = true) {},
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(label, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
        Text(value, style = GoatTokens.TabularNumericStyle, color = colors.foreground)
    }
}
