package si.goat.mobile.core.ffi

/**
 * The message a reply quotes (`goat2_contracts::QuotedMessage`). It travels beside the person's words and is never part of them.
 */
data class QuotedMessage(
    /** Plain words, at most 600 characters. */
    val excerpt: String,
    /** The computer's own id of the original: an input id, an answer's message id or `notify:<seq>`. Null when it cannot be named. */
    val messageId: String? = null,
    val selectedText: String? = null,
    val authorLabel: String? = null,
    /** One of [PERSON], [BOT] and [AGENT]. */
    val authorKind: String? = null,
    val authorBotId: String? = null,
    val sourceThreadId: String? = null,
    val sourceMachineId: String? = null,
    /** Read out of a message that was saved with its quote written above the words. [selectedText] then holds the quoted Markdown. */
    val isWrittenInText: Boolean = false,
) {
    companion object {
        const val PERSON = "person"
        const val BOT = "bot"
        const val AGENT = "agent"
    }
}

/** A message that was saved with its quote written above the words. */
data class LegacyQuote(val quoted: String, val excerpt: String, val body: String)

/**
 * The shared rules for quotes (`quoted_reply_ffi.rs`). `DirectQuotedReplyUniFfi` calls the Rust library. The JVM tests, which have
 * none, bring their own.
 */
interface QuotedReplyCore {
    fun excerpt(markdown: String): String
    fun splitLegacy(text: String, hasAttachments: Boolean): LegacyQuote?

    /** The text for a computer that cannot read the field. */
    fun fallbackText(quote: QuotedMessage, text: String): String
    fun isCommand(text: String): Boolean
    fun fromJson(json: String): QuotedMessage?

    /** Null when the quote breaks a limit of the contract. */
    fun toJson(quote: QuotedMessage): String?
}
