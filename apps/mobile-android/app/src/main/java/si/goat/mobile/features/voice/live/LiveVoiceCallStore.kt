package si.goat.mobile.features.voice.live

import androidx.activity.addCallback
import androidx.activity.compose.LocalOnBackPressedDispatcherOwner
import androidx.annotation.MainThread
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.draggable
import androidx.compose.foundation.gestures.rememberDraggableState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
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
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.ProcessLifecycleOwner
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlin.math.roundToInt
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

data class LiveVoiceCallTarget(
    val environmentId: String,
    val targetRef: String,
    val title: String,
) {
    internal fun isSameAs(other: LiveVoiceCallTarget): Boolean =
        environmentId == other.environmentId && targetRef == other.targetRef
}

data class LiveVoiceCall(
    val target: LiveVoiceCallTarget,
    val controller: LiveVoiceSessionController,
    val expanded: Boolean = true,
)

/**
 * The one live call of the app, aligned with RN `state/liveCall.ts`. The store owns the session's
 * coroutine scope, so leaving the thread screen minimizes the call and never ends it.
 *
 * To mount it, call [open] from a thread's or bot chat's live voice button, call [minimize] when that
 * screen goes away, and place [LiveVoiceCallHost] once above the navigation host. A controller
 * handed to the store must run on the given scope and must not be disposed by a screen.
 */
class LiveVoiceCallStore(
    private val newScope: () -> CoroutineScope = { CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate) },
    private val appLifecycle: () -> Lifecycle = { ProcessLifecycleOwner.get().lifecycle },
) : DefaultLifecycleObserver {
    private val _call = MutableStateFlow<LiveVoiceCall?>(null)
    val call: StateFlow<LiveVoiceCall?> = _call.asStateFlow()

    private var callScope: CoroutineScope? = null

    /**
     * Shows the call for [target]. A call that is still running elsewhere is shown instead, so a second
     * microphone session never starts.
     */
    @MainThread
    fun open(
        target: LiveVoiceCallTarget,
        createController: (CoroutineScope) -> LiveVoiceSessionController,
    ): LiveVoiceCall {
        _call.value?.let { current ->
            if (current.target.isSameAs(target) || current.controller.snapshot.value.isActive) {
                return current.copy(expanded = true).also { _call.value = it }
            }
            end()
        }
        val scope = newScope()
        val opened = LiveVoiceCall(target, createController(scope))
        callScope = scope
        _call.value = opened
        appLifecycle().addObserver(this)
        scope.launch { followSession(opened.controller) }
        return opened
    }

    @MainThread
    fun expand() {
        _call.value = _call.value?.copy(expanded = true)
    }

    /** Folds the call into the pill. A call that never started, or is over, just goes away. */
    @MainThread
    fun minimize() {
        val current = _call.value ?: return
        if (current.controller.snapshot.value.sessionState == LiveVoiceV2SessionState.IDLE) {
            end()
        } else {
            _call.value = current.copy(expanded = false)
        }
    }

    @MainThread
    fun end() {
        val current = _call.value ?: return
        _call.value = null
        appLifecycle().removeObserver(this)
        current.controller.dispose()
        callScope?.cancel()
        callScope = null
    }

    /** The microphone never stays open in the background. */
    override fun onStop(owner: LifecycleOwner) {
        _call.value?.controller?.stop()
    }

    private suspend fun followSession(controller: LiveVoiceSessionController) {
        var started = false
        controller.snapshot.map { it.sessionState }.distinctUntilChanged().collect { state ->
            when (state) {
                LiveVoiceV2SessionState.IDLE -> if (started && _call.value?.expanded == false) end()
                // A failure needs words and a way to retry, which the pill has no room for.
                LiveVoiceV2SessionState.ERROR -> expand()
                else -> started = true
            }
        }
    }

    companion object {
        val Default = LiveVoiceCallStore()
    }
}

