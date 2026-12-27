package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import si.goat.mobile.core.ffi.QuotedMessage
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.QuotedReplies
import si.goat.mobile.designsystem.components.rememberSystemReduceMotionEnabled
import si.goat.mobile.features.quotes.QuoteHighlight
import si.goat.mobile.features.quotes.QuoteOriginals
import si.goat.mobile.features.quotes.isFromElsewhere
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.resolveLiveThreadRuntime

/** A quote of [item]. [words] are the ones its row shows, so a message that quotes another one is quoted without that quote. */
internal fun quoteOfMessage(item: ThreadFeedItem, words: String, you: String, assistant: String, selected: String? = null): QuotedMessage? =
    if (item.kind == ThreadMessageKind.USER) QuotedReplies.quote(words, item.hostMessageId, you, QuotedMessage.PERSON, selected = selected)
    else QuotedReplies.quote(words, item.hostMessageId, assistant, QuotedMessage.AGENT, selected = selected)

/** Whether the computer calls this message [messageId]. A quote of a message that was just sent names its request instead. */
internal fun ThreadFeedItem.isCalled(messageId: String): Boolean =
    hostMessageId == messageId || (kind == ThreadMessageKind.USER && AcceptedRequestIds.requestOf(hostMessageId ?: id) == messageId)

/** Whether the computer that takes messages for [environmentId] knows `quotedMessage` and `editedInputId`. */
internal fun readsQuotedReply(coreClient: GoatCoreClient, environmentId: String): Boolean {
    val runtime = resolveLiveThreadRuntime(coreClient) ?: return false
    val transport = runtime.resolveTransportAndMachine(environmentId.ifBlank { null }).first ?: environmentId
    return runtime.frames.readsQuotedReply(transport) == true
}

/** The names a quote can use for the machine of [environmentId]. */
internal fun quoteMachineIds(coreClient: GoatCoreClient, environmentId: String): Set<String> =
    resolveLiveThreadRuntime(coreClient)?.frames?.localNodeIdToEnvironmentIdSnapshot().orEmpty()
        .filterValues { it == environmentId }.keys + environmentId

/** Scrolls to the message the computer calls [messageId], and opens the fold that hides it. Null when it is not loaded. */
internal suspend fun ThreadFeedController.revealOriginal(messageId: String, listState: LazyListState, animates: Boolean): String? {
    val rows = uiState.value.rows
    val shown = rows.mapNotNull { (it as? ThreadFeedRow.Message)?.message?.item }
    val item = (shown + extras.state.value.messages).firstOrNull { it.isCalled(messageId) } ?: return null
    val isFolded = rows.any { it is ThreadFeedRow.RunFold && !it.expanded && item.id in it.fold.hiddenEntryIds }
    val index = feedListIndexOf(rows) { it is ThreadFeedRow.Message && it.message.item.id == item.id }.takeIf { it >= 0 }
        ?: (if (isFolded) findMessageRow(item.id) else null)
        ?: return null
    if (animates) listState.animateScrollToItem(index) else listState.scrollToItem(index)
    return item.id
}

@Composable
internal fun rememberThreadQuoteOriginals(
    coreClient: GoatCoreClient, threadKey: String, controller: ThreadFeedController, listState: LazyListState,
): QuoteOriginals {
    val scope = rememberCoroutineScope()
    val reducesMotion = rememberSystemReduceMotionEnabled()
    return remember(coreClient, threadKey, controller, listState, reducesMotion) {
        val scoped = HostScopedThreadId.parse(threadKey)
        QuoteOriginals(
            scope = scope,
            highlight = QuoteHighlight(reducesMotion),
            isElsewhere = { it.isFromElsewhere(scoped.threadId, quoteMachineIds(coreClient, scoped.environmentId)) },
            reveal = { controller.revealOriginal(it, listState, animates = !reducesMotion) },
        )
    }
}

/** Quotes the words somebody selected in [item]. */
internal fun ThreadFeedActions.quoteSelected(item: ThreadFeedItem): ((String) -> Unit)? =
    onQuoteReply?.let { quote -> { selected -> quote(item, item.body, selected) } }
