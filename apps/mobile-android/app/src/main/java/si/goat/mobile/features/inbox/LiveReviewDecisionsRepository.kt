package si.goat.mobile.features.inbox

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.InboxItemKind
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.settings.SettingsDecisionItem
import si.goat.mobile.features.settings.SettingsDecisionState
import java.text.DateFormat
import java.time.Instant
import java.util.Date
import java.util.Locale
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap

/**
 * Canonical parser for GOAT 2 `decision_list` / `decision.list` RPC payloads
 * (`packages/contracts/src/decisions.ts:9-76`).
 */
internal object DecisionHistoryParser {
    const val METHOD_DECISION_LIST = "decision_list"

    fun buildListParams(status: String?, limit: Int = 100): JSONObject = JSONObject().apply {
        put("limit", limit.coerceIn(1, 200))
        status?.trim()?.takeIf { it.isNotEmpty() }?.let { put("status", it) }
    }

    fun isUnsupportedDecisionListFailure(failure: CoreValueResult.Failure): Boolean {
        val code = failure.errorCode?.trim()?.lowercase(Locale.US).orEmpty()
        if (code in setOf("bad_frame", "invalid_frame", "unsupported", "method_not_found", "-32601", "unknown_frame", "not_available")) {
            return true
        }
        val msg = failure.message.lowercase(Locale.US)
        return msg.contains("bad_frame") ||
            msg.contains("unknown variant") ||
            msg.contains("unsupported") ||
            msg.contains("unknown frame") ||
            msg.contains("method not found")
    }

    fun hasCanonicalItemsArray(rawJson: String): Boolean {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return false
        val payload = root.optJSONObject("decisionList")
            ?: root.optJSONObject("decisions")
            ?: root.optJSONObject("value")
            ?: root
        return payload.optJSONArray("items") != null || root.optJSONArray("items") != null
    }

