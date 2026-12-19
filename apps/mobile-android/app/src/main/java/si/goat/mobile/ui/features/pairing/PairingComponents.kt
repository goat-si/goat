package si.goat.mobile.ui.features.pairing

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
import androidx.compose.material.icons.outlined.CloudQueue
import androidx.compose.material.icons.outlined.Dns
import androidx.compose.material.icons.outlined.Lan
import androidx.compose.material.icons.outlined.VpnLock
import androidx.compose.material.icons.outlined.WifiOff
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.CutoverMigrationState
import si.goat.mobile.core.ConnectionRouteKind
import si.goat.mobile.core.CoreConnectionState
import si.goat.mobile.core.HostConnectionSummary
import si.goat.mobile.ui.components.GoatFeedbackBanner
import si.goat.mobile.ui.components.GoatSemanticBadge
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

@Composable
internal fun CutoverMigrationBanner(
    cutoverState: CutoverMigrationState,
    onRetry: () -> Unit,
    modifier: Modifier = Modifier,
) {
    when (cutoverState) {
        is CutoverMigrationState.Running -> GoatFeedbackBanner(
            message = "Migrating saved GOAT 2 credentials into Android EncryptedSharedPreferences...",
            isWarning = false,
            modifier = modifier,
        )
        is CutoverMigrationState.Incomplete -> GoatFeedbackBanner(
            message = "Cutover migration incomplete (${cutoverState.report.migratedKeys.size} migrated, " +
                "${cutoverState.report.failures.size} pending). Retry to restore all saved keys.",
            isWarning = true,
            actionLabel = if (cutoverState.retryable) "Retry" else null,
            onAction = if (cutoverState.retryable) onRetry else null,
            modifier = modifier,
        )
        is CutoverMigrationState.Failed -> GoatFeedbackBanner(
            message = "Cutover migration paused (${cutoverState.errorCategory}). Saved legacy entries remain untouched.",
            isDanger = true,
            actionLabel = if (cutoverState.retryable) "Retry" else null,
            onAction = if (cutoverState.retryable) onRetry else null,
            modifier = modifier,
        )
        is CutoverMigrationState.Completed -> if (cutoverState.report.migratedKeys.isNotEmpty()) {
            GoatFeedbackBanner(
                message = "Migrated ${cutoverState.report.migratedKeys.size} saved credential(s) cleanly.",
                modifier = modifier,
            )
        }
        CutoverMigrationState.Pending,
        CutoverMigrationState.NoLegacyData,
        -> Unit
    }
}

