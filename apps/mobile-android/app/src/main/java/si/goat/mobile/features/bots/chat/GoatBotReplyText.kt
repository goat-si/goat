package si.goat.mobile.features.bots.chat

import si.goat.mobile.core.rpc.MobileWireFfi
import si.goat.mobile.features.threads.detail.ThreadInternalDeliveryClassifier
import si.goat.mobile.features.threads.detail.ThreadMessageParseCache
import si.goat.mobile.features.threads.detail.ThreadRemoteReportsParser

/**
 * What a person sees of a bot's reply. The shared core decides it (`is_suppressed_assistant_message` and
 * `sanitize_assistant_reply`), as it does for threads and on iOS.
 *
 * The chat is projected again for every update. So a settled reply is asked about once, and a reply that is still written once for
 * each of its texts.
 */
internal object GoatBotReplyText {
    @Volatile private var lastWritten: Pair<String, String?>? = null

    /** [text] without what leaked into it, or null when nothing of it is for a person. [streaming] text may still grow. */
    fun shown(text: String, streaming: Boolean = false): String? {
        if (text.isBlank()) return null
        if (!streaming) return ThreadMessageParseCache.getOrReadReply(text) { read(it, streaming = false) }
        lastWritten?.let { (written, shown) -> if (written == text) return shown }
        return read(text, streaming = true).also { lastWritten = text to it }
    }

    private fun read(text: String, streaming: Boolean): String? =
        if (MobileWireFfi.isNoReplySuppressed(text, bot = true) || ThreadInternalDeliveryClassifier.isSuppressedAssistantMessage(text, streaming)) null
        else ThreadRemoteReportsParser.visibleAssistantReply(text, streaming).takeIf { it.isNotBlank() }
}