    fun parseHistoryPage(rawJson: String, fallbackEnvironmentId: String): DecisionHistoryPage {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return DecisionHistoryPage(emptyList())
        val payload = root.optJSONObject("decisionList")
            ?: root.optJSONObject("decisions")
            ?: root.optJSONObject("value")
            ?: root
        val itemsArr = payload.optJSONArray("items") ?: root.optJSONArray("items") ?: JSONArray()
        val items = InboxFleetFanInDedup.deduplicateDecisionRecords(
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

    fun parseSettingsItems(
        rawJson: String,
        fallbackEnvironmentId: String,
        hostLabelFallback: String? = null,
    ): List<SettingsDecisionItem> = parseHistoryPage(rawJson, fallbackEnvironmentId).items.map { rec ->
        val resolvedAnswer = rec.answer?.takeIf { it.isNotBlank() }?.let { ans ->
            rec.options.firstOrNull { it.id == ans }?.label ?: ans
        }
        val expiresLabel = rec.expiresAtMs?.let { ms ->
            DateFormat.getDateTimeInstance(DateFormat.MEDIUM, DateFormat.SHORT).format(Date(ms))
        }
        SettingsDecisionItem(
            id = rec.id,
            title = rec.title,
            state = when (rec.status) {
                DecisionStatus.OPEN -> SettingsDecisionState.OPEN
                DecisionStatus.ANSWERED -> SettingsDecisionState.ANSWERED
                DecisionStatus.EXPIRED -> SettingsDecisionState.EXPIRED
                DecisionStatus.WITHDRAWN -> SettingsDecisionState.WITHDRAWN
            },
            roleLabel = rec.requiredProfile,
            answer = resolvedAnswer,
            expiresLabel = expiresLabel,
            context = rec.context,
            environmentId = rec.environmentId ?: fallbackEnvironmentId,
            hostLabel = rec.host ?: hostLabelFallback,
            humanRequired = rec.humanRequired,
            answeredBy = rec.answeredByLabel ?: rec.answeredBy,
        )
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
 * Live [ReviewDecisionsRepository] wired into [DecisionHistoryScreen].
 *
 * Queries canonical `decision_list` when supported by the host; on GOAT 2 hosts whose WS
 * `ClientFrame` does not expose `decision_list` (`bad_frame` / `unsupported`), latches the
 * unsupported state per environment and projects real open + closed decisions from the host's
 * live `subscribe_inbox` / `settingsSuite` snapshot (matching RN `decisionMethod.ts:477-513`).
 */
internal class LiveReviewDecisionsRepository(
    private val coreClient: GoatCoreClient?,
    private val rpc: LiveViewHostRpc? = coreClient as? LiveViewHostRpc,
) : ReviewDecisionsRepository {
    private val unsupportedRpcEnvs = ConcurrentHashMap.newKeySet<String>()
    private val seenDecisionsByEnv = ConcurrentHashMap<String, MutableMap<String, DecisionRecord>>()

    override suspend fun loadDecisions(query: DecisionHistoryQuery): Result<DecisionHistoryPage> {
        val envId = query.environmentId
        val liveRpc = rpc
        if (liveRpc != null && envId !in unsupportedRpcEnvs) {
            val params = DecisionHistoryParser.buildListParams(status = query.status, limit = query.limit)
            when (
                val res = liveRpc.performLiveViewRpc(
                    environmentId = envId,
                    method = DecisionHistoryParser.METHOD_DECISION_LIST,
                    params = params,
                    clientRequestId = "crq-${UUID.randomUUID()}",
                )
            ) {
                is CoreValueResult.Success -> {
                    if (DecisionHistoryParser.hasCanonicalItemsArray(res.value)) {
                        return Result.success(DecisionHistoryParser.parseHistoryPage(res.value, envId))
                    }
                    unsupportedRpcEnvs.add(envId)
                }
                is CoreValueResult.Failure -> {
                    if (DecisionHistoryParser.isUnsupportedDecisionListFailure(res)) {
                        unsupportedRpcEnvs.add(envId)
                    } else if (coreClient == null) {
                        return Result.failure(IllegalStateException(res.message))
                    }
                }
            }
        }
        return projectFromClientSnapshot(query)
    }

    private fun projectFromClientSnapshot(query: DecisionHistoryQuery): Result<DecisionHistoryPage> {
        val client = coreClient ?: return Result.success(DecisionHistoryPage(emptyList()))
        val ws = client.workspace.value
        val hostLabel = ws.hosts.firstOrNull { it.id == query.environmentId }?.name
        val activeOpen = LinkedHashMap<String, DecisionRecord>()
        val queueItems = InboxFleetFanInDedup.deduplicateQueueItems(
            (client as? InboxQueueClient)?.inboxQueue?.value?.items.orEmpty(),
        )
        for (q in queueItems) {
            if (q.environmentId != null && q.environmentId != query.environmentId) continue
            activeOpen[q.id] = DecisionRecord(
                id = q.id,
                environmentId = q.environmentId ?: query.environmentId,
                host = q.fromHost ?: InboxFleetFanInDedup.forwardedRemoteHost(q) ?: q.machineLabel.ifBlank { hostLabel },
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
        for (wsItem in InboxFleetFanInDedup.deduplicateWorkspaceItems(ws.inboxItems)) {
            if (wsItem.kind != InboxItemKind.DECISION && wsItem.kind != InboxItemKind.APPROVAL && wsItem.kind != InboxItemKind.QUESTION) continue
            val parsed = HostScopedThreadId.parse(wsItem.threadId)
            val remote = InboxFleetFanInDedup.decodeRemoteMachineThreadId(parsed.threadId)
            val itemEnv = parsed.environmentId.ifBlank { query.environmentId }
            if (itemEnv != query.environmentId) continue
            activeOpen.putIfAbsent(
                wsItem.id,
                DecisionRecord(
                    id = wsItem.id,
                    environmentId = itemEnv,
                    host = remote?.nodeId ?: wsItem.environmentName.ifBlank { hostLabel },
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
