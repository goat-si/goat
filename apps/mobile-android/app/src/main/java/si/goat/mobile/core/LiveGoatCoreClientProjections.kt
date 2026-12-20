package si.goat.mobile.core

import org.json.JSONArray
import org.json.JSONObject
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.TimeZone

internal data class ParsedThreadPage(
    val items: List<ThreadFeedItem>,
    val maxSeq: Long,
    val runBoundaries: List<ThreadRunBoundary> = emptyList(),
    val sawRunLifecycle: Boolean = false,
    val hasOpenRun: Boolean = false,
    val hasMore: Boolean = false,
    val oldestSeq: Long? = null,
)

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
    ): ThreadFeedItem? =
        LiveGoatCoreClientFeedParser.parseLogLine(obj, index, hostRequestIdByItemId, runStartMsById)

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

    fun parseDecisionItem(
        environmentId: String,
        envName: String,
        obj: JSONObject,
        nowMs: Long,
    ): Pair<InboxItem, InboxResolutionMeta>? {
        val itemId = obj.optString("id", "").trim()
        if (itemId.isEmpty()) return null
        val source = obj.optString("source", "pending_request").lowercase()
        val rawKind = obj.optString("kind", "").lowercase()
        if (rawKind == "usage_limit") return null
        val fromObj = obj.optJSONObject("from")
        val dockObj = obj.optJSONObject("dock")
        val pendingObj = obj.optJSONObject("pending")
        val rawThreadId = pendingObj?.optString("threadId", "").orEmpty().trim()
            .ifEmpty { dockObj?.optString("threadId", "").orEmpty().trim() }
            .ifEmpty { fromObj?.optString("threadId", "").orEmpty().trim() }
        val requestId = pendingObj?.optString("requestId", "").orEmpty().trim()
            .ifEmpty { dockObj?.optString("requestId", "").orEmpty().trim() }
            .ifEmpty { itemId }

        val questionsArr = pendingObj?.optJSONArray("questions")
        val firstQuestion = questionsArr?.optJSONObject(0)
        val firstQuestionId = firstQuestion?.optString("id", "")?.trim()?.takeIf { it.isNotEmpty() }
        val hasApproval = pendingObj?.optJSONObject("approval") != null

        val kind = when {
            rawKind == "approval" || hasApproval -> InboxItemKind.APPROVAL
            rawKind == "question" || firstQuestion != null -> InboxItemKind.QUESTION
            source == "decision" || rawKind == "decision" -> InboxItemKind.DECISION
            else -> InboxItemKind.APPROVAL
        }

        val options = buildList {
            val topOptions = obj.optJSONArray("options")
            if (topOptions != null) {
                for (i in 0 until topOptions.length()) {
                    val o = topOptions.optJSONObject(i) ?: continue
                    val id = o.optString("id", "").trim()
                    val label = o.optString("label", "").trim().ifEmpty { id }
                    if (id.isNotEmpty() || label.isNotEmpty()) add(id.ifEmpty { label } to label)
                }
            }
            if (isEmpty()) {
                val qOpts = firstQuestion?.optJSONArray("options")
                if (qOpts != null) {
                    for (i in 0 until qOpts.length()) {
                        val o = qOpts.optJSONObject(i) ?: continue
                        val value = o.optString("value", "").trim()
                        val label = o.optString("label", "").trim().ifEmpty { value }
                        if (label.isNotEmpty()) add(value.ifEmpty { label } to label)
                    }
                }
            }
        }

        val title = obj.optString("title", "").trim().ifEmpty {
            fromObj?.optString("threadTitle", "").orEmpty().trim().ifEmpty { "Attention needed" }
        }
        val summary = obj.optString("context", "").trim().ifEmpty {
            pendingObj?.optJSONObject("approval")?.optString("prompt", "").orEmpty().trim()
        }.ifEmpty {
            firstQuestion?.optString("question", "").orEmpty().trim()
        }.ifEmpty {
            "Action required on $envName"
        }
        val updatedRaw = obj.optString("updatedAt", "").ifBlank { obj.optString("createdAt", "") }
        val tsMs = parseRfc3339Ms(updatedRaw) ?: nowMs
        val scopedThreadId = if (rawThreadId.isNotEmpty()) {
            HostScopedThreadId.format(environmentId, rawThreadId)
        } else {
            HostScopedThreadId.format(environmentId, itemId)
        }

        val inboxItem = InboxItem(
            id = itemId,
            threadId = scopedThreadId,
            title = title,
            summary = summary,
            environmentName = envName,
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
            firstQuestionId = firstQuestionId,
            options = options,
        )
        return inboxItem to meta
    }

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
}
