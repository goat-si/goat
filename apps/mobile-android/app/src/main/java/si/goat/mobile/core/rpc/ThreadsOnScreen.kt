package si.goat.mobile.core.rpc

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow

/** The threads that are on screen, each with the screens that show it. A page that slides out leaves after the next one came. */
internal class ThreadsOnScreen {
    private val screensById = LinkedHashMap<String, Set<Any>>()
    private val _ids = MutableStateFlow<Set<String>>(emptySet())
    val ids: StateFlow<Set<String>> = _ids

    @Synchronized operator fun contains(threadId: String): Boolean = threadId in screensById

    /** The one that came last of those that are still there. */
    @Synchronized fun newest(): String? = screensById.keys.lastOrNull()

    fun enter(threadId: String, screen: Any) = change { screensById[threadId] = screensById.remove(threadId).orEmpty() + screen }

    fun leave(threadId: String, screen: Any) = change {
        val left = screensById[threadId].orEmpty() - screen
        if (left.isEmpty()) screensById -= threadId else screensById[threadId] = left
    }

    fun forget(threadId: String) = change { screensById -= threadId }
    fun clear() = change { screensById.clear() }

    @Synchronized
    private fun change(edit: () -> Unit) {
        edit()
        _ids.value = screensById.keys.toSet()
    }
}
