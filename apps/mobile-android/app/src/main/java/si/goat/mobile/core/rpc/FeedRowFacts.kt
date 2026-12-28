package si.goat.mobile.core.rpc

import java.util.Locale
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.features.threads.detail.ThreadAutoReviewDecision

internal enum class FeedPlanStepStatus { PENDING, RUNNING, COMPLETED }

internal data class FeedPlanStep(val text: String, val status: FeedPlanStepStatus)

internal enum class FeedInnerCallStatus { RUNNING, COMPLETED, FAILED, NEEDS_PERSON, STOPPED }

/** One GOAT call a Code Mode cell made (`CodeRunInnerCall`, crates/goat2-contracts/src/tool_output_meta.rs). */
internal data class FeedInnerCall(
    val name: String,
    val target: String?,
    val status: FeedInnerCallStatus,
    val durationMs: Long?,
    val errorCode: String?,
)

/** [total] is larger than [calls] when the host left some out to fit its size limit. */
internal data class FeedInnerCalls(val calls: List<FeedInnerCall>, val total: Int)

/** A failed workspace preparation. The host holds the queue until it is retried. */
internal data class FeedPreparationFailure(val runId: String?, val canRetry: Boolean, val canSkipSetup: Boolean)

internal enum class FeedRunEnd { FAILED, INTERRUPTED, UNKNOWN }

/** What a provider's own subagent was asked and answered. Its steps come with `get_turn_item`. */
internal data class FeedSubagentFacts(
    val itemId: String,
    val runId: String?,
    val prompt: String,
    val result: String,
)

/** What a turn item says beyond the fields every feed row has. */
internal data class FeedRowFacts(
    val itemId: String,
    val toolLabel: String? = null,
    val planSteps: List<FeedPlanStep> = emptyList(),
    val planExplanation: String? = null,
    val autoReview: ThreadAutoReviewDecision? = null,
    val innerCalls: FeedInnerCalls? = null,
    val preparation: FeedPreparationFailure? = null,
    val runEnd: FeedRunEnd? = null,
    val isRetrying: Boolean = false,
    /** Set on the input of a turn that the end of background work started. */
    val wake: ThreadWakeTrigger? = null,
)

private data class SequencedPlanFacts(
    val seq: Long?,
    val steps: List<FeedPlanStep>,
    val explanation: String?,
)

/** The facts of the items in memory, newest kept, beside [TurnItemRichMetadataStore]. */
internal object FeedRowFactsStore {
    /** Several long threads with their older pages: a row on screen must not lose what it says to an older one that loads. */
    private const val MAX_ITEMS = 4_096
    private val lock = Any()
    private val _revisionFlow = MutableStateFlow(0L)
    val revisionFlow: StateFlow<Long> = _revisionFlow.asStateFlow()
    private val byItemId = LinkedHashMap<String, FeedRowFacts>()
    private val planByItemId = LinkedHashMap<String, SequencedPlanFacts>()
    private val autoReviewByItemId = LinkedHashMap<String, ThreadAutoReviewDecision>()
    private val subagentById = LinkedHashMap<String, FeedSubagentFacts>()

    fun record(facts: FeedRowFacts) = synchronized(lock) {
        // Most items say nothing extra, and they take no place; replacing with empty clears prior state (e.g., retry recovery).
        if (facts == FeedRowFacts(facts.itemId)) {
            if (byItemId.remove(facts.itemId) != null) _revisionFlow.value += 1L
        } else {
            put(byItemId, facts.itemId, facts)
        }
    }

    fun recordAutoReview(itemId: String, decision: ThreadAutoReviewDecision) = synchronized(lock) {
        put(autoReviewByItemId, itemId, decision)
    }

    fun recordPlanSteps(itemId: String, steps: List<FeedPlanStep>, explanation: String?, seq: Long?) = synchronized(lock) {
        if (steps.isEmpty()) return@synchronized
        val prev = planByItemId[itemId]
        if (prev != null && prev.seq != null && seq != null && seq < prev.seq) return@synchronized
        put(planByItemId, itemId, SequencedPlanFacts(seq = seq ?: prev?.seq, steps = steps, explanation = explanation ?: prev?.explanation))
    }

    fun recordSubagent(subagentId: String, facts: FeedSubagentFacts) = synchronized(lock) { put(subagentById, subagentId, facts) }

