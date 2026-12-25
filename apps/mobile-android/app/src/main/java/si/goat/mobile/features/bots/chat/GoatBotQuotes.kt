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
import si.goat.mobile.core.rpc.QuotedReplies
import si.goat.mobile.designsystem.components.rememberSystemReduceMotionEnabled
import si.goat.mobile.features.quotes.QuoteHighlight
import si.goat.mobile.features.quotes.QuoteOriginals
import si.goat.mobile.features.quotes.isFromElsewhere
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.threads.detail.AcceptedRequestIds
import si.goat.mobile.features.threads.detail.quoteMachineIds

/** A quote of this message or of the words [selected] in it, or null for a row that is none. */
internal fun GoatBotEntry.quoted(botName: String, botId: String?, you: String, selected: String? = null): QuotedMessage? = when (this) {
    is GoatBotEntry.User -> QuotedReplies.quote(GoatBotUserText.shown(text), hostMessageId, you, QuotedMessage.PERSON, selected = selected)
    is GoatBotEntry.Bot -> QuotedReplies.quote(text, hostMessageId, botName, QuotedMessage.BOT, botId, selected)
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
internal class GoatBotQuoteActions(val onQuote: (entry: GoatBotEntry, selected: String?) -> Unit, val onOpen: (QuotedMessage) -> Unit)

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
            onQuote = { entry, selected -> entry.quoted(latestBot.first, latestBot.second, you, selected)?.let(viewModel::setQuote) },
            onOpen = originals::open,
        )
        GoatBotQuotes(actions, originals) { jump.value }
    }
}
