package si.goat.mobile.core.rpc

import org.json.JSONArray
import org.json.JSONObject
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.TimeZone
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.ffi.DirectCoreUtilityUniFfi
import si.goat.mobile.core.ffi.NativeActivityItemRecord
import si.goat.mobile.core.ffi.NativeOutboxEntryRecord
import si.goat.mobile.core.ffi.NativeOutboxKind
import si.goat.mobile.core.ffi.NativeShellCardRecord
import si.goat.mobile.core.ffi.RustShellCardV3Record
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.InboxBucket
import si.goat.mobile.core.models.InboxItem
import si.goat.mobile.core.models.InboxItemKind
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.bots.string
import si.goat.mobile.features.inbox.InboxApprovalOption
import si.goat.mobile.features.inbox.InboxApprovalRequestKind
import si.goat.mobile.features.inbox.InboxHandoffKind
import si.goat.mobile.features.inbox.InboxQuestion
import si.goat.mobile.features.inbox.InboxQuestionOption
import si.goat.mobile.features.inbox.InboxResponseCapability
import si.goat.mobile.features.inbox.InboxRouting
import si.goat.mobile.features.inbox.InboxSecretKind
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.OutboxMessageItem
import si.goat.mobile.features.threads.PendingThreadDraft
import si.goat.mobile.features.threads.ThreadFeedInputIntent
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.features.threads.askedBeside
import si.goat.mobile.features.threads.isApprovalTextCut
import si.goat.mobile.features.threads.mayBeCutSummary

internal data class ParsedThreadPage(
    val items: List<ThreadFeedItem>,
    val maxSeq: Long,
    val minSeq: Long = 0L,
    val hasMore: Boolean = false,
    val runBoundaries: List<ThreadRunBoundary> = emptyList(),
    val sawRunLifecycle: Boolean = false,
    val hasOpenRun: Boolean = false,
    val oldestSeq: Long? = null,
    val pendingResends: List<si.goat.mobile.features.threads.detail.ThreadPendingResendRequest> = emptyList(),
    val foldApprovals: List<si.goat.mobile.features.threads.PendingApproval> = emptyList(),
    val foldUserInputs: List<si.goat.mobile.features.threads.PendingUserInput> = emptyList(),
)

internal data class NativeComposerDraftRecord(
    val environmentId: String,
    val scopeId: String,
    val text: String,
    val attachmentPaths: List<String> = emptyList(),
    val updatedAtMs: Long = 0L,
    val modelSelection: ComposerSelection? = null,
    val replyToMessageId: String? = null,
    val editingOutboxEntryId: String? = null,
    val editSessionId: Long? = null,
)

internal data class NativeThreadBaselineRecord(
    val scope: String,
    val baselineSeq: Long,
    val baseline: ByteArray,
    val deltas: List<Pair<Long, ByteArray>> = emptyList(),
    val cursorSeq: Long = baselineSeq,
    val generation: Long = 0L,
) {
    override fun equals(other: Any?): Boolean = this === other || (
        other is NativeThreadBaselineRecord &&
            scope == other.scope && baselineSeq == other.baselineSeq && baseline.contentEquals(other.baseline) &&
            deltas.size == other.deltas.size && deltas.indices.all { i ->
                deltas[i].first == other.deltas[i].first && deltas[i].second.contentEquals(other.deltas[i].second)
            } && cursorSeq == other.cursorSeq && generation == other.generation
        )

    override fun hashCode(): Int {
        var r = 31 * (31 * scope.hashCode() + baselineSeq.hashCode()) + baseline.contentHashCode()
        for ((seq, payload) in deltas) r = 31 * (31 * r + seq.hashCode()) + payload.contentHashCode()
        return 31 * (31 * r + cursorSeq.hashCode()) + generation.hashCode()
    }
}

