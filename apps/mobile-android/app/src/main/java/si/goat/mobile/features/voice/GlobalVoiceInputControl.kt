package si.goat.mobile.features.voice

import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.ErrorOutline
import androidx.compose.material.icons.rounded.Mic
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.VerticalDivider
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import si.goat.mobile.R
import si.goat.mobile.features.liveview.overlay.resolve
import si.goat.mobile.features.voice.live.rememberLiveVoiceCallRunning
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

private val EdgePillCollapsedWidth = 72.dp
private val EdgePillExpandedMaxWidth = 280.dp
// RN androidControlSizing.ts:7 at scale 1 (the native app has no base font size setting).
private val EdgePillFabSize = 56.dp

/** RN EdgeDictationPill.tsx:68-71 on Android: max(inset, 16) + 16 + fabSize + 12 from the bottom, on every screen. */
internal fun edgePillBottomOffset(navigationBarInset: Dp, fabSize: Dp = EdgePillFabSize): Dp =
    maxOf(navigationBarInset, 16.dp) + 16.dp + fabSize + 12.dp
private val EdgePillCompactWaveformWidth = 34.dp
private const val EdgePillCompactWaveformBars = 8
private val EdgePillShape = RoundedCornerShape(topStart = 999.dp, bottomStart = 999.dp)

/** Added on both sides of the hairline between the expanded pill's × and its "Recording" collapse target. */
private val EdgePillCancelGap = 4.dp
internal const val EDGE_PILL_CANCEL_TAG = "edge-dictation-cancel"
internal const val EDGE_PILL_COLLAPSE_TAG = "edge-dictation-collapse"

val LocalGlobalVoiceInputRegistry = staticCompositionLocalOf { GlobalVoiceInputRegistry.Default }

/**
 * Root wrapper carrying the off-screen dictation overlay ([EdgeDictationPill]) and providing the
 * hoisted [GlobalVoiceInputRegistry] via [LocalGlobalVoiceInputRegistry], aligned with RN
 * `VoiceInputProvider.tsx:96-138`, `GlobalVoiceInputControl.tsx:50-72`, and `EdgeDictationPill.tsx`.
 *
 * A sheet or dialog covers the activity and with it the composer's own dictation controls. While one is open, the pill
 * shows above it, opened, for every running dictation.
 */
@Composable
fun GlobalVoiceInputControl(
    modifier: Modifier = Modifier,
    registry: GlobalVoiceInputRegistry = GlobalVoiceInputRegistry.Default,
    /** The host's floor for the pill's bottom offset (lane A1: the phone dock's height + 12 while it shows). */
    minBottomOffset: Dp = 0.dp,
    content: @Composable () -> Unit,
) {
    val snapshot by registry.snapshot.collectAsStateWithLifecycle()
    val lifecycleOwner = LocalLifecycleOwner.current
    var expanded by remember { mutableStateOf(false) }

    DisposableEffect(lifecycleOwner, registry) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_STOP) {
                registry.onAppBackground()
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
    }

    // The computer still writes down what was said while the phase is TRANSCRIBING, and a lock would lose that too.
    KeepScreenAwake(snapshot.state.blocksSubmission)

    val callRunning = rememberLiveVoiceCallRunning()
    LaunchedEffect(callRunning) {
        // The microphone is free again, so the message about the call is no longer true.
        if (!callRunning && registry.snapshot.value.state.error == VoiceInputMessages.CALL_HAS_MICROPHONE) registry.cancelActive()
    }

    val windows = rememberCoveringWindows(active = snapshot.presentation.status != null)
    val covered = windows?.covered == true
    // Focus belongs to a composer under the sheet, where nobody can see its controls.
    val pillSnapshot = if (covered) snapshot.copy(focusedOwners = emptySet()) else snapshot

    LaunchedEffect(pillSnapshot.isEdgePillVisible, covered) {
        expanded = covered && pillSnapshot.isEdgePillVisible
    }

    CompositionLocalProvider(LocalGlobalVoiceInputRegistry provides registry) {
        Box(modifier = modifier.fillMaxSize()) {
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .pointerInput(expanded) {
                        if (!expanded) return@pointerInput
                        awaitPointerEventScope {
                            while (true) {
                                val event = awaitPointerEvent(PointerEventPass.Initial)
                                if (event.changes.any { it.pressed }) {
                                    expanded = false
                                }
                            }
                        }
                    },
            ) {
                content()
            }

            if (pillSnapshot.isEdgePillVisible) {
                BoxWithConstraints(
                    modifier = Modifier
                        .fillMaxSize()
                        .padding(
                            bottom = maxOf(
                                edgePillBottomOffset(
                                    WindowInsets.navigationBars.asPaddingValues().calculateBottomPadding(),
                                ),
                                minBottomOffset,
                            ),
                        ),
                    contentAlignment = Alignment.BottomEnd,
                ) {
                    val expandedMaxWidth = (maxWidth - 32.dp)
                        .coerceAtMost(EdgePillExpandedMaxWidth)
                        .coerceAtLeast(EdgePillCollapsedWidth)
                    val pill: @Composable () -> Unit = {
                        EdgeDictationPill(
                            snapshot = pillSnapshot,
                            expanded = expanded,
                            expandedMaxWidth = expandedMaxWidth,
                            onExpand = { expanded = true },
                            onCollapse = { expanded = false },
                            onCancel = registry::cancelActive,
                            onFinish = registry::stopActive,
                            onRetry = registry::retryActive,
                        )
                    }
                    if (windows != null && covered) {
                        VoicePillWindow(windows, EdgePillAboveSheet, stringResource(R.string.b22_voice_dictation_controls)) { pill() }
                    } else {
                        pill()
                    }
                }
            }
        }
    }
}

