package si.goat.mobile.features.threads.detail

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.threads.ThreadChildKind
import si.goat.mobile.features.threads.ThreadFeedSourceEntry
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.list.childThreadPreview
import si.goat.mobile.features.threads.resolveThreadChildKind

/** How a turn reached another thread (`packages/shared/src/turnThreadTargets.ts:104`). */
enum class TurnThreadCardVia {
    LAUNCH,
    SEND,
}

/** Live card status matching Desktop & RN `TurnThreadCards.tsx:26-49`. */
enum class TurnThreadCardStatus {
    WORKING,
    WAITING,
    DONE,
    FAILED,
    IDLE,
}

/**
 * A child/launched/messaged thread started or contacted by a turn, rendered as an inline card
 * after the turn's answer.
 *
 * Faithful port of:
 * - `packages/shared/src/turnThreadTargets.ts` (`readGoatThreadCall`, `collectTurnThreadTargets`)
 * - `apps/web/src/components/chat/turnThreadTargets.ts` & `goatThreadCalls.ts`
 * - `apps/mobile/src/features/threads/turnThreadCards.logic.ts`
 */
data class TurnThreadCardTarget(
    val threadId: String,
    val title: String? = null,
    val via: TurnThreadCardVia = TurnThreadCardVia.LAUNCH,
    val childKind: ThreadChildKind = ThreadChildKind.SUBTHREAD,
    val host: String? = null,
    val nodeId: String? = null,
    val providerId: String? = null,
    val modelLabel: String? = null,
    val placed: Boolean = false,
    /** The bot whose own chat a send reached, as the computer recorded it. */
    val targetBotId: String? = null,
    val targetBotName: String? = null,
    val targetIsBot: Boolean = false,
    /** What the turn last sent there, on one line and without secrets. */
    val messagePreview: String? = null,
    /** The thread's title when the computer recorded a send to it. */
    val recordedTitle: String? = null,
    /** The title another entry of the same feed gives the thread ([ThreadFeedTitleIndex]). */
    val feedTitle: String? = null,
)

data class TurnThreadCardPresentation(
    val target: TurnThreadCardTarget,
    val title: String,
    val detailExcerpt: String?,
    val childKind: ThreadChildKind,
    val status: TurnThreadCardStatus?,
    val hostLabel: String?,
    val openTargetId: String?,
    val isDeleted: Boolean = false,
    /** Nothing this phone holds names the thread, so [title] is only a word for what it is. */
    val isTitleKnown: Boolean = true,
    /** Set when the thread is a bot's own chat. */
    val bot: CrossThreadBot? = null,
    val messagePreview: String? = null,
)

private enum class GoatThreadToolKind {
    LAUNCH,
    CREATE_MANY,
    SSH_LAUNCH,
    TASK,
    SEND,
}

/**
 * Extracts inline [TurnThreadCardTarget] entries from a `thread_created` or completed `dynamic_tool`
 * turn item (`packages/shared/src/turnThreadTargets.ts:36-102`, `goatThreadCalls.ts:36-116`).
 */