    fun of(rowId: String): FeedRowFacts? = synchronized(lock) {
        val canonical = itemIdOf(rowId)
        val base = byItemId[rowId] ?: byItemId[canonical]
        val plan = planByItemId[rowId] ?: planByItemId[canonical]
        val autoReview = autoReviewByItemId[rowId] ?: autoReviewByItemId[canonical]
        if (base == null && plan == null && autoReview == null) return@synchronized null
        val resolved = base ?: FeedRowFacts(canonical)
        resolved.copy(
            planSteps = if (plan != null) plan.steps else resolved.planSteps,
            planExplanation = plan?.explanation ?: resolved.planExplanation,
            autoReview = autoReview ?: resolved.autoReview,
        )
    }

    fun subagent(subagentId: String): FeedSubagentFacts? = synchronized(lock) { subagentById[subagentId] }

    fun clearForTests() = synchronized(lock) {
        byItemId.clear()
        planByItemId.clear()
        autoReviewByItemId.clear()
        subagentById.clear()
        _revisionFlow.value += 1L
    }

    private fun itemIdOf(rowId: String): String =
        rowId.removePrefix("error:").removePrefix("work-row:").removeSuffix(":tool").removeSuffix(":diff")

    private fun <V> put(map: LinkedHashMap<String, V>, key: String, value: V) {
        val isNew = map.remove(key) != value
        map[key] = value
        while (map.size > MAX_ITEMS) map.remove(map.keys.first())
        if (isNew) _revisionFlow.value += 1L
    }
}

