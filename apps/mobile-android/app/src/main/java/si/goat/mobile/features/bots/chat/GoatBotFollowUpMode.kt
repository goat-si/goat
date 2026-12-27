package si.goat.mobile.features.bots.chat

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import java.util.concurrent.ConcurrentHashMap
import si.goat.mobile.R
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.bots.LiveGoatBotOutbox
import si.goat.mobile.features.settings.bot.AutomationPillButton
import si.goat.mobile.features.threads.detail.ComposerDispatchMode
import si.goat.mobile.features.threads.resolveLiveThreadRuntime
import si.goat.mobile.features.threads.resolveThreadControlOperationsClient
import si.goat.mobile.features.threads.ServerQueueAndHoldStore

/**
 * Carries the chosen mode of the next message to the live service.
 * The chat holds a wrapper of that service whose send call takes the text alone.
 */
internal object GoatBotFollowUpBridge {
    private val staged = ConcurrentHashMap<String, ComposerDispatchMode>()

    fun stage(snapshot: GoatBotFullSnapshot?, choice: ComposerDispatchMode?) {
        val threadId = snapshot?.activeThreadId ?: return
        val key = HostScopedThreadId.format(snapshot.environmentId, threadId)
        // Without a running turn there is nothing to steer.
        if (snapshot.activeRunId.isNullOrBlank()) staged.remove(key) else staged[key] = choice ?: snapshot.followUpDefault
    }

    /** This chat's running turn says nothing about another bot's, so a message to that one waits its turn there. */
    fun clear(snapshot: GoatBotFullSnapshot?) {
        take(snapshot?.environmentId, snapshot?.activeThreadId)
    }

    fun take(environmentId: String?, rawThreadId: String?): ComposerDispatchMode =
        rawThreadId?.let { staged.remove(HostScopedThreadId.format(environmentId, it)) } ?: ComposerDispatchMode.QUEUE
}

/** The queue calls of [client]. The core keeps a message it is sending right now, so a cancel is checked. */
internal fun goatBotQueueCalls(client: GoatCoreClient) = GoatBotQueueCalls(
    edit = { threadId, inputId, text ->
        resolveThreadControlOperationsClient(client)?.editQueuedInput(threadId, inputId, text, ServerQueueAndHoldStore.queueRevisionFor(threadId))
            ?: CoreActionResult.Unavailable("Queue edit unavailable.")
    },
    cancel = { threadId, entryId ->
        val runtime = resolveLiveThreadRuntime(client)?.takeIf { GoatBotQueueCalls.isOnThisPhone(entryId) }
        if (runtime != null && !LiveGoatBotOutbox.isWaiting(runtime, entryId)) {
            CoreActionResult.Rejected("This message was already sent.")
        } else {
            val result = client.cancelOutboxItem(threadId, entryId)
            if (runtime != null && LiveGoatBotOutbox.isWaiting(runtime, entryId)) {
                CoreActionResult.Rejected("This message is being sent.")
            } else {
                runtime?.let { LiveGoatBotOutbox.drainThread(it, threadId) }
                result
            }
        }
    },
    retry = { threadId, entryId ->
        client.retryOutboxItem(threadId, entryId).also { resolveLiveThreadRuntime(client)?.let { runtime -> LiveGoatBotOutbox.drainThread(runtime, threadId) } }
    },
)

/** Takes back, retries or changes a waiting message through the client the threads use for their own queue. */
class GoatBotQueueCalls(
    val cancel: suspend (threadId: String, entryId: String) -> CoreActionResult,
    val retry: suspend (threadId: String, entryId: String) -> CoreActionResult,
    /** Replaces the text of a message the computer holds. Its files and its place stay. */
    val edit: suspend (threadId: String, inputId: String, text: String) -> CoreActionResult,
) {
    companion object {
        /** An entry of this phone's outbox. The host's own queue names its messages by input id. */
        fun isOnThisPhone(entryId: String): Boolean = entryId.startsWith("outbox-")

        /** Null when the call went through. A retry that waits for the computer did too. */
        fun failure(result: CoreActionResult): String? = when (result) {
            CoreActionResult.Accepted, is CoreActionResult.QueuedOffline -> null
            is CoreActionResult.Rejected -> result.message
            is CoreActionResult.Unavailable -> result.reason
        }
    }
}

