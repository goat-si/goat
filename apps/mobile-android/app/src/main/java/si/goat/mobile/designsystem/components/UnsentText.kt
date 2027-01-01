package si.goat.mobile.designsystem.components

import java.util.concurrent.ConcurrentHashMap

/**
 * Words typed into a comment box and not sent. Back or a link can close the page, so they wait here for its next visit, until the app
 * ends. Sending takes them out, and only a failed send gives them back, so a posted comment is never offered again.
 */
internal object UnsentText {
    /** A key stays once it was used. Its empty text means that the words were sent or deleted. */
    private val texts = ConcurrentHashMap<String, String>()

    operator fun get(key: String): String = texts[key].orEmpty()

    operator fun set(key: String, text: String) {
        texts[key] = text
    }

    /** The send failed. Words typed on a newer visit stay. */
    fun giveBack(key: String, text: String) {
        texts.merge(key, text) { newer, older -> newer.ifBlank { older } }
    }

    /** What to show when Android restores a page with [saved] words. They only count after the app was ended, when nothing is known here. */
    fun restore(key: String, saved: String): String = texts.putIfAbsent(key, saved) ?: saved
}