/** Reads [FeedRowFacts] out of turn items. */
internal object FeedRowFactsParser {
    private const val MAX_TARGET_CHARS = 80
    private val PULL_REQUEST_URL = Regex("""/(?:pull|pulls|issues|merge_requests)/(\d+)(?:\D|$)""")
    private val LONG_ID = Regex("""\b([A-Za-z]{1,12}[_-])?([0-9a-f]{8})[0-9a-f-]{8,}\b""", RegexOption.IGNORE_CASE)
    private val CUT_FIELD = Regex(""""(query|title|name|branch|path|threadId|taskId|id)":"((?:[^"\\]|\\.)+)"""")
    private val NUMBER_KEYS = listOf("number", "prNumber", "pr", "pullRequestNumber", "issue", "issueNumber")
    private val URL_KEYS = listOf("url", "prUrl", "pullRequestUrl", "htmlUrl", "issueUrl")
    private val TEXT_KEYS = listOf(
        "title", "name", "label", "branch", "path", "file", "filePath", "command", "cwd", "threadId", "taskId", "projectId", "id",
    )

    fun planSteps(steps: JSONArray?): List<FeedPlanStep> = objects(steps).mapNotNull { step ->
        val text = step.optNonNullString("text").ifBlank { step.optNonNullString("step") }.trim()
        val status = when (step.optNonNullString("status").trim().lowercase(Locale.ROOT)) {
            "completed", "done" -> FeedPlanStepStatus.COMPLETED
            "running", "in_progress", "inprogress" -> FeedPlanStepStatus.RUNNING
            else -> FeedPlanStepStatus.PENDING
        }
        if (text.isEmpty()) null else FeedPlanStep(text, status)
    }

    fun innerCalls(outputMeta: JSONObject?): FeedInnerCalls? {
        val calls = objects(outputMeta?.optJSONArray("innerCalls")).mapNotNull { call ->
            val path = call.optNonNullString("path").trim().ifEmpty { return@mapNotNull null }
            FeedInnerCall(
                name = GoatToolNames.nameOfTarget(path),
                target = target(call.optNonNullString("argsSummary")) ?: call.optNonNullString("summary").trim().ifEmpty { null }?.let(::short),
                status = when (call.optNonNullString("status").trim().lowercase(Locale.ROOT)) {
                    "running", "in_progress", "inprogress", "pending" -> FeedInnerCallStatus.RUNNING
                    "needs_human", "needshuman", "waiting" -> FeedInnerCallStatus.NEEDS_PERSON
                    "stopped", "aborted", "cancelled", "canceled" -> FeedInnerCallStatus.STOPPED
                    "failed", "error", "denied" -> FeedInnerCallStatus.FAILED
                    else -> FeedInnerCallStatus.COMPLETED
                },
                durationMs = call.optDouble("durationMs", -1.0).takeIf { it >= 0.0 }?.toLong(),
                errorCode = call.optNonNullString("errorCode").trim().ifEmpty { null },
            )
        }
        if (calls.isEmpty()) return null
        return FeedInnerCalls(calls, maxOf(calls.size, outputMeta?.optInt("innerCallsTotal", 0) ?: 0))
    }

    /** What a call was about, from its arguments: "#4848", a quoted query, a title or a short id. */
    private fun target(argsSummary: String): String? {
        val text = argsSummary.trim().ifEmpty { return null }
        // The host cuts the arguments at 160 characters, and then they are no JSON any more.
        val args = runCatching { JSONObject(text) }.getOrNull() ?: return targetOfCutArguments(text)
        URL_KEYS.firstNotNullOfOrNull { PULL_REQUEST_URL.find(args.optNonNullString(it)) }?.let { return "#${it.groupValues[1]}" }
        NUMBER_KEYS.firstNotNullOfOrNull { args.optNonNullString(it).trim().toLongOrNull()?.takeIf { n -> n > 0 } }?.let { return "#$it" }
        listOf("query", "q", "pattern", "search").firstNotNullOfOrNull { args.optNonNullString(it).trim().ifEmpty { null } }
            ?.let { return "\u201C${short(it)}\u201D" }
        return TEXT_KEYS.firstNotNullOfOrNull { args.optNonNullString(it).trim().ifEmpty { null } }?.let(::short)
    }

    private fun targetOfCutArguments(text: String): String? {
        PULL_REQUEST_URL.find(text)?.let { return "#${it.groupValues[1]}" }
        val (key, value) = CUT_FIELD.find(text)?.destructured ?: return null
        return if (key == "query") "\u201C${short(value)}\u201D" else short(value)
    }

    private fun short(text: String): String {
        val line = text.lineSequence().first().trim().replace(LONG_ID) { "${it.groupValues[1]}${it.groupValues[2]}\u2026" }
        return if (line.length > MAX_TARGET_CHARS) line.take(MAX_TARGET_CHARS - 1).trimEnd() + "\u2026" else line
    }

    /**
     * RN `thread-work-log.tsx:1098-1107`: Retry unless the input itself was invalid, and "Continue without setup" only for a
     * setup script that waits for a person's approval. The host refuses it for everything else (`actor/preparation.rs:587-607`).
     */
    fun preparation(item: JSONObject, runId: String?): FeedPreparationFailure {
        val run = runId ?: item.optNonNullString("runId").trim().ifEmpty { null }
        val canRetry = item.optBoolean("canRetry", true)
        val waitsForApproval = item.optNonNullString("reason").trim() == "setup_script" && item.optJSONObject("setupScriptApproval") != null
        return FeedPreparationFailure(run, canRetry, canSkipSetup = canRetry && waitsForApproval && run != null)
    }

    private fun objects(array: JSONArray?): List<JSONObject> =
        if (array == null) emptyList() else (0 until array.length()).mapNotNull(array::optJSONObject)
}

/** The words for a provider error that was retried (web and React Native `providerErrorPresentation`). */
internal data class ProviderRetryWording(val label: String, val detail: String, val isRunning: Boolean) {
    companion object {
        fun of(item: JSONObject, message: String, isUsageLimit: Boolean): ProviderRetryWording? {
            val retry = item.optJSONObject("retry") ?: return null
            val attempt = retry.optInt("attempt", 0)
            val max = retry.optInt("maxAttempts", 0)
            val progress = if (max > 0) "$attempt/$max" else "$attempt"
            val retries = if (progress == "1") "1 retry" else "$progress retries"
            val status = item.optNonNullString("status").trim().lowercase(Locale.ROOT)
            val label = when (status) {
                "running", "pending", "in_progress" -> "Retrying provider ($progress)"
                "completed", "succeeded" -> "Provider recovered ($retries)"
                "failed", "error", "" -> "${if (isUsageLimit) "Usage limit reached" else "Provider error"} after $retries"
                else -> "Provider retry stopped ($progress)"
            }
            val isRunning = label.startsWith("Retrying")
            val delayMs = retry.optLong("retryDelayMs", 0L).takeIf { isRunning && it > 0L }
            val wait = when {
                delayMs == null -> ""
                delayMs < 1_000L -> " Retrying in ${delayMs}ms."
                else -> " Retrying in ${String.format(Locale.ROOT, "%.1f", delayMs / 1_000.0).removeSuffix(".0")}s."
            }
            return ProviderRetryWording(label, (message + wait).trim(), isRunning)
        }
    }
}