fun parseTurnThreadCardTargets(
    item: JSONObject,
    bodyType: String,
): List<TurnThreadCardTarget> {
    if (bodyType == "thread_created") {
        val targetThreadId = item.optNonNullTrimmed("targetThreadId") ?: return emptyList()
        val machine = item.optJSONObject("targetMachine")
        val nodeId = machine?.optNonNullTrimmed("nodeId")
            ?: item.optNonNullTrimmed("targetPeerNodeId")
        val host = machine?.optNonNullTrimmed("name")
        return listOf(
            TurnThreadCardTarget(
                threadId = targetThreadId,
                title = item.optNonNullTrimmed("title"),
                via = TurnThreadCardVia.LAUNCH,
                childKind = ThreadChildKind.SUBTHREAD,
                host = host,
                nodeId = nodeId,
                providerId = item.optNonNullTrimmed("targetProviderInstanceId"),
                modelLabel = item.optNonNullTrimmed("targetModel"),
                placed = nodeId != null || host != null,
            ),
        )
    }
    if (bodyType != "dynamic_tool") return emptyList()
    val rawStatus = item.optNonNullTrimmed("status")?.lowercase().orEmpty()
    if (rawStatus !in setOf("", "completed", "succeeded")) return emptyList()

    val rawToolName = item.optNonNullTrimmed("toolName").orEmpty()
    val rawInput = item.optJSONObject("input")
    val (resolvedName, resolvedArgs) = unwrapGoatCall(rawToolName, rawInput)
    val toolKind = classifyGoatThreadTool(resolvedName) ?: return emptyList()

    val outputOmitted = item.optBoolean("outputOmitted", false)
    val directOutput = item.opt("output")?.takeUnless { it === JSONObject.NULL }
    // Persisted logs omit `output` (`outputOmitted: true`) and carry compact thread/host metadata in `outputMeta`
    // (`crates/goat2-contracts/src/tool_output_meta.rs:515-605`, `threadProjectionItems.ts:369`).
    val effectiveOutput = directOutput ?: item.opt("outputMeta")?.takeUnless { it === JSONObject.NULL }
    val resultObj = unwrapToolResult(effectiveOutput) as? JSONObject ?: return emptyList()
    val records = ArrayList<JSONObject>()
    val threadsArr = resultObj.optJSONArray("threads")
    if (threadsArr != null) {
        for (i in 0 until threadsArr.length()) {
            threadsArr.optJSONObject(i)?.let(records::add)
        }
    } else {
        records.add(resultObj)
    }
    val topHost = resultObj.optNonNullTrimmed("host")
    val topNodeId = resultObj.optNonNullTrimmed("peerNodeId")
    val argsTitle = resolvedArgs?.optNonNullTrimmed("title")
    val via = if (toolKind == GoatThreadToolKind.SEND) TurnThreadCardVia.SEND else TurnThreadCardVia.LAUNCH
    val childKind = if (toolKind == GoatThreadToolKind.TASK) {
        ThreadChildKind.SUBAGENT
    } else {
        ThreadChildKind.SUBTHREAD
    }

    val targets = ArrayList<TurnThreadCardTarget>(records.size)
    for (rec in records) {
        val tid = rec.optNonNullTrimmed("threadId")
            ?: rec.optJSONObject("thread")?.optNonNullTrimmed("threadId")
            ?: rec.optNonNullTrimmed("childThreadId")
            ?: if (toolKind == GoatThreadToolKind.TASK) rec.optNonNullTrimmed("taskId") else null
        if (tid == null) continue
        val nodeId = rec.optNonNullTrimmed("peerNodeId") ?: topNodeId
        val host = if (toolKind == GoatThreadToolKind.SEND || nodeId != null) {
            rec.optNonNullTrimmed("host") ?: topHost
        } else {
            null
        }
        val title = when {
            toolKind == GoatThreadToolKind.SEND -> null
            records.size > 1 -> rec.optNonNullTrimmed("title")
            else -> argsTitle ?: rec.optNonNullTrimmed("title")
        }
        val isSend = toolKind == GoatThreadToolKind.SEND
        val bot = if (isSend) SentBot.read(rec, resultObj) else SentBot.NONE
        targets.add(
            TurnThreadCardTarget(
                threadId = tid,
                title = title,
                via = via,
                childKind = childKind,
                host = host,
                nodeId = nodeId,
                placed = !outputOmitted || nodeId != null,
                targetBotId = bot.id,
                targetBotName = bot.name,
                targetIsBot = bot.isBot,
                messagePreview = if (isSend) sentPreview(rec, resultObj, resolvedArgs) else null,
                recordedTitle = if (isSend) rec.optNonNullTrimmed("title") else null,
            ),
        )
    }
    return targets
}

