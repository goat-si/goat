package si.goat.mobile.features.bots.chat

import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.res.stringResource
import kotlinx.coroutines.delay
import si.goat.mobile.R
import si.goat.mobile.core.ffi.QuotedMessage
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.QuotedReplies
import si.goat.mobile.designsystem.components.rememberSystemReduceMotionEnabled
import si.goat.mobile.features.quotes.QuoteHighlight
import si.goat.mobile.features.quotes.QuoteOriginals
import si.goat.mobile.features.quotes.isFromElsewhere
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.threads.detail.AcceptedRequestIds
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.threads.detail.quoteMachineIds
import si.goat.mobile.preview.PreviewGoatCoreClient

/** Keeps the quote of each chat with its draft, so it is there again after Android ended the app. */
interface GoatBotQuoteDrafts {
    fun load(chat: String): QuotedMessage?
    fun save(chat: String, quote: QuotedMessage?)
}

/** The drafts the threads use. A bot chat is a thread, so its quote goes when the computer is removed. */
internal class StoredGoatBotQuoteDrafts(private val store: ThreadDraftStore) : GoatBotQuoteDrafts {
    override fun load(chat: String): QuotedMessage? = store.get(chat).quote
    override fun save(chat: String, quote: QuotedMessage?) {
        store.mutate(chat) { it.copy(quote = quote) }
    }

    companion object {
        fun of(client: GoatCoreClient): GoatBotQuoteDrafts =
            StoredGoatBotQuoteDrafts(if (client is PreviewGoatCoreClient) ThreadDraftStore(persistence = null) else ThreadDraftStore.forProcess())
    }
}

/** The open chat, by the key its thread has everywhere. Null while the chat has no thread yet. */
internal val GoatBotFullUiState.quoteChat: String?
    get() = snapshot?.let { open -> open.activeThreadId?.takeIf(String::isNotBlank)?.let { HostScopedThreadId.format(open.environmentId, it) } }

/** Shows the quote of the chat that is open now. The text of the message box goes along to another chat, and a quote does not. */
internal fun GoatBotFullUiState.withQuoteOfOpenChat(drafts: GoatBotQuoteDrafts?): GoatBotFullUiState {
    val chat = quoteChat?.takeIf { it != composerQuoteChat } ?: return this
    if (composerQuoteChat == null && composerQuote != null) {
        // A chat that only just got its thread is still the same chat.
        drafts?.save(chat, composerQuote)
        return copy(composerQuoteChat = chat)
    }
    return copy(composerQuoteChat = chat, composerQuote = drafts?.load(chat))
}

/** Puts [quote] on the message being written, or takes the quote off. The text stays as it is. */
internal fun GoatBotFullUiState.withQuote(quote: QuotedMessage?, drafts: GoatBotQuoteDrafts?): GoatBotFullUiState {
    val chat = quoteChat
    if (chat != null) drafts?.save(chat, quote)
    return copy(composerQuote = quote, composerQuoteChat = chat)
}

/** The message went out from [chat] with [sent]. A quote chosen since then belongs to the next message. */
internal fun GoatBotFullUiState.withoutSentQuote(chat: String?, sent: QuotedMessage?, drafts: GoatBotQuoteDrafts?): GoatBotFullUiState {
    if (sent == null) return this
    if (chat != null && drafts?.load(chat) == sent) drafts.save(chat, null)
    return if (composerQuoteChat == chat && composerQuote == sent) copy(composerQuote = null) else this
}

/** A quote of this message, or null for a row that is none. */
internal fun GoatBotEntry.quoted(botName: String, botId: String?, you: String): QuotedMessage? = when (this) {
    is GoatBotEntry.User -> QuotedReplies.quote(GoatBotUserText.shown(text), hostMessageId, you, QuotedMessage.PERSON)
    is GoatBotEntry.Bot -> QuotedReplies.quote(text, hostMessageId, botName, QuotedMessage.BOT, botId)
    else -> null
}

/** Whether the computer calls this message [messageId]. A quote of a message that was just sent names its request instead. */
internal fun GoatBotEntry.isCalled(messageId: String): Boolean = when (this) {
    is GoatBotEntry.User -> hostMessageId == messageId || AcceptedRequestIds.requestOf(hostMessageId ?: id) == messageId
    is GoatBotEntry.Bot -> hostMessageId == messageId
    else -> false
}

/** What the rows of a chat do with quotes. */
@Stable
internal class GoatBotQuoteActions(val onQuote: (GoatBotEntry) -> Unit, val onOpen: (QuotedMessage) -> Unit)

/** The quotes of an open bot chat: how to make one, and the way from one to its original. */
@Stable
internal class GoatBotQuotes(val actions: GoatBotQuoteActions, val originals: QuoteOriginals, private val target: () -> String?) {
    /** The row to scroll to. */
    val targetEntryId: String? get() = target()
}

private const val JUMP_MS = 500L

@Composable
internal fun rememberGoatBotQuotes(viewModel: GoatBotFullViewModel, botName: String, botId: String?): GoatBotQuotes {
    val scope = rememberCoroutineScope()
    val reducesMotion = rememberSystemReduceMotionEnabled()
    val client = LocalRichContentScope.current?.host as? GoatCoreClient
    val you = stringResource(R.string.quote_author_you)
    val latestBot by rememberUpdatedState(botName to botId)
    val jump = remember(viewModel) { mutableStateOf<String?>(null) }
    // Let go of after the scroll, so a second tap on the same quote scrolls again.
    LaunchedEffect(jump.value) {
        if (jump.value != null) {
            delay(JUMP_MS)
            jump.value = null
        }
    }
    return remember(viewModel, client, you, reducesMotion) {
        val originals = QuoteOriginals(
            scope = scope,
            highlight = QuoteHighlight(reducesMotion),
            isElsewhere = { quote ->
                val open = viewModel.uiState.value.snapshot
                val environmentId = open?.environmentId.orEmpty()
                quote.isFromElsewhere(open?.activeThreadId.orEmpty(), client?.let { quoteMachineIds(it, environmentId) } ?: setOf(environmentId))
            },
            reveal = { messageId ->
                val row = viewModel.uiState.value.rows.firstOrNull { it is GoatBotChatRow.Item && it.entry.isCalled(messageId) }
                (row as? GoatBotChatRow.Item)?.entry?.id?.also {
                    // A match that Find stands on would hold the list where it is.
                    if (viewModel.uiState.value.findOpen) viewModel.closeFind()
                    jump.value = it
                }
            },
        )
        val actions = GoatBotQuoteActions(
            onQuote = { entry -> entry.quoted(latestBot.first, latestBot.second, you)?.let(viewModel::setQuote) },
            onOpen = originals::open,
        )
        GoatBotQuotes(actions, originals) { jump.value }
    }
}
