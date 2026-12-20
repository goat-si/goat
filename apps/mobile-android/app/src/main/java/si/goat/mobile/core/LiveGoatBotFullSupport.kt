package si.goat.mobile.core

import org.json.JSONObject
import si.goat.mobile.features.goatbotfull.GoatBotBotTone
import si.goat.mobile.features.goatbotfull.GoatBotDelivery
import si.goat.mobile.features.goatbotfull.GoatBotEntry
import si.goat.mobile.features.goatbotfull.GoatBotMemoryNote
import si.goat.mobile.features.goatbotfull.GoatBotRoutine
import si.goat.mobile.features.goatbotfull.GoatBotRoutineSchedule
import si.goat.mobile.features.goatbotfull.GoatBotWorkSection
import si.goat.mobile.features.goatbotfull.GoatBotWorkTask

internal data class BotTargetRoute(
    val transportEnvId: String?,
    val targetNodeId: String?,
    val isRemoteHub: Boolean,
    val expectedPoolOwner: PoolOwnerRecord?,
    val hostStatus: HostStatusRecord?,
) {
    val effectiveEnvId: String? get() = targetNodeId ?: transportEnvId
}

internal data class OptimisticBotMessage(
    val clientRequestId: String,
    val serverInputId: String?,
    val text: String,
    val createdAtMs: Long,
)

/**
 * Routing, thread-id normalization, model resolution, and transcript/optimistic-send projection
 * helpers for [LiveGoatBotFullService].
 */
internal object LiveGoatBotFullSupport {

    fun resolveRoute(
        botId: String?,
        rosterEnvironmentId: String?,
        runtime: LiveGoatCoreClientRuntime,
    ): BotTargetRoute {
        val requested = rosterEnvironmentId?.takeIf { it.isNotBlank() } ?: runtime.activeEnvironmentId
        if (requested != null && runtime.isConnected(requested)) {
            val status = runtime.frames.fleetState.hostStatus(requested)
            val poolOwner = status?.poolOwner
            val poolMain = status?.poolMain
            if (botId.isNullOrBlank() && poolOwner != null && poolOwner.nodeId != requested) {
                return BotTargetRoute(
                    transportEnvId = requested,
                    targetNodeId = poolOwner.nodeId,
                    isRemoteHub = true,
                    expectedPoolOwner = poolOwner.takeIf { it.isReady },
                    hostStatus = status,
                )
            }
            if (botId.isNullOrBlank() && poolMain != null && poolMain.nodeId != requested) {
                return BotTargetRoute(
                    transportEnvId = requested,
                    targetNodeId = poolMain.nodeId,
                    isRemoteHub = true,
                    expectedPoolOwner = poolOwner?.takeIf { it.isReady && it.nodeId == poolMain.nodeId },
                    hostStatus = status,
                )
            }
            return BotTargetRoute(
                transportEnvId = requested,
                targetNodeId = requested,
                isRemoteHub = false,
                expectedPoolOwner = poolOwner?.takeIf { it.isReady && it.nodeId == requested },
                hostStatus = status,
            )
        }
        if (requested != null) {
            val relay = runtime.frames.fleetState.findTransportForPoolHub(requested, runtime::isConnected)
            if (relay != null) {
                val (transportEnv, status) = relay
                val poolOwner = status.poolOwner?.takeIf { it.isReady && it.nodeId == requested }
                return BotTargetRoute(
                    transportEnvId = transportEnv,
                    targetNodeId = requested,
                    isRemoteHub = true,
                    expectedPoolOwner = poolOwner,
                    hostStatus = status,
                )
            }
            return BotTargetRoute(
                transportEnvId = requested,
                targetNodeId = requested,
                isRemoteHub = false,
                expectedPoolOwner = null,
                hostStatus = runtime.frames.fleetState.hostStatus(requested),
            )
        }
        val fallbackEnv = runtime.resolveAttachedSocket(null)?.environmentId
        val status = fallbackEnv?.let { runtime.frames.fleetState.hostStatus(it) }
        return BotTargetRoute(
            transportEnvId = fallbackEnv,
            targetNodeId = fallbackEnv,
            isRemoteHub = false,
            expectedPoolOwner = status?.poolOwner?.takeIf { it.isReady && it.nodeId == fallbackEnv },
            hostStatus = status,
        )
    }

    fun stripRawThreadId(raw: String): String {
        val trimmed = raw.trim()
        val unscoped = HostScopedThreadId.parse(trimmed).threadId
        if (unscoped.startsWith("remote:")) {
            val secondColon = unscoped.indexOf(':', startIndex = "remote:".length)
            if (secondColon > 0 && secondColon + 1 < unscoped.length) {
                return unscoped.substring(secondColon + 1)
            }
        }
        return unscoped
    }

