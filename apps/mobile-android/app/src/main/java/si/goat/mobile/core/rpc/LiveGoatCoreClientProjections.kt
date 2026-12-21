package si.goat.mobile.core.rpc

import org.json.JSONArray
import org.json.JSONObject
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.TimeZone
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.inbox.InboxApprovalOption
import si.goat.mobile.features.inbox.InboxApprovalRequestKind
import si.goat.mobile.core.models.InboxBucket
import si.goat.mobile.features.inbox.InboxHandoffKind
import si.goat.mobile.core.models.InboxItem
import si.goat.mobile.core.models.InboxItemKind
import si.goat.mobile.features.inbox.InboxQuestion
import si.goat.mobile.features.inbox.InboxQuestionOption
import si.goat.mobile.features.inbox.InboxResponseCapability
import si.goat.mobile.features.inbox.InboxRouting
import si.goat.mobile.features.inbox.InboxSecretKind
import si.goat.mobile.core.ffi.NativeActivityItemRecord
import si.goat.mobile.core.ffi.NativeClientBridge
import si.goat.mobile.core.ffi.NativeOutboxEntryRecord
import si.goat.mobile.core.ffi.NativeOutboxKind
import si.goat.mobile.core.ffi.NativeShellCardRecord
import si.goat.mobile.features.threads.OutboxMessageItem
import si.goat.mobile.features.threads.PendingThreadDraft
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.ffi.DirectCoreUtilityUniFfi
import si.goat.mobile.core.ffi.UniFFINativeClientBridge
import si.goat.mobile.core.ffi.UniFFIReflectionSupport
import si.goat.mobile.features.threads.responseCapability
import si.goat.mobile.features.bots.string

internal data class ParsedThreadPage(
    val items: List<ThreadFeedItem>,
    val maxSeq: Long,
    val minSeq: Long = 0L,
    val hasMore: Boolean = false,
    val runBoundaries: List<ThreadRunBoundary> = emptyList(),
    val sawRunLifecycle: Boolean = false,
    val hasOpenRun: Boolean = false,
    val oldestSeq: Long? = null,
)

/** Projected Rust `ComposerOutboxHandle` v2 draft entry (`LANE-RS-2` `FfiComposerDraftState`). */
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

/** Projected Rust `ConversationCache` baseline entry (`LANE-RS-2` `CachedScope`). */
internal data class NativeThreadBaselineRecord(
    val scope: String,
    val baselineSeq: Long,
    val baseline: ByteArray,
    val deltas: List<Pair<Long, ByteArray>> = emptyList(),
    val cursorSeq: Long = baselineSeq,
    val generation: Long = 0L,
) {
    override fun equals(other: Any?): Boolean {
        if (this === other) return true
        if (other !is NativeThreadBaselineRecord) return false
        return scope == other.scope &&
            baselineSeq == other.baselineSeq &&
            baseline.contentEquals(other.baseline) &&
            deltas.size == other.deltas.size &&
            deltas.indices.all { i ->
                deltas[i].first == other.deltas[i].first &&
                    deltas[i].second.contentEquals(other.deltas[i].second)
            } &&
            cursorSeq == other.cursorSeq &&
            generation == other.generation
    }

    override fun hashCode(): Int {
        var result = scope.hashCode()
        result = 31 * result + baselineSeq.hashCode()
        result = 31 * result + baseline.contentHashCode()
        for ((seq, payload) in deltas) {
            result = 31 * result + seq.hashCode()
            result = 31 * result + payload.contentHashCode()
        }
        result = 31 * result + cursorSeq.hashCode()
        result = 31 * result + generation.hashCode()
        return result
    }
}

/**
 * Pure JSON & Rust-DTO projection helpers translating `M1-INT` shell cards, `ThreadSessionHandle`
 * activity items, `goat2-contracts` HostFrame RPC responses (`Page.lines` / `LogLine`), and Rust
 * `ComposerOutboxHandle` entries into Android UI models.
 */
internal object LiveGoatCoreClientProjections {

