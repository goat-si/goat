package si.goat.mobile.features.voice.live

import androidx.activity.addCallback
import androidx.activity.compose.LocalOnBackPressedDispatcherOwner
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.draggable
import androidx.compose.foundation.gestures.rememberDraggableState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.CallEnd
import androidx.compose.material.icons.rounded.GraphicEq
import androidx.compose.material.icons.rounded.Mic
import androidx.compose.material.icons.rounded.MicOff
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlin.math.roundToInt
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.voice.CoveringWindows
import si.goat.mobile.features.voice.KeepScreenAwake
import si.goat.mobile.features.voice.VoicePillWindow
import si.goat.mobile.features.voice.callPillAboveSheet
import si.goat.mobile.features.voice.rememberCoveringWindows

/**
 * Renders the app's live call above every screen, sheet and dialog: the full card, the pill once minimized, or the
 * summary of a call that just ended. [onOpenThread] opens a thread page and answers whether it could.
 */
@Composable
fun LiveVoiceCallHost(
    modifier: Modifier = Modifier,
    store: LiveVoiceCallStore = LiveVoiceCallStore.Default,
    onOpenThread: ((environmentId: String, threadId: String) -> Boolean)? = null,
) {
    val current by store.call.collectAsStateWithLifecycle()
    val ended by store.ended.collectAsStateWithLifecycle()
    val notice by store.notice.collectAsStateWithLifecycle()
    val windows = rememberCoveringWindows(active = current != null || ended != null || notice != null)
    val call = current
    val summary = ended
    LiveVoiceMediaStage()
    KeepScreenAwake(rememberLiveVoiceActive(call?.controller))
    if (windows != null && call != null) {
        if (call.expanded) {
            ExpandedCall(call, store, windows, onOpenThread, modifier)
        } else {
            FoldedCall(call, store, windows, modifier)
        }
    } else if (windows != null && summary != null) {
        BackFirst(store::closeSummary)
        val above by rememberOpensAbove(windows)
        CallLayer(above, windows, onDismiss = store::closeSummary, modifier) {
            LiveVoiceSummaryCard(
                call = summary,
                onCallAgain = store::callAgain,
                onClose = store::closeSummary,
                onOpenThread = onOpenThread?.let { open ->
                    { threadId -> if (open(summary.target.environmentId, threadId)) store.closeSummary() }
                },
            )
        }
    }
    notice?.let { shown -> LiveVoiceNoticeBar(shown, onDismiss = store::dismissNotice, modifier) }
}

/** True when a sheet or dialog was already open as the card appeared. It is settled once, so an open card never jumps. */
@Composable
private fun rememberOpensAbove(windows: CoveringWindows): MutableState<Boolean> {
    val above = remember(windows) { mutableStateOf(windows.covered) }
    LaunchedEffect(windows) { above.value = windows.covered }
    return above
}

/** Puts a card at the bottom of the screen, in a window of its own when it would otherwise open behind a sheet. */
@Composable
private fun CallLayer(
    above: Boolean,
    windows: CoveringWindows,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier,
    content: @Composable () -> Unit,
) {
    if (above) {
        Dialog(
            onDismissRequest = onDismiss,
            properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false),
        ) {
            val root = LocalView.current.rootView
            SideEffect { windows.exclude(root) }
            CardFrame(Modifier, content)
        }
    } else {
        CardFrame(modifier, content)
    }
}

@Composable
private fun CardFrame(modifier: Modifier, content: @Composable () -> Unit) {
    Box(
        modifier = modifier
            .fillMaxSize()
            .safeDrawingPadding()
            .padding(horizontal = GoatLayout.ComposerScreenInset, vertical = 6.dp),
        contentAlignment = Alignment.BottomCenter,
    ) { content() }
}

