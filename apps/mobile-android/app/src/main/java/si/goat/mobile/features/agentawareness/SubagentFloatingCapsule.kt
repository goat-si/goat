package si.goat.mobile.features.agentawareness

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.FormatListNumbered
import androidx.compose.material.icons.outlined.Group
import androidx.compose.material.icons.outlined.KeyboardArrowDown
import androidx.compose.material.icons.outlined.Public
import androidx.compose.material.icons.outlined.Smartphone
import androidx.compose.material3.Icon
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.ripple
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * One floating capsule with flat segments (no inner pills, no dividers) plus optional sibling
 * Scroll-to-end circle button.
 *
 * RN truth:
 * - apps/mobile/src/features/threads/floating-working-control.tsx:74-88,214-294,347-397,691-719
 * - apps/mobile/src/features/threads/floating-working-status.ts:38-70,252-273
 */
@Composable
fun SubagentFloatingCapsule(
    pill: SubagentPillSegment?,
    statusLabel: String?,
    stopAction: CapsuleStopAction?,
    onOpenAgents: () -> Unit,
    onStop: (CapsuleStopAction) -> Unit,
    modifier: Modifier = Modifier,
) {
    val syntheticStatus = statusLabel?.let { label ->
        if (stopAction?.kind == CapsuleStopKind.FORCE_STOP) {
            FloatingWorkingStatus.Stop(label = label, unresponsive = true, action = stopAction)
        } else {
            FloatingWorkingStatus.Preparing(label = label)
        }
    }
    SubagentFloatingCapsule(
        status = syntheticStatus,
        pill = pill,
        stopAction = stopAction,
        onOpenAgents = onOpenAgents,
        onStop = onStop,
        renderPlainLabelOnly = syntheticStatus is FloatingWorkingStatus.Preparing,
        modifier = modifier,
    )
}

/**
 * Full stateless floating working control covering all 10 [FloatingWorkingStatus] kinds,
 * Pi extension status, device/browser previews, agents pill, queue segment, Stop/Force stop,
 * and the sibling Scroll-to-end circle button.
 */
