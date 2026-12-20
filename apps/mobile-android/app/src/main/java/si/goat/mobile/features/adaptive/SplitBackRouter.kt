package si.goat.mobile.features.adaptive

import androidx.activity.BackEventCompat
import androidx.activity.OnBackPressedCallback
import androidx.activity.OnBackPressedDispatcher
import androidx.activity.OnBackPressedDispatcherOwner
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.Lifecycle
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoutePresentation
import si.goat.mobile.navigation.WorkspaceTab

/**
 * System Back and predictive back in the split, in RN's order: the open rail menu closes first
 * (GoatWorkspaceNavigationModule.kt:649-657); then the topmost route's own handlers; then that route leaves,
 * a Thread together with the copies of it stacked below (useAndroidWorkspaceBack, android-workspace-navigation.ts);
 * at Home, Home's handlers (an open tab search), then the return to Bots (WorkspaceRootScreen.android.tsx:84-93).
 * Each stack entry and Home get their own dispatcher, so a BackHandler inside them reaches only this router,
 * whatever order they composed in (the same design as GoatBackRouter in the phone shell).
 */
internal class SplitBackRouter(
    private val navigator: GoatNavigator,
    private val lifecycle: Lifecycle,
    private val railMenuOpen: () -> Boolean,
    private val closeRailMenu: () -> Unit,
) : OnBackPressedCallback(false) {
    private val homeDispatcher = dispatcher(HOME)
    private val entryDispatchers = HashMap<Long, OnBackPressedDispatcher>()
    private val enabledChildren = mutableStateMapOf<Long, Boolean>()
    private var forwarding: OnBackPressedDispatcher? = null

    /** Progress of a gesture that will close the top page or sheet, 0 when none runs (as GoatBackRouter in the phone shell). */
    var popProgress by mutableFloatStateOf(0f)
        private set

    /** Bumped for each Back that closes the top sheet, so the sheet animates itself away. */
    var sheetDismissRequests by mutableIntStateOf(0)
        private set

    val homeOwner: OnBackPressedDispatcherOwner = owner(homeDispatcher)

    fun ownerFor(key: Long): OnBackPressedDispatcherOwner = owner(entryDispatchers.getOrPut(key) { dispatcher(key) })

    fun retain(keys: Set<Long>) {
        entryDispatchers.keys.retainAll(keys)
        enabledChildren.keys.retainAll(keys + HOME)
        val active = forwarding
        if (active != null && active !== homeDispatcher && active !in entryDispatchers.values) {
            forwarding = null
        }
    }

    private fun fallbackTab(): WorkspaceTab? = androidFallbackBackTab(WorkspaceTab.FIXED_ORDER, navigator.selectedTab)

    fun refreshEnabled() {
        isEnabled = railMenuOpen() || navigator.stack.isNotEmpty() || enabledChildren[HOME] == true || fallbackTab() != null
    }

    private fun target(): OnBackPressedDispatcher? {
        val top = navigator.stack.lastOrNull() ?: return homeDispatcher.takeIf { it.hasEnabledCallbacks() }
        return entryDispatchers[top.key]?.takeIf { it.hasEnabledCallbacks() }
    }

    override fun handleOnBackStarted(backEvent: BackEventCompat) {
        if (railMenuOpen()) return
        forwarding = target()
        forwarding?.dispatchOnBackStarted(backEvent)
    }

    override fun handleOnBackProgressed(backEvent: BackEventCompat) {
        if (railMenuOpen()) return
        val child = forwarding?.takeIf { it.hasEnabledCallbacks() }
        if (child != null) {
            child.dispatchOnBackProgressed(backEvent)
        } else {
            forwarding = null
            if (navigator.stack.isNotEmpty()) {
                popProgress = backEvent.progress
            }
        }
    }

    override fun handleOnBackCancelled() {
        forwarding?.dispatchOnBackCancelled()
        forwarding = null
        popProgress = 0f
    }

    override fun handleOnBackPressed() {
        if (railMenuOpen()) {
            forwarding = null
            popProgress = 0f
            closeRailMenu()
            refreshEnabled()
            return
        }
        val child = forwarding?.takeIf { it.hasEnabledCallbacks() } ?: target()
        forwarding = null
        popProgress = 0f
        if (child != null) {
            child.onBackPressed()
            refreshEnabled()
            return
        }
        val stack = navigator.stack
        val top = stack.lastOrNull()
        when {
            top != null && top.route.presentation is GoatRoutePresentation.FormSheet -> {
                // Run the guard at dispatch time, even if a layout transition remounts the sheet.
                if (!navigator.removalBlocked(top.key)) sheetDismissRequests += 1
            }
            top != null -> {
                val count = splitBackPopCount(stack)
                // Check the whole pop before changing the stack, including repeated thread entries.
                if (stack.takeLast(count).asReversed().none { navigator.removalBlocked(it.key) }) {
                    repeat(count) { navigator.goBack() }
                }
            }
            else -> fallbackTab()?.let { navigator.selectTab(it) }
        }
        refreshEnabled()
    }

    private fun dispatcher(key: Long) = OnBackPressedDispatcher(null) { enabled ->
        enabledChildren[key] = enabled
        refreshEnabled()
    }

    private fun owner(dispatcher: OnBackPressedDispatcher) = object : OnBackPressedDispatcherOwner {
        override val onBackPressedDispatcher: OnBackPressedDispatcher = dispatcher
        override val lifecycle: Lifecycle = this@SplitBackRouter.lifecycle
    }

    private companion object {
        const val HOME = -1L
    }
}
