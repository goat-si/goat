package si.goat.mobile.features.threads.detail

import java.lang.ref.WeakReference
import org.json.JSONObject
import si.goat.mobile.core.ffi.DirectCrossThreadUniFfi
import si.goat.mobile.core.ffi.RustCrossThreadFeedEntry
import si.goat.mobile.core.ffi.RustFeedThreadName
import si.goat.mobile.core.ffi.RustTurnThreadItemInput
import si.goat.mobile.core.ffi.RustTurnThreadTarget
import si.goat.mobile.features.threads.ThreadChildKind
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadFeedSourceEntry
import si.goat.mobile.features.threads.ThreadMessageKind

/** A turn item that reached other threads, as the shared core reads it, and the threads it alone names. */
data class CrossThreadCall(val item: RustTurnThreadItemInput, val targets: List<TurnThreadCardTarget>) {
    companion object {
        /** Every tool the core knows has one of these in its name, or in the input of goat_call. Other results are not written out to ask it. */
        private val TOOL_WORDS = listOf("thread", "task")
        private fun namesThreadTool(text: String?) = text != null && TOOL_WORDS.any { text.contains(it, ignoreCase = true) }

        /** Null for an item that reached no thread. */
        fun read(item: JSONObject, itemType: String, runId: String?): CrossThreadCall? {
            val input = when (itemType) {
                "thread_created" -> threadCreated(item, runId)
                "dynamic_tool" -> dynamicTool(item, runId)
                else -> null
            } ?: return null
            // The core leaves out items without a run. What this item names is the same with any.
            val alone = input.copy(runId = runId?.ifBlank { null } ?: "-")
            val targets = DirectCrossThreadUniFfi.collectCrossThreadTargets(listOf(RustCrossThreadFeedEntry.Item(alone))).map(::cardTarget)
            return if (targets.isEmpty()) null else CrossThreadCall(input, targets)
        }

        private fun threadCreated(item: JSONObject, runId: String?): RustTurnThreadItemInput {
            val machine = item.optJSONObject("targetMachine")
            return RustTurnThreadItemInput(
                runId = runId, itemId = item.text("id").orEmpty(), itemType = "thread_created", outputOmitted = false,
                targetThreadId = item.text("targetThreadId"), title = item.text("title"), targetModel = item.text("targetModel"),
                targetProviderInstanceId = item.text("targetProviderInstanceId"), targetMachineName = machine?.text("name"),
                targetMachineNodeId = machine?.text("nodeId") ?: item.text("targetPeerNodeId"), launchedVia = item.text("launchedVia"),
            )
        }

        private fun dynamicTool(item: JSONObject, runId: String?): RustTurnThreadItemInput? {
            val toolName = item.text("toolName") ?: return null
            // An older computer leaves the status out, or calls it "succeeded".
            if (item.text("status")?.lowercase() !in setOf(null, "completed", "succeeded")) return null
            val inputJson = if (namesThreadTool(toolName) || toolName.contains("call", ignoreCase = true)) item.json("input") else return null
            if (!namesThreadTool(toolName) && !namesThreadTool(inputJson)) return null
            return RustTurnThreadItemInput(
                runId = runId, itemId = item.text("id").orEmpty(), itemType = "dynamic_tool",
                status = "completed", toolName = toolName, inputJson = inputJson,
                // Stored logs leave the output out and keep outputMeta.
                outputJson = item.json("output") ?: item.json("outputMeta") ?: return null,
                outputOmitted = item.optBoolean("outputOmitted", false),
            )
        }

        private fun JSONObject.text(key: String): String? = if (isNull(key)) null else optString(key).trim().ifEmpty { null }

        private fun JSONObject.json(key: String): String? = when (val value = opt(key)) {
            null, JSONObject.NULL -> null
            is String -> JSONObject.quote(value)
            else -> value.toString()
        }
    }
}

