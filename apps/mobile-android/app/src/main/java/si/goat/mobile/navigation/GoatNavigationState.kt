package si.goat.mobile.navigation

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelStore
import si.goat.mobile.ui.workspace.WorkspaceTab

/** One route on the root stack above Home. The key stays while the route is on the stack. */
data class GoatStackEntry(val key: Long, val route: GoatRoute)

/**
 * The navigation state the activity keeps across configuration changes (rotation, system dark mode). It lives
 * in [GoatShellViewModel], so it dies with the process: RN keeps no navigation state either
 * (App.tsx:451 has no persistence prop), and a cold start opens Bots (workspace-tabs-state.ts:51).
 */
class GoatNavigationState {
    /** The selected workspace tab (RN `WorkspaceTabsState.selectedTab`). */
    var selectedTab: WorkspaceTab by mutableStateOf(WorkspaceTab.BOTS)
        internal set

    /** Routes above Home, bottom first (RN root stack without its `Home` route). */
    var stack: List<GoatStackEntry> by mutableStateOf(emptyList())
        private set

    private var nextKey = 1L
    private val viewModelStores = HashMap<Long, ViewModelStore>()

    internal fun entry(route: GoatRoute): GoatStackEntry = GoatStackEntry(nextKey++, route)

    /** Replaces the stack; entries that left it lose their view models. */
    internal fun setStack(entries: List<GoatStackEntry>) {
        val kept = entries.mapTo(HashSet()) { it.key }
        stack.filter { it.key !in kept }.forEach { viewModelStores.remove(it.key)?.clear() }
        stack = entries
    }

    /** The view models of one stack entry; cleared when the entry leaves the stack. */
    fun viewModelStore(key: Long): ViewModelStore = viewModelStores.getOrPut(key) { ViewModelStore() }

    internal fun clear() {
        viewModelStores.values.forEach { it.clear() }
        viewModelStores.clear()
    }
}

/** Holds [GoatNavigationState] above activity recreation. */
class GoatShellViewModel : ViewModel() {
    val navigation = GoatNavigationState()

    override fun onCleared() {
        navigation.clear()
    }
}
