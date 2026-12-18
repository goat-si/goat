package si.goat.mobile.features.liveview

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.ArrowUpward
import androidx.compose.material.icons.rounded.BackHand
import androidx.compose.material.icons.rounded.Block
import androidx.compose.material.icons.rounded.ChevronLeft
import androidx.compose.material.icons.rounded.ChevronRight
import androidx.compose.material.icons.rounded.DesktopWindows
import androidx.compose.material.icons.rounded.GppMaybe
import androidx.compose.material.icons.rounded.Key
import androidx.compose.material.icons.rounded.Lock
import androidx.compose.material.icons.rounded.PhoneAndroid
import androidx.compose.material.icons.rounded.Public
import androidx.compose.material.icons.rounded.Shield
import androidx.compose.material.icons.rounded.StopCircle
import androidx.compose.material.icons.rounded.TouchApp
import androidx.compose.material.icons.rounded.VisibilityOff
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import si.goat.mobile.ui.components.GoatSemanticBadge
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

internal fun LiveViewTargetKind.iconVector(): ImageVector = when (this) {
    LiveViewTargetKind.BROWSER_TAB -> Icons.Rounded.Public
    LiveViewTargetKind.DESKTOP_APP -> Icons.Rounded.DesktopWindows
    LiveViewTargetKind.PHONE_DEVICE -> Icons.Rounded.PhoneAndroid
}

/** Fail-closed privacy curtain covering the entire viewport surface and blocking all touch input underneath. */
@Composable
fun LiveViewPrivacyCurtainOverlay(
    reason: PrivacyCurtainReason,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val icon = when (reason) {
        PrivacyCurtainReason.ACCESS_OFF -> Icons.Rounded.Block
        PrivacyCurtainReason.SCREEN_LOCKED -> Icons.Rounded.Lock
        PrivacyCurtainReason.SECURE_FIELD -> Icons.Rounded.Key
        PrivacyCurtainReason.PRIVATE_WINDOW -> Icons.Rounded.VisibilityOff
        PrivacyCurtainReason.PERMISSION_MISSING, PrivacyCurtainReason.APP_NOT_APPROVED -> Icons.Rounded.GppMaybe
        PrivacyCurtainReason.AWAITING_VERIFICATION, PrivacyCurtainReason.UNKNOWN -> Icons.Rounded.Shield
    }
    val accentColor = when (reason) {
        PrivacyCurtainReason.ACCESS_OFF -> colors.danger
        PrivacyCurtainReason.PERMISSION_MISSING, PrivacyCurtainReason.APP_NOT_APPROVED,
        PrivacyCurtainReason.SECURE_FIELD,
        -> colors.warning
        PrivacyCurtainReason.AWAITING_VERIFICATION, PrivacyCurtainReason.SCREEN_LOCKED,
        PrivacyCurtainReason.PRIVATE_WINDOW, PrivacyCurtainReason.UNKNOWN,
        -> colors.foreground
    }

    Box(
        modifier = modifier
            .fillMaxSize()
            .background(colors.card)
            .pointerInput(Unit) {
                awaitPointerEventScope {
                    while (true) {
                        awaitPointerEvent().changes.forEach { it.consume() }
                    }
                }
            }
            .semantics(mergeDescendants = true) {
                contentDescription = "Privacy curtain active: ${reason.title}. ${reason.guidance}"
            }
            .padding(24.dp),
        contentAlignment = Alignment.Center,
    ) {
        Column(
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(10.dp),
            modifier = Modifier.widthIn(max = 300.dp),
        ) {
            Icon(icon, contentDescription = null, tint = accentColor, modifier = Modifier.size(30.dp))
            Text(reason.title, style = MaterialTheme.typography.titleMedium, color = colors.foreground, textAlign = TextAlign.Center)
            Text(reason.guidance, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted, textAlign = TextAlign.Center)
        }
    }
}

