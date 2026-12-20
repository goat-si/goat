package si.goat.mobile.core

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.features.goatbotfull.BotRoutineContext
import si.goat.mobile.features.goatbotfull.GoatBotApprovalRequest
import si.goat.mobile.features.goatbotfull.GoatBotDelivery
import si.goat.mobile.features.goatbotfull.GoatBotEntry
import si.goat.mobile.features.goatbotfull.GoatBotFullService
import si.goat.mobile.features.goatbotfull.GoatBotFullSnapshot
import si.goat.mobile.features.goatbotfull.GoatBotHomeWorkLogic
import si.goat.mobile.features.goatbotfull.GoatBotMemoryNote
import si.goat.mobile.features.goatbotfull.GoatBotRoutine
import si.goat.mobile.features.goatbotfull.GoatBotRoutineSchedule
import si.goat.mobile.features.goatbotfull.GoatBotSuggestionId
import si.goat.mobile.features.goatbotfull.GoatBotTaskPeek
import si.goat.mobile.features.goatbotfull.GoatBotTaskSearchResult
import si.goat.mobile.features.goatbotfull.GoatBotWorkSection
import si.goat.mobile.features.goatbotfull.GoatBotWorkTask
import si.goat.mobile.features.goatbotfull.GoatBotDraftAttachment
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.settingssuite.ScheduledTaskUpsertRequest
import java.util.UUID

/**
 * Live [GoatBotFullService] backed by canonical GOAT 2 host RPCs (`bot_chat_tab`, `send_input`,
 * `stop_thread`, `resolve_request`, `resolve_bot_proposal`, `change_thread`, `reset_bot_memory`,
 * `list_bot_notes`, `list_bot_work`, `list_scheduled_tasks`, `create_scheduled_task`,
 * `update_scheduled_task`, `delete_scheduled_task`, `run_scheduled_task`, `search_threads`).
 */
