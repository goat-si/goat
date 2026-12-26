package si.goat.mobile.features.threads.detail

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.MobileWireFfi
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.PendingApproval
import si.goat.mobile.features.threads.PendingUserInput
import si.goat.mobile.features.threads.RequestResponseCapability
import si.goat.mobile.features.threads.UserInputOption
import si.goat.mobile.features.threads.UserInputQuestion
import si.goat.mobile.features.threads.askText
import si.goat.mobile.features.threads.contextBeside
import si.goat.mobile.features.threads.isAskCut
import si.goat.mobile.features.threads.openedApproval
import si.goat.mobile.features.threads.questionDetails
import si.goat.mobile.features.threads.responseCapability
import java.util.UUID

/** One user input held under a `resend:<runId>` request (`crates/goat2-contracts/src/log.rs:HeldInputs`). */
data class ThreadHeldInputPreview(
    val inputId: String,
    val text: String,
    val mode: String = "followup",
)

/** Open unconfirmed-message resend hold blocking provider switches (`crates/goat2-host-ports/src/core/mod.rs:202`). */
data class ThreadPendingResendRequest(
    val requestId: String,
    val runId: String? = null,
    val summary: String = "",
    val heldInputs: List<ThreadHeldInputPreview> = emptyList(),
    val canRespond: Boolean = true,
)

/** Open requests hydrated from `checkpoint.fold` / `thread_caught_up.fold` + subsequent log events. */
internal data class ThreadFoldProjection(
    val pendingResends: List<ThreadPendingResendRequest> = emptyList(),
    val pendingApprovals: List<PendingApproval> = emptyList(),
    val pendingUserInputs: List<PendingUserInput> = emptyList(),
)

/** Optional client capability for canonical `resolve_request` on `kind == "resend"` holds. */
interface ThreadResendActionsClient {
    suspend fun respondToResend(threadId: String, requestId: String, resend: Boolean): CoreActionResult
}

/**
 * Pure parser and replay projector for `checkpoint.fold.heldInputs`, `checkpoint.fold.openRequests`
 * (`kind == "resend"` plus open runless approvals/questions), `thread_caught_up.fold`, and live
 * `request.opened` / `request.resolved` / `run.finished` transitions.
 */
internal object ThreadHeldInputsParser {

    /** Parses a single `checkpoint.fold` or `thread_caught_up.fold` JSON object. */
    fun parseFold(fold: JSONObject?): ThreadFoldProjection {
        if (fold == null) return ThreadFoldProjection()
        val resendsById = LinkedHashMap<String, ThreadPendingResendRequest>()
        val approvalsById = LinkedHashMap<String, PendingApproval>()
        val questionsById = LinkedHashMap<String, PendingUserInput>()
        hydrateFromFold(fold, resendsById, approvalsById, questionsById)
        return ThreadFoldProjection(
            pendingResends = resendsById.values.toList(),
            pendingApprovals = approvalsById.values.toList(),
            pendingUserInputs = questionsById.values.toList(),
        )
    }

