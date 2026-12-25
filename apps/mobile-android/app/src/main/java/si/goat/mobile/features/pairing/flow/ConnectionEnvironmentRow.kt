package si.goat.mobile.features.pairing.flow

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.tween
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkVertically
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.outlined.Delete
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material3.Icon
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.features.pairing.pairing.ConnectionPhase
import si.goat.mobile.features.pairing.pairing.SavedEnvironment
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.l10n.appCopy

private const val GOAT_CONNECT_UNAVAILABLE_COPY =
    "Unavailable. Connect with Tailscale for now."

/** Port of RN `StatusTone` / `connectionTone.ts`. */
@Immutable
data class ConnectionStatusTone(
    val label: String,
    val containerColor: Color,
    val contentColor: Color,
)

/** Port of RN `connectionTone(state)` (`features/connection/connectionTone.ts`). */
fun connectionTone(
    phase: ConnectionPhase,
    colors: GoatColorTokens,
): ConnectionStatusTone = when (phase) {
    ConnectionPhase.CONNECTED -> ConnectionStatusTone(
        label = "Connected",
        containerColor = colors.statusOnlineSurface,
        contentColor = colors.statusOnline,
    )
    ConnectionPhase.RECONNECTING -> ConnectionStatusTone(
        label = "Reconnecting",
        containerColor = colors.warningSurface,
        contentColor = colors.warning,
    )
    ConnectionPhase.CONNECTING -> ConnectionStatusTone(
        label = "Connecting",
        containerColor = colors.focus.copy(alpha = 0.14f),
        contentColor = colors.focus,
    )
    ConnectionPhase.UNSUPPORTED -> ConnectionStatusTone(
        label = "Client not supported",
        containerColor = colors.secondarySurface,
        contentColor = colors.foregroundMuted,
    )
    ConnectionPhase.ERROR -> ConnectionStatusTone(
        label = "Connection failed",
        containerColor = colors.dangerSurface,
        contentColor = colors.danger,
    )
    ConnectionPhase.OFFLINE -> ConnectionStatusTone(
        label = "Offline",
        containerColor = colors.dangerSurface,
        contentColor = colors.danger,
    )
    ConnectionPhase.AVAILABLE -> ConnectionStatusTone(
        label = "Available",
        containerColor = colors.secondarySurface,
        contentColor = colors.foregroundMuted,
    )
}

