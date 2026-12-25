package si.goat.mobile.features.demo

import androidx.annotation.StringRes
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.lifecycle.ViewModel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import si.goat.mobile.navigation.WorkspaceTab

/** A page over the four tabs of the demo. */
internal sealed interface DemoPage {
    data class Bot(val bot: DemoBot) : DemoPage
    data class Thread(val thread: DemoThread) : DemoPage
    data class Document(val document: DemoDocument) : DemoPage
    data object Settings : DemoPage
}

/** One message of a sample conversation: the app's own words, or what the person typed. */
internal data class DemoMessage(val isFromPerson: Boolean, @StringRes val textRes: Int? = null, val typed: String = "")

/** Everything the demo knows. It lives in memory only. */
internal data class DemoModeState(
    val tab: WorkspaceTab = WorkspaceTab.BOTS,
    val page: DemoPage? = null,
    /** What was typed after the sample messages, by the id of the bot or thread. */
    val typed: Map<String, List<DemoMessage>> = emptyMap(),
    /** The answer to "may I run the tests", null while it waits. */
    val runsTests: Boolean? = null,
    @StringRes val chosenColor: Int? = null,
    val isColorSent: Boolean = false,
    val tellsWhenNeeded: Boolean = true,
) {
    /** The dot on the Inbox tab, which the switch in Settings turns off. */
    val dotCount: Int get() = if (tellsWhenNeeded) waitingCount else 0

    val waitingCount: Int get() = (if (runsTests == null) 1 else 0) + (if (isColorSent) 0 else 1)
}

/**
 * The demo for someone without a computer, such as a reviewer of the store. It is a separate small world: it holds no core client,
 * no preferences and no outbox, so it cannot reach the network or change what the app keeps. It survives rotation and ends with the
 * process. While it is open the real app is not drawn, and Exit shows it again where it was.
 */
class DemoModeSession : ViewModel() {
    private val _state = MutableStateFlow<DemoModeState?>(null)
    internal val state: StateFlow<DemoModeState?> = _state.asStateFlow()

    fun enter() = _state.update { it ?: DemoModeState() }

    fun exit() { _state.value = null }

    internal fun select(tab: WorkspaceTab) = change { it.copy(tab = tab, page = null) }

    internal fun open(page: DemoPage) = change { it.copy(page = page) }

    /** Back closes a page, then goes to the first tab, then leaves the demo. */
    internal fun back() = _state.update { state ->
        when {
            state == null -> null
            state.page != null -> state.copy(page = null)
            state.tab != WorkspaceTab.BOTS -> state.copy(tab = WorkspaceTab.BOTS)
            else -> null
        }
    }

    internal fun say(conversationId: String, text: String) {
        val words = text.trim().ifEmpty { return }
        change {
            val answered = it.typed[conversationId].orEmpty() + DemoMessage(true, typed = words) + DemoMessage(false, DemoSamples.reply)
            it.copy(typed = it.typed + (conversationId to answered))
        }
    }

    internal fun answerTests(runs: Boolean) = change { if (it.runsTests == null) it.copy(runsTests = runs) else it }

    internal fun chooseColor(@StringRes color: Int) = change { if (it.isColorSent) it else it.copy(chosenColor = color) }

    internal fun sendColor() = change { if (it.chosenColor == null) it else it.copy(isColorSent = true) }

    internal fun setTellsWhenNeeded(on: Boolean) = change { it.copy(tellsWhenNeeded = on) }

    private fun change(block: (DemoModeState) -> DemoModeState) = _state.update { it?.let(block) }
}

/** Opens the demo from the page of the first connection. Null where there is no demo, and the page then does not offer it. */
val LocalDemoModeEntry = staticCompositionLocalOf<(() -> Unit)?> { null }