    fun projectShellCards(
        cards: List<NativeShellCardRecord>,
        hostsById: Map<String, HostConnectionSummary>,
        nowMs: Long = System.currentTimeMillis(),
    ): List<ThreadSummary> = cards
        .sortedByDescending { it.sortTsMs }
        .map { card ->
            val envName = hostsById[card.environmentId]?.name ?: card.environmentId.ifBlank { "Host" }
            val statusLower = card.status.lowercase()
            ThreadSummary(
                id = HostScopedThreadId.format(card.environmentId, card.threadId),
                title = card.title.ifBlank { "Untitled thread" },
                projectName = card.projectId.takeIf { it.isNotBlank() && !looksLikeUuid(it) }.orEmpty(),
                environmentName = envName,
                updatedRelativeLabel = formatRelativeTime(card.sortTsMs, nowMs),
                unreadCount = card.unreadCount.coerceAtLeast(0),
                needsAttention = statusLower == "needs_you" || statusLower == "approval",
                isRunning = statusLower == "running" || statusLower == "working",
                environmentId = card.environmentId,
                isOwnedByMe = card.owned,
                lastMessagePreview = plainLine(card.subtitle),
                updatedEpochMs = card.sortTsMs,
            )
        }

    fun projectActivityItems(
        records: List<NativeActivityItemRecord>,
        hostsById: Map<String, HostConnectionSummary>,
        nowMs: Long = System.currentTimeMillis(),
    ): List<InboxItem> = records
        .filter { it.bucket == InboxBucket.NEEDS_YOU && it.requiresAction }
        .sortedByDescending { it.lastActivityAtMs }
        .map { rec ->
            val envName = hostsById[rec.environmentId]?.name ?: rec.environmentId.ifBlank { "Host" }
            InboxItem(
                id = rec.itemId,
                threadId = HostScopedThreadId.format(rec.environmentId, rec.itemId),
                title = rec.title.ifBlank { "Attention needed" },
                summary = "Action required on $envName",
                environmentName = envName,
                kind = rec.kind,
                createdRelativeLabel = formatRelativeTime(rec.lastActivityAtMs, nowMs),
                requiresAction = true,
                bucket = InboxBucket.NEEDS_YOU,
                isRead = !rec.isUnread,
            )
        }

    fun parseThreadPage(rawJson: String): ParsedThreadPage =
        LiveGoatCoreClientFeedParser.parseThreadPage(rawJson)

    fun applyRequestResolution(obj: JSONObject, target: MutableList<ThreadFeedItem>) =
        LiveGoatCoreClientFeedParser.applyRequestResolution(obj, target)

    fun insertOrDeduplicateDecisionItem(
        item: ThreadFeedItem,
        target: MutableList<ThreadFeedItem>,
        prepend: Boolean = false,
    ) = LiveGoatCoreClientFeedParser.insertOrDeduplicateDecisionItem(item, target, prepend)

    fun parseLogLine(
        obj: JSONObject,
        index: Int,
        hostRequestIdByItemId: Map<String, String> = emptyMap(),
        runStartMsById: Map<String, Long> = emptyMap(),
        inputHumanByInputId: Map<String, Boolean> = emptyMap(),
    ): ThreadFeedItem? =
        LiveGoatCoreClientFeedParser.parseLogLine(obj, index, hostRequestIdByItemId, runStartMsById, inputHumanByInputId)

    fun plainLine(markdown: String): String =
        LiveGoatCoreClientFeedParser.plainLine(markdown)

