package si.goat.mobile.features.machines

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.core.ConnectionRouteKind
import si.goat.mobile.ui.components.GoatSemanticBadge
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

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
    val statusColor = when (host.status) {
        MachineConnectionStatus.ONLINE -> colors.statusOnline
        MachineConnectionStatus.CONNECTING, MachineConnectionStatus.DEGRADED -> colors.warning
        MachineConnectionStatus.OFFLINE -> colors.foregroundMuted
        MachineConnectionStatus.AUTH_EXPIRED -> colors.danger
    }
    val routeColor = when (host.routeKind) {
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
                verticalAlignment = Alignment.Top,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Box(
                    modifier = Modifier
                        .padding(top = 6.dp)
                        .size(9.dp)
                        .clip(CircleShape)
                        .background(statusColor),
                )
                Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Text(host.name, style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                        if (host.isHomeHost) {
                            GoatSemanticBadge(
                                label = "Home",
                                containerColor = colors.primary,
                                contentColor = colors.onPrimary,
                            )
                        }
                        if (host.isSelected) {
                            GoatSemanticBadge(
                                label = "Active",
                                containerColor = colors.groupedCard,
                                contentColor = colors.foreground,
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
                Text(
                    text = host.status.label,
                    style = MaterialTheme.typography.labelSmall,
                    color = statusColor,
                )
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
                GoatSemanticBadge(
                    label = routeLabel,
                    containerColor = colors.groupedCard,
                    contentColor = colors.foreground,
                    dotColor = routeColor,
                )
                Text(
                    text = "${host.activeBotCount} bots · ${host.activeThreadCount} threads",
                    style = GoatTokens.TabularNumericStyle,
                    color = colors.foregroundMuted,
                )
            }

            val actionTextColor = if (!isBusy) colors.foreground else colors.foreground.copy(alpha = 0.45f)
            val dangerTextColor = if (!isBusy) colors.danger else colors.danger.copy(alpha = 0.45f)
            Row(
                modifier = Modifier.horizontalScroll(rememberScrollState()),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (!host.isSelected) {
                    Button(
                        onClick = onSelect,
                        enabled = !isBusy,
                        shape = RoundedCornerShape(GoatTokens.CardRadius),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = colors.primary,
                            contentColor = colors.onPrimary,
                        ),
                        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                    ) {
                        Text("Select", style = MaterialTheme.typography.labelLarge)
                    }
                }
                if (!host.isHomeHost) {
                    OutlinedButton(
                        onClick = onSetHome,
                        enabled = !isBusy,
                        shape = RoundedCornerShape(GoatTokens.CardRadius),
                        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                    ) {
                        Text("Set Home", style = MaterialTheme.typography.labelLarge, color = actionTextColor)
                    }
                }
                if (host.status != MachineConnectionStatus.ONLINE) {
                    OutlinedButton(
                        onClick = onReconnect,
                        enabled = !isBusy,
                        shape = RoundedCornerShape(GoatTokens.CardRadius),
                        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                    ) {
                        Text("Reconnect", style = MaterialTheme.typography.labelLarge, color = actionTextColor)
                    }
                }
                OutlinedButton(
                    onClick = onForget,
                    enabled = !isBusy,
                    shape = RoundedCornerShape(GoatTokens.CardRadius),
                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text("Forget", style = MaterialTheme.typography.labelLarge, color = dangerTextColor)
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
            OutlinedButton(
                onClick = onReAdd,
                enabled = !isBusy,
                shape = RoundedCornerShape(GoatTokens.CardRadius),
                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
            ) {
                Text(
                    text = "Re-add",
                    style = MaterialTheme.typography.labelLarge,
                    color = if (!isBusy) colors.foreground else colors.foreground.copy(alpha = 0.45f),
                )
            }
        }
    }
}