/** Pure JSON & Rust-DTO projections translating Wave 18-A SQLite v3 shell cards, activity, and outbox entries to UI models. */
internal object LiveGoatCoreClientProjections {
    private val UTC_TZ: TimeZone = TimeZone.getTimeZone("UTC")
    private const val PRIORITY_FLAG_PINNED: Int = 1 shl 3
    private val UUID_REGEX = Regex("^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$")
    private val RFC3339_PATTERNS = arrayOf(
        "yyyy-MM-dd'T'HH:mm:ss.SSS'Z'", "yyyy-MM-dd'T'HH:mm:ss'Z'",
        "yyyy-MM-dd'T'HH:mm:ss.SSSXXX", "yyyy-MM-dd'T'HH:mm:ssXXX",
    )

    internal fun shellCardV3ToRecord(card: RustShellCardV3Record): NativeShellCardRecord = NativeShellCardRecord(
        environmentId = card.machineId,
        threadId = card.threadId,
        title = card.title,
        subtitle = "",
        projectId = card.projectId.ifBlank { "default" },
        status = card.status.ifBlank { if (card.needsYou) "needs_you" else if (card.running) "running" else "ready" },
        owned = true,
        unreadCount = if (card.needsYou) 1 else 0,
        sortTsMs = card.updatedAtMs,
    )

    fun projectShellCards(
        cards: List<NativeShellCardRecord>, hostsById: Map<String, HostConnectionSummary>, nowMs: Long = System.currentTimeMillis(),
    ): List<ThreadSummary> = cards.sortedByDescending { it.sortTsMs }.map { card ->
        val statusLower = card.status.lowercase()
        ThreadSummary(
            id = HostScopedThreadId.format(card.environmentId, card.threadId),
            title = card.title.ifBlank { "Untitled thread" },
            projectName = card.projectId.takeIf { it.isNotBlank() && !looksLikeUuid(it) }.orEmpty(),
            environmentName = hostsById[card.environmentId]?.name ?: card.environmentId.ifBlank { "Host" },
            updatedRelativeLabel = formatRelativeTime(card.sortTsMs, nowMs),
            unreadCount = card.unreadCount.coerceAtLeast(0),
            needsAttention = statusLower == "needs_you" || statusLower == "approval",
            isRunning = statusLower == "running" || statusLower == "working",
            environmentId = card.environmentId,
            isOwnedByMe = card.owned,
            lastMessagePreview = plainLine(card.subtitle),
            updatedEpochMs = card.sortTsMs,
            restsWhenIdle = true, // The saved list does not say who was kept active.
        )
    }

    /** Wave 18-A SQLite v3 projection preserving Rust keyset ordering, `isPinned`, `isArchived`, & `parentThreadId`. */
    fun projectShellCardsV3(
        cards: List<RustShellCardV3Record>, hostsById: Map<String, HostConnectionSummary>, nowMs: Long = System.currentTimeMillis(),
    ): List<ThreadSummary> = cards.map { card ->
        ThreadSummary(
            id = HostScopedThreadId.format(card.machineId, card.threadId),
            title = card.title.ifBlank { "Untitled thread" },
            projectName = card.projectId.takeIf { it.isNotBlank() && !looksLikeUuid(it) }.orEmpty(),
            environmentName = hostsById[card.machineId]?.name ?: card.machineId.ifBlank { "Host" },
            updatedRelativeLabel = formatRelativeTime(card.updatedAtMs, nowMs),
            unreadCount = if (card.needsYou) 1 else 0,
            needsAttention = card.needsYou,
            isRunning = card.running,
            environmentId = card.machineId,
            isPinned = (card.priorityFlags and PRIORITY_FLAG_PINNED) != 0,
            isArchived = card.archived,
            isOwnedByMe = true,
            lastMessagePreview = "",
            updatedEpochMs = card.updatedAtMs,
            restsWhenIdle = true, // The saved list does not say who was kept active.
            parentThreadId = card.parentThreadId,
        )
    }

