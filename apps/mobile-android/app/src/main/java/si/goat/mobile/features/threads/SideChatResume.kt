package si.goat.mobile.features.threads

import java.util.concurrent.ConcurrentHashMap
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.DirectSideChatsUniFfi
import si.goat.mobile.core.ffi.RustLastSideChat
import si.goat.mobile.core.ffi.RustSideChatCard
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.rpc.MobileWireFfi

/** The side chat opened last for each main thread, while the app runs. After a restart the cards decide. */
class LastSideChats {
    private val entries = ConcurrentHashMap<String, RustLastSideChat>()

    fun last(parentKey: String): RustLastSideChat? = entries[parentKey]

    fun opened(parentKey: String, sideChatId: String, hadCard: Boolean) {
        entries.compute(parentKey) { _, old -> RustLastSideChat(sideChatId, hadCard || (old?.id == sideChatId && old.hadCard)) }
    }

    /** [threadKey] was archived here. */
    fun forget(threadKey: String) {
        val thread = ownerScoped(threadKey)
        entries.entries.removeIf { it.value.id == thread.threadId && ownerScoped(it.key).environmentId == thread.environmentId }
    }
}

/** A thread by its own id and the machine that owns it, also when [threadKey] names it through a Hub. */
private fun ownerScoped(threadKey: String): HostScopedThreadId {
    val scoped = HostScopedThreadId.parse(threadKey)
    return MobileWireFfi.parseRemoteThreadId(scoped.threadId)?.let { HostScopedThreadId(it.machineNodeId, it.rawThreadId) } ?: scoped
}

/** The side chat of [threadKey] to go back to, or null when it has none. The rule is the core's `resume_side_chat`. */
internal fun ThreadExtendedActionsClient.resumableSideChat(threadKey: String): String? {
    val main = ownerScoped(threadKey)
    val metadata = (this as? ThreadsListClient)?.threadsListMetadata?.value.orEmpty()
    val sides = metadata.values.filter { side -> side.sideChatOfThreadId?.let { ownerScoped(it).threadId } == main.threadId }
    val threads = if (sides.isEmpty()) emptyMap() else (this as? GoatCoreClient)?.workspace?.value?.threads.orEmpty().associateBy { it.id }
    val keys = HashMap<String, String>()
    val cards = sides.mapNotNull { side ->
        val summary = threads[side.threadId] ?: return@mapNotNull null
        val own = ownerScoped(HostScopedThreadId.format(side.environmentId, HostScopedThreadId.parse(side.threadId).threadId))
        if (own.environmentId == main.environmentId) keys[own.threadId] = side.threadId
        RustSideChatCard(own.threadId, own.environmentId, main.threadId, summary.isArchived, hasConversation(summary, side), side.createdAtEpochMs)
    }
    val last = lastSideChats?.last(main.compositeId)
    val id = DirectSideChatsUniFfi.resume(main.threadId, main.environmentId, cards, last) ?: return null
    lastSideChats?.opened(main.compositeId, id, hadCard = id in keys)
    return keys[id] ?: HostScopedThreadId.format(main.environmentId, id)
}

/** What "Open side chat" and a bare /side open: the side chat the thread has, else a new one. A question starts a new one. */
internal suspend fun ThreadExtendedActionsClient.openSideChat(threadKey: String, prompt: String?): Pair<CoreActionResult, String?> {
    if (prompt.isNullOrBlank()) resumableSideChat(threadKey)?.let { return CoreActionResult.Accepted to it }
    return createSideChat(threadKey, prompt)
}

private fun hasConversation(thread: ThreadSummary, details: ThreadListItemMetadata): Boolean {
    val asked = details.lastPromptEpochMs
    return thread.lastMessagePreview.isNotBlank() || thread.isRunning || details.hasActiveRun || details.status == ThreadListStatus.FAILED ||
        (asked != null && asked > (details.createdAtEpochMs ?: Long.MIN_VALUE))
}