@Composable
fun SubagentFloatingCapsule(
    status: FloatingWorkingStatus?,
    pill: SubagentPillSegment?,
    stopAction: CapsuleStopAction? = null,
    extensionStatus: ExtensionStatusSummary? = null,
    devicePreviewCount: Int = 0,
    browserTabCount: Int = 0,
    queuedCount: Int = 0,
    showScrollToEnd: Boolean = false,
    nowMs: Long = System.currentTimeMillis(),
    onOpenBackgroundWork: (() -> Unit)? = null,
    onOpenAgents: (() -> Unit)? = null,
    onOpenQueue: (() -> Unit)? = null,
    onOpenDevicePreview: (() -> Unit)? = null,
    onOpenBrowserPreview: (() -> Unit)? = null,
    onOpenChildInput: ((String) -> Unit)? = null,
    onOpenExtensionStatus: ((ExtensionStatusSummary) -> Unit)? = null,
    onPressHeldStatus: ((FloatingWorkingStatus.Held) -> Unit)? = null,
    onReconnect: (() -> Unit)? = null,
    onScrollToEnd: (() -> Unit)? = null,
    onStop: ((CapsuleStopAction) -> Unit)? = null,
    renderPlainLabelOnly: Boolean = false,
    modifier: Modifier = Modifier,
) {
    val showDevice = devicePreviewCount > 0 && onOpenDevicePreview != null
    val showBrowser = browserTabCount > 0 && onOpenBrowserPreview != null
    val showAgents = pill != null && onOpenAgents != null
    val showQueue = queuedCount > 0 && onOpenQueue != null
    val showScroll = showScrollToEnd && onScrollToEnd != null
    val effectiveAction = stopAction ?: when (status) {
        is FloatingWorkingStatus.Stop -> status.action
        is FloatingWorkingStatus.Background -> status.action
        else -> null
    }
    val hasCapsule = status != null ||
        extensionStatus != null ||
        showDevice ||
        showBrowser ||
        showAgents ||
        showQueue ||
        effectiveAction != null
    if (!hasCapsule && !showScroll) return

    val colors = GoatTheme.colors
    val touchRipple = ripple()
    val previewCompact = status != null || showAgents || showQueue || (showDevice && showBrowser)

    Row(
        modifier = modifier,
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        if (hasCapsule) {
            Surface(
                modifier = Modifier.weight(1f, fill = false),
                shape = RoundedCornerShape(50),
                color = colors.card,
                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            ) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    if (status != null) {
                        FloatingStatusSegment(
                            status = status,
                            nowMs = nowMs,
                            plainLabelOnly = renderPlainLabelOnly,
                            onOpenBackgroundWork = onOpenBackgroundWork,
                            onOpenChildInput = onOpenChildInput,
                            onOpenExtensionStatus = onOpenExtensionStatus,
                            onPressHeldStatus = onPressHeldStatus,
                            onReconnect = onReconnect,
                            modifier = Modifier.weight(1f, fill = false),
                        )
                    }
                    if (extensionStatus != null) {
                        val extInteraction = remember { MutableInteractionSource() }
                        Row(
                            modifier = Modifier
                                .heightIn(min = 48.dp)
                                .then(
                                    if (onOpenExtensionStatus != null) {
                                        Modifier.clickable(
                                            interactionSource = extInteraction,
                                            indication = touchRipple,
                                            onClickLabel = "Shows the full Pi status",
                                            role = Role.Button,
                                            onClick = { onOpenExtensionStatus(extensionStatus) },
                                        )
                                    } else {
                                        Modifier
                                    },
                                )
                                .semantics { contentDescription = extensionStatus.label }
                                .padding(horizontal = 12.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Text(
                                text = extensionStatus.label,
                                color = colors.foreground,
                                fontSize = 12.sp,
                                fontWeight = FontWeight.Medium,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                    if (showDevice) {
                        PreviewSegmentButton(
                            icon = Icons.Outlined.Smartphone,
                            count = devicePreviewCount,
                            compact = previewCompact,
                            accessibilityLabel = if (devicePreviewCount == 1) "View device" else "View $devicePreviewCount devices",
                            clickLabel = "Watch and control devices open in this thread",
                            expandedText = if (devicePreviewCount == 1) "One device open" else "$devicePreviewCount devices open",
                            onClick = onOpenDevicePreview!!,
                        )
                    }
                    if (showBrowser) {
                        PreviewSegmentButton(
                            icon = Icons.Outlined.Public,
                            count = browserTabCount,
                            compact = previewCompact,
                            accessibilityLabel = if (browserTabCount == 1) "View browser" else "View $browserTabCount browser tabs",
                            clickLabel = "Watch and control browser tabs open in this thread",
                            expandedText = if (browserTabCount == 1) "One tab open" else "$browserTabCount tabs open",
                            onClick = onOpenBrowserPreview!!,
                        )
                    }
                    if (showAgents) {
                        val agentsInteraction = remember { MutableInteractionSource() }
                        Row(
                            modifier = Modifier
                                .sizeIn(minWidth = 48.dp, minHeight = 48.dp)
                                .clickable(
                                    interactionSource = agentsInteraction,
                                    indication = touchRipple,
                                    onClickLabel = "Opens this turn's agents",
                                    role = Role.Button,
                                    onClick = onOpenAgents!!,
                                )
                                .semantics { contentDescription = pill!!.accessibilityLabel }
                                .padding(horizontal = 12.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.Group,
                                contentDescription = null,
                                modifier = Modifier.size(16.dp),
                                tint = colors.foregroundMuted,
                            )
                            Text(
                                text = pill!!.label,
                                modifier = Modifier.padding(start = 6.dp),
                                color = colors.foreground,
                                fontSize = 12.sp,
                                fontWeight = FontWeight.Medium,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                style = GoatTokens.TabularNumericStyle,
                            )
                        }
                    }
                    if (showQueue) {
                        val queueInteraction = remember { MutableInteractionSource() }
                        Row(
                            modifier = Modifier
                                .sizeIn(minWidth = 48.dp, minHeight = 48.dp)
                                .clickable(
                                    interactionSource = queueInteraction,
                                    indication = touchRipple,
                                    onClickLabel = "Opens queued messages for reordering, steering, or removal",
                                    role = Role.Button,
                                    onClick = onOpenQueue!!,
                                )
                                .semantics { contentDescription = "Open queue, $queuedCount messages" }
                                .padding(horizontal = 12.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.FormatListNumbered,
                                contentDescription = null,
                                modifier = Modifier.size(14.dp),
                                tint = colors.foregroundMuted,
                            )
                            Text(
                                text = "$queuedCount queued",
                                color = colors.foreground,
                                fontSize = 12.sp,
                                fontWeight = FontWeight.Medium,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                style = GoatTokens.TabularNumericStyle,
                            )
                        }
                    }
                    if (effectiveAction != null && onStop != null) {
                        CapsuleStopSegment(action = effectiveAction, onStop = { onStop(effectiveAction) })
                    }
                }
            }
        }
        if (showScroll) {
            val scrollInteraction = remember { MutableInteractionSource() }
            Surface(
                shape = CircleShape,
                color = colors.card,
                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            ) {
                Box(
                    modifier = Modifier
                        .size(48.dp)
                        .clickable(
                            interactionSource = scrollInteraction,
                            indication = touchRipple,
                            role = Role.Button,
                            onClick = onScrollToEnd!!,
                        )
                        .semantics { contentDescription = "Scroll to end" },
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(
                        imageVector = Icons.Outlined.KeyboardArrowDown,
                        contentDescription = null,
                        modifier = Modifier.size(20.dp),
                        tint = colors.foreground,
                    )
                }
            }
        }
    }
}

/**
 * Navigator-wired capsule mount for the thread screen (lane A3 hook).
 * Gates every destination on `navigator.canOpen` / `navigator.canDraw` so unregistered routes stay hidden.
 * RN truth: apps/mobile/src/features/threads/ThreadDetailScreen.tsx:608-638,763-769,837-848,1632-1666.
 */
@Composable
fun SubagentFloatingCapsule(
    viewModel: AgentAwarenessViewModel,
    threadRef: GoatThreadRef,
    showScrollToEnd: Boolean = false,
    onScrollToEnd: (() -> Unit)? = null,
    onReconnect: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val navigator = LocalGoatNavigator.current
    SubagentFloatingCapsuleWithDialogs(
        viewModel = viewModel,
        showScrollToEnd = showScrollToEnd,
        onOpenBackgroundWork = if (navigator.canOpen(GoatRouteName.ThreadBackgroundWork)) {
            { navigator.push(GoatRoute.ThreadBackgroundWork(threadRef)) }
        } else {
            null
        },
        onOpenAgents = if (navigator.canOpen(GoatRouteName.ThreadAgents)) {
            { navigator.push(GoatRoute.ThreadAgents(threadRef)) }
        } else {
            null
        },
        onOpenQueue = if (navigator.canOpen(GoatRouteName.ThreadQueue)) {
            { navigator.push(GoatRoute.ThreadQueue(threadRef)) }
        } else {
            null
        },
        onOpenDevicePreview = if (navigator.canOpen(GoatRouteName.ThreadDevicePreview)) {
            { navigator.push(GoatRoute.ThreadDevicePreview(threadRef)) }
        } else {
            null
        },
        onOpenBrowserPreview = if (navigator.canOpen(GoatRouteName.ThreadBrowserPreview)) {
            { navigator.push(GoatRoute.ThreadBrowserPreview(threadRef)) }
        } else {
            null
        },
        onOpenChildInput = { childId ->
            val route = GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef(threadRef.environmentId, childId)))
            if (navigator.canDraw(route)) navigator.push(route)
        },
        onReconnect = onReconnect,
        onScrollToEnd = onScrollToEnd,
        modifier = modifier,
    )
}

