package si.goat.mobile.navigation

import android.content.SharedPreferences
import android.os.SystemClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import kotlinx.coroutines.flow.dropWhile
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.withTimeoutOrNull

/**
 * [sends] false only fills the composer of the screen, where files and the model are chosen. Not a data class, because the same words handed
 * over again are another message.
 */
internal class DockMessage(val tab: WorkspaceTab, val text: String, val sends: Boolean) {
    /** The key of the page the dock opened. No other page takes the message. Null when the person picks a project first. */
    var page: Long? = null

    /** The chat that page showed first. It is kept here because the page leaves the composition while another one covers it. */
    var destination: Any? = null
}

/**
 * What is typed in the field of the dock. The words stay in the dock until the screen it opens takes them, so nothing is lost when the
 * person comes back from the list of projects or the chat does not load.
 */
internal class WorkspaceDockDraft {
    private val texts = mutableStateMapOf<WorkspaceTab, String>()
    private var prefs: SharedPreferences? = null

    var pending: DockMessage? by mutableStateOf(null)
        private set

    /** When the person pressed Send. */
    var handedAt = 0L
        private set

    /** The keyboard is up for the field of the dock and not for a field of the tab. */
    var isFocused by mutableStateOf(false)

    fun restore(from: SharedPreferences) {
        if (prefs != null) return
        prefs = from
        WorkspaceTab.entries.forEach { tab -> from.getString(tab.name, null)?.let { texts.putIfAbsent(tab, it) } }
    }

    operator fun get(tab: WorkspaceTab): String = texts[tab].orEmpty()

    operator fun set(tab: WorkspaceTab, text: String) {
        if (text.isEmpty()) texts.remove(tab) else texts[tab] = text
        prefs?.edit()?.putString(tab.name, text.ifEmpty { null })?.apply()
    }

    fun hand(tab: WorkspaceTab, sends: Boolean) {
        handedAt = SystemClock.elapsedRealtime()
        pending = this[tab].trim().takeIf { it.isNotEmpty() }?.let { DockMessage(tab, it, sends) }
    }

    fun take(tab: WorkspaceTab): DockMessage? {
        val message = pending?.takeIf { it.tab == tab } ?: return null
        pending = null
        this[tab] = ""
        return message
    }

    /** The person is back at the tabs and no screen took the message. */
    fun keep() { pending = null }
}

/** How long a screen that is still loading may take before the message waits there for the person. */
private const val DOCK_SEND_LIMIT_MS = 10_000L

/**
 * Puts the message of the dock into the composer of the screen it opened, once that is [ready], and sends it when it may be sent. It is for
 * the first [destination] of this screen. When another one is shown before that is ready, the words stay in the dock. It is only sent by
 * itself into an empty composer ([isFree]), because words left there before would go with it. [choices] is what else goes with the words
 * and the person can change, such as the model they pick. After a change they send it themselves.
 */
@Composable
internal fun DockMessageEffect(
    dock: WorkspaceDockDraft,
    tab: WorkspaceTab,
    destination: Any?,
    ready: Boolean,
    text: String,
    isFree: Boolean,
    choices: List<Any?>,
    canSend: Boolean,
    onText: (String) -> Unit,
    onSend: () -> Unit,
) {
    val page = LocalGoatEntryKey.current
    val place by rememberUpdatedState(destination)
    val isReady by rememberUpdatedState(ready)
    val shown by rememberUpdatedState(text)
    val free by rememberUpdatedState(isFree)
    val chosen by rememberUpdatedState(choices)
    val sendable by rememberUpdatedState(canSend)
    val send by rememberUpdatedState(onSend)
    LaunchedEffect(dock) {
        // A page that is leaving is still composed, so a screen only ever takes the message that waited when it opened.
        val waiting = dock.pending?.takeIf { it.tab == tab && (it.page == null || it.page == page) } ?: return@LaunchedEffect
        val first = waiting.destination ?: snapshotFlow { place }.filterNotNull().first().also { waiting.destination = it }
        val (moved, _) = snapshotFlow { (place != null && place != first) to isReady }.first { (moved, ready) -> moved || ready }
        if (dock.pending !== waiting) return@LaunchedEffect
        if (moved) return@LaunchedEffect dock.keep()
        val message = dock.take(tab) ?: return@LaunchedEffect
        if (!free || shown.isNotBlank()) return@LaunchedEffect onText(listOf(shown, message.text).filter(String::isNotBlank).joinToString("\n"))
        val handed = message.text to chosen
        onText(message.text)
        if (!message.sends) return@LaunchedEffect
        // For a new thread the person may have looked for the project a while, so there the limit starts with the screen.
        val spent = if (tab == WorkspaceTab.BOTS) SystemClock.elapsedRealtime() - dock.handedAt else 0L
        val last = withTimeoutOrNull(DOCK_SEND_LIMIT_MS - spent) {
            snapshotFlow { (shown to chosen) to sendable }.dropWhile { it.first.first != message.text }.first { (now, ok) -> ok || now != handed }
        }
        if (last?.first == handed) send()
    }
}
