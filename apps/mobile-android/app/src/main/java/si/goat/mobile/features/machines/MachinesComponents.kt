package si.goat.mobile.features.machines

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * PHIL-07 (Data Before Lists): Overview metrics summary rendered above the paired machines list.
 */
@Composable
internal fun MachinesOverviewMetricsCard(snapshot: MachinesSnapshot) {
    val colors = GoatTheme.colors
    val activeHostLabel = snapshot.selectedHost?.name ?: "None"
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
                text = "Fleet Overview",
                style = MaterialTheme.typography.titleMedium,
                color = colors.foreground,
                modifier = Modifier.semantics { heading() },
            )
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                MachineMetricColumn(
                    label = "Connected",
                    value = "${snapshot.onlineCount}/${snapshot.hosts.size}",
                    modifier = Modifier.weight(1f),
                )
                MachineMetricColumn(
                    label = "Active Host",
                    value = activeHostLabel,
                    modifier = Modifier.weight(1f),
                )
                MachineMetricColumn(
                    label = "Workload",
                    value = "${snapshot.totalActiveBotCount}b · ${snapshot.totalActiveThreadCount}t",
                    modifier = Modifier.weight(1f),
                )
            }
        }
    }
}

@Composable
private fun MachineMetricColumn(
    label: String,
    value: String,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Column(
        modifier = modifier.semantics(mergeDescendants = true) {},
        horizontalAlignment = Alignment.Start,
        verticalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        Text(
            text = value,
            style = MaterialTheme.typography.titleMedium.copy(fontFeatureSettings = GoatTokens.TabularFontFeature),
            color = colors.foreground,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        Text(
            text = label,
            style = MaterialTheme.typography.bodySmall,
            color = colors.foregroundMuted,
            maxLines = 1,
        )
    }
}

@Composable
internal fun MachineHostCard(
    host: MachineHostItem,
    isBusy: Boolean,
    onSelect: () -> Unit,
    onSetHome: () -> Unit,
    onReconnect: () -> Unit,
    onForget: () -> Unit,
) {
    val colors = GoatTheme.colors
    // PHIL-02: Default (Online) is silent — surface only non-online exception states.
    val exceptionStatusLabel: String? = when (host.status) {
        MachineConnectionStatus.ONLINE -> null
        MachineConnectionStatus.CONNECTING,
        MachineConnectionStatus.DEGRADED,
        MachineConnectionStatus.OFFLINE,
        MachineConnectionStatus.AUTH_EXPIRED,
        -> host.status.label
    }
    val exceptionStatusColor = when (host.status) {
        MachineConnectionStatus.CONNECTING, MachineConnectionStatus.DEGRADED -> colors.warning
        MachineConnectionStatus.OFFLINE -> colors.foregroundMuted
        MachineConnectionStatus.AUTH_EXPIRED -> colors.danger
        MachineConnectionStatus.ONLINE -> colors.foregroundMuted
    }

    // PHIL-01: Selected machine uses a single tonal fill ONLY (no border, no Active badge, no checkmark).
    val cardContainer = if (host.isSelected) colors.navSelectedIndicator else colors.card
    val cardBorder = if (host.isSelected) null else BorderStroke(GoatTokens.BorderWidth, colors.border)
    val secondaryActionContainer = if (host.isSelected) colors.card else colors.groupedCard

    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = cardContainer,
        border = cardBorder,
        modifier = Modifier
            .fillMaxWidth()
            .semantics {
                selected = host.isSelected
                stateDescription = buildString {
                    append(if (host.isSelected) "Selected machine" else "Not selected")
                    if (host.isHomeHost) append(", Home host")
                    append(", ${host.status.label}")
                }
            },
    ) {
        Column(
            modifier = Modifier.padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(
                verticalAlignment = Alignment.Top,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Text(
                            text = host.name,
                            style = MaterialTheme.typography.titleMedium,
                            color = colors.foreground,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f, fill = false),
                        )
                        if (host.isHomeHost) {
                            Text(
                                text = "Home",
                                style = MaterialTheme.typography.labelMedium,
                                color = colors.foregroundMuted,
                            )
                        }
                    }
                    Text(
                        text = "${host.osLabel} · ${host.hostAddress}",
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                if (exceptionStatusLabel != null) {
                    Text(
                        text = exceptionStatusLabel,
                        style = MaterialTheme.typography.labelMedium,
                        color = exceptionStatusColor,
                    )
                }
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                val routeLabel = if (host.latencyMillis != null) {
                    "${host.routeKind.label} · ${host.latencyMillis}ms"
                } else {
                    host.routeKind.label
                }
                Text(
                    text = routeLabel,
                    style = GoatTokens.TabularNumericStyle,
                    color = colors.foreground,
                )
                Text(
                    text = "${host.activeBotCount} bots · ${host.activeThreadCount} threads",
                    style = GoatTokens.TabularNumericStyle,
                    color = colors.foregroundMuted,
                )
            }

            // PHIL-01 & PHIL-04: Borderless tonal 2x2 action grid — zero nested borders and
            // invariant button coordinates across selection or status transitions.
            val canSelect = !isBusy && !host.isSelected
            val canSetHome = !isBusy && !host.isHomeHost
            val canReconnect = !isBusy && host.status != MachineConnectionStatus.ONLINE
            val canForget = !isBusy

            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Button(
                        onClick = onSelect,
                        enabled = canSelect,
                        shape = RoundedCornerShape(12.dp),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = colors.primary,
                            contentColor = colors.onPrimary,
                            disabledContainerColor = secondaryActionContainer,
                            disabledContentColor = colors.foregroundMuted,
                        ),
                        elevation = ButtonDefaults.buttonElevation(defaultElevation = 0.dp, pressedElevation = 0.dp),
                        modifier = Modifier
                            .weight(1f)
                            .heightIn(min = GoatTokens.MinTouchTarget)
                            .semantics {
                                contentDescription = when {
                                    isBusy -> "Updating ${host.name}"
                                    host.isSelected -> "${host.name} is currently selected"
                                    else -> "Select ${host.name}"
                                }
                            },
                    ) {
                        Text(
                            text = if (host.isSelected) "Selected" else "Select",
                            style = MaterialTheme.typography.labelLarge,
                            maxLines = 1,
                        )
                    }
                    Button(
                        onClick = onSetHome,
                        enabled = canSetHome,
                        shape = RoundedCornerShape(12.dp),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = secondaryActionContainer,
                            contentColor = colors.foreground,
                            disabledContainerColor = secondaryActionContainer,
                            disabledContentColor = colors.foregroundMuted,
                        ),
                        elevation = ButtonDefaults.buttonElevation(defaultElevation = 0.dp, pressedElevation = 0.dp),
                        modifier = Modifier
                            .weight(1f)
                            .heightIn(min = GoatTokens.MinTouchTarget)
                            .semantics {
                                contentDescription = when {
                                    isBusy -> "Updating ${host.name}"
                                    host.isHomeHost -> "${host.name} is Home host"
                                    else -> "Set ${host.name} as Home host"
                                }
                            },
                    ) {
                        Text(
                            text = if (host.isHomeHost) "Home Host" else "Set Home",
                            style = MaterialTheme.typography.labelLarge,
                            maxLines = 1,
                        )
                    }
                }
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Button(
                        onClick = onReconnect,
                        enabled = canReconnect,
                        shape = RoundedCornerShape(12.dp),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = secondaryActionContainer,
                            contentColor = colors.foreground,
                            disabledContainerColor = secondaryActionContainer,
                            disabledContentColor = colors.foregroundMuted,
                        ),
                        elevation = ButtonDefaults.buttonElevation(defaultElevation = 0.dp, pressedElevation = 0.dp),
                        modifier = Modifier
                            .weight(1f)
                            .heightIn(min = GoatTokens.MinTouchTarget)
                            .semantics {
                                contentDescription = when {
                                    isBusy -> "Updating ${host.name}"
                                    host.status == MachineConnectionStatus.ONLINE -> "${host.name} is already connected"
                                    else -> "Reconnect to ${host.name}"
                                }
                            },
                    ) {
                        Text(
                            text = "Reconnect",
                            style = MaterialTheme.typography.labelLarge,
                            maxLines = 1,
                        )
                    }
                    Button(
                        onClick = onForget,
                        enabled = canForget,
                        shape = RoundedCornerShape(12.dp),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = secondaryActionContainer,
                            contentColor = colors.danger,
                            disabledContainerColor = secondaryActionContainer,
                            disabledContentColor = colors.foregroundMuted,
                        ),
                        elevation = ButtonDefaults.buttonElevation(defaultElevation = 0.dp, pressedElevation = 0.dp),
                        modifier = Modifier
                            .weight(1f)
                            .heightIn(min = GoatTokens.MinTouchTarget)
                            .semantics {
                                contentDescription = if (isBusy) {
                                    "Updating ${host.name}"
                                } else {
                                    "Forget ${host.name}"
                                }
                            },
                    ) {
                        Text(
                            text = "Forget",
                            style = MaterialTheme.typography.labelLarge,
                            maxLines = 1,
                        )
                    }
                }
            }
        }
    }
}

@Composable
internal fun ForgottenMachineRowCard(
    host: MachineHostItem,
    isBusy: Boolean,
    onReAdd: () -> Unit,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Row(
            modifier = Modifier.padding(14.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Column(modifier = Modifier.weight(1f)) {
                Text(host.name, style = MaterialTheme.typography.bodyMedium, color = colors.foreground)
                Text(
                    text = "${host.routeKind.label} · ${host.hostAddress}",
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            Button(
                onClick = onReAdd,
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
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .semantics { contentDescription = "Re-add ${host.name}" },
            ) {
                Text(
                    text = "Re-add",
                    style = MaterialTheme.typography.labelLarge,
                )
            }
        }
    }
}
