package si.goat.mobile.features.bots.work

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import si.goat.mobile.features.bots.BotCard
import si.goat.mobile.features.bots.LiveGoatBotFullSupport
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.inbox.InboxFleetFanInDedup
import si.goat.mobile.features.inbox.InboxQueueClient
import si.goat.mobile.features.inbox.InboxQueueItem
import si.goat.mobile.features.inbox.InboxQueueKind
import si.goat.mobile.features.inbox.InboxQueueViewModel
import si.goat.mobile.features.inbox.InboxRequestBody
import si.goat.mobile.features.inbox.LocalInboxBiometricAuthorizer
import si.goat.mobile.features.richcontent.LocalRichContentScope

/**
 * What the open chat itself waits for: secrets, handoffs, resends, decisions and questions. An approval has its own card
 * in the chat, and the requests of the bot's workers have [BotChildApprovalsDock].
 */
internal fun botChatRequests(items: List<InboxQueueItem>, snapshot: GoatBotFullSnapshot?): List<InboxQueueItem> {
    val environmentId = snapshot?.environmentId ?: return emptyList()
    val open = snapshot.activeThreadId?.let(LiveGoatBotFullSupport::stripRawThreadId) ?: return emptyList()
    return InboxFleetFanInDedup.deduplicateQueueItems(items).filter { item ->
        item.kind != InboxQueueKind.APPROVAL && item.environmentId == environmentId && item.requestRef() != null &&
            LiveGoatBotFullSupport.stripRawThreadId(item.threadId) == open
    }
}

/** The requests [BotRequestDock] shows. The card of the same question in the chat then offers no second answer. */
internal val LocalBotChatRequests = compositionLocalOf<List<InboxQueueItem>> { emptyList() }

@Composable
internal fun ProvideBotChatRequests(viewModel: GoatBotFullViewModel, content: @Composable () -> Unit) {
    val inbox = LocalRichContentScope.current?.host as? InboxQueueClient
    if (inbox == null) {
        content()
        return
    }
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val queue by inbox.inboxQueue.collectAsStateWithLifecycle()
    val snapshot = state.snapshot
    val requests = remember(queue.items, snapshot?.environmentId, snapshot?.activeThreadId) { botChatRequests(queue.items, snapshot) }
    CompositionLocalProvider(LocalBotChatRequests provides requests, content = content)
}

/** Above the message box: the open requests of this chat, answered as in the Inbox. */
@Composable
internal fun BotRequestDock() {
    val inbox = LocalRichContentScope.current?.host as? InboxQueueClient ?: return
    val requests = LocalBotChatRequests.current
    if (requests.isEmpty()) return
    val authorizer = LocalInboxBiometricAuthorizer.current
    val scope = remember(inbox) { CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate) }
    val actions = remember(inbox, scope, authorizer) { InboxQueueViewModel(inbox, scope, biometricAuthorizer = authorizer) }
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    DisposableEffect(actions, lifecycle) {
        // What a handoff shows only to this person leaves the screen with the app, as in the Inbox.
        val observer = LifecycleEventObserver { _, event -> if (event == Lifecycle.Event.ON_STOP) actions.clearOpenedHandoffs(clearClipboard = false) }
        lifecycle.addObserver(observer)
        onDispose {
            lifecycle.removeObserver(observer)
            actions.clearOpenedHandoffs()
            actions.close()
            scope.cancel()
        }
    }
    val state by actions.actions.collectAsStateWithLifecycle()
    val maxHeight = (LocalConfiguration.current.screenHeightDp * 0.45f).dp
    Column(
        Modifier.heightIn(max = maxHeight).verticalScroll(rememberScrollState()).padding(horizontal = 12.dp, vertical = 6.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        requests.forEach { item ->
            key(item.id, item.requestId) {
                BotCard {
                    InboxRequestBody(item, true, actions, state, onApprove = { actions.approve(item, it, grouped = false) }, onOpenThread = null)
                }
            }
        }
    }
}