/**
 * Trailing-edge pill that keeps an off-screen dictation visible and controllable.
 * Port of RN `EdgeDictationPill.tsx:38-230` using Recessed Precision tokens and 48dp touch targets.
 */
@Composable
fun EdgeDictationPill(
    snapshot: GlobalVoiceInputSnapshot,
    expanded: Boolean,
    expandedMaxWidth: Dp = EdgePillExpandedMaxWidth,
    onExpand: () -> Unit,
    onCollapse: () -> Unit,
    onCancel: () -> Unit,
    onFinish: () -> Unit,
    onRetry: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val pill = edgeDictationPillPresentation(snapshot)
    if (!pill.visible) return

    val colors = GoatTheme.colors
    val context = LocalContext.current
    val targetWidth = if (expanded) expandedMaxWidth else EdgePillCollapsedWidth
    val animatedWidth by animateDpAsState(
        targetValue = targetWidth,
        animationSpec = tween(durationMillis = 220),
        label = "EdgeDictationPillWidth",
    )

    Surface(
        modifier = modifier
            .width(animatedWidth)
            .heightIn(min = GoatTokens.MinTouchTarget),
        shape = EdgePillShape,
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        shadowElevation = 4.dp,
    ) {
        if (!expanded) {
            CollapsedEdgeDictationContent(
                state = snapshot.state,
                pill = pill,
                onExpand = onExpand,
            )
        } else {
            ExpandedEdgeDictationContent(
                state = snapshot.state,
                pill = pill,
                onCollapse = onCollapse,
                onCancel = onCancel,
                onFinish = onFinish,
                onRetry = onRetry,
                onOpenSettings = {
                    onCancel()
                    openApplicationDetailsSettings(context)
                },
            )
        }
    }
}

@Composable
private fun CollapsedEdgeDictationContent(
    state: VoiceInputState,
    pill: EdgeDictationPillPresentation,
    onExpand: () -> Unit,
) {
    val colors = GoatTheme.colors
    val phase = state.phase
    val collapsedLabel = pill.resolveCollapsedAccessibilityLabel()
    val collapsedHint = pill.collapsedAccessibilityHint.resolve()
    Row(
        modifier = Modifier
            .heightIn(min = GoatTokens.MinTouchTarget)
            .widthIn(min = EdgePillCollapsedWidth)
            .semantics {
                contentDescription = collapsedLabel
                if (phase != VoicePhase.RECORDING) {
                    liveRegion = LiveRegionMode.Polite
                }
            }
            .clickable(
                role = Role.Button,
                onClickLabel = collapsedHint,
                onClick = onExpand,
            )
            .padding(horizontal = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp, Alignment.CenterHorizontally),
    ) {
        when (phase) {
            VoicePhase.ERROR -> Icon(
                imageVector = Icons.Rounded.ErrorOutline,
                contentDescription = null,
                tint = colors.danger,
                modifier = Modifier.size(16.dp),
            )
            VoicePhase.RECORDING -> {
                Box(
                    modifier = Modifier
                        .size(8.dp)
                        .clip(CircleShape)
                        .background(colors.danger),
                )
                Text(
                    text = formatVoiceRecordingTime(state.elapsedSeconds),
                    style = VoiceBadgeStyle.copy(fontFeatureSettings = GoatTokens.TabularFontFeature),
                    color = colors.foreground,
                    maxLines = 1,
                    softWrap = false,
                )
            }
            else -> CircularProgressIndicator(
                modifier = Modifier.size(16.dp),
                strokeWidth = 2.dp,
                color = colors.foregroundMuted,
            )
        }
    }
}

