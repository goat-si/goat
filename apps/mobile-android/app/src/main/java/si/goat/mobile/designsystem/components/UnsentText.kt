package si.goat.mobile.designsystem.components

import java.util.concurrent.ConcurrentHashMap

/**
 * Words typed into a comment box and not sent. Back or a link can close the page, so they wait here for its next visit, until the app
 * ends. Empty while they are being sent: a page left in that moment must not offer a comment that was posted.
 */
internal object UnsentText {
    private val texts = ConcurrentHashMap<String, String>()

    operator fun get(key: String): String = texts[key].orEmpty()

    operator fun set(key: String, text: String) {
        if (text.isBlank()) texts.remove(key) else texts[key] = text
    }
}