    /**
     * Replays `read_page` log lines chronologically to extract active `pendingResends` as well as
     * any open approvals/questions hydrated from `checkpoint.fold.openRequests` that were not
     * closed by a later `request.resolved`.
     */
    fun parsePageFoldAndResends(lines: JSONArray): ThreadFoldProjection {
        val resendsById = LinkedHashMap<String, ThreadPendingResendRequest>()
        val approvalsById = LinkedHashMap<String, PendingApproval>()
        val questionsById = LinkedHashMap<String, PendingUserInput>()

        var activeRunId: String? = null
        val activeRunInputIds = ArrayList<String>()
        var activeRunReachedEngine = false
        val queuedInputs = ArrayList<ThreadHeldInputPreview>()
        val pendingSteers = ArrayList<ThreadHeldInputPreview>()

        fun takeInput(list: MutableList<ThreadHeldInputPreview>, inputId: String): ThreadHeldInputPreview? {
            val idx = list.indexOfFirst { it.inputId == inputId }
            return if (idx >= 0) list.removeAt(idx) else null
        }

        fun holdForRun(runId: String, items: List<ThreadHeldInputPreview>) {
            if (runId.isBlank()) return
            val reqId = "resend:$runId"
            val existing = resendsById[reqId]
            val mergedInputs = mergeHeldInputs(existing?.heldInputs.orEmpty(), items)
            resendsById[reqId] = ThreadPendingResendRequest(
                requestId = reqId,
                runId = existing?.runId ?: runId,
                summary = existing?.summary.orEmpty(),
                heldInputs = mergedInputs,
                canRespond = existing?.canRespond ?: true,
            )
        }

        for (i in 0 until lines.length()) {
            val obj = lines.optJSONObject(i) ?: continue
            val tag = obj.optNonNull("type").trim().lowercase()
            when (tag) {
                "checkpoint" -> {
                    val fold = obj.optJSONObject("fold") ?: continue
                    resendsById.clear()
                    approvalsById.clear()
                    questionsById.clear()
                    queuedInputs.clear()
                    pendingSteers.clear()
                    activeRunInputIds.clear()
                    activeRunId = fold.optNonNull("activeRunId").trim().ifEmpty { null }
                    fold.optJSONArray("activeRunInputIds")?.let { arr ->
                        for (k in 0 until arr.length()) {
                            arr.optString(k, "").trim().takeIf { it.isNotEmpty() }?.let(activeRunInputIds::add)
                        }
                    }
                    activeRunReachedEngine = fold.optBoolean("activeRunReachedEngine", false)
                    parseHeldInputList(fold.optJSONArray("queuedInputs"), queuedInputs)
                    parseHeldInputList(fold.optJSONArray("pendingSteers"), pendingSteers)
                    hydrateFromFold(fold, resendsById, approvalsById, questionsById)
                }
                "input.accepted" -> {
                    val id = obj.optNonNull("inputId").trim().ifEmpty { obj.optNonNull("id").trim() }
                    if (id.isNotEmpty() && queuedInputs.none { it.inputId == id }) {
                        queuedInputs.add(
                            ThreadHeldInputPreview(
                                inputId = id,
                                text = obj.optNonNull("text"),
                                mode = obj.optNonNull("mode").ifBlank { "followup" },
                            ),
                        )
                    }
                }
                "input.steering" -> {
                    val id = obj.optNonNull("inputId").trim()
                    if (id.isNotEmpty()) takeInput(queuedInputs, id)?.let(pendingSteers::add)
                }
                "input.changed" -> {
                    val id = obj.optNonNull("inputId").trim()
                    if (id.isNotEmpty() && obj.optBoolean("cancelled", false)) {
                        takeInput(queuedInputs, id)
                    }
                }
                "input.cancelled", "input.dropped" -> {
                    val id = obj.optNonNull("inputId").trim().ifEmpty { obj.optNonNull("id").trim() }
                    if (id.isNotEmpty()) takeInput(queuedInputs, id)
                }
                "input.delivered" -> {
                    val id = obj.optNonNull("inputId").trim()
                    val isSteer = obj.optNonNull("as").equals("steer", ignoreCase = true)
                    val outcome = obj.optNonNull("outcome").trim().lowercase()
                    val runId = obj.optNonNull("runId").trim().ifEmpty { null }
                    when (outcome) {
                        "accepted" -> {
                            if (isSteer) takeInput(pendingSteers, id) ?: takeInput(queuedInputs, id)
                            else takeInput(queuedInputs, id)
                            if (!isSteer && runId != null && runId == activeRunId) activeRunReachedEngine = true
                        }
                        "declined" -> {
                            activeRunInputIds.remove(id)
                            if (isSteer) takeInput(pendingSteers, id)?.let { queuedInputs.add(0, it) }
                        }
                        "refused" -> {
                            activeRunInputIds.remove(id)
                            takeInput(queuedInputs, id)
                            if (isSteer) takeInput(pendingSteers, id)
                        }
                        else -> {
                            activeRunInputIds.remove(id)
                            val taken = if (isSteer) {
                                takeInput(pendingSteers, id) ?: takeInput(queuedInputs, id)
                            } else {
                                takeInput(queuedInputs, id)
                            }
                            if (taken != null && runId != null) holdForRun(runId, listOf(taken))
                        }
                    }
                }
                "run.started" -> {
                    activeRunId = obj.optNonNull("runId").trim().ifEmpty { null }
                    activeRunInputIds.clear()
                    obj.optJSONArray("inputIds")?.let { arr ->
                        for (k in 0 until arr.length()) {
                            arr.optString(k, "").trim().takeIf { it.isNotEmpty() }?.let(activeRunInputIds::add)
                        }
                    }
                    activeRunReachedEngine = false
                }
                "run.accepted", "item.completed" -> {
                    val rid = obj.optNonNull("runId").trim().ifEmpty { null }
                    if (rid != null && rid == activeRunId) activeRunReachedEngine = true
                }
                "request.opened" -> {
                    val kind = obj.optNonNull("kind").trim().lowercase()
                    val rid = obj.optNonNull("runId").trim().ifEmpty { null }
                    if (kind != "resend" && rid != null && rid == activeRunId) activeRunReachedEngine = true
                    if (kind == "resend") {
                        upsertResendFromRequest(obj, resendsById)
                    }
                }
                "request.resolved" -> {
                    val reqId = obj.optNonNull("requestId").trim()
                    if (reqId.isNotEmpty()) {
                        val removed = resendsById.remove(reqId)
                        approvalsById.remove(reqId)
                        questionsById.remove(reqId)
                        if (removed != null && obj.optNonNull("outcome").equals("resend", ignoreCase = true)) {
                            queuedInputs.addAll(0, removed.heldInputs)
                        }
                    }
                }
                "run.finished" -> {
                    val rid = obj.optNonNull("runId").trim().ifEmpty { null }
                    if (rid != null && rid == activeRunId) {
                        val runInputs = activeRunInputIds.toList()
                        activeRunInputIds.clear()
                        val outcome = obj.optNonNull("outcome").trim().lowercase()
                        val unknownOutcome = outcome != "completed" && outcome != "failed" && outcome != "interrupted"
                        val resendOpen = resendsById.containsKey("resend:$rid")
                        if (activeRunReachedEngine) {
                            runInputs.forEach { takeInput(queuedInputs, it) }
                        } else if (unknownOutcome || resendOpen) {
                            val held = runInputs.mapNotNull { takeInput(queuedInputs, it) }
                            if (held.isNotEmpty() || resendOpen) holdForRun(rid, held)
                        }
                        if (pendingSteers.isNotEmpty()) {
                            val steers = pendingSteers.toList()
                            pendingSteers.clear()
                            holdForRun(rid, steers)
                        }
                        activeRunId = null
                        activeRunReachedEngine = false
                    }
                }
            }
        }

        return ThreadFoldProjection(
            pendingResends = resendsById.values.toList(),
            pendingApprovals = approvalsById.values.toList(),
            pendingUserInputs = questionsById.values.toList(),
        )
    }