    fun projectActivityItems(
        records: List<NativeActivityItemRecord>, hostsById: Map<String, HostConnectionSummary>, nowMs: Long = System.currentTimeMillis(),
    ): List<InboxItem> = records
        .filter { it.bucket == InboxBucket.NEEDS_YOU && it.requiresAction }
        .sortedByDescending { it.lastActivityAtMs }
        .map { rec ->
            val envName = hostsById[rec.environmentId]?.name ?: rec.environmentId.ifBlank { "Host" }
            InboxItem(
                id = rec.itemId, threadId = HostScopedThreadId.format(rec.environmentId, rec.itemId),
                title = rec.title.ifBlank { "Attention needed" }, summary = "Action required on $envName",
                environmentName = envName, kind = rec.kind, createdRelativeLabel = formatRelativeTime(rec.lastActivityAtMs, nowMs),
                requiresAction = true, bucket = InboxBucket.NEEDS_YOU, isRead = !rec.isUnread,
            )
        }

    fun parseThreadPage(rawJson: String): ParsedThreadPage = LiveGoatCoreClientFeedParser.parseThreadPage(rawJson)
    fun applyRequestResolution(obj: JSONObject, target: MutableList<ThreadFeedItem>) = LiveGoatCoreClientFeedParser.applyRequestResolution(obj, target)
    fun insertOrDeduplicateDecisionItem(item: ThreadFeedItem, target: MutableList<ThreadFeedItem>, prepend: Boolean = false) =
        LiveGoatCoreClientFeedParser.insertOrDeduplicateDecisionItem(item, target, prepend)
    fun parseLogLine(
        obj: JSONObject, index: Int, hostRequestIdByItemId: Map<String, String> = emptyMap(),
        runStartMsById: Map<String, Long> = emptyMap(), inputHumanByInputId: Map<String, Boolean> = emptyMap(),
        readAtMsByInputId: Map<String, Long> = emptyMap(),
    ): ThreadFeedItem? = LiveGoatCoreClientFeedParser.parseLogLine(
        obj, index, hostRequestIdByItemId, runStartMsById, inputHumanByInputId, readAtMsByInputId,
    )
    fun plainLine(markdown: String): String = LiveGoatCoreClientFeedParser.plainLine(markdown)

    /** [localNodeIdToEnvId] names the paired computers: a message sent to one of them through a Hub carries its node id. */
    fun projectOutboxItems(
        entries: List<NativeOutboxEntryRecord>, environmentId: String, rawThreadId: String, localNodeIdToEnvId: Map<String, String> = emptyMap(),
    ): List<OutboxMessageItem> =
        entries.mapNotNull { entry ->
            if (entry.kind != NativeOutboxKind.THREAD_MESSAGE || entry.threadId != rawThreadId) return@mapNotNull null
            val payload = runCatching { JSONObject(entry.payloadJson) }.getOrNull()
            val params = payload?.optJSONObject("params") ?: payload
            val logicalEnv = canonicalizeMachineNodeId(params?.optJSONObject("machine")?.trimmed("nodeId"), localNodeIdToEnvId) ?: entry.environmentId
            if (logicalEnv != environmentId) return@mapNotNull null
            val config = payload?.optJSONObject("changeThread")
            val model = config?.optJSONObject("modelSelection")
            val selection = if (model == null) ComposerSelection() else ComposerSelection(
                modelId = model.optString("model"), modelLabel = model.optString("model"),
                providerInstanceId = model.string("instanceId"),
                mode = config.string("interactionMode") ?: config.string("runtimeMode").orEmpty(),
                effort = model.optJSONArray("options")?.optJSONObject(0)?.string("value").orEmpty(),
            )
            val attachments = params?.optJSONArray("attachments").mapObjectsNotNull { file ->
                val id = file.trimmed("id") ?: return@mapObjectsNotNull null
                val mime = file.trimmed("mimeType")
                val image = file.optString("type") == "image" || mime?.startsWith("image/", ignoreCase = true) == true
                ComposerAttachment(id = id, name = file.optString("name", id), kind = if (image) AttachmentKind.IMAGE else AttachmentKind.FILE, sizeLabel = "", mimeType = mime, sizeBytes = file.optLong("sizeBytes", -1L).takeIf { it >= 0L })
            }
            val routedBot = params?.optJSONArray("contextRecords").mapObjectsNotNull { record -> record.takeIf { it.optString("kind") == "bot" } }.firstOrNull()
            OutboxMessageItem(entry.entryId, HostScopedThreadId.format(logicalEnv, entry.threadId), params?.optString("text", "").orEmpty(),
                selection, attachments, entry.status, entry.lastError, "now",
                intent = if (params?.trimmed("mode").equals("steer", ignoreCase = true)) ThreadFeedInputIntent.STEER else ThreadFeedInputIntent.NORMAL,
                clientRequestId = entry.clientRequestId, routedBotId = routedBot?.trimmed("botId"), routedBotName = routedBot?.trimmed("name"),
                quote = params?.let(QuotedReplies::of), hostMessageId = entry.clientRequestId)
        }