/** Renders the app's live call above every screen: the full card, or the pill once minimized. */
@Composable
fun LiveVoiceCallHost(
    modifier: Modifier = Modifier,
    store: LiveVoiceCallStore = LiveVoiceCallStore.Default,
) {
    val current by store.call.collectAsStateWithLifecycle()
    val call = current ?: return
    val controller = call.controller
    if (call.expanded) {
        val snapshot by controller.snapshot.collectAsStateWithLifecycle()
        FoldOnBack(store)
        Box(
            modifier = modifier
                .fillMaxSize()
                .safeDrawingPadding()
                .padding(horizontal = GoatLayout.ComposerScreenInset, vertical = 6.dp),
            contentAlignment = Alignment.BottomCenter,
        ) {
            LiveVoiceV2Overlay(
                snapshot = snapshot,
                onStart = controller::start,
                onStop = store::end,
                onToggleMute = controller::toggleMute,
                onBargeIn = controller::bargeIn,
                onRetry = controller::retry,
                onSelectByokProvider = controller::selectByokProvider,
                onSaveByokKey = controller::saveByokKey,
                onRemoveByokKey = controller::removeByokKey,
                onDismiss = store::end,
                onMinimize = store::minimize,
            )
        }
        return
    }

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
        LiveCallPill(
            title = call.target.title,
            snapshot = snapshot,
            onExpand = store::expand,
            onToggleMute = controller::toggleMute,
            onEnd = store::end,
            modifier = Modifier
                .align(Alignment.TopCenter)
                .offset { IntOffset(0, y.roundToInt()) }
                .draggable(
                    state = rememberDraggableState { drag += it },
                    orientation = Orientation.Vertical,
                    onDragStopped = {
                        restsLow = ((if (restsLow) low else top) + drag) > (top + low) / 2
                        drag = 0f
                    },
                ),
        )
    }
}

/**
 * Back folds the open card first. The newest back callback wins, and a recreated activity composes the card together with
 * the navigation host, so the card registers from a launched effect, which runs after every BackHandler of that pass.
 */
@Composable
private fun FoldOnBack(store: LiveVoiceCallStore) {
    val dispatcher = LocalOnBackPressedDispatcherOwner.current?.onBackPressedDispatcher ?: return
    val lifecycleOwner = LocalLifecycleOwner.current
    LaunchedEffect(dispatcher, lifecycleOwner, store) {
        val callback = dispatcher.addCallback(lifecycleOwner) { store.minimize() }
        try {
            awaitCancellation()
        } finally {
            callback.remove()
        }
    }
}

private val PillHeaderClearance = 52.dp
private val PillComposerClearance = 76.dp

private fun pillSnapshot(snapshot: LiveVoiceV2UiSnapshot): LiveVoiceV2UiSnapshot =
    snapshot.copy(inputLevel = 0f, captions = emptyList())

/**
 * The minimized call: its state in words with working Mute and End, so threads stay usable while
 * talking. Tapping it opens the call again (RN `LiveCallPill.tsx`).
 */
@Composable
fun LiveCallPill(
    title: String,
    snapshot: LiveVoiceV2UiSnapshot,
    onExpand: () -> Unit,
    onToggleMute: () -> Unit,
    onEnd: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val strings = liveVoiceStrings()
    val label = strings.callStatus(snapshot)
    Surface(
        modifier = modifier.widthIn(max = 340.dp).padding(horizontal = 16.dp).height(GoatTokens.MinTouchTarget),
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
                        stateDescription = "$title, $label"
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
                Text(
                    text = label,
                    style = LiveVoiceV2OverlayTokens.ControlLabelStyle,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            if (snapshot.isActive) {
                IconButton(onClick = onToggleMute, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                    Icon(
                        if (snapshot.isMuted) Icons.Rounded.MicOff else Icons.Rounded.Mic,
                        if (snapshot.isMuted) strings.unmute else strings.mute,
                        tint = colors.foreground,
                        modifier = Modifier.size(20.dp),
                    )
                }
            }
            IconButton(onClick = onEnd, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                Box(Modifier.size(36.dp).clip(CircleShape).background(colors.primary), contentAlignment = Alignment.Center) {
                    Icon(Icons.Rounded.CallEnd, strings.endCall, tint = colors.onPrimary, modifier = Modifier.size(18.dp))
                }
            }
        }
    }
}
