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

/** Each route owns a dispatcher so composition order cannot change which handler wins. */
internal open class GoatBackRouter(
    protected val navigator: GoatNavigator,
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
        protected set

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

    protected open val railDismissal: (() -> Unit)? get() = null
    protected open val canReturnHome: Boolean get() = false
    protected open val tracksProgress: Boolean get() = true

    fun refreshEnabled() {
        isEnabled = railDismissal != null || navigator.stack.isNotEmpty() || enabledChildren[HOME] == true || canReturnHome
    }

    private fun target(): OnBackPressedDispatcher? {
        val top = navigator.stack.lastOrNull() ?: return homeDispatcher.takeIf { it.hasEnabledCallbacks() }
        return entryDispatchers[top.key]?.takeIf { it.hasEnabledCallbacks() }
    }

    override fun handleOnBackStarted(backEvent: BackEventCompat) {
        if (railDismissal != null) return
        forwarding = target()
        forwarding?.dispatchOnBackStarted(backEvent)
    }

    override fun handleOnBackProgressed(backEvent: BackEventCompat) {
        if (railDismissal != null) return
        val child = forwarding?.takeIf { it.hasEnabledCallbacks() }
        if (child != null) {
            child.dispatchOnBackProgressed(backEvent)
        } else {
            forwarding = null
            if (tracksProgress) popProgress = backEvent.progress
        }
    }

    override fun handleOnBackCancelled() {
        forwarding?.dispatchOnBackCancelled()
        forwarding = null
        popProgress = 0f
    }

    override fun handleOnBackPressed() {
        val dismiss = railDismissal
        val child = if (dismiss != null) null else forwarding?.takeIf { it.hasEnabledCallbacks() } ?: target()
        forwarding = null
        val gestured = popProgress > 0f
        popProgress = 0f
        when {
            dismiss != null -> dismiss()
            child != null -> child.onBackPressed()
            else -> handleWorkspaceBack(gestured)
        }
        refreshEnabled()
    }

    protected open fun handleWorkspaceBack(gestured: Boolean) {
        val top = navigator.stack.lastOrNull() ?: return
        if (top.route.presentation is GoatRoutePresentation.FormSheet) {
            // The phone sheet checks its removal guard when it starts dismissing.
            sheetDismissRequests += 1
        } else if (!navigator.removalBlocked(top.key)) {
            poppedByGesture = gestured
            navigator.goBack()
        }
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