    fun mapComposerModeToInputMode(rawMode: String): String = when (rawMode.trim().lowercase()) {
        "steer" -> "steer"; "collect" -> "collect"; "interrupt" -> "interrupt"; else -> "followup"
    }

    fun parseSnoozeDurationMs(label: String): Long {
        val clean = label.trim().lowercase()
        val num = Regex("\\d+").find(clean)?.value?.toLongOrNull() ?: 1L
        return when {
            clean.contains("min") || clean.endsWith("m") -> num.coerceIn(1L, 1440L) * 60_000L
            clean.contains("day") || clean.endsWith("d") -> num.coerceIn(1L, 30L) * 86_400_000L
            clean.contains("tomorrow") -> 86_400_000L
            else -> num.coerceIn(1L, 168L) * 3_600_000L
        }
    }

    fun formatRfc3339Utc(epochMs: Long): String =
        SimpleDateFormat("yyyy-MM-dd'T'HH:mm:ss'Z'", Locale.US).apply { timeZone = UTC_TZ }.format(Date(epochMs))

    fun parseRfc3339Ms(raw: String?): Long? {
        val text = raw?.trim().orEmpty()
        if (text.isEmpty()) return null
        val normalized = text
            .replace(Regex("\\.(\\d{3})\\d+(Z|[+-]\\d\\d:\\d\\d)$"), ".$1$2")
            .replace(Regex("\\.(\\d{1,2})(Z|[+-]\\d\\d:\\d\\d)$")) { "." + it.groupValues[1].padEnd(3, '0') + it.groupValues[2] }
        for (pattern in RFC3339_PATTERNS) {
            runCatching { SimpleDateFormat(pattern, Locale.US).apply { timeZone = UTC_TZ; isLenient = false }.parse(normalized)?.time }
                .getOrNull()?.let { return it }
        }
        return null
    }

    fun looksLikeUuid(value: String): Boolean = UUID_REGEX.matches(value.trim())

    fun lastPathSegment(path: String?): String? {
        val trimmed = path?.trim()?.trimEnd('/', '\\')?.takeIf { it.isNotEmpty() } ?: return null
        val idx = maxOf(trimmed.lastIndexOf('/'), trimmed.lastIndexOf('\\'))
        return (if (idx >= 0) trimmed.substring(idx + 1) else trimmed).takeIf { it.isNotEmpty() }
    }

    fun parseStringList(arr: JSONArray?): List<String> =
        if (arr == null) emptyList() else (0 until arr.length()).mapNotNull { arr.optString(it, "").trim().takeIf(String::isNotEmpty) }

    fun canonicalizeMachineNodeId(rawNodeId: String?, localNodeIdToEnvId: Map<String, String>): String? {
        val trimmed = rawNodeId?.trim()?.takeIf { it.isNotEmpty() } ?: return null
        return localNodeIdToEnvId[trimmed]?.trim()?.takeIf { it.isNotEmpty() } ?: trimmed
    }