/** The computer holds this message until the turn ends, so an edit changes it there and its files stay. */
internal val GoatBotEntry.User.isHeldByComputer: Boolean
    get() = delivery == GoatBotDelivery.QUEUED && !GoatBotQueueCalls.isOnThisPhone(id)

/** The computer never got this message. */
internal val GoatBotEntry.User.waitsOnThisPhone: Boolean
    get() = delivery == GoatBotDelivery.QUEUED && GoatBotQueueCalls.isOnThisPhone(id)

/** Leaving the chat ends an edit. The message stays queued there as it was. */
internal fun GoatBotFullUiState.withoutEditOfAnotherChat(): GoatBotFullUiState {
    val open = snapshot?.activeThreadId
    if (editingQueuedId == null || open == null || open == editingQueuedThreadId) return this
    return copy(editingQueuedId = null, editingQueuedThreadId = null, editingQueuedQuote = null, composerText = "")
}

/** Edit moves only the text back, so a message of this phone that has files does not offer it. */
internal val GoatBotEntry.User.canReturnToComposer: Boolean
    get() = isHeldByComputer || (attachments.isEmpty() && (delivery == GoatBotDelivery.FAILED || GoatBotQueueCalls.isOnThisPhone(id)))

/** The mode the next message goes out with, or null while no turn runs or nothing is typed. */
internal fun GoatBotFullUiState.offeredFollowUpMode(): ComposerDispatchMode? {
    val snap = snapshot?.takeIf { it.isOnline && !it.activeRunId.isNullOrBlank() } ?: return null
    if (editingQueuedId != null || (composerText.isBlank() && attachments.isEmpty())) return null
    if (attachments.isEmpty() && GoatBotComposerRules.isClearCommand(composerText)) return null
    return followUpChoice ?: snap.followUpDefault
}

/** True when this draft can wait on the phone until the computer is back. Files wait with it on a paired computer. */
internal fun GoatBotFullSnapshot.keepsUnsent(text: String, attachmentCount: Int): Boolean =
    !isOnline && canQueueOffline && refusedBy == null && (attachmentCount == 0 || attachmentsSupported) && !GoatBotComposerRules.isClearCommand(text)

/** Above the message box while the bot works: whether the message reaches this turn or waits for its end. */
@Composable
internal fun GoatBotFollowUpModeRow(mode: ComposerDispatchMode, onSelect: (ComposerDispatchMode) -> Unit) {
    val steers = mode == ComposerDispatchMode.STEER
    Row(
        Modifier.fillMaxWidth().selectableGroup(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        listOf(
            ComposerDispatchMode.STEER to stringResource(R.string.b22_bot_steer),
            ComposerDispatchMode.QUEUE to stringResource(R.string.b22_bot_queue),
        ).forEach { (choice, label) ->
            AutomationPillButton(
                label = label,
                onClick = { onSelect(choice) },
                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                primary = choice == mode,
                role = Role.RadioButton,
                selectedState = choice == mode,
            )
        }
        Text(
            stringResource(if (steers) R.string.b22_bot_steer_about else R.string.b22_bot_queue_about),
            style = MaterialTheme.typography.bodySmall,
            color = GoatTheme.colors.foregroundMuted,
            modifier = Modifier.weight(1f),
        )
    }
}

/** Above the message box while its text belongs to a message the computer holds. */
@Composable
internal fun GoatBotQueuedEditRow(onCancel: () -> Unit) {
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(
            stringResource(R.string.b25_bot_editing_queued),
            style = MaterialTheme.typography.bodySmall,
            color = GoatTheme.colors.foregroundMuted,
            modifier = Modifier.weight(1f),
        )
        AutomationPillButton(
            label = stringResource(R.string.b25_bot_editing_cancel),
            onClick = onCancel,
            modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
        )
    }
}