/**
 * The bot a send reached, as the stored row (threadKind, botId, botName) or the result itself (targetKind, targetBotId,
 * targetBotName) names it. Same rules as SentBot in crates/goat2-client-core/src/composer_subagent/turn_thread_cards.rs.
 */
private class SentBot(val id: String?, val name: String?, val isBot: Boolean) {
    companion object {
        val NONE = SentBot(null, null, false)

        fun read(record: JSONObject, result: JSONObject): SentBot {
            fun field(row: String, own: String) =
                record.optNonNullTrimmed(row) ?: record.optNonNullTrimmed(own) ?: result.optNonNullTrimmed(own)
            val kind = field("threadKind", "targetKind")
            // A kind that says otherwise wins over a bot id: a bot's workers carry its id too.
            if (kind != null && kind != "bot") return NONE
            val id = field("botId", "targetBotId")
            return SentBot(id, field("botName", "targetBotName"), isBot = kind != null || id != null)
        }
    }
}

private const val MESSAGE_PREVIEW_MAX_CHARS = 160

/** The computer's preview has every registered secret removed, so it wins. An older computer sends none. */
private fun sentPreview(record: JSONObject, result: JSONObject, args: JSONObject?): String? {
    val text = record.optNonNullTrimmed("messagePreview") ?: result.optNonNullTrimmed("messagePreview")
        ?: args?.optNonNullTrimmed("text") ?: args?.optNonNullTrimmed("message") ?: return null
    return singleLineText(text, MESSAGE_PREVIEW_MAX_CHARS)
}

/** single_line_text of crates/goat2-contracts/src/message_preview.rs. */
internal fun singleLineText(text: String, maxChars: Int): String? {
    val line = text.map { if (it.isWhitespace() || it.isISOControl()) ' ' else it }.joinToString("")
        .split(' ').filter { it.isNotEmpty() }.joinToString(" ")
    if (line.isEmpty()) return null
    if (line.codePointCount(0, line.length) <= maxChars) return line
    return line.substring(0, line.offsetByCodePoints(0, maxChars - 1)).trimEnd(' ', '\u200d') + "…"
}

/**
 * Collects and deduplicates [TurnThreadCardTarget] items per run in timeline order, mirroring
 * `packages/shared/src/turnThreadTargets.ts:132-199` and `apps/web/src/components/chat/turnThreadTargets.ts:46-120`.
 */
fun collectTurnThreadTargetsByRun(
    entries: List<ThreadFeedSourceEntry>,
): Map<String, List<TurnThreadCardTarget>> {
    val byRun = LinkedHashMap<String, MutableList<TurnThreadCardTarget>>()
    for (entry in entries) {
        if (entry !is ThreadFeedSourceEntry.Activity) continue
        val targets = entry.activity.threadCardTargets
        if (targets.isEmpty()) continue
        // Mirror packages/shared/src/turnThreadTargets.ts:163: skip runless items so distinct
        // legacy turns never clump into a single shared bucket.
        val runKey = entry.activity.runId?.takeIf { it.isNotBlank() } ?: continue
        val list = byRun.getOrPut(runKey) { mutableListOf() }
        for (next in targets) {
            val idx = list.indexOfFirst { sameTurnTarget(it, next) }
            if (idx < 0) {
                list.add(next)
            } else {
                list[idx] = mergeTurnTarget(list[idx], next)
            }
        }
    }
    return byRun
}

private fun sameTurnTarget(existing: TurnThreadCardTarget, next: TurnThreadCardTarget): Boolean {
    if (existing.threadId != next.threadId) return false
    if (existing.placed && next.placed) {
        return existing.host == next.host && existing.nodeId == next.nodeId
    }
    if (!existing.placed && !next.placed) return true
    val placed = if (existing.placed) existing else next
    return placed.via == TurnThreadCardVia.LAUNCH || (placed.host == null && placed.nodeId == null)
}