    fun parseDecisionItem(
        environmentId: String, envName: String, obj: JSONObject, nowMs: Long, localNodeIdToEnvId: Map<String, String> = emptyMap(),
    ): Pair<InboxItem, InboxResolutionMeta>? {
        val itemId = obj.trimmed("id") ?: return null
        val source = (obj.trimmed("source") ?: "pending_request").lowercase()
        val rawKind = obj.trimmed("kind").orEmpty().lowercase()
        if (rawKind == "usage_limit") return null
        val fromObj = obj.optJSONObject("from")
        val dockObj = obj.optJSONObject("dock")
        val pendingObj = obj.optJSONObject("pending")
        val rawThreadId = pendingObj?.trimmed("threadId") ?: dockObj?.trimmed("threadId") ?: fromObj?.trimmed("threadId").orEmpty()

        val questionsArr = pendingObj?.optJSONArray("questions")
        val parsedQuestions = parseInboxQuestions(questionsArr)
        val firstQuestion = questionsArr?.optJSONObject(0)
        val approvalObj = pendingObj?.optJSONObject("approval")
        val machineObj = obj.optJSONObject("machine")
        val rawRemoteNodeId = machineObj?.trimmed("nodeId")
        val remoteMachineNodeId = canonicalizeMachineNodeId(rawRemoteNodeId, localNodeIdToEnvId)?.takeIf { it != environmentId }
        val remoteMachineName = if (remoteMachineNodeId != null) machineObj?.trimmed("name") else null

        val kind = when {
            rawKind in setOf("handoff", "secret", "signin", "resend") -> InboxItemKind.DECISION
            rawKind == "approval" || (rawKind.isEmpty() && approvalObj != null) -> InboxItemKind.APPROVAL
            rawKind == "question" || (rawKind.isEmpty() && firstQuestion != null) -> InboxItemKind.QUESTION
            else -> InboxItemKind.DECISION
        }
        val optionConsequences = LinkedHashMap<String, String>()
        val options = buildList {
            obj.optJSONArray("options").mapObjectsNotNull { o ->
                val id = o.trimmed("id").orEmpty(); val label = o.trimmed("label") ?: id; val key = id.ifEmpty { label }
                if (key.isEmpty()) null else { o.trimmed("consequence")?.let { optionConsequences[key] = it }; key to label }
            }.let(::addAll)
            if (isEmpty() && rawKind == "resend") { add("resend" to "Resend"); add("dropped" to "Drop") }
            if (isEmpty()) firstQuestion?.optJSONArray("options").mapObjectsNotNull { o ->
                val value = o.trimmed("value").orEmpty(); val label = o.trimmed("label") ?: value
                if (label.isEmpty()) null else (value.ifEmpty { label } to label)
            }.let(::addAll)
        }
        val approvalRequestKind = when (approvalObj?.optString("kind", "")?.lowercase()) {
            "command" -> InboxApprovalRequestKind.COMMAND; "file-read" -> InboxApprovalRequestKind.FILE_READ
            "file-change" -> InboxApprovalRequestKind.FILE_CHANGE; "mcp-elicitation" -> InboxApprovalRequestKind.MCP_ELICITATION
            "permission" -> InboxApprovalRequestKind.PERMISSION; else -> null
        }
        val escalationObj = obj.optJSONObject("escalation")
        val approvalOptions = approvalObj?.optJSONArray("options").mapObjectsNotNull { o ->
            val dec = o.trimmed("decision") ?: return@mapObjectsNotNull null
            InboxApprovalOption(dec, o.trimmed("label") ?: dec, o.trimmed("warning"))
        }.takeIf { it.isNotEmpty() }
        val handoffObj = obj.optJSONObject("handoff") ?: pendingObj?.optJSONObject("handoff")
        val handoffKind = when {
            rawKind == "signin" -> InboxHandoffKind.PROVIDER
            handoffObj?.optJSONObject("target")?.trimmed("kind")?.lowercase() == "browser" -> InboxHandoffKind.BROWSER
            else -> InboxHandoffKind.STEP
        }
        val secretObj = obj.optJSONObject("secret") ?: pendingObj?.optJSONObject("secret")
        val secretKind = when (secretObj?.trimmed("kind")?.lowercase()) {
            "login" -> InboxSecretKind.LOGIN; "card" -> InboxSecretKind.CARD; else -> InboxSecretKind.SECRET
        }
        val secretPendingHandoff = rawKind == "secret" &&
            (handoffObj?.trimmed("state").orEmpty().lowercase() == "pending" || secretObj?.trimmed("status").orEmpty().lowercase() == "pending")
        val fromThreadTitle = fromObj?.trimmed("threadTitle")
        val title = obj.trimmed("title") ?: fromThreadTitle ?: "Attention needed"
        val summary = obj.trimmed("context") ?: approvalObj?.trimmed("prompt") ?: firstQuestion?.trimmed("question")
            ?: "Action required on ${remoteMachineName ?: envName}"
        val tsMs = parseRfc3339Ms(obj.trimmed("updatedAt") ?: obj.trimmed("createdAt")) ?: nowMs
        val scopedThreadId = HostScopedThreadId.format(remoteMachineNodeId ?: environmentId, rawThreadId.ifEmpty { itemId })

        return InboxItem(
            id = itemId, threadId = scopedThreadId, title = title, summary = summary,
            environmentName = remoteMachineName ?: envName, kind = kind, createdRelativeLabel = formatRelativeTime(tsMs, nowMs),
            requiresAction = true, bucket = InboxBucket.NEEDS_YOU, isRead = false,
        ) to InboxResolutionMeta(
            itemId = itemId, environmentId = environmentId, threadId = rawThreadId,
            source = source, rawKind = rawKind, threadTitle = fromThreadTitle,
            firstQuestionId = parsedQuestions.firstOrNull()?.id ?: firstQuestion?.trimmed("id"),
            options = options, optionConsequences = optionConsequences, recommended = obj.trimmed("recommended"),
            questions = parsedQuestions, approvalOptions = approvalOptions,
            approvalRequestKind = approvalRequestKind, approvalReason = approvalObj?.trimmed("prompt") ?: askedInTheTitle(obj).takeIf { kind == InboxItemKind.APPROVAL },
            isTextCut = kind == InboxItemKind.APPROVAL && isListedTextCut(obj, approvalObj),
            isItemListed = approvalObj != null,
            isSingleCall = kind == InboxItemKind.APPROVAL && SINGLE_CALL in summary,
            routing = InboxRouting(fromObj?.trimmed("parentThreadTitle"), escalationObj?.trimmed("by"), escalationObj?.trimmed("reason")),
            handoffKind = handoffKind, handoffLocation = handoffObj?.trimmed("location"),
            handoffNeed = handoffObj?.trimmed("need"), handoffTabId = handoffObj?.optJSONObject("target")?.trimmed("tabId"),
            secretKind = secretKind, secretPlaceholder = secretObj?.trimmed("placeholder"),
            secretPendingHandoff = secretPendingHandoff, remoteMachineNodeId = remoteMachineNodeId,
            remoteMachineName = remoteMachineName,
        )
    }

