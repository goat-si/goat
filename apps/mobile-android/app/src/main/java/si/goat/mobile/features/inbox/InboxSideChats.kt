package si.goat.mobile.features.inbox

import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.threads.ThreadExtendedActionsClient
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.threads.detail.ThreadComposerTriggerCoordinator

/** "/side ..." or "/btw ..." typed as the answer to [question] (RN `sideChatAnswer`, answer-side-chat.ts:35-56). */
internal data class InboxSideChatCommand(val question: InboxQuestion, val prompt: String?)

internal sealed interface InboxSideChatResult {
    data class Opened(val threadId: String) : InboxSideChatResult
    data class Refused(val message: String, val reason: String? = null) : InboxSideChatResult
}

/** Opens a thread's side chat from the Inbox and Decisions, as its composer does (RN decisionInboxSideChat.ts:13-55). */
internal class InboxSideChats private constructor(
    private val core: GoatCoreClient,
    private val actions: ThreadExtendedActionsClient,
    private val threads: ThreadsListClient?,
) {
    /** The first typed answer that is a side chat command, or null when the answers are ordinary ones. */
    fun commandIn(item: InboxQueueItem, typed: (InboxQuestion) -> String?): InboxSideChatCommand? {
        val command = item.questions.firstNotNullOfOrNull { question ->
            typed(question)?.let { ThreadComposerTriggerCoordinator.parseSideChatSendCommand(it, isSideChat = false) }
                ?.let { InboxSideChatCommand(question, it.prompt) }
        }
        return command?.takeIf { canStart(item) }
    }

    /** A side chat cannot start from a side chat or a sub-agent (RN `canStartSideChat`); there the text is an answer. */
    private fun canStart(item: InboxQueueItem): Boolean {
        val environmentId = item.environmentId?.takeIf { it.isNotBlank() } ?: return false
        if (item.threadId.isBlank()) return false
        val thread = threads?.threadsListMetadata?.value?.get(core.threadKey(environmentId, item.threadId)) ?: return true
        return !thread.isSideChat && thread.sideChatOfThreadId.isNullOrBlank() && !thread.isSubagent
    }

    suspend fun open(item: InboxQueueItem, prompt: String?): InboxSideChatResult {
        val environmentId = item.environmentId.orEmpty()
        val existing = newestSideChat(environmentId, item.threadId)
        if (existing != null) {
            val sent = if (prompt == null) CoreActionResult.Accepted else core.sendMessage(existing, prompt)
            return refusal(sent)?.let { InboxSideChatResult.Refused(it, reasonOf(sent)) } ?: InboxSideChatResult.Opened(existing)
        }
        val (result, created) = actions.createSideChat(core.threadKey(environmentId, item.threadId), prompt)
        val message = refusal(result) ?: if (created.isNullOrBlank()) "Could not open side chat." else null
        return if (message == null) InboxSideChatResult.Opened(requireNotNull(created)) else InboxSideChatResult.Refused(message, reasonOf(result))
    }

    private fun newestSideChat(environmentId: String, threadId: String): String? {
        val rawParent = HostScopedThreadId.parse(threadId).threadId
        val open = core.workspace.value.threads.filterNot { it.isArchived }.mapTo(HashSet()) { it.id }
        return threads?.threadsListMetadata?.value?.values.orEmpty()
            .filter { it.threadId in open && it.environmentId == environmentId && it.isSideChatOf(rawParent) }
            .maxByOrNull { it.createdAtEpochMs ?: 0L }?.threadId
    }

    private fun ThreadListItemMetadata.isSideChatOf(rawParent: String): Boolean =
        sideChatOfThreadId?.let { HostScopedThreadId.parse(it).threadId } == rawParent

    private fun reasonOf(result: CoreActionResult): String? = (result as? CoreActionResult.Rejected)?.reason

    private fun refusal(result: CoreActionResult): String? = when (result) {
        CoreActionResult.Accepted, is CoreActionResult.QueuedOffline -> null
        is CoreActionResult.Rejected -> result.message.ifBlank { "Could not open side chat." }
        is CoreActionResult.Unavailable -> result.reason.ifBlank { "Could not open side chat." }
    }

    companion object {
        /** Null for a client that cannot start side chats. */
        fun of(client: InboxQueueClient): InboxSideChats? {
            val core = client as? GoatCoreClient ?: return null
            return InboxSideChats(core, client as? ThreadExtendedActionsClient ?: return null, client as? ThreadsListClient)
        }
    }
}