/** Control lease status badge, Take Control / Release action, and semantic-danger Emergency Stop (`>= 48dp`). */
@Composable
fun LiveViewControlBar(
    session: LiveViewSession,
    isCurtainVisible: Boolean,
    hasLocalLease: Boolean,
    remainingSeconds: Int,
    onTakeControl: () -> Unit,
    onReleaseControl: () -> Unit,
    onEmergencyStop: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val leaseColor = when (session.controlLease.holder) {
        ControlLeaseHolder.LOCAL_OPERATOR -> colors.statusOnline
        ControlLeaseHolder.AGENT -> colors.focus
        ControlLeaseHolder.REMOTE_VIEWER -> colors.warning
        ControlLeaseHolder.NONE -> colors.foregroundMuted
    }

    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Surface(
                    shape = RoundedCornerShape(999.dp),
                    color = colors.groupedCard,
                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                ) {
                    Row(
                        modifier = Modifier.padding(horizontal = 10.dp, vertical = 5.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Box(modifier = Modifier.size(8.dp).clip(CircleShape).background(leaseColor))
                        Text(
                            text = "Control: ${session.controlLease.holder.displayLabel}",
                            style = MaterialTheme.typography.labelMedium,
                            color = colors.foreground,
                        )
                        if (remainingSeconds > 0) {
                            Text("· ${remainingSeconds}s", style = GoatTokens.TabularNumericStyle, color = colors.foregroundMuted)
                        }
                    }
                }
                GoatSemanticBadge(session.accessMode.label, containerColor = colors.groupedCard, contentColor = colors.foregroundMuted)
            }

            Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                if (hasLocalLease) {
                    OutlinedButton(
                        onClick = onReleaseControl,
                        shape = RoundedCornerShape(GoatTokens.CardRadius),
                        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                        colors = ButtonDefaults.outlinedButtonColors(contentColor = colors.foreground),
                        modifier = Modifier.weight(1f).heightIn(min = GoatTokens.MinTouchTarget),
                    ) {
                        Icon(Icons.Rounded.BackHand, contentDescription = null, modifier = Modifier.size(16.dp))
                        Spacer(modifier = Modifier.width(6.dp))
                        Text("Release", maxLines = 1)
                    }
                } else {
                    Button(
                        onClick = onTakeControl,
                        enabled = !isCurtainVisible && session.accessMode == LiveViewAccessMode.CONTROL,
                        shape = RoundedCornerShape(GoatTokens.CardRadius),
                        colors = ButtonDefaults.buttonColors(containerColor = colors.primary, contentColor = colors.onPrimary),
                        modifier = Modifier.weight(1f).heightIn(min = GoatTokens.MinTouchTarget),
                    ) {
                        Icon(Icons.Rounded.TouchApp, contentDescription = null, modifier = Modifier.size(16.dp))
                        Spacer(modifier = Modifier.width(6.dp))
                        Text("Take Control", maxLines = 1)
                    }
                }

                Button(
                    onClick = onEmergencyStop,
                    shape = RoundedCornerShape(999.dp),
                    colors = ButtonDefaults.buttonColors(containerColor = colors.danger, contentColor = colors.onPrimary),
                    modifier = Modifier
                        .weight(1f)
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .semantics { contentDescription = "Emergency Stop: immediately revoke control and disable live access" },
                ) {
                    Icon(Icons.Rounded.StopCircle, contentDescription = null, modifier = Modifier.size(16.dp))
                    Spacer(modifier = Modifier.width(6.dp))
                    Text("Emergency Stop", maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
        }
    }
}

/** Tabular-digit telemetry strip displaying FPS, Dropped, Received, Age ms, and Viewport W×H. */
@Composable
fun LiveViewTelemetryStrip(
    telemetry: LiveViewTelemetry,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier.fillMaxWidth(),
    ) {
        Row(modifier = Modifier.fillMaxWidth().padding(10.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            TelemetryMetricCell("FPS", telemetry.formattedFps, Modifier.weight(1f))
            TelemetryMetricCell("Dropped", telemetry.framesDropped.toString(), Modifier.weight(1f), telemetry.framesDropped > 0L)
            TelemetryMetricCell("Received", telemetry.framesReceived.toString(), Modifier.weight(1f))
            TelemetryMetricCell("Age", "${telemetry.lastFrameAgeMs}ms", Modifier.weight(1f))
            TelemetryMetricCell("Viewport", telemetry.formattedViewport, Modifier.weight(1.2f))
        }
    }
}

