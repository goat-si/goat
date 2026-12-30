package si.goat.mobile.features.liveview.overlay

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import org.json.JSONObject
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserTabOwner
import si.goat.mobile.features.settings.optNullableString

internal const val OWNER_STREAM_LAGGED = "owner_stream_lagged"
private const val MAX_REMEMBERED_TABS = 256

/** Adds [tabId] as the newest and forgets the oldest over [MAX_REMEMBERED_TABS], but none that is [open]. */
private fun Set<String>.withNewest(tabId: String, open: List<Wave11FBrowserTab> = emptyList()): Set<String> {
    val ids = LinkedHashSet(this - tabId).apply { add(tabId) }
    val excess = ids.size - MAX_REMEMBERED_TABS
    if (excess > 0) ids.removeAll(ids.filter { id -> open.none { it.tabId == id } }.take(excess).toSet())
    return ids
}

/**
 * The browser tabs of one thread as its host lists them. The host names every open tab in "browser_tab_owner" frames, ends
 * the list with "browser_tab_owners_caught_up", and then reports each change. It lists all of them again when this phone
 * subscribes, after it had to drop frames, and when a desktop app comes back. What a list does not name was closed in the
 * meantime, but only when its end says "tabsComplete": until a desktop app has named its tabs, a list can be short.
 */
internal class LiveBrowserTabs {
    /** [named] holds the tabs the host has told about on this connection, also closed ones. */
    data class State(val open: List<Wave11FBrowserTab> = emptyList(), val named: Set<String> = emptySet()) {
        /** The host keeps the tabs of a desktop app that went away, without knowing whether they are still open. */
        val known: List<Wave11FBrowserTab> = open.filter { it.owner != RemoteBrowserTabOwner.OTHER }
    }

    private val lock = Any()
    private var subscription: String? = null
    private val namedInList = HashSet<String>()

    /** Closed from this phone. The host can go on listing such a tab, for example when it was already gone there. */
    private var closedHere = emptySet<String>()
    private val _state = MutableStateFlow(State())
    val state: StateFlow<State> = _state.asStateFlow()

    fun accept(frame: JSONObject) = synchronized(lock) {
        val subId = frame.optString("subId", "").trim()
        when (frame.optString("type")) {
            "browser_tab_owners_caught_up" -> if (subId.isNotEmpty()) {
                follow(subId)
                if (frame.opt("tabsComplete") == true) {
                    _state.value = _state.value.let { it.copy(open = it.open.filter { tab -> tab.tabId in namedInList }) }
                }
                namedInList.clear() // The next list can come under the same subscription.
            }
            else -> {
                val tabId = frame.optString("tabId", "").trim().ifEmpty { return@synchronized }
                follow(subId)
                if (frame.optBoolean("closed", false)) drop(tabId)
                else if (tabId !in closedHere) {
                    val machine = frame.optJSONObject("machine")?.optString("name", "")?.trim()?.ifEmpty { null }
                    put(Wave11FBrowserTab(tabId, machine, ownerOf(frame), frame.optNullableString("title"), frame.optNullableString("url")))
                }
            }
        }
    }

    /** The host dropped frames of [subId] and lists its tabs again. A close can be among what was lost. */
    fun restartList(subId: String): Boolean = synchronized(lock) {
        if (subscription != subId) return@synchronized false
        namedInList.clear()
        true
    }

    fun opened(tabId: String, machine: String?) = synchronized(lock) {
        closedHere -= tabId
        val listed = _state.value.open.firstOrNull { it.tabId == tabId }
        put(Wave11FBrowserTab(tabId, machine, title = listed?.title, url = listed?.url))
    }

    fun closed(tabId: String) = synchronized(lock) {
        closedHere = closedHere.withNewest(tabId)
        drop(tabId)
    }

    fun clear() = synchronized(lock) {
        subscription = null
        namedInList.clear()
        closedHere = emptySet()
        _state.value = State()
    }

    private fun follow(subId: String) {
        if (subId.isEmpty() || subId == subscription) return
        subscription = subId
        namedInList.clear()
    }

    private fun put(tab: Wave11FBrowserTab) {
        namedInList.add(tab.tabId)
        val now = _state.value
        val open = if (now.open.any { it.tabId == tab.tabId }) now.open.map { if (it.tabId == tab.tabId) tab else it } else now.open + tab
        _state.value = State(open, now.named.withNewest(tab.tabId, open))
    }

    private fun drop(tabId: String) {
        namedInList.remove(tabId)
        val open = _state.value.open.filterNot { it.tabId == tabId }
        _state.value = State(open, _state.value.named.withNewest(tabId, open))
    }

    /** Hosts from before this field listed only tabs of an agent. */
    private fun ownerOf(frame: JSONObject): RemoteBrowserTabOwner = when (frame.optString("owner", "")) {
        "person" -> RemoteBrowserTabOwner.PERSON
        "unknown" -> RemoteBrowserTabOwner.OTHER
        else -> RemoteBrowserTabOwner.AGENT
    }
}