    fun JSONObject.withRoute(
        route: BotTargetRoute,
        runtime: LiveGoatCoreClientRuntime,
        includeExpectedPoolOwner: Boolean,
    ): JSONObject {
        if (route.isRemoteHub && !route.targetNodeId.isNullOrBlank()) {
            put("machine", runtime.machineRefJson(route.targetNodeId))
        }
        if (includeExpectedPoolOwner && route.expectedPoolOwner != null) {
            put("expectedPoolOwner", route.expectedPoolOwner.toExpectedPoolOwnerJson())
        }
        return this
    }

    fun resolveSelectedModel(
        scopedKey: String?,
        isPrimarySessionThread: Boolean,
        profile: LiveBotProfile?,
        availableModels: List<ComposerModelOption>,
        runtime: LiveGoatCoreClientRuntime,
        localOverride: ComposerSelection?,
        clearOverride: () -> Unit,
    ): ComposerSelection? {
        val profileModel = parseBotModelSelectionJson(profile?.modelJson)
        if (localOverride != null && profileModel != null &&
            localOverride.modelId == profileModel.modelId &&
            (localOverride.providerInstanceId.isNullOrBlank() || localOverride.providerInstanceId == profileModel.instanceId) &&
            localOverride.effort.equals(profileModel.reasoningEffort, ignoreCase = true)
        ) {
            clearOverride()
        }
        val threadModel = scopedKey?.let { runtime.frames.threadModels.current(it) }
            ?.takeIf { it.modelId.isNotBlank() }
        val profileSelection = profileModel?.let {
            ComposerSelection(
                modelId = it.modelId,
                modelLabel = it.modelId,
                effort = it.reasoningEffort,
                providerInstanceId = it.instanceId,
            )
        }
        val authoritative = if (isPrimarySessionThread) {
            profileSelection ?: threadModel
        } else {
            threadModel ?: profileSelection
        }
        val base = localOverride
            ?: authoritative
            ?: availableModels.firstOrNull()?.let {
                ComposerSelection(
                    modelId = it.id,
                    modelLabel = it.label,
                    effort = it.efforts.firstOrNull().orEmpty(),
                    providerInstanceId = it.providerInstanceId,
                )
            }
            ?: return null
        val matched = availableModels.firstOrNull {
            it.id == base.modelId &&
                (base.providerInstanceId.isNullOrBlank() || it.providerInstanceId == base.providerInstanceId)
        } ?: availableModels.firstOrNull { it.id == base.modelId }
        return base.copy(
            modelLabel = matched?.label?.takeIf { it.isNotBlank() } ?: base.modelLabel.ifBlank { base.modelId },
            providerInstanceId = base.providerInstanceId?.takeIf { it.isNotBlank() } ?: matched?.providerInstanceId,
        )
    }

    fun projectEntries(
        scopedKey: String?,
        rawTid: String?,
        runtime: LiveGoatCoreClientRuntime,
        optimisticMessages: MutableList<OptimisticBotMessage>,
    ): List<GoatBotEntry> {
        val threadSnap = scopedKey?.let { runtime.threadFlows[it]?.value }
        val hostItems = threadSnap?.items?.asReversed().orEmpty()
        val projected = ArrayList<GoatBotEntry>(hostItems.size + 4)
        var lastTs = 0L
        for (item in hostItems) {
            val ts = item.createdAtEpochMs ?: (lastTs + 1L)
            if (ts > lastTs) lastTs = ts
            when (item.kind) {
                ThreadMessageKind.USER -> {
                    val attSuffix = if (item.attachments.isNotEmpty()) {
                        item.attachments.joinToString(", ") { it.name }.let { "[$it]" }
                    } else {
                        ""
                    }
                    val body = when {
                        item.body.isNotBlank() && attSuffix.isNotEmpty() -> "${item.body}\n$attSuffix"
                        item.body.isNotBlank() -> item.body
                        else -> attSuffix
                    }
                    if (body.isNotBlank()) {
                        projected.add(GoatBotEntry.User(item.id, body, ts, GoatBotDelivery.SENT))
                    }
                }
                ThreadMessageKind.ASSISTANT -> {
                    if (item.body.isNotBlank()) {
                        projected.add(GoatBotEntry.Bot(item.id, item.body, ts, tone = GoatBotBotTone.REPLY))
                    }
                }
                ThreadMessageKind.ASK -> {
                    val ask = item.ask
                    val text = ask?.question?.ifBlank { item.body } ?: item.body
                    val options = ask?.options.orEmpty()
                    val answerIndex = ask?.selectedAnswer?.let { selected ->
                        options.indexOfFirst { it.equals(selected, ignoreCase = true) }.takeIf { it >= 0 }
                    }
                    if (text.isNotBlank() || options.isNotEmpty()) {
                        projected.add(
                            GoatBotEntry.Bot(
                                id = item.id,
                                text = text,
                                createdAtMillis = ts,
                                tone = GoatBotBotTone.QUESTION,
                                options = options,
                                answerIndex = answerIndex,
                            ),
                        )
                    }
                }
                ThreadMessageKind.SYSTEM -> {
                    if (item.body.isNotBlank()) {
                        projected.add(GoatBotEntry.Event(item.id, item.body, ts))
                    }
                }
                ThreadMessageKind.TOOL -> {
                    val tool = item.toolCall
                    if (tool != null && tool.isSevereError) {
                        val errText = tool.outputPreview.ifBlank { tool.summary }
                        if (errText.isNotBlank()) {
                            projected.add(GoatBotEntry.Bot(item.id, errText, ts, tone = GoatBotBotTone.FAILURE))
                        }
                    }
                }
                ThreadMessageKind.APPROVAL, ThreadMessageKind.SUBAGENT, ThreadMessageKind.DIFF -> Unit
            }
        }
        val streamingDelta = scopedKey?.let { runtime.streamingDeltaFlows[it]?.value }?.takeIf { it.isNotBlank() }
        if (streamingDelta != null && rawTid != null) {
            projected.add(
                GoatBotEntry.Bot(
                    id = "streaming-$rawTid",
                    text = streamingDelta,
                    createdAtMillis = maxOf(lastTs + 1L, runtime.clockMs()),
                    tone = GoatBotBotTone.REPLY,
                ),
            )
        }
        reconcileOptimisticMessages(projected, optimisticMessages)
        return projected
    }