private fun mergeTurnTarget(
    existing: TurnThreadCardTarget,
    next: TurnThreadCardTarget,
): TurnThreadCardTarget {
    val placedBy = when {
        existing.placed -> existing
        next.placed -> next
        else -> null
    }
    val mergedKind = when {
        existing.childKind == ThreadChildKind.SUBAGENT || next.childKind == ThreadChildKind.SUBAGENT ->
            ThreadChildKind.SUBAGENT
        existing.childKind == ThreadChildKind.SIDE_CHAT || next.childKind == ThreadChildKind.SIDE_CHAT ->
            ThreadChildKind.SIDE_CHAT
        else -> ThreadChildKind.SUBTHREAD
    }
    val mergedVia = if (existing.via == TurnThreadCardVia.LAUNCH || next.via == TurnThreadCardVia.LAUNCH) {
        TurnThreadCardVia.LAUNCH
    } else {
        TurnThreadCardVia.SEND
    }
    return TurnThreadCardTarget(
        threadId = existing.threadId,
        title = existing.title ?: next.title,
        via = mergedVia,
        childKind = mergedKind,
        host = (placedBy ?: existing).host ?: next.host,
        nodeId = (placedBy ?: existing).nodeId ?: next.nodeId,
        providerId = existing.providerId ?: next.providerId,
        modelLabel = existing.modelLabel ?: next.modelLabel,
        placed = placedBy != null,
        targetBotId = existing.targetBotId ?: next.targetBotId,
        targetBotName = existing.targetBotName ?: next.targetBotName,
        targetIsBot = existing.targetIsBot || next.targetIsBot,
        // Entries come in timeline order, so the later message is the one the card shows.
        messagePreview = next.messagePreview ?: existing.messagePreview,
        recordedTitle = next.recordedTitle ?: existing.recordedTitle,
        feedTitle = next.feedTitle ?: existing.feedTitle,
    )
}

/**
 * Joins a [TurnThreadCardTarget] with live [workspace] and [metadata] to resolve live title,
 * canonical [ThreadChildKind], status dot/label, host label, and tappable open target ID.
 * Mirrors Desktop & RN `TurnThreadCards.tsx:26-49,134-184`.
 */
