package si.goat.mobile.features.inbox

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.InboxItemKind
import si.goat.mobile.core.rpc.MobileWireFfi
import java.time.Instant
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap

/**
 * Canonical parser for GOAT 2 decision records
 * (`packages/contracts/src/decisions.ts:9-76`).
 */
internal object DecisionHistoryParser {
    fun parseHistoryPage(rawJson: String, fallbackEnvironmentId: String): DecisionHistoryPage {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return DecisionHistoryPage(emptyList())
        val payload = root.optJSONObject("decisionList")
            ?: root.optJSONObject("decisions")
            ?: root.optJSONObject("value")
            ?: root
        val itemsArr = payload.optJSONArray("items") ?: root.optJSONArray("items") ?: JSONArray()
        val items = deduplicateDecisionRecords(
            buildList(itemsArr.length()) {
                for (i in 0 until itemsArr.length()) {
                    val obj = itemsArr.optJSONObject(i) ?: continue
                    parseRecord(obj, fallbackEnvironmentId)?.let(::add)
                }
            },
        )
        val unavailableArr = payload.optJSONArray("unavailableHosts") ?: root.optJSONArray("unavailableHosts")
        val unavailableHosts = buildList {
            if (unavailableArr != null) {
                for (i in 0 until unavailableArr.length()) {
                    val u = unavailableArr.optJSONObject(i) ?: continue
                    val host = u.optCleanString("host")
                    val message = u.optCleanString("message")
                    if (host.isNotEmpty()) add(DecisionUnavailableHost(host, message.ifEmpty { "Unavailable" }))
                }
            }
        }
        val truncated = payload.optBoolean("truncated", root.optBoolean("truncated", false))
        return DecisionHistoryPage(items = items, truncated = truncated, unavailableHosts = unavailableHosts)
    }

    /** Deduplicates [DecisionRecord]s across direct + multi-Hub responses, preserving `from.host`. */
    private fun deduplicateDecisionRecords(records: List<DecisionRecord>): List<DecisionRecord> {
        if (records.size <= 1) return records
        val winners = LinkedHashMap<String, Triple<Int, DecisionRecord, Boolean>>(records.size)
        for ((index, rec) in records.withIndex()) {
            val envId = rec.environmentId?.trim().orEmpty()
            val remoteHost = rec.host?.trim()?.takeIf { it.isNotEmpty() && it != envId }
            val ownerId = remoteHost ?: envId
            val key = "$ownerId\u0000${rec.id}"
            val direct = remoteHost == null
            val existing = winners[key]
            val replace = when {
                existing == null -> true
                direct != existing.third -> direct
                else -> envId < existing.second.environmentId.orEmpty()
            }
            if (replace) {
                val slot = existing?.first ?: index
                winners[key] = Triple(slot, rec, direct)
            }
        }
        return winners.values.sortedBy { it.first }.map { it.second }
    }

    private fun parseRecord(obj: JSONObject, fallbackEnvironmentId: String): DecisionRecord? {
        val id = obj.optCleanString("id")
        if (id.isEmpty()) return null
        val from = obj.optJSONObject("from")
        val envId = from?.optCleanString("environmentId")?.ifEmpty { null }
            ?: obj.optCleanString("environmentId").ifEmpty { null }
            ?: fallbackEnvironmentId
        val host = from?.optCleanString("host")?.ifEmpty { null }
            ?: obj.optCleanString("host").ifEmpty { null }
        val options = parseOptions(obj.optJSONArray("options"))
        val pendingQuestions = parsePendingQuestions(obj.optJSONObject("pending")?.optJSONArray("questions"))
        val status = when (obj.optCleanString("status").lowercase(Locale.US)) {
            "answered" -> DecisionStatus.ANSWERED
            "expired" -> DecisionStatus.EXPIRED
            "withdrawn" -> DecisionStatus.WITHDRAWN
            else -> DecisionStatus.OPEN
        }
        return DecisionRecord(
            id = id,
            environmentId = envId,
            host = host,
            title = obj.optCleanString("title").ifEmpty { "Decision" },
            context = obj.optCleanString("context").ifEmpty { null },
            options = options,
            recommended = obj.optCleanString("recommended").ifEmpty { null },
            requiredProfile = obj.optCleanString("requiredProfile").ifEmpty { "owner" },
            expiresAtMs = parseTimestampMs(obj, "expiresAt", "expiresAtMs"),
            status = status,
            answer = obj.optCleanString("answer").ifEmpty { null },
            answeredBy = obj.optCleanString("answeredBy").ifEmpty { null },
            answeredByLabel = obj.optCleanString("answeredByLabel").ifEmpty { null },
            createdAtMs = parseTimestampMs(obj, "createdAt", "createdAtMs") ?: 0L,
            updatedAtMs = parseTimestampMs(obj, "updatedAt", "updatedAtMs") ?: 0L,
            humanRequired = obj.optBoolean("humanRequired", false),
            pendingQuestions = pendingQuestions,
        )
    }