@Composable
private fun ExpandedEdgeDictationContent(
    state: VoiceInputState,
    pill: EdgeDictationPillPresentation,
    onCollapse: () -> Unit,
    onCancel: () -> Unit,
    onFinish: () -> Unit,
    onRetry: () -> Unit,
    onOpenSettings: () -> Unit,
) {
    val colors = GoatTheme.colors
    val isError = state.phase == VoicePhase.ERROR
    val resolvedLabel = pill.label.resolve()
    val resolvedStatus = pill.resolveStatus()
    val resolvedDestination = pill.destination?.resolve()
    val expandedLabel = pill.resolveExpandedLabelAccessibilityLabel()
    val expandedHint = pill.expandedLabelAccessibilityHint.resolve()
    val cancelLabel = pill.cancelAccessibilityLabel.resolve()
    Row(
        modifier = Modifier
            .heightIn(min = GoatTokens.MinTouchTarget)
            .padding(end = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        VoiceIconButton(
            onClick = onCancel,
            icon = Icons.Rounded.Close,
            contentDescription = cancelLabel,
            variant = VoiceButtonVariant.PLAIN,
            visualSize = 30.dp,
            iconSizeOverride = 16.dp,
            modifier = Modifier.testTag(EDGE_PILL_CANCEL_TAG),
        )
        // The × throws the dictation away and its 48dp target reaches past the drawn glyph, so a hairline marks where it
        // ends and a gap keeps a tap meant for "Recording" (collapse) from landing on it.
        Spacer(Modifier.width(EdgePillCancelGap))
        VerticalDivider(
            thickness = GoatTokens.BorderWidth,
            color = colors.border,
            modifier = Modifier.height(20.dp),
        )
        Spacer(Modifier.width(EdgePillCancelGap))
        Row(
            modifier = Modifier
                .weight(1f)
                .heightIn(min = GoatTokens.MinTouchTarget)
                .testTag(EDGE_PILL_COLLAPSE_TAG)
                .semantics(mergeDescendants = true) {
                    contentDescription = expandedLabel
                    if (state.phase != VoicePhase.RECORDING) {
                        liveRegion = LiveRegionMode.Polite
                    }
                }
                .clickable(
                    role = Role.Button,
                    onClickLabel = expandedHint,
                    onClick = onCollapse,
                ),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Text(
                text = if (isError) (resolvedStatus ?: resolvedLabel) else resolvedLabel,
                style = VoiceBadgeStyle,
                color = if (isError) colors.danger else colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f, fill = false),
            )
            if (resolvedDestination != null) {
                Text(
                    text = resolvedDestination,
                    style = VoiceBadgeStyle,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        when (pill.trailingAction) {
            EdgeDictationTrailingAction.Finish -> {
                VoiceLevelMeter(
                    level = state.level,
                    maxBars = EdgePillCompactWaveformBars,
                    meterHeight = 14.dp,
                    barWidthDp = 2.dp,
                    barGapDp = 2.dp,
                    modifier = Modifier.width(EdgePillCompactWaveformWidth),
                )
                Text(
                    text = formatVoiceRecordingTime(state.elapsedSeconds),
                    style = VoiceBadgeStyle.copy(fontFeatureSettings = GoatTokens.TabularFontFeature),
                    color = colors.foregroundMuted,
                    maxLines = 1,
                    softWrap = false,
                )
                VoiceIconButton(
                    onClick = onFinish,
                    icon = Icons.Rounded.Check,
                    contentDescription = stringResource(R.string.w11f_voice_finish_dictation),
                    variant = VoiceButtonVariant.PRIMARY,
                    visualSize = 28.dp,
                    iconSizeOverride = 14.dp,
                )
            }
            EdgeDictationTrailingAction.Retry -> VoiceIconButton(
                onClick = onRetry,
                icon = Icons.Rounded.Mic,
                contentDescription = stringResource(R.string.w11f_voice_retry_dictation),
                variant = VoiceButtonVariant.PLAIN,
                visualSize = 30.dp,
                iconSizeOverride = 16.dp,
            )
            EdgeDictationTrailingAction.OpenSettings -> VoiceIconButton(
                onClick = onOpenSettings,
                icon = Icons.Rounded.Mic,
                contentDescription = stringResource(R.string.w11f_voice_open_mic_settings),
                variant = VoiceButtonVariant.PLAIN,
                visualSize = 30.dp,
                iconSizeOverride = 16.dp,
            )
            EdgeDictationTrailingAction.Busy -> Box(
                modifier = Modifier
                    .size(GoatTokens.MinTouchTarget)
                    .semantics {
                        if (resolvedStatus != null) {
                            contentDescription = resolvedStatus
                        }
                        liveRegion = LiveRegionMode.Polite
                    },
                contentAlignment = Alignment.Center,
            ) {
                CircularProgressIndicator(
                    modifier = Modifier.size(16.dp),
                    strokeWidth = 2.dp,
                    color = colors.foregroundMuted,
                )
            }
            EdgeDictationTrailingAction.None -> Unit
        }
    }
}