private fun cardTarget(target: RustTurnThreadTarget) = TurnThreadCardTarget(
    threadId = target.threadId,
    title = target.title,
    via = TurnThreadCardVia.valueOf(target.via.name),
    childKind = if (target.isSubagent) ThreadChildKind.SUBAGENT else ThreadChildKind.SUBTHREAD,
    host = target.host,
    nodeId = target.nodeId,
    providerId = target.providerLabel,
    modelLabel = target.modelLabel,
    targetBotId = target.targetBotId,
    targetBotName = target.targetBotName,
    targetIsBot = target.targetIsBot,
    messagePreview = target.messagePreview,
)

/** What the loaded feed says about other threads. The rules are the shared core's, and nothing here asks a computer. */
internal class CrossThreadFeed private constructor(private val entries: List<RustCrossThreadFeedEntry>) {
    /** The threads each run started or messaged, one card per thread, with every title the feed can give. */
    val targetsByRun: Map<String, List<TurnThreadCardTarget>> by lazy {
        if (entries.none { it is RustCrossThreadFeedEntry.Item }) emptyMap()
        else DirectCrossThreadUniFfi.collectCrossThreadTargets(entries).groupBy({ it.runId }, ::cardTarget)
    }
    private val titles by lazy { DirectCrossThreadUniFfi.feedThreadTitles(entries) }

    /** The newest title the feed gives the thread. Null also when the id is on several machines and none is named. */
    fun titleOf(threadId: String, host: String? = null, nodeId: String? = null): String? =
        if (entries.isEmpty()) null else titles.titleOf(threadId, host, nodeId)

    /** The threads a message names as its sources, by the id written in it, that the feed can title. */
    fun titlesFor(item: ThreadFeedItem): Map<String, String> {
        if (item.kind != ThreadMessageKind.SYSTEM || entries.isEmpty()) return emptyMap()
        val found = LinkedHashMap<String, String>()
        fun add(threadId: String?, machine: String?) {
            if (!threadId.isNullOrBlank()) titleOf(threadId, host = machine)?.let { found[threadId] = it }
        }
        val reports = ThreadRemoteReportsParser.parse(item.body)
        if (reports != null) {
            reports.reports.forEach { add(it.threadId, it.machine) }
        } else {
            ThreadInternalDeliveryClassifier.classify(item)?.let { add(it.senderThreadId, it.senderMachine) }
        }
        return found
    }

    companion object {
        private const val CHILD_REPORT_OPENING = "[child thread"

        /** An answer that streams changes the feed many times a second, and what it says about other threads almost never. Weak, so a closed thread is not kept. */
        @Volatile private var latest = WeakReference<CrossThreadFeed>(null)

        fun of(source: List<ThreadFeedSourceEntry>): CrossThreadFeed {
            val entries = source.flatMap(::read)
            return latest.get()?.takeIf { it.entries == entries } ?: CrossThreadFeed(entries).also { latest = WeakReference(it) }
        }

        private fun read(entry: ThreadFeedSourceEntry): List<RustCrossThreadFeedEntry> = when (entry) {
            is ThreadFeedSourceEntry.Activity -> listOfNotNull(
                entry.activity.crossThreadCall?.let { RustCrossThreadFeedEntry.Item(it.item) },
                entry.activity.subagent?.let { sub -> sub.childThreadId?.let { name(it, sub.title, sub.remoteHost) } },
            )
            is ThreadFeedSourceEntry.Message -> listOfNotNull(readMessage(entry.message.item))
        }

        private fun readMessage(item: ThreadFeedItem): RustCrossThreadFeedEntry? {
            if (item.kind != ThreadMessageKind.SYSTEM) return null
            if (ThreadMessageParseCache.startsWithTrimmed(item.body, CHILD_REPORT_OPENING)) return RustCrossThreadFeedEntry.HostMessage(item.body)
            val delivery = ThreadInternalDeliveryClassifier.classify(item) ?: return null
            val sender = delivery.senderThreadId ?: return null
            if (delivery.senderLabel == delivery.senderMachine) return null
            return name(sender, delivery.senderLabel, delivery.senderMachine, isSenderLabel = true)
        }

        private fun name(threadId: String, title: String?, host: String?, isSenderLabel: Boolean = false) =
            RustCrossThreadFeedEntry.Name(RustFeedThreadName(threadId, title, host, isSenderLabel = isSenderLabel))
    }
}