    private fun parseOptions(arr: JSONArray?): List<DecisionOption> {
        if (arr == null || arr.length() == 0) return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val o = arr.optJSONObject(i) ?: continue
                val id = o.optCleanString("id")
                val label = o.optCleanString("label")
                if (id.isEmpty() || label.isEmpty()) continue
                add(DecisionOption(id = id, label = label, consequence = o.optCleanString("consequence").ifEmpty { null }))
            }
        }
    }

    private fun parsePendingQuestions(arr: JSONArray?): List<DecisionPendingQuestion> {
        if (arr == null || arr.length() == 0) return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val q = arr.optJSONObject(i) ?: continue
                val text = q.optCleanString("question").ifEmpty { q.optCleanString("text") }
                if (text.isEmpty()) continue
                val optsArr = q.optJSONArray("options")
                val opts = buildList {
                    if (optsArr != null) {
                        for (j in 0 until optsArr.length()) {
                            val opt = optsArr.optJSONObject(j) ?: continue
                            val label = opt.optCleanString("label")
                            if (label.isEmpty()) continue
                            add(DecisionQuestionOption(label, opt.optCleanString("description").ifEmpty { null }))
                        }
                    }
                }
                add(DecisionPendingQuestion(text, opts))
            }
        }
    }

    private fun parseTimestampMs(obj: JSONObject, isoKey: String, msKey: String): Long? {
        if (obj.has(msKey) && !obj.isNull(msKey)) {
            val numeric = obj.optLong(msKey, -1L)
            if (numeric > 0L) return numeric
        }
        val raw = obj.optCleanString(isoKey)
        if (raw.isEmpty()) return null
        raw.toLongOrNull()?.takeIf { it > 0L }?.let { return it }
        return runCatching { Instant.parse(raw).toEpochMilli() }.getOrNull()
    }

    private fun JSONObject.optCleanString(key: String): String =
        if (isNull(key)) "" else optString(key, "").trim()
}

/**
 * Live [ReviewDecisionsRepository] of [DecisionHistoryScreen]: the open decisions of the computer's inbox feed, plus the
 * ones this phone saw leave it. A phone cannot ask for decisions. decision_list is no phone frame (ClientFrame in
 * goat2-contracts subscribe.rs), so asking only made every computer, and every one behind a Hub, answer bad_frame.
 */
internal class LiveReviewDecisionsRepository(private val coreClient: GoatCoreClient?) : ReviewDecisionsRepository {
    private val seenDecisionsByEnv = ConcurrentHashMap<String, MutableMap<String, DecisionRecord>>()

    override suspend fun loadDecisions(query: DecisionHistoryQuery): Result<DecisionHistoryPage> = projectFromClientSnapshot(query)

    private fun projectFromClientSnapshot(query: DecisionHistoryQuery): Result<DecisionHistoryPage> {
        val client = coreClient ?: return Result.success(DecisionHistoryPage(emptyList()))
        val ws = client.workspace.value
        val hostLabel = ws.hosts.firstOrNull { it.id == query.environmentId }?.name
        val activeOpen = LinkedHashMap<String, DecisionRecord>()
        for (q in (client as? InboxQueueClient)?.inboxQueue?.value?.items.orEmpty()) {
            if (q.environmentId != null && q.environmentId != query.environmentId) continue
            activeOpen[q.id] = DecisionRecord(
                id = q.id,
                environmentId = q.environmentId ?: query.environmentId,
                host = q.machineLabel.ifBlank { hostLabel },
                title = q.title,
                context = q.detail,
                options = q.decisionOptions.map { DecisionOption(it.id, it.label, it.consequence) },
                recommended = q.decisionRecommended,
                requiredProfile = "owner",
                expiresAtMs = null,
                status = DecisionStatus.OPEN,
                answer = null,
                answeredBy = null,
                createdAtMs = 0L,
                updatedAtMs = 0L,
                humanRequired = !q.routedToAgent,
                pendingQuestions = q.questions.map { pq ->
                    DecisionPendingQuestion(pq.text, pq.options.map { DecisionQuestionOption(it.label, it.description) })
                },
            )
        }
        for (wsItem in ws.inboxItems) {
            if (wsItem.kind != InboxItemKind.DECISION && wsItem.kind != InboxItemKind.APPROVAL && wsItem.kind != InboxItemKind.QUESTION) continue
            val parsed = HostScopedThreadId.parse(wsItem.threadId)
            val remote = MobileWireFfi.parseRemoteThreadId(parsed.threadId)
            val itemEnv = parsed.environmentId.ifBlank { query.environmentId }
            if (itemEnv != query.environmentId) continue
            activeOpen.putIfAbsent(
                wsItem.id,
                DecisionRecord(
                    id = wsItem.id,
                    environmentId = itemEnv,
                    host = remote?.machineNodeId ?: wsItem.environmentName.ifBlank { hostLabel },
                    title = wsItem.title,
                    context = wsItem.summary.takeIf { it.isNotBlank() },
                    options = emptyList(),
                    recommended = null,
                    requiredProfile = "owner",
                    expiresAtMs = null,
                    status = DecisionStatus.OPEN,
                    answer = null,
                    answeredBy = null,
                    createdAtMs = 0L,
                    updatedAtMs = 0L,
                    humanRequired = wsItem.requiresAction,
                ),
            )
        }
        val seen = seenDecisionsByEnv.computeIfAbsent(query.environmentId) { LinkedHashMap() }
        val merged = synchronized(seen) {
            for ((id, prev) in seen.entries.toList()) {
                if (id !in activeOpen && prev.status == DecisionStatus.OPEN) {
                    seen[id] = prev.copy(status = DecisionStatus.ANSWERED)
                }
            }
            for ((id, openRec) in activeOpen) {
                seen[id] = openRec
            }
            seen.values.toList()
        }
        val filtered = merged.filter { rec ->
            query.status == null || query.status.equals(rec.status.name, ignoreCase = true)
        }
        return Result.success(
            DecisionHistoryPage(
                items = filtered.take(query.limit),
                truncated = filtered.size > query.limit,
            ),
        )
    }
}