@Composable
internal fun HostRouteStatusCard(
    state: PairingUiState,
    onOpenHostSwitcher: () -> Unit,
    onReconnect: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    // PHIL-02 Default Is Silent: Connected route already appears in the headline; surface badges
    // only on non-default/exception connection states (zero green online badge noise).
    val exceptionBadge: Triple<Color, Color, String>? = when (state.connectionState) {
        is CoreConnectionState.Connected -> null
        is CoreConnectionState.Connecting,
        is CoreConnectionState.Reconnecting,
        -> Triple(colors.attentionSurface, colors.attention, "Reconnecting")
        is CoreConnectionState.AuthExpired -> Triple(colors.dangerSurface, colors.danger, "Auth expired")
        is CoreConnectionState.Error -> Triple(colors.dangerSurface, colors.danger, "Error")
        is CoreConnectionState.Unbound -> Triple(colors.groupedCard, colors.foregroundMuted, "Unbound")
        CoreConnectionState.Disconnected -> Triple(colors.warningSurface, colors.warning, "Offline")
    }
    val routeIcon = when (state.routeKind) {
        ConnectionRouteKind.DIRECT_LAN -> Icons.Outlined.Lan
        ConnectionRouteKind.TAILSCALE -> Icons.Outlined.VpnLock
        ConnectionRouteKind.PEN_RELAY -> Icons.Outlined.CloudQueue
        ConnectionRouteKind.OFFLINE -> Icons.Outlined.WifiOff
    }

    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Icon(
                    imageVector = routeIcon,
                    contentDescription = null,
                    tint = colors.foreground,
                    modifier = Modifier.size(20.dp),
                )
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        text = state.routeStatusHeadline,
                        style = MaterialTheme.typography.titleMedium,
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Text(
                        text = state.routeStatusDetail,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                if (exceptionBadge != null) {
                    GoatSemanticBadge(
                        label = exceptionBadge.third,
                        containerColor = exceptionBadge.first,
                        contentColor = exceptionBadge.second,
                        dotColor = exceptionBadge.second,
                    )
                }
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (state.hosts.isNotEmpty()) {
                    Button(
                        onClick = onOpenHostSwitcher,
                        shape = RoundedCornerShape(12.dp),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = colors.secondarySurface,
                            contentColor = colors.onSecondarySurface,
                        ),
                        elevation = ButtonDefaults.buttonElevation(0.dp, 0.dp),
                        modifier = Modifier
                            .weight(1f)
                            .height(GoatTokens.MinTouchTarget),
                    ) {
                        Text(
                            text = "Switch host (${state.hosts.size})",
                            color = colors.onSecondarySurface,
                            style = MaterialTheme.typography.labelLarge,
                        )
                    }
                }
                val needsReconnect = state.connectionState is CoreConnectionState.Disconnected ||
                    state.connectionState is CoreConnectionState.Reconnecting ||
                    state.connectionState is CoreConnectionState.Error
                if (needsReconnect && state.activeHost != null) {
                    Button(
                        onClick = onReconnect,
                        shape = RoundedCornerShape(12.dp),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = colors.primary,
                            contentColor = colors.onPrimary,
                        ),
                        modifier = Modifier
                            .weight(1f)
                            .height(GoatTokens.MinTouchTarget),
                    ) {
                        Text(text = "Reconnect")
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun HostSwitcherBottomSheet(
    hosts: List<HostConnectionSummary>,
    onSelectHost: (String) -> Unit,
    onDismiss: () -> Unit,
) {
    val colors = GoatTheme.colors
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        containerColor = colors.card,
        shape = RoundedCornerShape(topStart = GoatTokens.SheetRadius, topEnd = GoatTokens.SheetRadius),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Text(
                text = "Connected machines",
                style = MaterialTheme.typography.titleLarge,
                color = colors.foreground,
                modifier = Modifier.padding(bottom = 4.dp),
            )
            hosts.forEach { host ->
                HostSwitcherRow(
                    host = host,
                    onClick = { onSelectHost(host.id) },
                )
            }
        }
    }
}

/**
 * Single-marked picker row (`PHIL-01`): active host uses monochrome ink fill ONLY (zero nested
 * card border, zero redundant trailing checkmark).
 */
@Composable
private fun HostSwitcherRow(
    host: HostConnectionSummary,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    val container = if (host.isActive) colors.primary else Color.Transparent
    val primaryInk = if (host.isActive) colors.onPrimary else colors.foreground
    val secondaryInk = if (host.isActive) colors.onPrimary.copy(alpha = 0.85f) else colors.foregroundMuted

    Surface(
        onClick = onClick,
        shape = RoundedCornerShape(12.dp),
        color = container,
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .semantics { selected = host.isActive },
    ) {
        Row(
            modifier = Modifier.padding(14.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Icon(
                imageVector = Icons.Outlined.Dns,
                contentDescription = null,
                tint = primaryInk,
                modifier = Modifier.size(20.dp),
            )
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = host.name,
                    style = MaterialTheme.typography.titleMedium,
                    color = primaryInk,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                val latency = host.latencyMs?.let { " · ${it}ms" }.orEmpty()
                Text(
                    text = "${host.routeKind.label}$latency · ${host.activeThreadCount} threads",
                    style = MaterialTheme.typography.bodySmall,
                    color = secondaryInk,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            if (host.authExpired) {
                GoatSemanticBadge(
                    label = "Auth expired",
                    containerColor = colors.dangerSurface,
                    contentColor = colors.danger,
                )
            } else if (!host.isOnline) {
                GoatSemanticBadge(
                    label = "Offline",
                    containerColor = colors.warningSurface,
                    contentColor = colors.warning,
                )
            }
        }
    }
}
