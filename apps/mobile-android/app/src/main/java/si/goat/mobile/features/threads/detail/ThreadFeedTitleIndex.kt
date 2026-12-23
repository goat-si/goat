package si.goat.mobile.features.threads.detail

import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadFeedSourceEntry
import si.goat.mobile.features.threads.ThreadMessageKind

/**
 * Titles of other threads that the same feed already names, for a card whose thread this phone does not hold.
 *
 * One pass over the loaded entries: threads a turn started, sends the computer named, worker reports, subagents and the
 * senders of messages. It reads nothing but the feed, so a missing title never costs a request.
 */
internal class ThreadFeedTitleIndex private constructor(private val namesByThread: Map<String, List<Name>>) {
    /** [isLabel]: what a message calls its sender, which is less than a title. */
    private class Name(val title: String, val host: String?, val nodeId: String?, val isLabel: Boolean) {
        fun canBeOn(host: String?, nodeId: String?): Boolean = when {
            this.nodeId != null && nodeId != null -> this.nodeId == nodeId
            this.host != null && host != null -> this.host.equals(host, ignoreCase = true)
            else -> true
        }
    }

    /** The latest title the feed gives the thread. Two computers can hold the same id, so a named place has to match. */
    fun titleOf(threadId: String?, host: String? = null, nodeId: String? = null): String? {
        val names = namesByThread[rawId(threadId ?: return null)]?.filter { it.canBeOn(host, nodeId) }.orEmpty()
        return (names.lastOrNull { !it.isLabel } ?: names.lastOrNull())?.title
    }

    companion object {
        private const val CHILD_REPORT_OPENING = "[child thread"

        fun build(entries: List<ThreadFeedSourceEntry>): ThreadFeedTitleIndex {
            val names = HashMap<String, MutableList<Name>>()
            fun add(threadId: String?, title: String?, host: String? = null, nodeId: String? = null, isLabel: Boolean = false) {
                val id = rawId(threadId ?: return).ifEmpty { return }
                val clean = title?.trim()?.takeIf { it.isNotEmpty() } ?: return
                if (clean == id || clean == ThreadRemoteReportsParser.shortThreadIdLabel(id)) return
                names.getOrPut(id) { ArrayList(1) }.add(Name(clean, host?.trim()?.ifEmpty { null }, nodeId?.trim()?.ifEmpty { null }, isLabel))
            }
            for (entry in entries) when (entry) {
                is ThreadFeedSourceEntry.Activity -> {
                    entry.activity.threadCardTargets.forEach { add(it.threadId, it.title ?: it.recordedTitle, it.host, it.nodeId) }
                    entry.activity.subagent?.let { add(it.childThreadId, it.title, host = it.remoteHost) }
                }
                is ThreadFeedSourceEntry.Message -> {
                    val item = entry.message.item
                    if (item.kind != ThreadMessageKind.SYSTEM) continue
                    if (ThreadMessageParseCache.startsWithTrimmed(item.body, CHILD_REPORT_OPENING)) {
                        ThreadChildResult.parse(item.body)?.let { add(it.threadId, it.title) }
                        continue
                    }
                    val delivery = ThreadInternalDeliveryClassifier.classify(item) ?: continue
                    if (delivery.senderLabel != delivery.senderMachine) {
                        add(delivery.senderThreadId, delivery.senderLabel, host = delivery.senderMachine, isLabel = true)
                    }
                }
            }
            return ThreadFeedTitleIndex(names)
        }

        /** The threads a message names as its sources, by the id written in it, that this index can title. */
        fun titlesFor(item: ThreadFeedItem, index: ThreadFeedTitleIndex): Map<String, String> {
            if (item.kind != ThreadMessageKind.SYSTEM) return emptyMap()
            val titles = LinkedHashMap<String, String>()
            fun add(threadId: String?, machine: String?) {
                if (threadId.isNullOrBlank()) return
                index.titleOf(threadId, host = machine)?.let { titles[threadId] = it }
            }
            val reports = ThreadRemoteReportsParser.parse(item.body)
            if (reports != null) {
                reports.reports.forEach { add(it.threadId, it.machine) }
            } else {
                ThreadInternalDeliveryClassifier.classify(item)?.let { add(it.senderThreadId, it.senderMachine) }
            }
            return titles
        }

        private fun rawId(threadId: String): String =
            si.goat.mobile.core.models.HostScopedThreadId.parse(threadId.trim()).threadId.trim()
    }
}