@Composable
private fun ExpandedCall(
    call: LiveVoiceCall,
    store: LiveVoiceCallStore,
    windows: CoveringWindows,
    onOpenThread: ((String, String) -> Boolean)?,
    modifier: Modifier,
) {
    val controller = call.controller
    val snapshot by controller.snapshot.collectAsStateWithLifecycle()
    val viewed by store.viewed.collectAsStateWithLifecycle()
    val openedAt = remember(windows) { windows.generation }
    var above by rememberOpensAbove(windows)
    // The person opened a sheet while the card was up. The card folds, and the pill above the sheet keeps Mute and End.
    LaunchedEffect(windows.generation) {
        if (windows.generation != openedAt && controller.snapshot.value.isActive) store.minimize()
    }
    val openThread: ((String) -> Unit)? = onOpenThread?.let { open ->
        { threadId -> if (open(call.target.environmentId, threadId)) store.minimize() }
    }
    val close = { if (snapshot.isActive) store.hangUp() else store.end() }
    BackFirst(store::minimize)
    // Before Android 10 the card cannot tell a sheet from the notification shade, so it stays and the pill joins it.
    if (windows.covered && !above && snapshot.isActive) FoldedCall(call, store, windows, Modifier, onExpand = { above = true })
    CallLayer(above, windows, onDismiss = store::minimize, modifier) {
        if (call.awaitsPrivacyNotice) {
            LiveVoicePrivacyCard(call.target, onStart = store::startCall, onClose = store::end)
            return@CallLayer
        }
        val ownThread = call.target.threadId
        LiveVoiceV2Overlay(
            snapshot = snapshot,
            onStart = store::startCall,
            onStop = store::hangUp,
            onToggleMute = controller::toggleMute,
            onBargeIn = controller::bargeIn,
            onRetry = store::retry,
            onSelectByokProvider = controller::selectByokProvider,
            onSaveByokKey = controller::saveByokKey,
            onRemoveByokKey = controller::removeByokKey,
            onDismiss = close,
            onMinimize = store::minimize,
            call = LiveVoiceCallDetails(
                target = call.target,
                startedAtMs = call.startedAtMs,
                clockMs = store.clockMs,
                onOpenThread = openThread,
                // Without typed input on this voice service, the thread's own composer takes the words (RN `LiveOrb.tsx`).
                onTypeElsewhere = { threadId ->
                    val thread = threadId ?: ownThread
                    if (thread != null && openThread != null) openThread(thread) else store.minimize()
                },
                typed = call.typed,
                viewedTitle = viewed?.takeIf { snapshot.isActive && !it.target.isSameAs(call.target) }?.target?.title,
                onMoveHere = { viewed?.let(store::moveTo) },
            ),
        )
    }
}

@Composable
private fun FoldedCall(
    call: LiveVoiceCall,
    store: LiveVoiceCallStore,
    windows: CoveringWindows,
    modifier: Modifier,
    onExpand: () -> Unit = store::expand,
) {
    val controller = call.controller
    // The microphone level changes many times a second and the pill does not draw it.
    val pillFlow = remember(controller) { controller.snapshot.map(::pillSnapshot).distinctUntilChanged() }
    val snapshot by pillFlow.collectAsStateWithLifecycle(initialValue = pillSnapshot(controller.snapshot.value))
    BoxWithConstraints(modifier = modifier.fillMaxSize().safeDrawingPadding()) {
        val density = LocalDensity.current
        val top = with(density) { PillHeaderClearance.toPx() }
        val low = with(density) { (maxHeight - GoatTokens.MinTouchTarget - PillComposerClearance).toPx() }.coerceAtLeast(top)
        var restsLow by rememberSaveable { mutableStateOf(false) }
        var drag by remember { mutableFloatStateOf(0f) }
        val y = ((if (restsLow) low else top) + drag).coerceIn(top, low)
        val rest: () -> Unit = {
            restsLow = ((if (restsLow) low else top) + drag) > (top + low) / 2
            drag = 0f
        }
        val pill: @Composable (Modifier) -> Unit = { place ->
            LiveCallPill(
                title = call.target.title,
                computer = call.target.computer,
                snapshot = snapshot,
                startedAtMs = call.startedAtMs,
                clockMs = store.clockMs,
                onExpand = onExpand,
                onToggleMute = controller::toggleMute,
                onEnd = store::end,
                modifier = place,
            )
        }
        if (windows.covered) {
            VoicePillWindow(
                windows = windows,
                placement = callPillAboveSheet(y),
                title = liveVoiceStrings().title,
                onDrag = { drag += it },
                onDragEnd = rest,
            ) { pill(Modifier) }
        } else {
            pill(
                Modifier
                    .align(Alignment.TopCenter)
                    .offset { IntOffset(0, y.roundToInt()) }
                    .draggable(
                        state = rememberDraggableState { drag += it },
                        orientation = Orientation.Vertical,
                        onDragStopped = { rest() },
                    ),
            )
        }
    }
}

/**
 * Back folds or closes the open card first. The newest back callback wins, and a recreated activity composes the card together with
 * the navigation host, so the card registers from a launched effect, which runs after every BackHandler of that pass.
 */