    /** Every gate of the computer writes this for a call that is approved alone, inside a script or not (gate.rs, grants.rs, cua desk/open.rs). */
    private const val SINGLE_CALL = "this exact single call only"

    /** What is asked, when the text of the card is only its explanation. */
    private fun askedInTheTitle(obj: JSONObject): String? {
        val context = if (obj.isNull("context")) "" else obj.optString("context", "")
        return if (context.isBlank() || obj.isNull("title")) null else askedBeside(obj.optString("title", ""), context)
    }

    /** A computer that does not find the item lists only the summary. A longer text ends at the limit of the list (DECISION_PROMPT_MAX_CHARS). */
    private fun isListedTextCut(obj: JSONObject, approval: JSONObject?): Boolean {
        fun JSONObject.raw(key: String) = if (isNull(key)) "" else optString(key, "")
        val title = obj.raw("title")
        val prompt = approval?.raw("prompt").orEmpty()
        return isApprovalTextCut(title, obj.raw("context"), prompt) || prompt.codePointCount(0, prompt.length) >= 4_000 ||
            prompt.isNotBlank() && prompt.trim() == title.trim() && mayBeCutSummary(title)
    }

    private fun parseInboxQuestions(arr: JSONArray?): List<InboxQuestion> = arr.mapObjectsNotNullIndexed { i, q ->
        val text = q.trimmed("question") ?: q.trimmed("header") ?: return@mapObjectsNotNullIndexed null
        val opts = q.optJSONArray("options").mapObjectsNotNull { o ->
            // An empty text is a value too, as in "Submit empty value".
            val label = o.trimmed("label"); val value = (o.opt("value") as? String)?.trim()
            if (label == null && value.isNullOrEmpty()) null else InboxQuestionOption(label ?: value.orEmpty(), value, o.trimmed("description"))
        }
        val required = if (q.has("required") && !q.isNull("required")) q.optBoolean("required", true) else true
        InboxQuestion(q.trimmed("id") ?: "q-$i", text, opts, q.optBoolean("multiSelect", false), q.optBoolean("allowCustomAnswer", true), !required, q.trimmed("initialAnswer"))
    }