internal class LiveGoatBotFullService(
    private val botId: String?,
    private val rosterEnvironmentId: String?,
    private val runtime: LiveGoatCoreClientRuntime,
    private val settingsService: LiveSettingsSuiteService,
) : GoatBotFullService {

    private val hiddenSuggestions = linkedSetOf<GoatBotSuggestionId>()
    private var lastSnapshot: GoatBotFullSnapshot? = null

    private fun freshCid(): String = "crq-${UUID.randomUUID()}"

    private fun targetEnvId(): String? = rosterEnvironmentId?.takeIf { it.isNotBlank() } ?: runtime.activeEnvironmentId

    private fun resolvedBotId(): String = botId?.takeIf { it.isNotBlank() } ?: "goat-bot"

    private fun sessionThreadId(): String? {
        val envId = targetEnvId()
        val bots = runtime.workspaceFlow.value.bots
        val matched = if (botId.isNullOrBlank()) bots.firstOrNull() else bots.firstOrNull { it.id == botId }
        return matched?.sessionThreadId?.takeIf { it.isNotBlank() }
            ?: runtime.workspaceFlow.value.threads.firstOrNull {
                (envId == null || it.environmentId == envId) && it.botId == resolvedBotId()
            }?.let { HostScopedThreadId.parse(it.id, it.environmentId).threadId }
    }

    private fun CoreValueResult.Failure.toM4c(): M4CResult.Failure =
        M4CResult.Failure(if (isUnavailable) M4CServiceError.Offline(message) else M4CServiceError.ValidationFailed(message))

    override suspend fun loadSnapshot(): M4CResult<GoatBotFullSnapshot> {
        val envId = targetEnvId()
        val ws = runtime.workspaceFlow.value
        val host = ws.hosts.firstOrNull { it.id == envId } ?: ws.hosts.firstOrNull()
        val botSummary = if (botId.isNullOrBlank()) ws.bots.firstOrNull() else ws.bots.firstOrNull { it.id == botId }
        val online = (envId != null && runtime.isConnected(envId)) || host?.isOnline == true
        val notes = mutableListOf<GoatBotMemoryNote>()
        val tasks = mutableListOf<GoatBotWorkTask>()
        val routines = mutableListOf<GoatBotRoutine>()
        if (envId != null && runtime.isConnected(envId)) {
            val notesRes = runtime.performCanonicalRpc(envId, "list_bot_notes", JSONObject().put("botId", resolvedBotId()), freshCid())
            if (notesRes is CoreValueResult.Success) {
                val arr = runCatching { JSONObject(notesRes.value).optJSONArray("notes") }.getOrNull()
                if (arr != null) {
                    for (i in 0 until arr.length()) {
                        val n = arr.optJSONObject(i) ?: continue
                        notes.add(GoatBotMemoryNote(n.optString("id", "note-$i"), n.optString("text"), n.optString("dateLabel", "")))
                    }
                }
            }
            val workRes = runtime.performCanonicalRpc(envId, "list_bot_work", JSONObject().put("botId", resolvedBotId()), freshCid())
            if (workRes is CoreValueResult.Success) {
                val arr = runCatching { JSONObject(workRes.value).optJSONArray("tasks") }.getOrNull()
                if (arr != null) {
                    for (i in 0 until arr.length()) {
                        val t = arr.optJSONObject(i) ?: continue
                        val done = t.optBoolean("done", false)
                        tasks.add(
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
            val schedRes = runtime.performCanonicalRpc(envId, "list_scheduled_tasks", JSONObject(), freshCid())
            if (schedRes is CoreValueResult.Success) {
                val arr = runCatching { JSONObject(schedRes.value).optJSONArray("tasks") }.getOrNull()
                if (arr != null) {
                    for (i in 0 until arr.length()) {
                        val r = arr.optJSONObject(i) ?: continue
                        routines.add(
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
        }
        val entries = sessionThreadId()?.let { rawTid ->
            val key = HostScopedThreadId.format(envId, rawTid)
            runtime.threadFlows[key]?.value?.items?.asReversed()?.map { item ->
                val ts = item.createdAtEpochMs ?: 0L
                if (item.kind == ThreadMessageKind.USER) {
                    GoatBotEntry.User(item.id, item.body, ts, GoatBotDelivery.SENT)
                } else {
                    GoatBotEntry.Bot(item.id, item.body, ts)
                }
            }
        }.orEmpty()
        val snap = GoatBotFullSnapshot(
            botName = botSummary?.name ?: "GOAT Bot",
            machineName = host?.name ?: ws.activeEnvironmentName ?: "Host",
            isOnline = online,
            entries = entries,
            routines = routines,
            isMember = !botId.isNullOrBlank(),
            chatTabsSupported = true,
            memoryNotes = notes,
            availableModels = envId?.let { runtime.frames.usageAndCatalog.availableModels(it) }.orEmpty(),
            environmentId = envId,
            computersCount = ws.hosts.size,
            hiddenSuggestions = hiddenSuggestions.toSet(),
            taskSearchSupported = true,
            workTasks = tasks,
        )
        lastSnapshot = snap
        return M4CResult.Success(snap)
    }

    override suspend fun sendMessage(text: String): M4CResult<GoatBotFullSnapshot> {
        val envId = targetEnvId()
        val rawTid = sessionThreadId()
        val method = if (rawTid != null) LiveGoatCoreClient.METHOD_SEND_INPUT else LiveGoatCoreClient.METHOD_START_THREAD
        val params = if (rawTid != null) {
            JSONObject().put("threadId", rawTid).put("text", text.trim()).put("mode", "steer")
        } else {
            JSONObject().put("kind", "bot").put("botId", resolvedBotId()).put("text", text.trim())
        }
        return when (val res = runtime.performCanonicalRpc(envId, method, params, freshCid())) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> loadSnapshot()
        }
    }

    override suspend fun sendMessageWithAttachments(
        text: String,
        attachments: List<GoatBotDraftAttachment>,
    ): M4CResult<GoatBotFullSnapshot> =
        if (attachments.isEmpty()) {
            sendMessage(text)
        } else {
            M4CResult.Failure(
                M4CServiceError.ValidationFailed("Bot chat attachments are not supported yet; remove attachments to send."),
            )
        }

    override suspend fun uploadAttachments(
        attachments: List<GoatBotDraftAttachment>,
    ): M4CResult<List<GoatBotDraftAttachment>> =
        if (attachments.isEmpty()) {
            M4CResult.Success(emptyList())
        } else {
            M4CResult.Failure(
                M4CServiceError.ValidationFailed("Bot chat attachment upload is not supported on this host yet."),
            )
        }

    override suspend fun resetSession(): M4CResult<GoatBotFullSnapshot> = openNewChat()

    override suspend fun readApproval(requestId: String): M4CResult<GoatBotApprovalRequest?> = M4CResult.Success(null)

    override suspend fun respondToApproval(requestId: String, optionId: String): M4CResult<GoatBotFullSnapshot> {
        val rawTid = sessionThreadId() ?: requestId
        val params = JSONObject().put("threadId", rawTid).put("requestId", requestId).put("outcome", "decided").put("optionId", optionId)
        return when (val res = runtime.performCanonicalRpc(targetEnvId(), LiveGoatCoreClient.METHOD_RESOLVE_REQUEST, params, freshCid())) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> loadSnapshot()
        }
    }

    override suspend fun resolveProposal(proposalId: String, accept: Boolean): M4CResult<GoatBotFullSnapshot> {
        val params = JSONObject().put("proposalId", proposalId).put("accept", accept)
        return when (val res = runtime.performCanonicalRpc(targetEnvId(), "resolve_bot_proposal", params, freshCid())) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> loadSnapshot()
        }
    }

    override suspend fun answerQuestion(messageId: String, optionIndex: Int): M4CResult<GoatBotFullSnapshot> {
        val rawTid = sessionThreadId() ?: messageId
        val params = JSONObject().put("threadId", rawTid).put("requestId", messageId).put("outcome", "answered").put("text", optionIndex.toString())
        return when (val res = runtime.performCanonicalRpc(targetEnvId(), LiveGoatCoreClient.METHOD_RESOLVE_REQUEST, params, freshCid())) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> loadSnapshot()
        }
    }

    override suspend fun setRoutineEnabled(routineId: String, enabled: Boolean): M4CResult<GoatBotFullSnapshot> {
        val envId = targetEnvId() ?: return M4CResult.Failure(M4CServiceError.Offline("No host connected."))
        return when (val res = settingsService.setScheduledTaskEnabled(envId, routineId, enabled)) {
            is M4CResult.Failure -> res
            is M4CResult.Success -> loadSnapshot()
        }
    }

    override suspend fun runRoutineNow(routineId: String): M4CResult<GoatBotFullSnapshot> {
        val envId = targetEnvId() ?: return M4CResult.Failure(M4CServiceError.Offline("No host connected."))
        return when (val res = settingsService.runScheduledTaskNow(envId, routineId)) {
            is M4CResult.Failure -> res
            is M4CResult.Success -> loadSnapshot()
        }
    }

    override suspend fun saveCheckIn(context: BotRoutineContext, request: ScheduledTaskUpsertRequest): M4CResult<GoatBotFullSnapshot> =
        when (val res = settingsService.upsertScheduledTask(context.environmentId, request)) {
            is M4CResult.Failure -> res
            is M4CResult.Success -> loadSnapshot()
        }

    override suspend fun deleteRoutine(context: BotRoutineContext, routineId: String): M4CResult<GoatBotFullSnapshot> =
        when (val res = settingsService.deleteScheduledTask(context.environmentId, routineId)) {
            is M4CResult.Failure -> res
            is M4CResult.Success -> loadSnapshot()
        }

    override suspend fun openNewChat(): M4CResult<GoatBotFullSnapshot> {
        val params = JSONObject().put("botId", resolvedBotId()).put("action", JSONObject().put("op", "open"))
        return when (val res = runtime.performCanonicalRpc(targetEnvId(), "bot_chat_tab", params, freshCid())) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> loadSnapshot()
        }
    }

    override suspend fun reopenClosedChat(): M4CResult<GoatBotFullSnapshot> {
        val params = JSONObject().put("botId", resolvedBotId()).put("action", JSONObject().put("op", "reopen"))
        return when (val res = runtime.performCanonicalRpc(targetEnvId(), "bot_chat_tab", params, freshCid())) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> loadSnapshot()
        }
    }

    override suspend fun resetBotMemory(): M4CResult<GoatBotFullSnapshot> {
        val params = JSONObject().put("botId", resolvedBotId())
        return when (val res = runtime.performCanonicalRpc(targetEnvId(), "reset_bot_memory", params, freshCid())) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> loadSnapshot()
        }
    }

    override suspend fun stopActiveRun(): M4CResult<GoatBotFullSnapshot> {
        val rawTid = sessionThreadId() ?: return loadSnapshot()
        return when (val res = runtime.performCanonicalRpc(targetEnvId(), LiveGoatCoreClient.METHOD_STOP_THREAD, JSONObject().put("threadId", rawTid), freshCid())) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> loadSnapshot()
        }
    }

    override suspend fun createRoutine(prompt: String): M4CResult<GoatBotFullSnapshot> {
        val trimmed = prompt.trim()
        val params = JSONObject().apply {
            put("prompt", trimmed.ifEmpty { "Scheduled check-in" })
            trimmed.take(48).takeIf { it.isNotEmpty() }?.let { put("title", it) }
            put("schedule", JSONObject().put("type", "fixed_time").put("timeOfDay", "09:00"))
        }
        return when (val res = runtime.performCanonicalRpc(targetEnvId(), "create_scheduled_task", params, freshCid())) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> loadSnapshot()
        }
    }

    override suspend fun selectModel(selection: ComposerSelection): M4CResult<GoatBotFullSnapshot> {
        val inst = selection.providerInstanceId?.takeIf { it.isNotBlank() }
            ?: targetEnvId()?.let { runtime.frames.usageAndCatalog.providerInstanceId(it, selection.modelId) }
            ?: ""
        val params = JSONObject().put("botId", resolvedBotId()).put(
            "defaultModelSelection",
            JSONObject()
                .put("instanceId", inst)
                .put("model", selection.modelId),
        )
        return when (val res = runtime.performCanonicalRpc(targetEnvId(), "update_bot", params, freshCid())) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> loadSnapshot()
        }
    }

    override suspend fun searchBotTasks(query: String): M4CResult<GoatBotTaskSearchResult> {
        val current = lastSnapshot ?: (loadSnapshot() as? M4CResult.Success)?.value
        val tasks = current?.workTasks.orEmpty()
        return M4CResult.Success(GoatBotHomeWorkLogic.filterTasks(tasks, query))
    }

    override suspend fun stopFollowingThread(environmentId: String, threadId: String): M4CResult<GoatBotFullSnapshot> =
        M4CResult.Failure(M4CServiceError.ValidationFailed("Stopping followed channel threads is not supported by this host."))

    override suspend fun hideSuggestion(suggestionId: GoatBotSuggestionId): M4CResult<GoatBotFullSnapshot> {
        hiddenSuggestions.add(suggestionId)
        return loadSnapshot()
    }

    override suspend fun loadTaskPeek(taskId: String): M4CResult<GoatBotTaskPeek?> {
        val task = lastSnapshot?.workTasks?.firstOrNull { it.taskId == taskId } ?: return M4CResult.Success(null)
        return M4CResult.Success(GoatBotTaskPeek(taskId = task.taskId, activity = task.activityPreview, threads = task.threads))
    }
}
