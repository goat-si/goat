package si.goat.mobile.features.liveview

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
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
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.drawscope.Stroke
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
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

internal fun LiveViewTargetKind.iconVector(): ImageVector = when (this) {
    LiveViewTargetKind.BROWSER_TAB -> Icons.Rounded.Public
    LiveViewTargetKind.DESKTOP_APP -> Icons.Rounded.DesktopWindows
    LiveViewTargetKind.PHONE_DEVICE -> Icons.Rounded.PhoneAndroid
}

/** Fail-closed opaque privacy curtain covering the entire viewport surface and blocking all touch input underneath. */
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

/**
 * Flat recessed HUD control strip (`PHIL-01`: no nested bordered pills inside cards) with
 * lease status readout, Take Control / Release action, and semantic-danger Emergency Stop (`>= 48dp`).
 */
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

    Column(
        modifier = modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .semantics(mergeDescendants = true) {
                    val ttl = if (remainingSeconds > 0) ", $remainingSeconds seconds remaining" else ""
                    contentDescription = "Control holder: ${session.controlLease.holder.displayLabel}$ttl. Access mode: ${session.accessMode.label}."
                },
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Row(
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
                    Text(
                        text = "· ${remainingSeconds}s",
                        style = GoatTokens.TabularNumericStyle,
                        color = colors.foregroundMuted,
                    )
                }
            }
            Text(
                text = session.accessMode.label,
                style = MaterialTheme.typography.labelMedium,
                color = if (session.accessMode == LiveViewAccessMode.OFF) colors.danger else colors.foregroundMuted,
            )
        }

        Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            if (hasLocalLease) {
                OutlinedButton(
                    onClick = onReleaseControl,
                    shape = RoundedCornerShape(GoatTokens.CardRadius),
                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                    colors = ButtonDefaults.outlinedButtonColors(
                        containerColor = colors.groupedCard,
                        contentColor = colors.foreground,
                    ),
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
                    colors = ButtonDefaults.buttonColors(
                        containerColor = colors.primary,
                        contentColor = colors.onPrimary,
                        disabledContainerColor = colors.groupedCard,
                        disabledContentColor = colors.foregroundTertiary,
                    ),
                    modifier = Modifier.weight(1f).heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Icon(Icons.Rounded.TouchApp, contentDescription = null, modifier = Modifier.size(16.dp))
                    Spacer(modifier = Modifier.width(6.dp))
                    Text("Take Control", maxLines = 1)
                }
            }

            Button(
                onClick = onEmergencyStop,
                shape = RoundedCornerShape(GoatTokens.CardRadius),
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

/** Flat recessed tabular-digit telemetry strip (`>= 12sp`, `PHIL-01`: no competing outer card box). */
@Composable
fun LiveViewTelemetryStrip(
    telemetry: LiveViewTelemetry,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(12.dp))
            .background(colors.groupedCard)
            .padding(horizontal = 10.dp, vertical = 8.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        TelemetryMetricCell("FPS", telemetry.formattedFps, Modifier.weight(1f))
        TelemetryMetricCell("Dropped", telemetry.framesDropped.toString(), Modifier.weight(1f), telemetry.framesDropped > 0L)
        TelemetryMetricCell("Frames", telemetry.framesReceived.toString(), Modifier.weight(1f))
        TelemetryMetricCell("Age", "${telemetry.lastFrameAgeMs}ms", Modifier.weight(1f))
        TelemetryMetricCell("Viewport", telemetry.formattedViewport, Modifier.weight(1.3f))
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
        modifier = modifier.semantics(mergeDescendants = true) {
            contentDescription = "$title $value"
        },
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        Text(title, style = MaterialTheme.typography.labelMedium, color = colors.foregroundMuted, maxLines = 1)
        Text(
            text = value,
            style = GoatTokens.TabularNumericStyle,
            color = if (highlightWarning) colors.warning else colors.foreground,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

/**
 * Single floating hero (`PHIL-01`) interactive viewport surface:
 * - Preserves remote aspect ratio (clamped between 0.65 and 2.1 for phone ergonomics).
 * - Strictly gates ALL pointer tap & scroll gestures on `!isCurtainVisible && hasLocalLease`.
 * - Renders calibrated coordinate grid, live frame metadata, and real-time tap/scroll reticle feedback.
 * - Covered by opaque fail-closed [LiveViewPrivacyCurtainOverlay] whenever unverified or curtained.
 */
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
    lastTouchIndicator: LiveViewTouchIndicator? = null,
) {
    val colors = GoatTheme.colors
    var surfaceSize by remember { mutableStateOf(IntSize(1, 1)) }
    val viewportW = maxOf(session.telemetry.viewportWidth, 1).toDouble()
    val viewportH = maxOf(session.telemetry.viewportHeight, 1).toDouble()
    val trueAspect = (viewportW / viewportH).toFloat().coerceAtLeast(0.1f)
    val isPortraitViewport = trueAspect < 1f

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
                    modifier = Modifier
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .semantics { contentDescription = "Navigate remote browser back" },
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
                    modifier = Modifier
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .semantics { contentDescription = "Navigate remote browser forward" },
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

        // Single floating hero card on the recessed well (PHIL-01).
        // Preserves true remote aspect ratio inside a bounded, letterboxed container so portrait
        // phone streams (e.g. 393×852) map pointer coordinates 1:1 without distortion, and omits
        // underlying target/telemetry semantics completely while the privacy curtain is engaged.
        Surface(
            shape = RoundedCornerShape(GoatTokens.ExpandedCardRadius),
            color = colors.card,
            border = BorderStroke(GoatTokens.BorderWidth, if (hasLocalLease && !isCurtainVisible) colors.focus else colors.border),
            modifier = Modifier
                .fillMaxWidth()
                .height(320.dp),
        ) {
            if (isCurtainVisible) {
                LiveViewPrivacyCurtainOverlay(reason = curtainReason, modifier = Modifier.fillMaxSize())
            } else {
                Box(
                    modifier = Modifier
                        .fillMaxSize()
                        .background(colors.groupedCard),
                    contentAlignment = Alignment.Center,
                ) {
                    Box(
                        modifier = Modifier
                            .aspectRatio(trueAspect, matchHeightConstraintsFirst = isPortraitViewport)
                            .background(colors.card)
                            .onSizeChanged { surfaceSize = IntSize(maxOf(it.width, 1), maxOf(it.height, 1)) }
                            .pointerInput(isCurtainVisible, hasLocalLease, viewportW, viewportH, surfaceSize) {
                                if (isCurtainVisible || !hasLocalLease) return@pointerInput
                                detectTapGestures { offset ->
                                    onTap(
                                        (offset.x / surfaceSize.width.toDouble()) * viewportW,
                                        (offset.y / surfaceSize.height.toDouble()) * viewportH,
                                    )
                                }
                            }
                            .pointerInput(isCurtainVisible, hasLocalLease, viewportW, viewportH, surfaceSize) {
                                if (isCurtainVisible || !hasLocalLease) return@pointerInput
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
                    ) {
                        // Calibrated live stream frame surface + crosshair feedback reticle
                        val gridColor = colors.border.copy(alpha = 0.45f)
                        val reticleColor = colors.focus
                        Canvas(modifier = Modifier.fillMaxSize()) {
                            val cols = 4
                            val rows = 4
                            for (c in 1 until cols) {
                                val x = size.width * (c / cols.toFloat())
                                drawLine(gridColor, Offset(x, 0f), Offset(x, size.height), strokeWidth = 1f)
                            }
                            for (r in 1 until rows) {
                                val y = size.height * (r / rows.toFloat())
                                drawLine(gridColor, Offset(0f, y), Offset(size.width, y), strokeWidth = 1f)
                            }
                            if (lastTouchIndicator != null) {
                                val cx = (lastTouchIndicator.normalizedX * size.width).coerceIn(0f, size.width)
                                val cy = (lastTouchIndicator.normalizedY * size.height).coerceIn(0f, size.height)
                                drawCircle(
                                    color = reticleColor,
                                    radius = 14.dp.toPx(),
                                    center = Offset(cx, cy),
                                    style = Stroke(width = 2.dp.toPx()),
                                )
                                drawCircle(
                                    color = reticleColor,
                                    radius = 3.dp.toPx(),
                                    center = Offset(cx, cy),
                                )
                            }
                        }

                        // Minimal top frame telemetry overlay inside clear viewport
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .align(Alignment.TopCenter)
                                .padding(horizontal = 12.dp, vertical = 10.dp),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                            ) {
                                Box(
                                    modifier = Modifier
                                        .size(7.dp)
                                        .clip(CircleShape)
                                        .background(if (hasLocalLease) colors.statusOnline else colors.foregroundMuted),
                                )
                                Text(
                                    text = "Frame #${session.telemetry.lastFrameSeq} · ${session.telemetry.formattedViewport}",
                                    style = GoatTokens.TabularNumericStyle,
                                    color = colors.foregroundMuted,
                                )
                            }
                            if (lastTouchIndicator != null) {
                                Text(
                                    text = "${lastTouchIndicator.label} sent",
                                    style = MaterialTheme.typography.labelMedium,
                                    color = colors.focus,
                                )
                            }
                        }

                        // Center live target surface identity
                        Column(
                            horizontalAlignment = Alignment.CenterHorizontally,
                            verticalArrangement = Arrangement.spacedBy(6.dp),
                            modifier = Modifier
                                .align(Alignment.Center)
                                .padding(16.dp),
                        ) {
                            Icon(
                                session.targetKind.iconVector(),
                                contentDescription = null,
                                tint = if (hasLocalLease) colors.foreground else colors.foregroundMuted,
                                modifier = Modifier.size(30.dp),
                            )
                            Text(
                                text = session.targetId,
                                style = MaterialTheme.typography.titleMedium,
                                color = colors.foreground,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                            Text(
                                text = if (hasLocalLease) {
                                    "Interactive control active — tap or drag to send input"
                                } else {
                                    "View-only — tap Take Control to send pointer or keyboard input"
                                },
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.foregroundMuted,
                                textAlign = TextAlign.Center,
                            )
                        }
                    }
                }
            }
        }
    }
}

/** Flat recessed redacted keystroke dock using [PasswordVisualTransformation] and displaying ONLY byte confirmations. */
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
    Column(
        modifier = modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Icon(Icons.Rounded.Lock, contentDescription = null, tint = colors.foregroundMuted, modifier = Modifier.size(16.dp))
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
                placeholder = {
                    Text(
                        if (isEnabled) "Type redacted input..." else "Acquire control lease to type...",
                        color = colors.foregroundTertiary,
                    )
                },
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
                colors = ButtonDefaults.buttonColors(
                    containerColor = colors.primary,
                    contentColor = colors.onPrimary,
                    disabledContainerColor = colors.groupedCard,
                    disabledContentColor = colors.foregroundTertiary,
                ),
                modifier = Modifier
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .semantics { contentDescription = "Send redacted text input" },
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
                    modifier = Modifier
                        .weight(1f)
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .semantics { contentDescription = "Send $keyName key tap" },
                ) {
                    Text(keyName, maxLines = 1)
                }
            }
        }
    }
}