fun resolveTurnThreadCardPresentation(
    target: TurnThreadCardTarget,
    workspace: WorkspaceSnapshot?,
    metadata: Map<String, ThreadListItemMetadata>,
    currentEnvironmentId: String?,
    /** The computer the shown thread runs on, when the paired one only relays it. */
    currentMachine: String? = null,
): TurnThreadCardPresentation {
    val curEnv = currentEnvironmentId?.trim().orEmpty()
    val hosts = workspace?.hosts.orEmpty()
    val explicitHost = target.host?.trim()?.takeIf { it.isNotEmpty() }
    val namedHostMatches = explicitHost?.let { hostName ->
        hosts.filter { it.name.equals(hostName, ignoreCase = true) }
    }.orEmpty()
    val isAmbiguousHost = target.nodeId == null && namedHostMatches.size > 1
    val isUnknownHost = target.nodeId == null && explicitHost != null && namedHostMatches.isEmpty()
    val unresolvedRemote = isAmbiguousHost || isUnknownHost
    val matchedHost = target.nodeId?.let { node -> hosts.firstOrNull { it.id == node } }
        ?: namedHostMatches.singleOrNull()
    val isLocalMatchedHost = matchedHost != null && curEnv.isNotBlank() && matchedHost.id == curEnv
    val resolvedEnvId = if (unresolvedRemote) "" else (matchedHost?.id ?: target.nodeId ?: curEnv)
    val rawTid = HostScopedThreadId.parse(target.threadId, resolvedEnvId).threadId

    val matchedSummary: ThreadSummary? = if (unresolvedRemote) {
        null
    } else {
        workspace?.threads.orEmpty().firstOrNull { summary ->
            val parsed = HostScopedThreadId.parse(summary.id, summary.environmentId)
            parsed.threadId == rawTid &&
                (resolvedEnvId.isBlank() || parsed.environmentId.isBlank() || parsed.environmentId == resolvedEnvId)
        } ?: workspace?.threads.orEmpty().filter { summary ->
            HostScopedThreadId.parse(summary.id, summary.environmentId).threadId == rawTid
        }.singleOrNull()
    }

    val meta = matchedSummary?.let { metadata[it.id] }
        ?: if (unresolvedRemote) null else (metadata[HostScopedThreadId.format(resolvedEnvId, rawTid)] ?: metadata[rawTid])

    val refinedKind = when {
        target.childKind == ThreadChildKind.SUBAGENT -> ThreadChildKind.SUBAGENT
        matchedSummary != null -> resolveThreadChildKind(matchedSummary, meta, depth = 1) ?: target.childKind
        meta != null -> resolveThreadChildKind(
            ThreadSummary(rawTid, target.title.orEmpty(), "", "", "", environmentId = resolvedEnvId),
            meta,
            depth = 1,
        ) ?: target.childKind
        else -> target.childKind
    }

    val knownTitle = matchedSummary?.title?.trim()?.takeIf { it.isNotEmpty() }
        ?: target.title?.trim()?.takeIf { it.isNotEmpty() }
        ?: target.feedTitle?.trim()?.takeIf { it.isNotEmpty() }
        ?: target.recordedTitle?.trim()?.takeIf { it.isNotEmpty() }
    val liveTitle = knownTitle ?: if (refinedKind == ThreadChildKind.SUBAGENT) "Subagent" else "Subthread"
    val bot = CrossThreadBots.ofThread(target.threadId, target.nodeId ?: explicitHost ?: currentMachine, workspace, metadata, currentEnvironmentId)
        ?: if (target.targetIsBot) CrossThreadBots.recorded(target.targetBotId, target.targetBotName) else null

    val hostLabel = if (isLocalMatchedHost) {
        null
    } else {
        matchedHost?.name?.takeIf { it.isNotBlank() && matchedHost.id != curEnv }
            ?: meta?.remoteMachineName?.takeIf { it.isNotBlank() }
            ?: matchedSummary?.environmentName?.takeIf {
                it.isNotBlank() && matchedSummary.environmentId.isNotBlank() && matchedSummary.environmentId != curEnv
            }
            ?: explicitHost
    }

    val status = matchedSummary?.let { resolveLiveCardStatus(it, meta) }
    val excerpt = childThreadPreview(matchedSummary?.lastMessagePreview)
    val openEnv = matchedSummary?.environmentId?.takeIf { it.isNotBlank() }
        ?: resolvedEnvId.takeIf { it.isNotBlank() }
    val openTargetId = when {
        unresolvedRemote -> null
        matchedSummary?.isArchived == true -> null
        openEnv != null -> HostScopedThreadId.format(openEnv, rawTid)
        else -> rawTid
    }

    return TurnThreadCardPresentation(
        target = target,
        title = liveTitle,
        detailExcerpt = excerpt,
        childKind = refinedKind,
        status = status,
        hostLabel = hostLabel,
        openTargetId = openTargetId,
        isDeleted = false,
        isTitleKnown = knownTitle != null,
        bot = bot,
        messagePreview = crossThreadPreview(target.messagePreview).takeIf { it.isNotEmpty() },
    )
}

