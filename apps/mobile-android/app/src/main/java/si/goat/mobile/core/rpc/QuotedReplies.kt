package si.goat.mobile.core.rpc

import kotlin.coroutines.AbstractCoroutineContextElement
import kotlin.coroutines.CoroutineContext
import kotlin.coroutines.EmptyCoroutineContext
import kotlinx.coroutines.currentCoroutineContext
import org.json.JSONObject
import si.goat.mobile.core.ffi.DirectQuotedReplyUniFfi
import si.goat.mobile.core.ffi.QuotedMessage
import si.goat.mobile.core.ffi.QuotedReplyCore
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind

/** The words a person wrote, and the quote that belongs to them. */
internal data class QuotedWords(val body: String, val quote: QuotedMessage?)

/** Quotes on their way in and out of the log, with every rule taken from the shared library. */
internal object QuotedReplies {
    const val FIELD = "quotedMessage"
    private const val LABEL_MAX = 200
    /** Most characters of the selected words (QUOTE_SELECTION_MAX_CHARS of goat2-contracts). */
    private const val SELECTION_MAX = 8_000
    private val WHITE_SPACE = Regex("[\\s\\u0085]+")
    private const val PROMPT_BLOCK_START = "\n\n<quoted_message "
    private const val PROMPT_BLOCK_END = "</quoted_message>"

    /** The tests put theirs here, because a JVM cannot load the Android library. */
    @Volatile internal var testCore: QuotedReplyCore? = null

    private inline fun <T> ask(call: (QuotedReplyCore) -> T): T? = try {
        call(testCore ?: DirectQuotedReplyUniFfi)
    } catch (_: LinkageError) {
        null
    }

    /** A quote of [words] or of the part [selected] in them, or null when there is nothing to quote. */
    fun quote(
        words: String, messageId: String?, authorLabel: String?, authorKind: String?, authorBotId: String? = null, selected: String? = null,
    ): QuotedMessage? {
        if (words.isBlank()) return null
        val part = selected?.let(::selection)
        val label = authorLabel?.filterNot { it.isISOControl() && !it.isWhitespace() }?.split(WHITE_SPACE)?.filter(String::isNotEmpty)?.joinToString(" ").orEmpty()
        return QuotedMessage(
            excerpt = ask { it.excerpt(part ?: words) } ?: return null,
            selectedText = part,
            messageId = messageId?.trim()?.ifEmpty { null },
            authorLabel = label.substring(0, label.offsetByCodePoints(0, minOf(LABEL_MAX, label.codePointCount(0, label.length)))).ifEmpty { null },
            authorKind = authorKind,
            authorBotId = authorBotId?.trim()?.ifEmpty { null },
        )
    }

    /** Selected words as the computer takes them: no control characters, and no more than it allows. */
    private fun selection(words: String): String? {
        val text = words.replace("\r\n", "\n").replace('\r', '\n').filterNot { it.isISOControl() && it != '\n' && it != '\t' }.trim()
        return text.substring(0, text.offsetByCodePoints(0, minOf(SELECTION_MAX, text.codePointCount(0, text.length)))).ifEmpty { null }
    }

    /** The `quotedMessage` of a logged line, a queued input or a saved send. */
    fun of(json: JSONObject): QuotedMessage? = json.optJSONObject(FIELD)?.let { parse(it.toString()) }

    fun parse(json: String): QuotedMessage? = ask { it.fromJson(json) }

    /** The object to send or save. A quote taken out of an old message can be longer than the contract allows, and then keeps its excerpt. */
    fun json(quote: QuotedMessage): String? = ask { it.toJson(quote) ?: it.toJson(quote.copy(selectedText = null)) }

    fun isCommand(text: String): Boolean = ask { it.isCommand(text) } == true

    /** [body] with [quote] written above it, for a place that has no field for a quote. */
    fun written(quote: QuotedMessage?, body: String): String = if (quote == null) body else ask { it.fallbackText(quote, body) } ?: body

    /** Takes a quote that was written above the words out of [text]. A message with a [logged] quote keeps its text as it is. */
    fun read(text: String, hasAttachments: Boolean, logged: QuotedMessage?): QuotedWords {
        // The model gets no quote with a command, also when a queued message was changed into one.
        if (logged != null || !text.startsWith('>')) return QuotedWords(text, logged?.takeUnless { isCommand(text) })
        val old = ask { it.splitLegacy(text, hasAttachments) } ?: return QuotedWords(text, null)
        return QuotedWords(old.body, QuotedMessage(excerpt = old.excerpt, selectedText = old.quoted, isWrittenInText = true))
    }

    /**
     * The words of an engine's echo of a turn. The echo ends with the block the computer wrote for the model
     * (goat2-host-ports quoted_message.rs), which is not part of the message. Web does the same in quotedMessage.ts.
     */
    fun withoutPromptBlock(text: String): String {
        if (!text.trimEnd().endsWith(PROMPT_BLOCK_END)) return text
        val at = text.indexOf(PROMPT_BLOCK_START)
        return if (at < 0) text else text.substring(0, at)
    }

    /** The field for a message with [text]. A command goes without its quote. */
    fun outgoing(quote: QuotedMessage?, text: String): JSONObject? =
        if (quote == null || isCommand(text)) null else json(quote)?.let(::JSONObject)
}

/** Carries the quote of one send through the client interfaces, as the context records of a message do. */
internal class QuotedMessageContext(val quote: QuotedMessage) : AbstractCoroutineContextElement(Key) {
    companion object Key : CoroutineContext.Key<QuotedMessageContext>
}

internal fun quoteContext(quote: QuotedMessage?): CoroutineContext = if (quote == null) EmptyCoroutineContext else QuotedMessageContext(quote)

internal suspend fun currentQuote(): QuotedMessage? = currentCoroutineContext()[QuotedMessageContext]?.quote

/**
 * The quotes of logged inputs. An engine writes an item of its own for a message, which takes the place of the logged input and does
 * not repeat the quote. The two can come on different pages.
 */
internal object LoggedQuotes {
    private const val LIMIT = 2_000
    private val byInputId = object : LinkedHashMap<String, QuotedMessage>() {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, QuotedMessage>?) = size > LIMIT
    }

    fun record(line: JSONObject) {
        if (line.optString("type") != "input.accepted") return
        val quote = QuotedReplies.of(line) ?: return
        listOf("inputId", "id").forEach { note(if (line.isNull(it)) "" else line.optString(it), quote) }
    }

    fun note(inputId: String, quote: QuotedMessage) {
        val id = inputId.trim().ifEmpty { return }
        synchronized(byInputId) { byInputId[id] = quote }
    }

    fun of(inputId: String?): QuotedMessage? = inputId?.let { synchronized(byInputId) { byInputId[it] } }

    fun clearForTests() = synchronized(byInputId) { byInputId.clear() }
}

/** A message of the person with its quote apart from the words. */
internal fun ThreadFeedItem.withQuote(logged: QuotedMessage?): ThreadFeedItem {
    val words = QuotedReplies.read(body, attachments.isNotEmpty(), logged)
    return if (words.quote == null) this else copy(body = words.body, quote = words.quote)
}

/** Adds the quote of a message whose logged input came on a later page than the message itself. */
internal fun ThreadFeedItem.withLoggedQuote(): ThreadFeedItem {
    if (kind != ThreadMessageKind.USER || quote?.isWrittenInText == false) return this
    val logged = LoggedQuotes.of(hostMessageId ?: id) ?: return this
    return copy(body = QuotedReplies.written(quote, body), quote = logged)
}