    /** Applies live `thread_event` / `thread_event_batch` lines onto pending resend, approval, and question holds. */
    fun applyLiveFoldLines(
        existingResends: List<ThreadPendingResendRequest>,
        existingApprovals: List<PendingApproval>,
        existingUserInputs: List<PendingUserInput>,
        lines: List<JSONObject>,
        replace: Boolean,
    ): ThreadFoldProjection {
        val resendsById = LinkedHashMap<String, ThreadPendingResendRequest>()
        val approvalsById = LinkedHashMap<String, PendingApproval>()
        val questionsById = LinkedHashMap<String, PendingUserInput>()
        if (!replace) {
            existingResends.forEach { resendsById[it.requestId] = it }
            existingApprovals.forEach { approvalsById[it.requestId] = it }
            existingUserInputs.forEach { questionsById[it.requestId] = it }
        }
        for (line in lines) {
            when (line.optNonNull("type").trim().lowercase()) {
                "checkpoint" -> {
                    val fold = line.optJSONObject("fold") ?: continue
                    resendsById.clear()
                    approvalsById.clear()
                    questionsById.clear()
                    hydrateFromFold(fold, resendsById, approvalsById, questionsById)
                }
                "request.opened" -> {
                    if (line.optNonNull("kind").trim().equals("resend", ignoreCase = true)) {
                        upsertResendFromRequest(line, resendsById)
                    }
                }
                "request.resolved" -> {
                    val reqId = line.optNonNull("requestId").trim()
                    if (reqId.isNotEmpty()) {
                        resendsById.remove(reqId)
                        approvalsById.remove(reqId)
                        questionsById.remove(reqId)
                    }
                }
            }
        }
        return ThreadFoldProjection(
            pendingResends = resendsById.values.toList(),
            pendingApprovals = approvalsById.values.toList(),
            pendingUserInputs = questionsById.values.toList(),
        )
    }