/** Callback-wired ViewModel overload (apps/mobile/src/features/threads/ThreadDetailScreen.tsx:608-638,837-848). */
@Composable
fun SubagentFloatingCapsule(
    viewModel: AgentAwarenessViewModel,
    onOpenAgents: () -> Unit,
    modifier: Modifier = Modifier,
    onOpenBackgroundWork: (() -> Unit)? = null,
    onOpenQueue: (() -> Unit)? = null,
    showScrollToEnd: Boolean = false,
    onScrollToEnd: (() -> Unit)? = null,
) {
    SubagentFloatingCapsuleWithDialogs(
        viewModel = viewModel,
        showScrollToEnd = showScrollToEnd,
        onOpenBackgroundWork = onOpenBackgroundWork,
        onOpenAgents = onOpenAgents,
        onOpenQueue = onOpenQueue,
        onOpenDevicePreview = null,
        onOpenBrowserPreview = null,
        onOpenChildInput = null,
        onReconnect = null,
        onScrollToEnd = onScrollToEnd,
        modifier = modifier,
    )
}

@Composable
private fun SubagentFloatingCapsuleWithDialogs(
    viewModel: AgentAwarenessViewModel,
    showScrollToEnd: Boolean,
    onOpenBackgroundWork: (() -> Unit)?,
    onOpenAgents: (() -> Unit)?,
    onOpenQueue: (() -> Unit)?,
    onOpenDevicePreview: (() -> Unit)?,
    onOpenBrowserPreview: (() -> Unit)?,
    onOpenChildInput: ((String) -> Unit)?,
    onReconnect: (() -> Unit)?,
    onScrollToEnd: (() -> Unit)?,
    modifier: Modifier,
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    SubagentFloatingCapsule(
        status = state.floatingStatus,
        pill = state.pill,
        stopAction = state.stopAction,
        extensionStatus = state.extensionStatus,
        devicePreviewCount = state.devicePreviewCount,
        browserTabCount = state.browserTabCount,
        queuedCount = state.queuedCount,
        showScrollToEnd = showScrollToEnd,
        onOpenBackgroundWork = onOpenBackgroundWork,
        onOpenAgents = onOpenAgents,
        onOpenQueue = onOpenQueue,
        onOpenDevicePreview = onOpenDevicePreview,
        onOpenBrowserPreview = onOpenBrowserPreview,
        onOpenChildInput = onOpenChildInput,
        onOpenExtensionStatus = viewModel::showExtensionStatusDialog,
        onPressHeldStatus = viewModel::pressHeldStatus,
        onReconnect = onReconnect,
        onScrollToEnd = onScrollToEnd,
        onStop = { action ->
            when (action.kind) {
                CapsuleStopKind.FORCE_STOP -> viewModel.requestForceStop(action.runId)
                CapsuleStopKind.BACKGROUND_STOP -> viewModel.stopBackgroundWork()
            }
        },
        modifier = modifier,
    )
    state.stopAlert?.let { AgentAlertDialog(it, viewModel::dismissStopMessage) }
    state.pendingForceStopId?.let { runId ->
        ForceStopConfirmDialog(
            onConfirm = { viewModel.confirmForceStop(runId) },
            onDismiss = viewModel::cancelForceStop,
        )
    }
    state.pendingHeldStop?.let { held ->
        HeldTurnStopConfirmDialog(
            held = held,
            onConfirm = viewModel::confirmStopHeldTurn,
            onDismiss = viewModel::cancelStopHeldTurn,
        )
    }
}
