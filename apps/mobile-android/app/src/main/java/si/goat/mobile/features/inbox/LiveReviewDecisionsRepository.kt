package si.goat.mobile.features.inbox

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.settings.SettingsDecisionItem
import si.goat.mobile.features.settings.SettingsDecisionState
import java.text.DateFormat
import java.time.Instant
import java.util.Date
import java.util.Locale
import java.util.UUID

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

    fun parseHistoryPage(rawJson: String, fallbackEnvironmentId: String): DecisionHistoryPage {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return DecisionHistoryPage(emptyList())
        val payload = root.optJSONObject("decisionList")
            ?: root.optJSONObject("decisions")
            ?: root.optJSONObject("value")
            ?: root
        val itemsArr = payload.optJSONArray("items") ?: root.optJSONArray("items") ?: JSONArray()
        val items = buildList(itemsArr.length()) {
            for (i in 0 until itemsArr.length()) {
                val obj = itemsArr.optJSONObject(i) ?: continue
                parseRecord(obj, fallbackEnvironmentId)?.let(::add)
            }
        }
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
 * Live [ReviewDecisionsRepository] backed by GOAT 2's canonical `decision_list` host RPC,
 * wiring real open and closed (answered / expired / withdrawn) decisions into [DecisionHistoryScreen].
 */
internal class LiveReviewDecisionsRepository(
    private val rpc: LiveViewHostRpc,
) : ReviewDecisionsRepository {
    override suspend fun loadDecisions(query: DecisionHistoryQuery): Result<DecisionHistoryPage> {
        val params = DecisionHistoryParser.buildListParams(status = query.status, limit = query.limit)
        return when (
            val res = rpc.performLiveViewRpc(
                environmentId = query.environmentId,
                method = DecisionHistoryParser.METHOD_DECISION_LIST,
                params = params,
                clientRequestId = "crq-${UUID.randomUUID()}",
            )
        ) {
            is CoreValueResult.Failure -> Result.failure(IllegalStateException(res.message))
            is CoreValueResult.Success -> Result.success(
                DecisionHistoryParser.parseHistoryPage(res.value, query.environmentId),
            )
        }
    }
}