    /** Dispatches canonical `resolve_request` (`outcome = "resend"` or `"dropped"`) with remote machine routing. */
    suspend fun resolveResendRequestRpc(
        coreClient: GoatCoreClient,
        threadId: String,
        requestId: String,
        resend: Boolean,
    ): CoreActionResult {
        val cleanReqId = requestId.trim()
        if (cleanReqId.isEmpty()) return CoreActionResult.Rejected("Missing resend request ID.")
        if (coreClient is ThreadResendActionsClient) {
            val res = coreClient.respondToResend(threadId, cleanReqId, resend)
            return normalizeAlreadyClosed(res)
        }
        val rpc = coreClient as? LiveViewHostRpc
            ?: return CoreActionResult.Unavailable("This action requires a connected host.")
        val (targetEnv, rawThreadId) = parseThreadTarget(threadId)
        val (transportEnv, machineRef) = ThreadRequestWireParser.resolveFleetTransportAndMachine(
            coreClient,
            targetEnv.ifBlank { null },
        )
        val params = JSONObject()
            .put("threadId", rawThreadId)
            .put("requestId", cleanReqId)
            .put("outcome", if (resend) "resend" else "dropped")
            .apply { machineRef?.let { put("machine", it) } }
        return when (
            val res = rpc.performLiveViewRpc(
                transportEnv,
                LiveGoatCoreClient.METHOD_RESOLVE_REQUEST,
                params,
                "crq-${UUID.randomUUID()}",
            )
        ) {
            is CoreValueResult.Success -> CoreActionResult.Accepted
            is CoreValueResult.Failure -> {
                if (isRequestNotFoundMessage(res.message)) {
                    CoreActionResult.Accepted
                } else if (res.isUnavailable) {
                    CoreActionResult.Unavailable(res.message)
                } else {
                    CoreActionResult.Rejected(res.message)
                }
            }
        }
    }

    /** True when a switch error/feedback banner refers to an unconfirmed message / resend blocker. */
    fun isResendSwitchBlockerMessage(message: String?): Boolean {
        val text = message?.trim()?.lowercase() ?: return false
        return text.contains("unconfirmed message") ||
            text.contains("resend or drop") ||
            text.contains("before switching providers") ||
            text.contains("확인되지 않은 메시지")
    }

    private fun hydrateFromFold(
        fold: JSONObject,
        resendsById: LinkedHashMap<String, ThreadPendingResendRequest>,
        approvalsById: LinkedHashMap<String, PendingApproval>,
        questionsById: LinkedHashMap<String, PendingUserInput>,
    ) {
        val rawHeld = fold.optJSONArray("heldInputs")
        if (rawHeld != null) {
            for (i in 0 until rawHeld.length()) {
                val hold = rawHeld.optJSONObject(i) ?: continue
                val reqId = hold.optNonNull("requestId").trim()
                val runId = hold.optNonNull("runId").trim().ifEmpty { null }
                val effectiveId = reqId.ifEmpty { runId?.let { "resend:$it" }.orEmpty() }
                if (effectiveId.isEmpty()) continue
                val inputs = ArrayList<ThreadHeldInputPreview>()
                parseHeldInputList(hold.optJSONArray("inputs"), inputs)
                val existing = resendsById[effectiveId]
                resendsById[effectiveId] = ThreadPendingResendRequest(
                    requestId = effectiveId,
                    runId = runId ?: existing?.runId,
                    summary = existing?.summary.orEmpty(),
                    heldInputs = mergeHeldInputs(existing?.heldInputs.orEmpty(), inputs),
                    canRespond = existing?.canRespond ?: true,
                )
            }
        }

        val openReqs = fold.optJSONArray("openRequests")
        if (openReqs != null) {
            for (i in 0 until openReqs.length()) {
                val req = openReqs.optJSONObject(i) ?: continue
                val reqId = req.optNonNull("requestId").trim()
                if (reqId.isEmpty()) continue
                if (req.optNonNull("origin").trim().equals("agent", ignoreCase = true)) continue
                val kind = req.optNonNull("kind").trim().lowercase()
                CodeCellApprovals.record(reqId, req)
                val nestedItem = req.optJSONObject("item")
                val isInRunWithoutPayload = req.optNonNull("runId").trim().isNotEmpty() &&
                    nestedItem == null &&
                    req.optJSONArray("questions") == null &&
                    req.optJSONArray("options") == null
                when (kind) {
                    "resend" -> upsertResendFromRequest(req, resendsById)
                    "question", "decision" -> {
                        if (isInRunWithoutPayload) continue
                        val details = nestedItem?.questionDetails().orEmpty().ifEmpty { req.questionDetails() }
                        val summary = req.optNonNull("summary")
                        val context = req.optNonNull("context")
                        val asked = askText(summary, context)
                        val fallbackOptions = buildList {
                            val optsArr = req.optJSONArray("options")
                            if (optsArr != null) {
                                for (k in 0 until optsArr.length()) {
                                    val o = optsArr.optJSONObject(k)
                                    val oid = o?.optNonNull("id")?.trim()?.ifEmpty { o.optNonNull("value").trim() }.orEmpty()
                                    val label = o?.optNonNull("label")?.trim()?.ifEmpty { oid }
                                        ?: optsArr.optString(k, "").trim()
                                    if (label.isNotEmpty()) add(UserInputOption(label, oid.ifEmpty { null }))
                                }
                            }
                        }
                        val questions = details.ifEmpty {
                            listOf(
                                UserInputQuestion(
                                    id = reqId,
                                    header = "",
                                    question = asked.ifEmpty { "Input requested" },
                                    options = fallbackOptions,
                                    allowCustomAnswer = true,
                                    isFromSummary = true,
                                ),
                            )
                        }
                        questionsById[reqId] = PendingUserInput(
                            requestId = reqId,
                            questions = questions,
                            dismissible = req.optBoolean("dismissible", false),
                            isDecision = kind == "decision",
                            context = details.takeIf { it.isNotEmpty() }?.let { known -> contextBeside(known.map { it.question }, context) },
                            isTextCut = isAskCut(summary, context, details.isNotEmpty()),
                            responseCapability = if (req.has("responseCapability")) {
                                req.responseCapability()
                            } else {
                                (nestedItem ?: req).responseCapability()
                            },
                        )
                    }
                    "approval", "permission", "" -> {
                        if (isInRunWithoutPayload) continue
                        val providerKind = (nestedItem ?: req).optNonNull("requestKind").trim().lowercase()
                        if (providerKind == "codex-hooks") continue
                        approvalsById[reqId] = req.openedApproval(reqId)
                    }
                }
            }
        }
    }