    fun parseNotes(rawJson: String): List<GoatBotMemoryNote> {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return emptyList()
        val arr = root.optJSONArray("notes") ?: root.optJSONObject("notes")?.optJSONArray("notes") ?: return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val n = arr.optJSONObject(i) ?: continue
                add(
                    GoatBotMemoryNote(
                        id = n.optString("id").ifBlank { "note-${n.optInt("index", i)}" },
                        text = n.optString("text"),
                        dateLabel = n.optString("dateLabel").ifBlank { n.optString("date") },
                    ),
                )
            }
        }
    }

    fun parseWorkTasks(rawJson: String): List<GoatBotWorkTask> {
        val arr = runCatching { JSONObject(rawJson).optJSONArray("tasks") }.getOrNull() ?: return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val t = arr.optJSONObject(i) ?: continue
                val done = t.optBoolean("done", false)
                add(
                    GoatBotWorkTask(
                        taskId = t.optString("taskId").ifBlank { t.optString("id", "work-$i") },
                        title = t.optString("title"),
                        section = if (done) GoatBotWorkSection.FINISHED else GoatBotWorkSection.RUNNING,
                        statusLabel = t.optString("statusLabel", if (done) "Done" else "Running"),
                        lastActivityLabel = t.optString("lastActivityLabel"),
                        done = done,
                    ),
                )
            }
        }
    }

    fun parseRoutines(rawJson: String): List<GoatBotRoutine> {
        val arr = runCatching { JSONObject(rawJson).optJSONArray("tasks") }.getOrNull() ?: return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val r = arr.optJSONObject(i) ?: continue
                add(
                    GoatBotRoutine(
                        id = r.optString("id"),
                        title = r.optString("title"),
                        prompt = r.optString("prompt"),
                        enabled = r.optBoolean("enabled", true),
                        schedule = GoatBotRoutineSchedule.Calendar(emptySet(), 9, 0),
                        nextRunAtMillis = null,
                        lastRunAtMillis = null,
                        lastRunLabel = null,
                        lastFailed = false,
                        lastError = null,
                    ),
                )
            }
        }
    }

    fun parseRemoteBots(rawJson: String): List<LiveBotProfile> {
        val arr = runCatching { JSONObject(rawJson).optJSONArray("bots") }.getOrNull() ?: return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val row = arr.optJSONObject(i) ?: continue
                if (!row.isNull("archivedAt")) continue
                parseLiveBotProfile(row)?.let(::add)
            }
        }
    }

    private fun reconcileOptimisticMessages(
        entries: MutableList<GoatBotEntry>,
        optimisticMessages: MutableList<OptimisticBotMessage>,
    ) {
        synchronized(optimisticMessages) {
            if (optimisticMessages.isEmpty()) return
            val hostUsers = entries.filterIsInstance<GoatBotEntry.User>()
            val matchedHostIndices = HashSet<Int>()
            val iter = optimisticMessages.iterator()
            while (iter.hasNext()) {
                val opt = iter.next()
                var matchedIdx = -1
                for (i in hostUsers.indices) {
                    if (i in matchedHostIndices) continue
                    val user = hostUsers[i]
                    if (user.id == opt.clientRequestId ||
                        (opt.serverInputId != null && user.id == opt.serverInputId) ||
                        user.text.trim() == opt.text.trim()
                    ) {
                        matchedIdx = i
                        break
                    }
                }
                if (matchedIdx >= 0) {
                    matchedHostIndices.add(matchedIdx)
                    iter.remove()
                } else {
                    entries.add(
                        GoatBotEntry.User(
                            id = opt.serverInputId ?: opt.clientRequestId,
                            text = opt.text,
                            createdAtMillis = opt.createdAtMs,
                            delivery = GoatBotDelivery.SENT,
                        ),
                    )
                }
            }
        }
    }
}