    fun projectOutboxItems(entries: List<NativeOutboxEntryRecord>, environmentId: String, rawThreadId: String): List<OutboxMessageItem> =
        entries
            .mapNotNull { entry ->
                if (entry.kind != NativeOutboxKind.THREAD_MESSAGE || entry.threadId != rawThreadId) return@mapNotNull null
                val payload = runCatching { JSONObject(entry.payloadJson) }.getOrNull()
                val params = payload?.optJSONObject("params") ?: payload
                val logicalEnv = params?.optJSONObject("machine")?.optString("nodeId")?.takeIf { it.isNotBlank() }
                    ?: entry.environmentId
                if (logicalEnv != environmentId) return@mapNotNull null
                val text = params?.optString("text", "").orEmpty()
                val config = payload?.optJSONObject("changeThread")
                val model = config?.optJSONObject("modelSelection")
                val selection = if (model == null) ComposerSelection() else ComposerSelection(
                    modelId = model.optString("model"),
                    modelLabel = model.optString("model"),
                    providerInstanceId = model.string("instanceId"),
                    mode = config.string("interactionMode") ?: config.string("runtimeMode").orEmpty(),
                    effort = model.optJSONArray("options")?.optJSONObject(0)?.string("value").orEmpty(),
                )
                val attachmentsArr = params?.optJSONArray("attachments")
                val attachments = buildList {
                    if (attachmentsArr != null) {
                        for (i in 0 until attachmentsArr.length()) {
                            val file = attachmentsArr.optJSONObject(i) ?: continue
                            val id = file.optString("id").takeIf { it.isNotBlank() && !file.isNull("id") } ?: continue
                            val mime = file.optString("mimeType").takeUnless { file.isNull("mimeType") }
                            val image = file.optString("type") == "image" || mime?.startsWith("image/", ignoreCase = true) == true
                            add(
                                ComposerAttachment(
                                    id = id,
                                    name = file.optString("name", id),
                                    kind = if (image) AttachmentKind.IMAGE else AttachmentKind.FILE,
                                    sizeLabel = "",
                                    mimeType = mime,
                                    sizeBytes = file.optLong("sizeBytes", -1L).takeIf { it >= 0L },
                                ),
                            )
                        }
                    }
                }
                OutboxMessageItem(
                    id = entry.entryId,
                    threadId = HostScopedThreadId.format(logicalEnv, entry.threadId),
                    text = text,
                    selection = selection,
                    attachments = attachments,
                    status = entry.status,
                    errorReason = entry.lastError,
                    createdRelativeLabel = "now",
                )
            }