@Composable
private fun TelemetryMetricCell(
    title: String,
    value: String,
    modifier: Modifier = Modifier,
    highlightWarning: Boolean = false,
) {
    val colors = GoatTheme.colors
    Column(
        modifier = modifier,
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        Text(title, style = MaterialTheme.typography.labelSmall, color = colors.foregroundMuted, maxLines = 1)
        Text(
            text = value,
            style = GoatTokens.TabularNumericStyle,
            color = if (highlightWarning) colors.warning else colors.foreground,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

/** Interactive touch & scroll viewport covered by the fail-closed Privacy Curtain whenever unverified. */
@Composable
fun LiveViewViewportSurface(
    session: LiveViewSession,
    isCurtainVisible: Boolean,
    curtainReason: PrivacyCurtainReason,
    hasLocalLease: Boolean,
    onTap: (Double, Double) -> Unit,
    onScroll: (Double, Double, Double, Double) -> Unit,
    onHistoryNavigate: (Boolean) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    var surfaceSize by remember { mutableStateOf(IntSize(1, 1)) }
    val viewportW = maxOf(session.telemetry.viewportWidth, 1).toDouble()
    val viewportH = maxOf(session.telemetry.viewportHeight, 1).toDouble()

    Column(modifier = modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (session.targetKind == LiveViewTargetKind.BROWSER_TAB) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                OutlinedButton(
                    onClick = { onHistoryNavigate(true) },
                    enabled = hasLocalLease && !isCurtainVisible,
                    shape = RoundedCornerShape(12.dp),
                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                    colors = ButtonDefaults.outlinedButtonColors(contentColor = colors.foreground),
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Icon(Icons.Rounded.ChevronLeft, contentDescription = null, modifier = Modifier.size(18.dp))
                    Text("Back")
                }
                OutlinedButton(
                    onClick = { onHistoryNavigate(false) },
                    enabled = hasLocalLease && !isCurtainVisible,
                    shape = RoundedCornerShape(12.dp),
                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                    colors = ButtonDefaults.outlinedButtonColors(contentColor = colors.foreground),
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text("Forward")
                    Icon(Icons.Rounded.ChevronRight, contentDescription = null, modifier = Modifier.size(18.dp))
                }
                Spacer(modifier = Modifier.weight(1f))
                Text(
                    text = session.targetId,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }

        Surface(
            shape = RoundedCornerShape(GoatTokens.CardRadius),
            color = colors.groupedCard,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            modifier = Modifier.fillMaxWidth().height(260.dp),
        ) {
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .onSizeChanged { surfaceSize = IntSize(maxOf(it.width, 1), maxOf(it.height, 1)) },
            ) {
                Box(
                    modifier = Modifier
                        .fillMaxSize()
                        .pointerInput(isCurtainVisible, viewportW, viewportH, surfaceSize) {
                            if (isCurtainVisible) return@pointerInput
                            detectTapGestures { offset ->
                                onTap(
                                    (offset.x / surfaceSize.width.toDouble()) * viewportW,
                                    (offset.y / surfaceSize.height.toDouble()) * viewportH,
                                )
                            }
                        }
                        .pointerInput(isCurtainVisible, viewportW, viewportH, surfaceSize) {
                            if (isCurtainVisible) return@pointerInput
                            var dragDx = 0.0
                            var dragDy = 0.0
                            var lastX = 0.0
                            var lastY = 0.0
                            detectDragGestures(
                                onDragStart = { start ->
                                    dragDx = 0.0
                                    dragDy = 0.0
                                    lastX = start.x.toDouble()
                                    lastY = start.y.toDouble()
                                },
                                onDrag = { change, amount ->
                                    change.consume()
                                    dragDx += amount.x.toDouble()
                                    dragDy += amount.y.toDouble()
                                    lastX = change.position.x.toDouble()
                                    lastY = change.position.y.toDouble()
                                },
                                onDragEnd = {
                                    onScroll(
                                        (lastX / surfaceSize.width.toDouble()) * viewportW,
                                        (lastY / surfaceSize.height.toDouble()) * viewportH,
                                        dragDx,
                                        dragDy,
                                    )
                                },
                            )
                        },
                    contentAlignment = Alignment.Center,
                ) {
                    Column(
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                        modifier = Modifier.padding(16.dp),
                    ) {
                        Icon(session.targetKind.iconVector(), contentDescription = null, tint = colors.foregroundMuted, modifier = Modifier.size(34.dp))
                        Text(session.targetId, style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                        Text(
                            text = if (hasLocalLease) "Tap or drag to send clamped input" else "Acquire control lease to interact",
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foregroundMuted,
                        )
                    }
                }

                if (isCurtainVisible) {
                    LiveViewPrivacyCurtainOverlay(reason = curtainReason, modifier = Modifier.matchParentSize())
                }
            }
        }
    }
}

/** Redacted keystroke dock using [PasswordVisualTransformation] and displaying ONLY redacted byte confirmations. */
@Composable
fun LiveViewRedactedKeystrokeDock(
    secureText: String,
    keystrokeState: RedactedKeystrokeState,
    isEnabled: Boolean,
    onSecureTextChange: (String) -> Unit,
    onSendText: () -> Unit,
    onSendKey: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    Icon(Icons.Rounded.Lock, contentDescription = null, tint = colors.foreground, modifier = Modifier.size(16.dp))
                    Text("Redacted Input", style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                }
                keystrokeState.confirmationLabel?.let { confirmation ->
                    Text(confirmation, style = GoatTokens.TabularNumericStyle, color = colors.statusOnline)
                }
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                OutlinedTextField(
                    value = secureText,
                    onValueChange = onSecureTextChange,
                    enabled = isEnabled,
                    singleLine = true,
                    placeholder = { Text("Type redacted input...", color = colors.foregroundTertiary) },
                    visualTransformation = PasswordVisualTransformation(),
                    keyboardOptions = KeyboardOptions(autoCorrectEnabled = false, keyboardType = KeyboardType.Password),
                    shape = RoundedCornerShape(12.dp),
                    colors = OutlinedTextFieldDefaults.colors(
                        focusedBorderColor = colors.focus,
                        unfocusedBorderColor = colors.border,
                        focusedContainerColor = colors.groupedCard,
                        unfocusedContainerColor = colors.groupedCard,
                        disabledContainerColor = colors.groupedCard,
                        focusedTextColor = colors.foreground,
                        unfocusedTextColor = colors.foreground,
                    ),
                    modifier = Modifier.weight(1f).heightIn(min = GoatTokens.MinTouchTarget),
                )

                Button(
                    onClick = onSendText,
                    enabled = isEnabled && secureText.isNotEmpty(),
                    shape = RoundedCornerShape(GoatTokens.CardRadius),
                    colors = ButtonDefaults.buttonColors(containerColor = colors.primary, contentColor = colors.onPrimary),
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Icon(Icons.Rounded.ArrowUpward, contentDescription = null, modifier = Modifier.size(16.dp))
                    Spacer(modifier = Modifier.width(4.dp))
                    Text("Send")
                }
            }

            Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                listOf("Return", "Escape", "Tab").forEach { keyName ->
                    OutlinedButton(
                        onClick = { onSendKey(keyName) },
                        enabled = isEnabled,
                        shape = RoundedCornerShape(12.dp),
                        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                        colors = ButtonDefaults.outlinedButtonColors(contentColor = colors.foreground),
                        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                    ) {
                        Text(keyName)
                    }
                }
            }
        }
    }
}