/** Port of RN `StatusPill` paired with `connectionTone.ts`. */
@Composable
fun ConnectionStatusPill(
    tone: ConnectionStatusTone,
    modifier: Modifier = Modifier,
    compact: Boolean = false,
) {
    val tr = appCopy()
    Box(
        modifier = modifier
            .clip(CircleShape)
            .background(tone.containerColor)
            .padding(
                horizontal = if (compact) 10.dp else 12.dp,
                vertical = if (compact) 4.dp else 6.dp,
            ),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            text = tr.phrase(tone.label),
            style = PairingText.xs.copy(
                fontSize = if (compact) 12.sp else 13.sp,
                lineHeight = if (compact) 16.sp else 17.sp,
                fontWeight = FontWeight.Bold,
            ),
            color = tone.contentColor,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

/** Port of RN `ConnectionStatusDot` (`features/connection/ConnectionStatusDot.tsx`). */
@Composable
fun ConnectionStatusDot(
    phase: ConnectionPhase,
    pulse: Boolean,
    modifier: Modifier = Modifier,
    size: Dp = 10.dp,
) {
    val colors = GoatTheme.colors
    val dotColor: Color
    val haloColor: Color
    when (phase) {
        ConnectionPhase.AVAILABLE,
        ConnectionPhase.UNSUPPORTED,
        -> {
            dotColor = colors.foregroundMuted
            haloColor = colors.foregroundMuted.copy(alpha = 0.42f)
        }
        ConnectionPhase.CONNECTED -> {
            dotColor = colors.statusOnline
            haloColor = colors.statusOnline.copy(alpha = 0.48f)
        }
        ConnectionPhase.CONNECTING,
        ConnectionPhase.RECONNECTING,
        -> {
            dotColor = colors.attention
            haloColor = colors.attention.copy(alpha = 0.50f)
        }
        ConnectionPhase.OFFLINE,
        ConnectionPhase.ERROR,
        -> {
            dotColor = colors.danger
            haloColor = colors.danger.copy(alpha = 0.48f)
        }
    }
    val haloSize = size + 4.dp
    val containerSize = haloSize + 4.dp

    Box(
        modifier = modifier.size(containerSize),
        contentAlignment = Alignment.Center,
    ) {
        if (pulse) {
            Box(
                modifier = Modifier
                    .size(haloSize)
                    .alpha(0.3f)
                    .clip(CircleShape)
                    .background(haloColor),
            )
        }
        Box(
            modifier = Modifier
                .size(size)
                .clip(CircleShape)
                .background(dotColor),
        )
    }
}

/**
 * Port of RN `ConnectionEnvironmentRow` (`features/connection/ConnectionEnvironmentRow.tsx`, Android branch).
 * Stateless except for draft edit fields (`label`, `url`) synced to [environment].
 */
@Composable
fun ConnectionEnvironmentRow(
    environment: SavedEnvironment,
    expanded: Boolean,
    onToggle: () -> Unit,
    onReconnect: (String) -> Unit,
    onRemove: (String) -> Unit,
    onSetEnabled: (String, Boolean) -> Unit,
    onUpdate: (String, String, String) -> Unit,
    modifier: Modifier = Modifier,
    opensDetails: Boolean = false,
    isHub: Boolean = false,
) {
    val tr = appCopy()
    val help = connectionHelpCopy()
    val colors = GoatTheme.colors
    var label by remember(environment.environmentId, environment.label) {
        mutableStateOf(environment.label)
    }
    var url by remember(environment.environmentId, environment.displayUrl) {
        mutableStateOf(environment.displayUrl)
    }

    // GOAT Connect is disabled on this build (isGoatConnectEnabled() == false).
    val connectUnavailable = environment.isRelayManaged
    val unsupported = connectUnavailable || environment.phase == ConnectionPhase.UNSUPPORTED
    val canRetry = !connectUnavailable && environment.canRetry
    val enabled = environment.isEnabled && !unsupported
    val isRetrying = enabled && (
        environment.phase == ConnectionPhase.CONNECTING ||
            environment.phase == ConnectionPhase.RECONNECTING
        )
    val dotPhase = when {
        connectUnavailable -> ConnectionPhase.UNSUPPORTED
        enabled || unsupported -> environment.phase
        else -> ConnectionPhase.AVAILABLE
    }
    val diagnosis = if (enabled) environment.diagnosis else null
    val hasConnectionFailure = enabled && environment.connectionFailed
    val statusTraceId = if (enabled) environment.connectionErrorTraceId?.takeIf { it.isNotBlank() } else null
    val freezeNotice = if (enabled) environment.freezeNotice?.takeIf { it.isNotBlank() } else null
    val statusLabel: String = when {
        connectUnavailable -> tr(GOAT_CONNECT_UNAVAILABLE_COPY)
        !environment.isEnabled && environment.phase != ConnectionPhase.UNSUPPORTED -> tr("Off")
        environment.statusText.isNotBlank() -> help(environment.statusText)
        else -> tr.phrase(connectionTone(environment.phase, colors).label)
    }
    val toggleAccessibilityLabel = if (opensDetails) {
        tr("Manage ${environment.label}")
    } else {
        tr("${if (expanded) "Collapse" else "Expand"} details for ${environment.label}")
    }

    Column(
        modifier = modifier
            .fillMaxWidth()
            .background(colors.card),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp, vertical = 14.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Column(
                modifier = Modifier
                    .weight(1f)
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .semantics { contentDescription = toggleAccessibilityLabel }
                    .clickable(role = Role.Button, onClick = onToggle),
                verticalArrangement = Arrangement.spacedBy(2.dp, Alignment.CenterVertically),
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    ConnectionStatusDot(
                        phase = dotPhase,
                        pulse = isRetrying,
                        size = 8.dp,
                    )
                    Icon(
                        imageVector = machineKindIcon(environment.machineKind),
                        contentDescription = environment.machineKind.label,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(14.dp),
                    )
                    Text(
                        text = environment.label,
                        style = PairingText.base.copy(fontWeight = FontWeight.Bold),
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f, fill = false),
                    )
                    if (isHub) {
                        Box(
                            modifier = Modifier
                                .clip(CircleShape)
                                .background(colors.foreground)
                                .padding(horizontal = 8.dp, vertical = 2.dp),
                        ) {
                            Text(
                                text = tr("Main computer"),
                                style = PairingText.xs.copy(
                                    fontSize = 12.sp,
                                    lineHeight = 18.sp,
                                    fontWeight = FontWeight.SemiBold,
                                ),
                                color = colors.screen,
                                maxLines = 1,
                            )
                        }
                    }
                }

                if (!environment.isRelayManaged && environment.displayUrl.isNotBlank()) {
                    Text(
                        text = environment.displayUrl,
                        style = PairingText.xs,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }

                if (diagnosis != null) {
                    Text(
                        text = help(diagnosis.headline),
                        style = PairingText.xs,
                        color = colors.danger,
                        maxLines = if (expanded) Int.MAX_VALUE else 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    if (environment.retryAttempt > 0) {
                        Text(
                            text = tr("Retrying · attempt ${environment.retryAttempt}"),
                            style = PairingText.xs,
                            color = colors.foregroundMuted,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                } else if (statusLabel.isNotBlank()) {
                    EnvironmentStatusLine(
                        statusLabel = statusLabel,
                        traceId = statusTraceId,
                        isFailure = hasConnectionFailure,
                        expanded = expanded,
                        onToggle = onToggle,
                    )
                }

                if (freezeNotice != null) {
                    Text(
                        text = freezeNotice,
                        style = PairingText.xs,
                        color = colors.warning,
                        maxLines = if (expanded) Int.MAX_VALUE else 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }

            Switch(
                checked = enabled,
                onCheckedChange = { next -> onSetEnabled(environment.environmentId, next) },
                enabled = !(unsupported && !canRetry),
                colors = SwitchDefaults.colors(
                    checkedThumbColor = colors.switchActiveThumb,
                    checkedTrackColor = colors.switchActiveTrack,
                    checkedBorderColor = Color.Transparent,
                    uncheckedThumbColor = colors.switchInactiveThumb,
                    uncheckedTrackColor = colors.switchInactiveTrack,
                    uncheckedBorderColor = Color.Transparent,
                    disabledCheckedThumbColor = colors.switchActiveThumb.copy(alpha = 0.5f),
                    disabledCheckedTrackColor = colors.switchActiveTrack.copy(alpha = 0.5f),
                    disabledCheckedBorderColor = Color.Transparent,
                    disabledUncheckedThumbColor = colors.switchInactiveThumb.copy(alpha = 0.5f),
                    disabledUncheckedTrackColor = colors.switchInactiveTrack.copy(alpha = 0.5f),
                    disabledUncheckedBorderColor = Color.Transparent,
                ),
                modifier = Modifier.semantics {
                    contentDescription = tr("Enable ${environment.label}")
                },
            )

            Box(
                modifier = Modifier
                    .size(GoatTokens.MinTouchTarget)
                    .clearAndSetSemantics {}
                    .clickable(onClick = onToggle),
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    imageVector = if (opensDetails) {
                        Icons.AutoMirrored.Rounded.KeyboardArrowRight
                    } else {
                        Icons.Rounded.KeyboardArrowDown
                    },
                    contentDescription = null,
                    tint = colors.foregroundTertiary,
                    modifier = Modifier
                        .size(20.dp)
                        .rotate(if (!opensDetails && expanded) 180f else 0f),
                )
            }
        }

        AnimatedVisibility(
            visible = expanded,
            enter = fadeIn(tween(200)) + expandVertically(tween(250)),
            exit = fadeOut(tween(150)) + shrinkVertically(tween(200)),
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(start = 16.dp, end = 16.dp, bottom = 16.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                if (diagnosis != null) {
                    ConnectionDiagnosisDetails(
                        hostLabel = environment.label,
                        diagnosis = diagnosis,
                    )
                }
                if (environment.isRelayManaged) {
                    Text(
                        text = tr(GOAT_CONNECT_UNAVAILABLE_COPY),
                        style = PairingText.sm,
                        color = colors.foregroundMuted,
                    )
                } else {
                    ConnectionFormField(
                        label = tr("Label"),
                        value = label,
                        onValueChange = { label = it },
                        placeholder = tr("My MacBook"),
                        keyboardOptions = KeyboardOptions(
                            capitalization = KeyboardCapitalization.Words,
                            autoCorrectEnabled = false,
                        ),
                    )
                    ConnectionFormField(
                        label = "URL",
                        value = url,
                        onValueChange = { url = it },
                        placeholder = "192.168.1.100:8080",
                        keyboardOptions = KeyboardOptions(
                            capitalization = KeyboardCapitalization.None,
                            autoCorrectEnabled = false,
                            keyboardType = KeyboardType.Uri,
                        ),
                    )
                }

                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
                ) {
                    if (!environment.isRelayManaged) {
                        PairingPill(
                            label = tr("Save"),
                            tone = PairingPillTone.Primary,
                            onClick = {
                                onUpdate(environment.environmentId, label.trim(), url.trim())
                            },
                            modifier = Modifier.weight(1f),
                        )
                    }
                    ConnectionRowIconButton(
                        icon = Icons.Rounded.Refresh,
                        contentDescription = tr("Reconnect environment"),
                        containerColor = colors.secondarySurface,
                        contentColor = colors.onSecondarySurface,
                        disabledContainerColor = colors.secondarySurface.copy(alpha = 0.5f),
                        disabledContentColor = colors.foregroundTertiary,
                        enabled = enabled,
                        onClick = { onReconnect(environment.environmentId) },
                    )
                    ConnectionRowIconButton(
                        icon = Icons.Outlined.Delete,
                        contentDescription = tr("Remove environment"),
                        containerColor = colors.dangerSurface,
                        contentColor = colors.danger,
                        disabledContainerColor = colors.secondarySurface.copy(alpha = 0.5f),
                        disabledContentColor = colors.foregroundTertiary,
                        enabled = true,
                        onClick = { onRemove(environment.environmentId) },
                    )
                }
            }
        }
    }
}

@Composable
private fun ConnectionFormField(
    label: String,
    value: String,
    onValueChange: (String) -> Unit,
    placeholder: String,
    keyboardOptions: KeyboardOptions,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Column(
        modifier = modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Text(
            text = label.uppercase(),
            style = PairingText.xs.copy(
                fontSize = 12.sp,
                lineHeight = 16.sp,
                fontWeight = FontWeight.Bold,
                letterSpacing = 0.8.sp,
            ),
            color = colors.foregroundMuted,
            modifier = Modifier.clearAndSetSemantics {},
        )
        OutlinedTextField(
            value = value,
            onValueChange = onValueChange,
            singleLine = true,
            textStyle = PairingText.base,
            placeholder = {
                Text(
                    text = placeholder,
                    style = PairingText.base,
                    color = colors.foregroundTertiary,
                )
            },
            keyboardOptions = keyboardOptions,
            shape = RoundedCornerShape(14.dp),
            colors = OutlinedTextFieldDefaults.colors(
                focusedContainerColor = colors.groupedCard,
                unfocusedContainerColor = colors.groupedCard,
                focusedBorderColor = colors.focus,
                unfocusedBorderColor = colors.border,
                focusedTextColor = colors.foreground,
                unfocusedTextColor = colors.foreground,
                cursorColor = colors.focus,
            ),
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 54.dp)
                .semantics { contentDescription = label },
        )
    }
}

@Composable
private fun ConnectionRowIconButton(
    icon: ImageVector,
    contentDescription: String,
    containerColor: Color,
    contentColor: Color,
    disabledContainerColor: Color,
    disabledContentColor: Color,
    enabled: Boolean,
    onClick: () -> Unit,
) {
    Box(
        modifier = Modifier
            .size(GoatTokens.MinTouchTarget)
            .clip(CircleShape)
            .background(if (enabled) containerColor else disabledContainerColor)
            .semantics { this.contentDescription = contentDescription }
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Icon(
            imageVector = icon,
            contentDescription = null,
            tint = if (enabled) contentColor else disabledContentColor,
            modifier = Modifier.size(24.dp),
        )
    }
}
