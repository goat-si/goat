package si.goat.mobile.navigation

import androidx.activity.BackEventCompat
import androidx.activity.OnBackPressedCallback
import androidx.activity.OnBackPressedDispatcher
import androidx.activity.OnBackPressedDispatcherOwner
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.Lifecycle

/**
 * Routes system Back and the predictive back gesture through the stack in a fixed order, whatever order the
 * screens composed in (after recreation a page composes before the host): the topmost entry's own handlers
 * first (a page closing its nested pane, a sheet's content), then the entry itself is popped; with nothing
 * open, Home's handlers (tab search, the shell's Back rules). Home and every entry get their own
 * [OnBackPressedDispatcher], so a BackHandler inside them reaches only this router.
 */
internal class GoatBackRouter(
    private val navigator: GoatNavigator,
    private val lifecycle: Lifecycle,
) : OnBackPressedCallback(false) {
    private val homeDispatcher = dispatcher(HOME)
    private val entryDispatchers = HashMap<Long, OnBackPressedDispatcher>()
    private val enabledChildren = mutableStateMapOf<Long, Boolean>()
    private var forwarding: OnBackPressedDispatcher? = null

    /** Progress of a gesture that will pop the top entry, 0 when none runs. */
    var popProgress by mutableFloatStateOf(0f)
        private set

    /** Bumped for each Back that closes the top sheet, so the sheet can animate itself away. */
    var sheetDismissRequests by mutableStateOf(0)
        private set

    /** True when the last pop finished a gesture: the page already moved, so the pop does not animate again. */
    var poppedByGesture by mutableStateOf(false)

    val homeOwner: OnBackPressedDispatcherOwner = owner(homeDispatcher)

    fun ownerFor(key: Long): OnBackPressedDispatcherOwner = owner(entryDispatchers.getOrPut(key) { dispatcher(key) })

    /** Drops the dispatchers of entries that left the stack. */
    fun retain(keys: Set<Long>) {
        entryDispatchers.keys.retainAll(keys)
        enabledChildren.keys.retainAll(keys + HOME)
        val active = forwarding
        if (active != null && active !== homeDispatcher && active !in entryDispatchers.values) {
            forwarding = null
        }
    }

    /** Recomputed by the host on every stack change and whenever a child's handlers turn on or off. */
    fun refreshEnabled() {
        isEnabled = navigator.stack.isNotEmpty() || enabledChildren[HOME] == true
    }

    private fun target(): OnBackPressedDispatcher? {
        val top = navigator.stack.lastOrNull() ?: return homeDispatcher.takeIf { it.hasEnabledCallbacks() }
        return entryDispatchers[top.key]?.takeIf { it.hasEnabledCallbacks() }
    }

    override fun handleOnBackStarted(backEvent: BackEventCompat) {
        forwarding = target()
        forwarding?.dispatchOnBackStarted(backEvent)
    }

    override fun handleOnBackProgressed(backEvent: BackEventCompat) {
        val child = forwarding?.takeIf { it.hasEnabledCallbacks() }
        if (child != null) {
            child.dispatchOnBackProgressed(backEvent)
        } else {
            forwarding = null
            popProgress = backEvent.progress
        }
    }

    override fun handleOnBackCancelled() {
        forwarding?.dispatchOnBackCancelled()
        forwarding = null
        popProgress = 0f
    }

    override fun handleOnBackPressed() {
        val child = forwarding?.takeIf { it.hasEnabledCallbacks() } ?: target()
        forwarding = null
        val gestured = popProgress > 0f
        popProgress = 0f
        if (child != null) {
            child.onBackPressed()
            refreshEnabled()
            return
        }
        val top = navigator.stack.lastOrNull()
        if (top != null && top.route.presentation is GoatRoutePresentation.FormSheet) {
            sheetDismissRequests += 1
        } else if (top != null && !navigator.removalBlocked(top.key)) {
            // RN beforeRemove runs for every pop (usePairingLifecycleGuards.ts:309-321): a screen that keeps itself
            // (Cancel pairing?) stays, on cards and full-screen routes as on sheets (pass-13 N14-307).
            poppedByGesture = gestured
            navigator.goBack()
        }
        refreshEnabled()
    }

    private fun dispatcher(key: Long) = OnBackPressedDispatcher(null) { enabled ->
        enabledChildren[key] = enabled
        refreshEnabled()
    }

    private fun owner(dispatcher: OnBackPressedDispatcher) = object : OnBackPressedDispatcherOwner {
        override val onBackPressedDispatcher: OnBackPressedDispatcher = dispatcher
        override val lifecycle: Lifecycle = this@GoatBackRouter.lifecycle
    }

    private companion object {
        const val HOME = -1L
    }
}
