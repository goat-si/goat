package si.goat.mobile.features.threads.list

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue

/**
 * The text of the Threads search field. The keyboard edits this copy at once; the list's own query follows through a
 * flow and can arrive a few keys late. A late query written back into the field would end the syllable the keyboard is
 * still composing, so ㅎ, 하, 한 would come out as ㅎㅏㄴ or lose a jamo. Only a query this field never sent, a cleared
 * or restored search, replaces what is typed.
 */
internal class ThreadsSearchFieldState(initial: String) {
    var text: String by mutableStateOf(initial)
        private set

    /** Typed and passed on, but not yet heard back, oldest first. */
    private val onTheirWay = ArrayDeque<String>()

    fun typed(value: String) {
        if (value == text) return
        text = value
        onTheirWay.addLast(value)
    }

    /** The field was emptied by its own button. */
    fun cleared() = typed("")

    fun queryChanged(query: String) {
        // The oldest match: after 가, 각 and Backspace the text is 가 again, and the late 각 is still to come.
        val echo = onTheirWay.indexOf(query)
        when {
            echo >= 0 -> repeat(echo + 1) { onTheirWay.removeFirst() }
            query != text -> {
                onTheirWay.clear()
                text = query
            }
        }
    }
}
