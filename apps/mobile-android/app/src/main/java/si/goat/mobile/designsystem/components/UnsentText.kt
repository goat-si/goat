package si.goat.mobile.designsystem.components

import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.Saver
import androidx.compose.runtime.setValue
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.CancellationException

/**
 * The comment box of one issue or discussion. Every page that shows it has this same box, so its words outlive Back and a link, until
 * the app ends, and a comment that one page posted is gone from all of them.
 */
@Stable
internal class UnsentText private constructor(text: String) {
    var text by mutableStateOf(text)

    /** The box is locked meanwhile, on every page. */
    var isSending by mutableStateOf(false)
        private set

    /**
     * [post] says whether the words arrived. They stay when they did not. Nobody knows when it was cancelled, so then they go.
     * False without a call while another page sends.
     */
    suspend fun send(post: suspend (String) -> Boolean): Boolean {
        if (isSending) return false
        isSending = true
        try {
            val isPosted = post(text)
            if (isPosted) text = ""
            return isPosted
        } catch (cancelled: CancellationException) {
            text = ""
            throw cancelled
        } finally {
            isSending = false
        }
    }

    companion object {
        private val boxes = ConcurrentHashMap<String, UnsentText>()

        /** [saved] only counts for a box this process has not shown yet, which is after the system ended the app. */
        fun box(key: String, saved: String = ""): UnsentText = boxes.getOrPut(key) { UnsentText(saved) }

        fun saver(key: String) = Saver<UnsentText, String>(save = { if (it.isSending) "" else it.text }, restore = { box(key, it) })
    }
}