private fun resolveLiveCardStatus(
    summary: ThreadSummary,
    meta: ThreadListItemMetadata?,
): TurnThreadCardStatus = when (meta?.status ?: summary.threadStatus) {
    ThreadListStatus.APPROVAL, ThreadListStatus.INPUT, ThreadListStatus.REQUEST -> TurnThreadCardStatus.WAITING
    ThreadListStatus.WORKING, ThreadListStatus.WAITING -> TurnThreadCardStatus.WORKING
    ThreadListStatus.FAILED, ThreadListStatus.LIMITED -> TurnThreadCardStatus.FAILED
    ThreadListStatus.READY -> when {
        summary.needsAttention -> TurnThreadCardStatus.WAITING
        summary.isRunning -> TurnThreadCardStatus.WORKING
        else -> TurnThreadCardStatus.DONE
    }
    null -> when {
        summary.needsAttention -> TurnThreadCardStatus.WAITING
        summary.isRunning -> TurnThreadCardStatus.WORKING
        summary.lastMessagePreview.isNotBlank() || summary.updatedEpochMs > 0L -> TurnThreadCardStatus.DONE
        else -> TurnThreadCardStatus.IDLE
    }
}

private fun unwrapGoatCall(
    toolName: String,
    input: JSONObject?,
): Pair<String, JSONObject?> {
    val normalized = toolName.trim().lowercase()
    if (
        normalized == "goat_call" ||
        normalized == "goat.call" ||
        normalized.endsWith("_goat_call") ||
        normalized.endsWith(":goat_call") ||
        normalized.endsWith("__goat_call") ||
        normalized.endsWith(".goat_call")
    ) {
        val path = input?.optNonNullTrimmed("path") ?: input?.optNonNullTrimmed("name")
        if (path != null) {
            val innerArgs = input?.optJSONObject("args") ?: input?.optJSONObject("arguments") ?: input
            return path to innerArgs
        }
    }
    return toolName to input
}

private val GOAT_SERVER_PREFIX_REGEX = Regex("^(?:mcp[_]+)?(?:goat(?:-[a-z0-9-]+)?|t3)[._:/-]+")

private fun classifyGoatThreadTool(rawName: String): GoatThreadToolKind? {
    var suffix = rawName.trim().lowercase().replace(':', '.').replace('/', '.')
    if ("__" in suffix) suffix = suffix.substringAfterLast("__")
    suffix = GOAT_SERVER_PREFIX_REGEX.replace(suffix, "")
    suffix = GOAT_SERVER_PREFIX_REGEX.replace(suffix, "")
    return when (suffix) {
        "thread.launch", "thread_launch", "goat_thread_launch" -> GoatThreadToolKind.LAUNCH
        "create_threads", "create.threads", "thread.create_many", "thread_create_many", "goat_thread_create_many" ->
            GoatThreadToolKind.CREATE_MANY
        "ssh.thread_launch", "ssh_thread_launch", "goat_ssh_thread_launch" -> GoatThreadToolKind.SSH_LAUNCH
        "task.create", "task_create", "goat_task_create", "delegate_task", "goat_delegate_task",
        "thread.start", "thread_start", "goat_thread_start" -> GoatThreadToolKind.TASK
        "thread.send", "thread_send", "goat_thread_send" -> GoatThreadToolKind.SEND
        else -> null
    }
}

private fun unwrapToolResult(output: Any?, depth: Int = 0): Any? {
    if (output == null || output === JSONObject.NULL || depth > 4) return null
    if (output is String) {
        val trimmed = output.trim()
        if (trimmed.startsWith("{") || trimmed.startsWith("[")) {
            val parsed = runCatching { JSONObject(trimmed) }.getOrNull() ?: return null
            return unwrapToolResult(parsed, depth + 1)
        }
        return null
    }
    if (output is JSONObject) {
        output.optJSONObject("structuredContent")?.let { return unwrapToolResult(it, depth + 1) }
        if (output.optString("status") == "ok" && output.has("value")) {
            return unwrapToolResult(output.opt("value"), depth + 1)
        }
        val content: JSONArray? = output.optJSONArray("content")
        if (content != null && content.length() > 0) {
            val first = content.optJSONObject(0)
            if (first != null && first.has("text")) {
                return unwrapToolResult(first.opt("text"), depth + 1)
            }
        }
        return output
    }
    return output
}

private fun JSONObject.optNonNullTrimmed(key: String): String? =
    if (isNull(key)) null else optString(key, "").trim().ifEmpty { null }