    private fun upsertResendFromRequest(
        req: JSONObject,
        resendsById: LinkedHashMap<String, ThreadPendingResendRequest>,
    ) {
        val reqId = req.optNonNull("requestId").trim()
        if (reqId.isEmpty()) return
        val runId = req.optNonNull("runId").trim().ifEmpty {
            reqId.takeIf { it.startsWith("resend:") }?.removePrefix("resend:")?.trim()?.ifEmpty { null }
        }
        val summary = req.optNonNull("summary").trim().ifEmpty { req.optNonNull("context").trim() }
        val capability = req.responseCapability()
        val existing = resendsById[reqId]
        val extraInputs = ArrayList<ThreadHeldInputPreview>()
        parseHeldInputList(req.optJSONArray("inputs"), extraInputs)
        resendsById[reqId] = ThreadPendingResendRequest(
            requestId = reqId,
            runId = runId ?: existing?.runId,
            summary = summary.ifEmpty { existing?.summary.orEmpty() },
            heldInputs = mergeHeldInputs(existing?.heldInputs.orEmpty(), extraInputs),
            canRespond = capability == RequestResponseCapability.LIVE,
        )
    }

    private fun parseHeldInputList(arr: JSONArray?, out: MutableList<ThreadHeldInputPreview>) {
        if (arr == null) return
        for (i in 0 until arr.length()) {
            val item = arr.optJSONObject(i) ?: continue
            val id = item.optNonNull("inputId").trim().ifEmpty { item.optNonNull("id").trim() }
            if (id.isEmpty()) continue
            out.add(
                ThreadHeldInputPreview(
                    inputId = id,
                    text = item.optNonNull("text"),
                    mode = item.optNonNull("mode").ifBlank { "followup" },
                ),
            )
        }
    }

    private fun mergeHeldInputs(
        first: List<ThreadHeldInputPreview>,
        second: List<ThreadHeldInputPreview>,
    ): List<ThreadHeldInputPreview> {
        if (second.isEmpty()) return first
        if (first.isEmpty()) return second
        val byId = LinkedHashMap<String, ThreadHeldInputPreview>(first.size + second.size)
        first.forEach { byId[it.inputId] = it }
        second.forEach { byId[it.inputId] = it }
        return byId.values.toList()
    }

    private fun parseThreadTarget(threadId: String): Pair<String, String> {
        val parsed = HostScopedThreadId.parse(threadId)
        val remote = MobileWireFfi.parseRemoteThreadId(parsed.threadId)
            ?: MobileWireFfi.parseRemoteThreadId(threadId)
        return if (remote != null) {
            remote.machineNodeId to remote.rawThreadId
        } else {
            parsed.environmentId to parsed.threadId
        }
    }

    private fun normalizeAlreadyClosed(result: CoreActionResult): CoreActionResult =
        if (result is CoreActionResult.Rejected &&
            (result.reason == REQUEST_NOT_FOUND_REASON || isRequestNotFoundMessage(result.message))
        ) {
            CoreActionResult.Accepted
        } else {
            result
        }

    private fun isRequestNotFoundMessage(message: String): Boolean =
        message.contains("request_not_found", ignoreCase = true) ||
            message.contains("not_found", ignoreCase = true) ||
            message.contains("not found", ignoreCase = true)

    private fun JSONObject.optNonNull(key: String): String =
        if (isNull(key)) "" else optString(key, "")
}
