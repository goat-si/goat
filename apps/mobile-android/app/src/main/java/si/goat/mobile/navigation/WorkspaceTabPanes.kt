package si.goat.mobile.navigation

import androidx.activity.BackEventCompat
import androidx.activity.OnBackPressedCallback
import androidx.activity.OnBackPressedDispatcher
import androidx.activity.OnBackPressedDispatcherOwner
import androidx.activity.compose.LocalOnBackPressedDispatcherOwner
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.zIndex
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.LifecycleRegistry
import androidx.lifecycle.compose.LocalLifecycleOwner
import si.goat.mobile.features.richcontent.livehtml.ProvideThreadWidgetVisibility

/**
 * False inside a tab pane that is retained but hidden. Tab bodies gate their own dialogs, sheets and effects on
 * it, so a hidden tab never presents a window over another tab (RN keeps hidden panes mounted but inactive,
 * WorkspaceTabPanes.tsx:7-95).
 */
val LocalWorkspacePaneVisible = compositionLocalOf { true }

/**
 * Keeps every visited tab composed so its list, scroll and in-tab state survive a tab switch (RN
 * WorkspaceTabPanes.tsx:7-95, pass-2 U1-36). A hidden pane draws nothing, takes no touch and no accessibility
 * focus, runs under a lifecycle held at CREATED (lifecycle-aware collection stops), and has its own Back
 * dispatcher that [WorkspaceHomeBackRouter] asks only while that tab is selected.
 */
@Composable
fun WorkspaceTabPanes(
    selected: WorkspaceTab,
    visited: Set<WorkspaceTab>,
    backRouter: WorkspaceHomeBackRouter,
    pane: @Composable (WorkspaceTab) -> Unit,
) {
    val parent = LocalLifecycleOwner.current
    val owners = remember(parent) { HashMap<WorkspaceTab, PaneLifecycleOwner>() }
    val currentSelected by rememberUpdatedState(selected)
    DisposableEffect(parent) {
        val observer = LifecycleEventObserver { _, _ ->
            owners.forEach { (tab, owner) -> owner.update(parent.lifecycle.currentState, tab == currentSelected) }
        }
        parent.lifecycle.addObserver(observer)
        onDispose {
            parent.lifecycle.removeObserver(observer)
            owners.values.forEach { it.destroy() }
        }
    }
    SideEffect { owners.forEach { (tab, owner) -> owner.update(parent.lifecycle.currentState, tab == selected) } }
    Box(Modifier.fillMaxSize()) {
        WorkspaceTab.FIXED_ORDER.filter { it in visited || it == selected }.forEach { tab ->
            key(tab) {
                val shown = tab == selected
                val owner = owners.getOrPut(tab) {
                    PaneLifecycleOwner().also { it.update(parent.lifecycle.currentState, shown) }
                }
                Box(
                    Modifier
                        .fillMaxSize()
                        .zIndex(if (shown) 1f else 0f)
                        .then(if (shown) Modifier else HiddenPane),
                ) {
                    CompositionLocalProvider(
                        LocalWorkspacePaneVisible provides shown,
                        LocalLifecycleOwner provides owner,
                        LocalOnBackPressedDispatcherOwner provides backRouter.paneOwner(tab, owner),
                    ) {
                        ProvideThreadWidgetVisibility(hostVisible = shown) {
                            pane(tab)
                        }
                    }
                }
            }
        }
    }
}

private val HiddenPane = Modifier
    .graphicsLayer { alpha = 0f }
    .clearAndSetSemantics { }
    .pointerInput(Unit) {
        awaitPointerEventScope {
            while (true) awaitPointerEvent(PointerEventPass.Initial).changes.forEach { it.consume() }
        }
    }

/** A pane's lifecycle: the activity's state while shown, at most CREATED while hidden. */
private class PaneLifecycleOwner : LifecycleOwner {
    private val registry = LifecycleRegistry(this)
    override val lifecycle: Lifecycle get() = registry

    fun update(parent: Lifecycle.State, shown: Boolean) {
        if (registry.currentState == Lifecycle.State.DESTROYED) return
        val target = if (shown || parent < Lifecycle.State.CREATED) parent else minOf(parent, Lifecycle.State.CREATED)
        if (registry.currentState == target) return
        if (target == Lifecycle.State.DESTROYED) destroy() else registry.currentState = target
    }

    fun destroy() {
        if (registry.currentState != Lifecycle.State.INITIALIZED) registry.currentState = Lifecycle.State.DESTROYED
    }
}

/**
 * Back on the phone Home, in a fixed order whatever the composition order (WorkspaceRootScreen.android.tsx:84-94):
 * the selected tab's own handlers (its search, ThreadsTabHeader.tsx:68, LibraryTabScreen.tsx:232); then another tab returns to Bots
 * (workspace-tabs-state.ts:201-208). On Bots with nothing open it is disabled and the system leaves the app.
 */
class WorkspaceHomeBackRouter : OnBackPressedCallback(false) {
    private val dispatchers = HashMap<WorkspaceTab, OnBackPressedDispatcher>()
    private val enabledPanes = mutableStateMapOf<WorkspaceTab, Boolean>()
    private var forwarding: OnBackPressedDispatcher? = null

    var selectedTab: WorkspaceTab = WorkspaceTab.BOTS
    var onFallback: (WorkspaceTab) -> Unit = {}

    fun paneOwner(tab: WorkspaceTab, lifecycleOwner: LifecycleOwner): OnBackPressedDispatcherOwner {
        val dispatcher = dispatchers.getOrPut(tab) {
            OnBackPressedDispatcher(null) { enabled ->
                enabledPanes[tab] = enabled
                refresh()
            }
        }
        return object : OnBackPressedDispatcherOwner {
            override val onBackPressedDispatcher: OnBackPressedDispatcher = dispatcher
            override val lifecycle: Lifecycle = lifecycleOwner.lifecycle
        }
    }

    fun refresh() {
        isEnabled = enabledPanes[selectedTab] == true || androidFallbackBackTab(selectedTab) != null
    }

    private fun selectedPane(): OnBackPressedDispatcher? = dispatchers[selectedTab]?.takeIf { it.hasEnabledCallbacks() }

    override fun handleOnBackStarted(backEvent: BackEventCompat) {
        forwarding = selectedPane()
        forwarding?.dispatchOnBackStarted(backEvent)
    }

    override fun handleOnBackProgressed(backEvent: BackEventCompat) {
        val pane = forwarding?.takeIf { it.hasEnabledCallbacks() }
        if (pane != null) pane.dispatchOnBackProgressed(backEvent) else forwarding = null
    }

    override fun handleOnBackCancelled() {
        forwarding?.dispatchOnBackCancelled()
        forwarding = null
    }

    override fun handleOnBackPressed() {
        val pane = forwarding?.takeIf { it.hasEnabledCallbacks() } ?: selectedPane()
        forwarding = null
        when {
            pane != null -> pane.onBackPressed()
            else -> androidFallbackBackTab(selectedTab)?.let(onFallback)
        }
        refresh()
    }
}