@Composable
private fun BackFirst(onBack: () -> Unit) {
    val dispatcher = LocalOnBackPressedDispatcherOwner.current?.onBackPressedDispatcher ?: return
    val lifecycleOwner = LocalLifecycleOwner.current
    val currentOnBack by rememberUpdatedState(onBack)
    LaunchedEffect(dispatcher, lifecycleOwner) {
        val callback = dispatcher.addCallback(lifecycleOwner) { currentOnBack() }
        try {
            awaitCancellation()
        } finally {
            callback.remove()
        }
    }
}

private val PillHeaderClearance = 52.dp
private val PillComposerClearance = 76.dp

/** Between Mute and End call on the minimized pill, so a tap meant for Mute never hangs up. */
private val PillMuteEndGap = 12.dp
internal const val LIVE_CALL_PILL_MUTE_TAG = "live-call-pill-mute"
internal const val LIVE_CALL_PILL_END_TAG = "live-call-pill-end"

private fun pillSnapshot(snapshot: LiveVoiceV2UiSnapshot): LiveVoiceV2UiSnapshot =
    snapshot.copy(inputLevel = 0f, captions = emptyList())

/**
 * The minimized call: the conversation and computer it runs on, its state in words, its length, and working Mute and End,
 * so threads stay usable while talking. Tapping it opens the call again (RN `LiveCallPill.tsx`).
 */
@Composable
fun LiveCallPill(
    title: String,
    snapshot: LiveVoiceV2UiSnapshot,
    onExpand: () -> Unit,
    onToggleMute: () -> Unit,
    onEnd: () -> Unit,
    modifier: Modifier = Modifier,
    computer: String? = null,
    startedAtMs: Long? = null,
    clockMs: () -> Long = { 0L },
) {
    val colors = GoatTheme.colors
    val strings = liveVoiceStrings()
    val label = strings.callStatus(snapshot)
    val place = listOfNotNull(title.takeIf(String::isNotBlank), computer).joinToString(" \u00B7 ")
    Surface(
        modifier = modifier.widthIn(max = 340.dp).padding(horizontal = 16.dp).heightIn(min = GoatTokens.MinTouchTarget),
        shape = CircleShape,
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        shadowElevation = 4.dp,
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Row(
                modifier = Modifier
                    .weight(1f)
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .semantics(mergeDescendants = true) {
                        contentDescription = strings.open
                        stateDescription = if (place.isEmpty()) label else "$place, $label"
                        liveRegion = LiveRegionMode.Polite
                    }
                    .clickable(role = Role.Button, onClick = onExpand)
                    .padding(start = 16.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(Icons.Rounded.GraphicEq, null, tint = colors.foreground, modifier = Modifier.size(18.dp))
                if (snapshot.needsYou) {
                    Box(Modifier.size(6.dp).clip(CircleShape).background(colors.attention))
                }
                Column(Modifier.weight(1f)) {
                    if (title.isNotBlank()) {
                        Text(
                            text = title,
                            style = LiveVoiceV2OverlayTokens.StatusBadgeStyle,
                            color = colors.foreground,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                    Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        Text(
                            text = label,
                            style = LiveVoiceV2OverlayTokens.SubtitleStyle,
                            color = colors.foreground,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                        // The pill announces its changes, and a clock would make TalkBack speak every second.
                        if (startedAtMs != null) LiveVoiceElapsed(startedAtMs, clockMs, Modifier.clearAndSetSemantics { })
                        if (computer != null) {
                            Text(
                                text = computer,
                                style = LiveVoiceV2OverlayTokens.SubtitleStyle,
                                color = colors.foregroundMuted,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f, fill = false),
                            )
                        }
                    }
                }
            }
            if (snapshot.isActive) {
                IconButton(onClick = onToggleMute, modifier = Modifier.size(GoatTokens.MinTouchTarget).testTag(LIVE_CALL_PILL_MUTE_TAG)) {
                    Icon(
                        if (snapshot.isMuted) Icons.Rounded.MicOff else Icons.Rounded.Mic,
                        if (snapshot.isMuted) strings.unmute else strings.mute,
                        tint = colors.foreground,
                        modifier = Modifier.size(20.dp),
                    )
                }
                Spacer(Modifier.width(PillMuteEndGap))
            }
            IconButton(onClick = onEnd, modifier = Modifier.size(GoatTokens.MinTouchTarget).testTag(LIVE_CALL_PILL_END_TAG)) {
                Box(Modifier.size(36.dp).clip(CircleShape).background(colors.primary), contentAlignment = Alignment.Center) {
                    Icon(Icons.Rounded.CallEnd, strings.endCall, tint = colors.onPrimary, modifier = Modifier.size(18.dp))
                }
            }
        }
    }
}