    private fun JSONObject.trimmed(key: String): String? = if (isNull(key)) null else optString(key, "").trim().takeIf { it.isNotEmpty() }
    private inline fun <T> JSONArray?.mapObjectsNotNull(transform: (JSONObject) -> T?): List<T> = mapObjectsNotNullIndexed { _, o -> transform(o) }
    private inline fun <T> JSONArray?.mapObjectsNotNullIndexed(transform: (Int, JSONObject) -> T?): List<T> {
        if (this == null || length() == 0) return emptyList()
        return buildList(length()) { for (i in 0 until length()) optJSONObject(i)?.let { transform(i, it) }?.let(::add) }
    }

    fun formatRelativeTime(epochMs: Long, nowMs: Long = System.currentTimeMillis()): String {
        if (epochMs <= 0L) return "now"
        val s = ((nowMs - epochMs) / 1000L).coerceAtLeast(0L)
        return when { s < 60L -> "now"; s < 3600L -> "${s / 60L}m"; s < 86_400L -> "${s / 3600L}h"; else -> "${s / 86_400L}d" }
    }

    fun threadBaselineScopeKey(environmentId: String, threadId: String): String =
        DirectCoreUtilityUniFfi.threadBaselineScopeKey(environmentId, threadId) ?: "$environmentId:$threadId"
    fun legacyThreadBaselineScopeKey(environmentId: String, threadId: String): String =
        DirectCoreUtilityUniFfi.legacyThreadBaselineScopeKey(environmentId, threadId) ?: JSONArray().put(environmentId).put(threadId).toString()
    fun normalizeReasoningEffortEnumName(rawEffort: String): String? = when (rawEffort.trim().lowercase()) {
        "low" -> "LOW"; "medium" -> "MEDIUM"; "high" -> "HIGH"; "max", "xhigh", "ultrabrowse" -> "MAX"; else -> null
    }
    fun normalizeInteractionModeEnumName(rawMode: String): String = when (rawMode.trim().lowercase()) {
        "plan" -> "PLAN"; "review" -> "REVIEW"; "steer" -> "STEER"; else -> "DEFAULT"
    }

    fun projectPendingThreadDrafts(drafts: List<NativeComposerDraftRecord>, hostsById: Map<String, HostConnectionSummary>): List<PendingThreadDraft> =
        drafts.filter { it.text.isNotBlank() || it.attachmentPaths.isNotEmpty() }.map { draft ->
            PendingThreadDraft(
                key = HostScopedThreadId.format(draft.environmentId, draft.scopeId),
                title = plainLine(draft.text).ifBlank { "Draft" },
                environmentId = draft.environmentId,
                environmentLabel = hostsById[draft.environmentId]?.name,
                isDraft = true,
            )
        }
}
