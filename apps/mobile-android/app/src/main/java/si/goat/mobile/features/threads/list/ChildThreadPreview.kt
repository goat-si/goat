package si.goat.mobile.features.threads.list

import si.goat.mobile.core.rpc.Beta18NoReplySuppression
import si.goat.mobile.features.richcontent.marks.InlineMarkScanner

/** A card holds the last answer on one line, so the text an agent leaked after its marker follows it after a space. */
private val FLATTENED_MARKER = Regex("""^(?:NO_REPLY|\[SILENT])\s+(?=(?:user|assistant|model|system)\b|<|\[GOAT\b)""")

/** The preview a child thread's card shows, or null when its last answer only says that there is no answer. */
internal fun childThreadPreview(lastAnswer: String?): String? {
    val text = lastAnswer?.trim().orEmpty()
    if (text.isEmpty() || FLATTENED_MARKER.containsMatchIn(text) || Beta18NoReplySuppression.isSuppressedSettledAssistant(text)) return null
    return InlineMarkScanner.strip(text)
}
