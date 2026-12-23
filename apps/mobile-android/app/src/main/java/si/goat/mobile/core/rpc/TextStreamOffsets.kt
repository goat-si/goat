package si.goat.mobile.core.rpc

import java.util.concurrent.ConcurrentHashMap

/** What an append adds to the text already held. */
internal sealed interface TextAppendStep {
    data class Add(val text: String) : TextAppendStep
    data class Replace(val text: String) : TextAppendStep
    /** A part before this append is missing. [isNew] is false while the computer was already asked for the whole text. */
    data class Gap(val isNew: Boolean) : TextAppendStep
}

/**
 * How far each streaming item is known, in UTF-16 units, as `text_append` counts them (host_frame_cards_threads.rs). An append
 * at the end is added, one that starts earlier loses what is already held, and one that starts later needs a resync.
 */
internal class TextStreamOffsets {
    private val endByItem = ConcurrentHashMap<String, Long>()
    private val waiting = ConcurrentHashMap.newKeySet<String>()

    fun step(key: String, text: String, offset: Long?, replace: Boolean): TextAppendStep {
        if (replace) {
            waiting -= key
            endByItem[key] = (offset ?: 0L) + text.length
            return TextAppendStep.Replace(text)
        }
        val held = endByItem[key] ?: 0L
        // An older computer sends no offset. Its appends always continue the text.
        val from = offset ?: held
        if (from > held) return TextAppendStep.Gap(isNew = waiting.add(key))
        endByItem[key] = maxOf(held, from + text.length)
        return TextAppendStep.Add(text.drop((held - from).coerceIn(0L, text.length.toLong()).toInt()))
    }

    fun forgetItem(key: String) {
        endByItem.remove(key)
        waiting -= key
    }

    fun forget(prefix: String) {
        endByItem.keys.removeAll { it.startsWith(prefix) }
        waiting.removeAll { it.startsWith(prefix) }
    }
}