    fun mapComposerModeToInputMode(rawMode: String): String = when (rawMode.trim().lowercase()) {
        "steer" -> "steer"
        "collect" -> "collect"
        "interrupt" -> "interrupt"
        else -> "followup"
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

    /** API-24-safe RFC 3339 UTC formatter matching `ClientFrame::SnoozeThread.snoozed_until`. */
    fun formatRfc3339Utc(epochMs: Long): String {
        val fmt = SimpleDateFormat("yyyy-MM-dd'T'HH:mm:ss'Z'", Locale.US).apply {
            timeZone = TimeZone.getTimeZone("UTC")
        }
        return fmt.format(Date(epochMs))
    }

    /** API-24-safe RFC 3339 UTC timestamp parser (`2026-12-19T02:48:30.123Z` or `...Z`). */
    fun parseRfc3339Ms(raw: String?): Long? {
        val text = raw?.trim().orEmpty()
        if (text.isEmpty()) return null
        val normalized = text
            .replace(Regex("\\.(\\d{3})\\d+(Z|[+-]\\d\\d:\\d\\d)$"), ".$1$2")
            .replace(Regex("\\.(\\d{1,2})(Z|[+-]\\d\\d:\\d\\d)$")) { m ->
                "." + m.groupValues[1].padEnd(3, '0') + m.groupValues[2]
            }
        val patterns = arrayOf(
            "yyyy-MM-dd'T'HH:mm:ss.SSS'Z'",
            "yyyy-MM-dd'T'HH:mm:ss'Z'",
            "yyyy-MM-dd'T'HH:mm:ss.SSSXXX",
            "yyyy-MM-dd'T'HH:mm:ssXXX",
        )
        for (pattern in patterns) {
            val parsed = runCatching {
                SimpleDateFormat(pattern, Locale.US).apply {
                    timeZone = TimeZone.getTimeZone("UTC")
                    isLenient = false
                }.parse(normalized)?.time
            }.getOrNull()
            if (parsed != null) return parsed
        }
        return null
    }

    private val UUID_REGEX = Regex("^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$")

    fun looksLikeUuid(value: String): Boolean = UUID_REGEX.matches(value.trim())

    fun lastPathSegment(path: String?): String? {
        val trimmed = path?.trim()?.trimEnd('/', '\\') ?: return null
        if (trimmed.isEmpty()) return null
        val idx = maxOf(trimmed.lastIndexOf('/'), trimmed.lastIndexOf('\\'))
        return (if (idx >= 0) trimmed.substring(idx + 1) else trimmed).takeIf { it.isNotEmpty() }
    }

    fun parseStringList(arr: JSONArray?): List<String> {
        if (arr == null) return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val value = arr.optString(i, "").trim()
                if (value.isNotEmpty()) add(value)
            }
        }
    }

    fun canonicalizeMachineNodeId(
        rawNodeId: String?,
        localNodeIdToEnvId: Map<String, String>,
    ): String? {
        val trimmed = rawNodeId?.trim()?.takeIf { it.isNotEmpty() } ?: return null
        return localNodeIdToEnvId[trimmed]?.trim()?.takeIf { it.isNotEmpty() } ?: trimmed
    }

    fun parseDecisionItem(
        environmentId: String,
        envName: String,
        obj: JSONObject,
        nowMs: Long,
        localNodeIdToEnvId: Map<String, String> = emptyMap(),
    ): Pair<InboxItem, InboxResolutionMeta>? {
        val itemId = obj.optString("id", "").trim()
        if (itemId.isEmpty()) return null
        val source = obj.optNonNullString("source").ifBlank { "pending_request" }.lowercase()
        val rawKind = obj.optNonNullString("kind").lowercase()
        if (rawKind == "usage_limit") return null
        val fromObj = obj.optJSONObject("from")
        val dockObj = obj.optJSONObject("dock")
        val pendingObj = obj.optJSONObject("pending")
        val hasLiveTarget = pendingObj != null || dockObj != null
        val rawThreadId = pendingObj?.optNonNullString("threadId").orEmpty().trim()
            .ifEmpty { dockObj?.optNonNullString("threadId").orEmpty().trim() }
            .ifEmpty { fromObj?.optNonNullString("threadId").orEmpty().trim() }
        val requestId = if (hasLiveTarget) {
            pendingObj?.optNonNullString("requestId").orEmpty().trim()
                .ifEmpty { dockObj?.optNonNullString("requestId").orEmpty().trim() }
                .ifEmpty { itemId }
        } else {
            ""
        }

        val questionsArr = pendingObj?.optJSONArray("questions")
        val parsedQuestions = parseInboxQuestions(questionsArr)
        val firstQuestion = questionsArr?.optJSONObject(0)
        val firstQuestionId = parsedQuestions.firstOrNull()?.id ?: firstQuestion?.optNonNullString("id")?.trim()?.takeIf { it.isNotEmpty() }
        val approvalObj = pendingObj?.optJSONObject("approval")
        val hasApproval = approvalObj != null
        val machineObj = obj.optJSONObject("machine")
        val rawRemoteMachineNodeId = machineObj?.optNonNullString("nodeId")?.trim()?.takeIf { it.isNotEmpty() }
        val canonicalRemoteEnvId = canonicalizeMachineNodeId(rawRemoteMachineNodeId, localNodeIdToEnvId)
        val remoteMachineNodeId = canonicalRemoteEnvId?.takeIf { it != environmentId }
        val wireRemoteMachineNodeId = if (remoteMachineNodeId != null) rawRemoteMachineNodeId else null
        val remoteMachineName = if (remoteMachineNodeId != null) {
            machineObj?.optNonNullString("name")?.trim()?.takeIf { it.isNotEmpty() }
        } else {
            null
        }

        val kind = when {
            rawKind == "handoff" || rawKind == "secret" || rawKind == "signin" || rawKind == "resend" ->
                InboxItemKind.DECISION
            rawKind == "approval" || (rawKind.isEmpty() && hasApproval) -> InboxItemKind.APPROVAL
            rawKind == "question" || (rawKind.isEmpty() && firstQuestion != null) -> InboxItemKind.QUESTION
            source == "decision" || rawKind == "decision" -> InboxItemKind.DECISION
            else -> InboxItemKind.DECISION
        }

        val optionConsequences = LinkedHashMap<String, String>()
        val options = buildList {
            val topOptions = obj.optJSONArray("options")
            if (topOptions != null) {
                for (i in 0 until topOptions.length()) {
                    val o = topOptions.optJSONObject(i) ?: continue
                    val id = o.optNonNullString("id").trim()
                    val label = o.optNonNullString("label").trim().ifEmpty { id }
                    val cons = o.optNonNullString("consequence").trim()
                    if (id.isNotEmpty() || label.isNotEmpty()) {
                        val key = id.ifEmpty { label }
                        add(key to label)
                        if (cons.isNotEmpty()) optionConsequences[key] = cons
                    }
                }
            }
            if (isEmpty() && rawKind == "resend") {
                add("resend" to "Resend")
                add("dropped" to "Drop")
            }
            if (isEmpty()) {
                val qOpts = firstQuestion?.optJSONArray("options")
                if (qOpts != null) {
                    for (i in 0 until qOpts.length()) {
                        val o = qOpts.optJSONObject(i) ?: continue
                        val value = o.optNonNullString("value").trim()
                        val label = o.optNonNullString("label").trim().ifEmpty { value }
                        if (label.isNotEmpty()) add(value.ifEmpty { label } to label)
                    }
                }
            }
        }

        val approvalRequestKind = when (approvalObj?.optString("kind", "")?.lowercase()) {
            "command" -> InboxApprovalRequestKind.COMMAND
            "file-read" -> InboxApprovalRequestKind.FILE_READ
            "file-change" -> InboxApprovalRequestKind.FILE_CHANGE
            "mcp-elicitation" -> InboxApprovalRequestKind.MCP_ELICITATION
            "permission" -> InboxApprovalRequestKind.PERMISSION
            else -> null
        }
        val escalationObj = obj.optJSONObject("escalation")
        val routing = InboxRouting(
            parent = fromObj?.optNonNullString("parentThreadTitle")?.trim()?.takeIf { it.isNotEmpty() },
            escalationBy = escalationObj?.optNonNullString("by")?.trim()?.takeIf { it.isNotEmpty() },
            reason = escalationObj?.optNonNullString("reason")?.trim()?.takeIf { it.isNotEmpty() },
        )
        val approvalOptions = approvalObj?.optJSONArray("options")?.let { arr ->
            buildList(arr.length()) {
                for (i in 0 until arr.length()) {
                    val o = arr.optJSONObject(i) ?: continue
                    val dec = o.optNonNullString("decision").trim()
                    val lbl = o.optNonNullString("label").trim().ifEmpty { dec }
                    if (dec.isNotEmpty() && lbl.isNotEmpty()) {
                        add(
                            InboxApprovalOption(
                                decision = dec,
                                label = lbl,
                                warning = o.optNonNullString("warning").trim().ifEmpty { null },
                            ),
                        )
                    }
                }
            }
        }?.takeIf { it.isNotEmpty() }
        val handoffObj = obj.optJSONObject("handoff") ?: pendingObj?.optJSONObject("handoff")
        val handoffState = handoffObj?.optNonNullString("state").orEmpty().trim().lowercase()
        val handoffTargetKind = handoffObj?.optJSONObject("target")?.optNonNullString("kind")?.lowercase().orEmpty()
        val handoffKind = when {
            rawKind == "signin" -> InboxHandoffKind.PROVIDER
            handoffTargetKind == "browser" -> InboxHandoffKind.BROWSER
            else -> InboxHandoffKind.STEP
        }
        val secretObj = obj.optJSONObject("secret") ?: pendingObj?.optJSONObject("secret")
        val secretKind = when (secretObj?.optNonNullString("kind")?.lowercase()) {
            "login" -> InboxSecretKind.LOGIN
            "card" -> InboxSecretKind.CARD
            else -> InboxSecretKind.SECRET
        }
        val secretStatus = secretObj?.optNonNullString("status").orEmpty().trim().lowercase()
        val secretPendingHandoff = rawKind == "secret" && (handoffState == "pending" || secretStatus == "pending")
        val responseCapability = when {
            !hasLiveTarget -> InboxResponseCapability.OTHER
            obj.optBoolean("truncated", false) -> InboxResponseCapability.OTHER
            else -> InboxResponseCapability.LIVE
        }

        val fromThreadTitle = fromObj?.optNonNullString("threadTitle").orEmpty().trim().ifEmpty { null }
        val title = obj.optNonNullString("title").trim().ifEmpty {
            fromThreadTitle ?: "Attention needed"
        }
        val summary = obj.optNonNullString("context").trim().ifEmpty {
            approvalObj?.optNonNullString("prompt").orEmpty().trim()
        }.ifEmpty {
            firstQuestion?.optNonNullString("question").orEmpty().trim()
        }.ifEmpty {
            "Action required on ${remoteMachineName ?: envName}"
        }
        val updatedRaw = obj.optNonNullString("updatedAt").ifBlank { obj.optNonNullString("createdAt") }
        val tsMs = parseRfc3339Ms(updatedRaw) ?: nowMs
        val targetEnvId = remoteMachineNodeId ?: environmentId
        val scopedThreadId = if (rawThreadId.isNotEmpty()) {
            HostScopedThreadId.format(targetEnvId, rawThreadId)
        } else {
            HostScopedThreadId.format(targetEnvId, itemId)
        }

        val inboxItem = InboxItem(
            id = itemId,
            threadId = scopedThreadId,
            title = title,
            summary = summary,
            environmentName = remoteMachineName ?: envName,
            kind = kind,
            createdRelativeLabel = formatRelativeTime(tsMs, nowMs),
            requiresAction = true,
            bucket = InboxBucket.NEEDS_YOU,
            isRead = false,
        )
        val meta = InboxResolutionMeta(
            itemId = itemId,
            environmentId = environmentId,
            threadId = rawThreadId,
            requestId = requestId,
            source = source,
            rawKind = rawKind,
            threadTitle = fromThreadTitle,
            firstQuestionId = firstQuestionId,
            options = options,
            optionConsequences = optionConsequences,
            recommended = obj.optNonNullString("recommended").trim().ifEmpty { null },
            questions = parsedQuestions,
            responseCapability = responseCapability,
            approvalOptions = approvalOptions,
            approvalRequestKind = approvalRequestKind,
            approvalReason = approvalObj?.optNonNullString("prompt")?.trim()?.ifEmpty { null },
            routing = routing,
            routedToAgent = obj.optNonNullString("routedTo").equals("parent", ignoreCase = true),
            handoffKind = handoffKind,
            handoffLocation = handoffObj?.optNonNullString("location")?.trim()?.ifEmpty { null },
            secretKind = secretKind,
            secretPlaceholder = secretObj?.optNonNullString("placeholder")?.trim()?.ifEmpty { null },
            secretPendingHandoff = secretPendingHandoff,
            remoteMachineNodeId = remoteMachineNodeId,
            remoteMachineName = remoteMachineName,
            wireRemoteMachineNodeId = wireRemoteMachineNodeId,
        )
        return inboxItem to meta
    }

    private fun parseInboxQuestions(arr: JSONArray?): List<InboxQuestion> {
        if (arr == null || arr.length() == 0) return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val q = arr.optJSONObject(i) ?: continue
                val id = q.optNonNullString("id").trim().ifEmpty { "q-$i" }
                val text = q.optNonNullString("question").trim().ifEmpty { q.optNonNullString("header").trim() }
                if (text.isEmpty()) continue
                val optsArr = q.optJSONArray("options")
                val opts = if (optsArr == null) emptyList() else buildList(optsArr.length()) {
                    for (j in 0 until optsArr.length()) {
                        val o = optsArr.optJSONObject(j) ?: continue
                        val label = o.optNonNullString("label").trim()
                        val value = o.optNonNullString("value").trim().ifEmpty { null }
                        val desc = o.optNonNullString("description").trim().ifEmpty { null }
                        if (label.isNotEmpty() || value != null) {
                            add(InboxQuestionOption(label = label.ifEmpty { value.orEmpty() }, value = value, description = desc))
                        }
                    }
                }
                val required = if (q.has("required") && !q.isNull("required")) q.optBoolean("required", true) else true
                add(
                    InboxQuestion(
                        id = id,
                        text = text,
                        options = opts,
                        multiSelect = q.optBoolean("multiSelect", false),
                        allowCustomAnswer = q.optBoolean("allowCustomAnswer", true),
                        optional = !required,
                        initialAnswer = q.optNonNullString("initialAnswer").ifBlank { null },
                    ),
                )
            }
        }
    }

    private fun JSONObject.optNonNullString(key: String): String =
        if (isNull(key)) "" else optString(key, "")

    fun formatRelativeTime(epochMs: Long, nowMs: Long = System.currentTimeMillis()): String {
        if (epochMs <= 0L) return "now"
        val deltaSec = ((nowMs - epochMs) / 1000L).coerceAtLeast(0L)
        return when {
            deltaSec < 60L -> "now"
            deltaSec < 3600L -> "${deltaSec / 60L}m"
            deltaSec < 86_400L -> "${deltaSec / 3600L}h"
            else -> "${deltaSec / 86_400L}d"
        }
    }

    // -------------------------------------------------------------------------
    // LANE-RS-2: Rust ConversationCache baseline LRU & ComposerOutboxHandle v2
    // -------------------------------------------------------------------------

    private const val FFI_TOP_LEVEL_CLASS = "${UniFFINativeClientBridge.PKG}.Goat_client_coreKt"

    fun threadBaselineScopeKey(environmentId: String, threadId: String): String {
        DirectCoreUtilityUniFfi.threadBaselineScopeKey(environmentId, threadId)?.let { return it }
        val rust = runCatching {
            val topLevel = UniFFIReflectionSupport.loadClassOrNull(FFI_TOP_LEVEL_CLASS) ?: return@runCatching null
            UniFFIReflectionSupport.invokeStatic(topLevel, "threadBaselineScopeKey", environmentId, threadId)?.toString()
        }.getOrNull()
        return rust ?: "$environmentId:$threadId"
    }

    fun legacyThreadBaselineScopeKey(environmentId: String, threadId: String): String {
        DirectCoreUtilityUniFfi.legacyThreadBaselineScopeKey(environmentId, threadId)?.let { return it }
        val rust = runCatching {
            val topLevel = UniFFIReflectionSupport.loadClassOrNull(FFI_TOP_LEVEL_CLASS) ?: return@runCatching null
            UniFFIReflectionSupport.invokeStatic(topLevel, "legacyThreadBaselineScopeKey", environmentId, threadId)?.toString()
        }.getOrNull()
        return rust ?: JSONArray().put(environmentId).put(threadId).toString()
    }

    fun resolveNativeHandle(bridge: NativeClientBridge): Any? =
        if (bridge is UniFFINativeClientBridge) bridge.rawHandle else null

    fun resolveRustSubHandle(bridge: NativeClientBridge, accessorName: String): Any? {
        val nativeHandle = resolveNativeHandle(bridge) ?: return null
        return runCatching {
            UniFFIReflectionSupport.invokeInstance(nativeHandle, accessorName)
        }.getOrNull()
    }

    fun invokeCompanionOrStatic(clazz: Class<*>, methodName: String, vararg args: Any?): Any? {
        val companion = runCatching {
            clazz.getDeclaredField("Companion").apply { isAccessible = true }.get(null)
        }.getOrNull()
        if (companion != null && UniFFIReflectionSupport.findMethod(companion.javaClass, methodName, args.size) != null) {
            return UniFFIReflectionSupport.invokeInstance(companion, methodName, *args)
        }
        return UniFFIReflectionSupport.invokeStatic(clazz, methodName, *args)
    }

    fun projectStickyModelSelection(raw: Any?): ComposerSelection? {
        if (raw == null) return null
        val modelId = UniFFIReflectionSupport.readString(raw, "modelId").trim()
        val providerId = UniFFIReflectionSupport.readNullableString(raw, "providerInstanceId")?.trim()?.takeIf { it.isNotEmpty() }
        if (modelId.isEmpty() && providerId == null) return null
        val effort = UniFFIReflectionSupport.readProperty(raw, "reasoningEffort")
            ?.toString()
            ?.trim()
            ?.lowercase()
            .orEmpty()
        val mode = UniFFIReflectionSupport.readProperty(raw, "interactionMode")
            ?.toString()
            ?.trim()
            ?.lowercase()
            .orEmpty()
        return ComposerSelection(
            modelId = modelId,
            modelLabel = modelId,
            providerInstanceId = providerId,
            mode = mode,
            effort = effort,
        )
    }

    fun normalizeReasoningEffortEnumName(rawEffort: String): String? = when (rawEffort.trim().lowercase()) {
        "low" -> "LOW"
        "medium" -> "MEDIUM"
        "high" -> "HIGH"
        "max", "xhigh" -> "MAX"
        else -> null
    }

    fun normalizeInteractionModeEnumName(rawMode: String): String = when (rawMode.trim().lowercase()) {
        "plan" -> "PLAN"
        "review" -> "REVIEW"
        "steer" -> "STEER"
        else -> "DEFAULT"
    }

    fun buildFfiComposerModelSelection(
        selection: ComposerSelection,
        pkg: String = UniFFINativeClientBridge.PKG,
    ): Any {
        val provider = selection.providerInstanceId?.trim()?.takeIf { it.isNotEmpty() } ?: "default"
        val modelId = selection.modelId.trim()
        val effortEnum = normalizeReasoningEffortEnumName(selection.effort)?.let {
            UniFFIReflectionSupport.enumConstant("$pkg.FfiReasoningEffort", it)
        }
        val modeEnum = UniFFIReflectionSupport.enumConstant(
            "$pkg.FfiComposerInteractionMode",
            normalizeInteractionModeEnumName(selection.mode),
        )
        return UniFFIReflectionSupport.constructRecord(
            UniFFIReflectionSupport.requireClass("$pkg.FfiComposerModelSelection"),
            provider,
            modelId,
            effortEnum,
            modeEnum,
        )
    }

    fun projectComposerDraft(raw: Any): NativeComposerDraftRecord? {
        val key = UniFFIReflectionSupport.readProperty(raw, "key") ?: return null
        val envId = UniFFIReflectionSupport.readString(key, "environmentId").trim()
        val scopeId = UniFFIReflectionSupport.readString(key, "scopeId").trim()
        if (envId.isEmpty() || scopeId.isEmpty()) return null
        val attachmentPaths = (UniFFIReflectionSupport.readProperty(raw, "attachmentPaths") as? List<*>)
            ?.mapNotNull { it?.toString()?.takeIf(String::isNotBlank) }
            .orEmpty()
        return NativeComposerDraftRecord(
            environmentId = envId,
            scopeId = scopeId,
            text = UniFFIReflectionSupport.readString(raw, "text"),
            attachmentPaths = attachmentPaths,
            updatedAtMs = UniFFIReflectionSupport.readLong(raw, "updatedAtMs"),
            modelSelection = projectStickyModelSelection(
                UniFFIReflectionSupport.readProperty(raw, "modelSelection"),
            ),
            replyToMessageId = UniFFIReflectionSupport.readNullableString(raw, "replyToMessageId"),
            editingOutboxEntryId = UniFFIReflectionSupport.readNullableString(raw, "editingOutboxEntryId"),
            editSessionId = UniFFIReflectionSupport.readNullableLong(raw, "editSessionId"),
        )
    }

    fun projectComposerDrafts(rawDrafts: List<*>): List<NativeComposerDraftRecord> =
        rawDrafts.mapNotNull { it?.let(::projectComposerDraft) }

    fun projectPendingThreadDrafts(
        drafts: List<NativeComposerDraftRecord>,
        hostsById: Map<String, HostConnectionSummary>,
    ): List<PendingThreadDraft> = drafts
        .filter { it.text.isNotBlank() || it.attachmentPaths.isNotEmpty() }
        .map { draft ->
            PendingThreadDraft(
                key = HostScopedThreadId.format(draft.environmentId, draft.scopeId),
                title = plainLine(draft.text).ifBlank { "Draft" },
                environmentId = draft.environmentId,
                environmentLabel = hostsById[draft.environmentId]?.name,
                isDraft = true,
            )
        }

    fun projectThreadBaseline(rawScope: Any?): NativeThreadBaselineRecord? {
        if (rawScope == null) return null
        val baseline = UniFFIReflectionSupport.readProperty(rawScope, "baseline") as? ByteArray ?: return null
        val rawDeltas = (UniFFIReflectionSupport.readProperty(rawScope, "deltas") as? List<*>).orEmpty()
        val deltas = rawDeltas.mapNotNull { delta ->
            if (delta == null) return@mapNotNull null
            val payload = UniFFIReflectionSupport.readProperty(delta, "payload") as? ByteArray ?: return@mapNotNull null
            UniFFIReflectionSupport.readLong(delta, "seq") to payload
        }
        return NativeThreadBaselineRecord(
            scope = UniFFIReflectionSupport.readString(rawScope, "scope"),
            baselineSeq = UniFFIReflectionSupport.readLong(rawScope, "baselineSeq"),
            baseline = baseline,
            deltas = deltas,
            cursorSeq = UniFFIReflectionSupport.readLong(rawScope, "cursorSeq"),
            generation = UniFFIReflectionSupport.readLong(rawScope, "generation"),
        )
    }
}
