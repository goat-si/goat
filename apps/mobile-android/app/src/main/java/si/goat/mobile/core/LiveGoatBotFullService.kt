package si.goat.mobile.core

import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import org.json.JSONObject
import si.goat.mobile.features.goatbotfull.*
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.settingssuite.ScheduledTaskUpsertRequest
import java.util.UUID

/**
 * Live [GoatBotFullService] combining:
 * - Real `read_page` conversation history + scroll-up pagination (`loadOlderHistory`)
 * - >32 `chatTabs` (`BotProfile.chatTabs` + prepended `sessionThreadId`, zero client cap)
 * - Closed-frame `bot_chat_tab { botId, action: { op, threadId? } }` (disabled for relayed bots)
 * - [stateMutex] + [tabGeneration] isolation so concurrent tab switches never bleed pages
 * - Text + attachment sending via [LiveGoatCoreClientActions.sendMessageWithOptions]
 * - Canonical host RPCs for bot notes, work tasks, routines/check-ins, approvals, proposals,
 *   memory reset, model selection, and task search.
 */
internal class LiveGoatBotFullService(
    private val botId: String?,
    private val rosterEnvironmentId: String?,
    private val runtime: LiveGoatCoreClientRuntime,
    private val actions: LiveGoatCoreClientActions,
    private val workspace: StateFlow<WorkspaceSnapshot>,
    private val settingsService: LiveSettingsSuiteService,
) : GoatBotFullService {

    private val stateMutex = Mutex()
    private val hiddenSuggestions = linkedSetOf<GoatBotSuggestionId>()
    private var tabGeneration: Long = 0L
    private var activeThreadId: String? = null
    private var oldestSeq: Long? = null
    private var hasMoreHistory: Boolean = false
    private var orderedEntries: List<GoatBotEntry> = emptyList()
    private var memoryNotes: List<GoatBotMemoryNote> = emptyList()
    private var workTasks: List<GoatBotWorkTask> = emptyList()
    private var routines: List<GoatBotRoutine> = emptyList()
    private var lastSnapshot: GoatBotFullSnapshot? = null

    private fun freshCid(): String = "crq-${UUID.randomUUID()}"

    private fun targetEnvId(): String? =
        resolveTarget()?.first ?: rosterEnvironmentId?.takeIf { it.isNotBlank() } ?: runtime.activeEnvironmentId

    private fun resolvedBotId(profile: LiveBotProfile? = resolveTarget()?.third): String =
        botId?.takeIf { it.isNotBlank() } ?: profile?.entry?.id ?: "goat-bot"

    private fun CoreValueResult.Failure.toM4c(): M4CResult.Failure =
        M4CResult.Failure(if (isUnavailable) M4CServiceError.Offline(message) else M4CServiceError.ValidationFailed(message))

    private fun resolveTarget(): Triple<String, String, LiveBotProfile?>? {
        val machines = runtime.frames.botRoster.machines.value
        val envId = rosterEnvironmentId?.takeIf { it.isNotBlank() }
            ?: runtime.activeEnvironmentId?.takeIf { it.isNotBlank() }
            ?: workspace.value.hosts.firstOrNull { it.isActive }?.id
            ?: workspace.value.hosts.firstOrNull()?.id
            ?: return null
        val machine = machines[envId]
        val profile = when {
            !botId.isNullOrBlank() -> machine?.profiles?.get(botId)
                ?: machines.values.firstNotNullOfOrNull { it.profiles[botId] }
            else -> machine?.profiles?.values?.firstOrNull { it.entry.isMain }
                ?: machines.values.firstNotNullOfOrNull { m -> m.profiles.values.firstOrNull { it.entry.isMain } }
        }
        val resolvedEnv = if (profile != null && machine?.profiles?.containsKey(profile.entry.id) != true) {
            machines.entries.firstOrNull { it.value.profiles.containsKey(profile.entry.id) }?.key ?: envId
        } else {
            envId
        }
        val machineName = workspace.value.hosts.firstOrNull { it.id == resolvedEnv }?.name
            ?: machine?.label
            ?: resolvedEnv
        return Triple(resolvedEnv, machineName, profile)
    }

    private fun currentThreadIdLocked(profile: LiveBotProfile?): String? =
        activeThreadId?.takeIf { it.isNotBlank() }
            ?: profile?.session?.takeIf { it.isNotBlank() }
            ?: profile?.chatTabs?.firstOrNull { it.closedAt == null }?.threadId
            ?: run {
                val envId = rosterEnvironmentId?.takeIf { it.isNotBlank() } ?: runtime.activeEnvironmentId
                val bots = workspace.value.bots
                val matched = if (botId.isNullOrBlank()) bots.firstOrNull() else bots.firstOrNull { it.id == botId }
                matched?.sessionThreadId?.takeIf { it.isNotBlank() }
                    ?: workspace.value.threads.firstOrNull {
                        (envId == null || it.environmentId == envId) && it.botId == (botId?.takeIf { b -> b.isNotBlank() } ?: "goat-bot")
                    }?.let { HostScopedThreadId.parse(it.id, it.environmentId).threadId }
            }

    /** Mirrors Rust `BotProfile::open_chats()` (`bot.rs:540-550`): `sessionThreadId` first, then open `chatTabs`. */
    private fun buildOpenTabs(profile: LiveBotProfile?): List<GoatBotChatTab> {
        val seen = LinkedHashSet<String>()
        val result = ArrayList<GoatBotChatTab>()
        val session = profile?.session?.takeIf { it.isNotBlank() }
        if (session != null && seen.add(session)) {
            result.add(GoatBotChatTab(tabId = session, title = "Chat 1", threadId = session, closedAt = null))
        }
        profile?.chatTabs.orEmpty().forEach { tab ->
            if (tab.closedAt == null && seen.add(tab.threadId)) {
                result.add(
                    GoatBotChatTab(
                        tabId = tab.tabId,
                        title = tab.title,
                        threadId = tab.threadId,
                        closedAt = null,
                    ),
                )
            }
        }
        return result
    }

    private fun buildSnapshotLocked(
        envId: String,
        machineName: String,
        profile: LiveBotProfile?,
    ): GoatBotFullSnapshot {
        val ws = workspace.value
        val host = ws.hosts.firstOrNull { it.id == envId }
        val online = runtime.isConnected(envId) || host?.isOnline == true
        val isRelayed = runtime.resolveRouteTarget(envId)?.remoteMachine != null
        val openTabs = buildOpenTabs(profile)
        val hasClosedTabs = profile?.chatTabs.orEmpty().any { it.closedAt != null }
        val activeTid = currentThreadIdLocked(profile)
        val activeTabId = openTabs.firstOrNull { it.threadId == activeTid }?.tabId ?: openTabs.firstOrNull()?.tabId
        val models = runtime.frames.usageAndCatalog.availableModels(envId)
        val selectedModel = activeTid?.let {
            runtime.frames.threadModels.current(HostScopedThreadId.format(envId, it))
        } ?: models.firstOrNull()?.let { ComposerSelection(modelId = it.id, modelLabel = it.label) }
        val botSummary = if (botId.isNullOrBlank()) ws.bots.firstOrNull() else ws.bots.firstOrNull { it.id == botId }
        val snap = GoatBotFullSnapshot(
            botName = profile?.entry?.name ?: botSummary?.name ?: "GOAT Bot",
            machineName = machineName,
            environmentId = envId,
            isOnline = online,
            entries = orderedEntries,
            routines = routines,
            memoryNotes = memoryNotes,
            availableModels = models,
            selectedModel = selectedModel,
            chatTabsSupported = !isRelayed,
            canReopenClosedChat = !isRelayed && hasClosedTabs,
            canFindInChat = true,
            attachmentsSupported = true,
            maxUploadBytes = 50L * 1024L * 1024L,
            computersCount = ws.hosts.size,
            isMember = profile?.entry?.isMain == false || (!botId.isNullOrBlank() && profile == null),
            hiddenSuggestions = hiddenSuggestions.toSet(),
            taskSearchSupported = true,
            workTasks = workTasks,
            hasMoreHistory = hasMoreHistory,
            chatTabs = openTabs,
            activeChatTabId = activeTabId,
        )
        lastSnapshot = snap
        return snap
    }

    /** Converts newest-first wire page items into chronological oldest-first [GoatBotEntry] rows. */
    private fun pageEntriesOldestFirst(itemsNewestFirst: List<ThreadFeedItem>): List<GoatBotEntry> =
        itemsNewestFirst.asReversed().mapNotNull { item ->
            val ts = item.createdAtEpochMs ?: 0L
            when (item.kind) {
                ThreadMessageKind.USER -> GoatBotEntry.User(
                    id = item.id,
                    text = item.body,
                    createdAtMillis = ts,
                    delivery = GoatBotDelivery.READ,
                )
                ThreadMessageKind.ASSISTANT -> GoatBotEntry.Bot(
                    id = item.id,
                    text = item.body,
                    createdAtMillis = ts,
                )
                else -> null
            }
        }

    /** Prepends [older] ahead of [existing] without sorting by fallback timestamps, deduplicating by entry ID. */
    private fun prependChronological(older: List<GoatBotEntry>, existing: List<GoatBotEntry>): List<GoatBotEntry> {
        val existingIds = existing.mapTo(HashSet(existing.size)) { it.id }
        val merged = ArrayList<GoatBotEntry>(older.size + existing.size)
        for (entry in older) {
            if (entry.id !in existingIds && existingIds.add(entry.id)) {
                merged.add(entry)
            }
        }
        merged.addAll(existing)
        return merged
    }

    private suspend fun fetchPage(envId: String, threadId: String, before: Long): M4CResult<ParsedThreadPage> {
        val route = runtime.resolveRouteTarget(envId)
        val transportEnv = route?.transportEnvironmentId ?: envId
        val params = JSONObject().apply {
            put("threadId", threadId)
            put("before", before)
            put("limit", PAGE_LIMIT)
            route?.remoteMachine?.let { (nodeId, name) ->
                put("machine", JSONObject().put("nodeId", nodeId).put("name", name))
            }
        }
        return when (val res = runtime.performCanonicalRpc(transportEnv, LiveGoatCoreClient.METHOD_READ_PAGE, params, null)) {
            is CoreValueResult.Failure -> M4CResult.Failure(M4CServiceError.RpcFailure(res.message))
            is CoreValueResult.Success -> M4CResult.Success(LiveGoatCoreClientProjections.parseThreadPage(res.value))
        }
    }

    private suspend fun refreshBotMetadata(envId: String, profile: LiveBotProfile?) {
        val bId = resolvedBotId(profile)
        val notes = mutableListOf<GoatBotMemoryNote>()
        val tasks = mutableListOf<GoatBotWorkTask>()
        val loadedRoutines = mutableListOf<GoatBotRoutine>()

        val notesRes = runtime.performCanonicalRpc(envId, "list_bot_notes", JSONObject().put("botId", bId), freshCid())
        if (notesRes is CoreValueResult.Success) {
            val arr = runCatching { JSONObject(notesRes.value).optJSONArray("notes") }.getOrNull()
            if (arr != null) {
                for (i in 0 until arr.length()) {
                    val n = arr.optJSONObject(i) ?: continue
                    notes.add(GoatBotMemoryNote(n.optString("id", "note-$i"), n.optString("text"), n.optString("dateLabel", "")))
                }
            }
        }
        val workRes = runtime.performCanonicalRpc(envId, "list_bot_work", JSONObject().put("botId", bId), freshCid())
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
                    loadedRoutines.add(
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
        stateMutex.withLock {
            memoryNotes = notes
            workTasks = tasks
            routines = loadedRoutines
        }
    }

    override suspend fun loadSnapshot(): M4CResult<GoatBotFullSnapshot> {
        val (envId, machineName, profile) = resolveTarget()
            ?: return M4CResult.Failure(M4CServiceError.RpcFailure("Connect a computer to chat with GOAT Bot."))
        val (threadId, expectedGen) = stateMutex.withLock {
            currentThreadIdLocked(profile) to tabGeneration
        }
        if (runtime.isConnected(envId)) {
            if (!threadId.isNullOrBlank()) {
                when (val pageRes = fetchPage(envId, threadId, MAX_SAFE_WIRE_INTEGER)) {
                    is M4CResult.Success -> {
                        val fresh = pageEntriesOldestFirst(pageRes.value.items)
                        stateMutex.withLock {
                            if (tabGeneration == expectedGen && currentThreadIdLocked(profile) == threadId) {
                                orderedEntries = fresh
                                oldestSeq = pageRes.value.oldestSeq
                                hasMoreHistory = pageRes.value.hasMore && (oldestSeq ?: 0L) > 1L
                            }
                        }
                    }
                    is M4CResult.Failure -> {
                        val empty = stateMutex.withLock { orderedEntries.isEmpty() }
                        if (empty) return pageRes
                    }
                }
            }
            refreshBotMetadata(envId, profile)
        }
        return stateMutex.withLock {
            M4CResult.Success(buildSnapshotLocked(envId, machineName, profile))
        }
    }

    override suspend fun loadOlderHistory(): M4CResult<GoatBotFullSnapshot> {
        val (envId, machineName, profile) = resolveTarget()
            ?: return M4CResult.Failure(M4CServiceError.RpcFailure("Connect a computer to load earlier messages."))
        val (threadId, requestedBefore, expectedGen, canLoad) = stateMutex.withLock {
            val tid = currentThreadIdLocked(profile)
            val before = oldestSeq
            val ok = hasMoreHistory && !tid.isNullOrBlank() && before != null && before > 1L
            if (!ok) hasMoreHistory = false
            Quad(tid, before, tabGeneration, ok)
        }
        if (!canLoad || threadId.isNullOrBlank() || requestedBefore == null) {
            return stateMutex.withLock { M4CResult.Success(buildSnapshotLocked(envId, machineName, profile)) }
        }
        return when (val pageRes = fetchPage(envId, threadId, requestedBefore)) {
            is M4CResult.Failure -> pageRes
            is M4CResult.Success -> {
                val page = pageRes.value
                val older = pageEntriesOldestFirst(page.items)
                stateMutex.withLock {
                    if (tabGeneration == expectedGen && currentThreadIdLocked(profile) == threadId) {
                        orderedEntries = prependChronological(older, orderedEntries)
                        val nextOldest = page.oldestSeq
                        val advanced = nextOldest != null && nextOldest < requestedBefore
                        if (advanced) oldestSeq = nextOldest
                        hasMoreHistory = page.hasMore && advanced && (nextOldest ?: 0L) > 1L
                    }
                    M4CResult.Success(buildSnapshotLocked(envId, machineName, profile))
                }
            }
        }
    }

    override suspend fun sendMessage(text: String): M4CResult<GoatBotFullSnapshot> =
        sendMessageWithAttachments(text, emptyList())

    override suspend fun uploadAttachments(
        attachments: List<GoatBotDraftAttachment>,
    ): M4CResult<List<GoatBotDraftAttachment>> = M4CResult.Success(attachments)

    override suspend fun sendMessageWithAttachments(
        text: String,
        attachments: List<GoatBotDraftAttachment>,
    ): M4CResult<GoatBotFullSnapshot> {
        val (envId, _, profile) = resolveTarget()
            ?: return M4CResult.Failure(M4CServiceError.RpcFailure("Connect a computer first."))
        val threadId = stateMutex.withLock { currentThreadIdLocked(profile) }
        if (threadId == null) {
            if (attachments.isNotEmpty()) {
                return M4CResult.Failure(M4CServiceError.RpcFailure("Bot session is not ready yet."))
            }
            val params = JSONObject().put("kind", "bot").put("botId", resolvedBotId(profile)).put("text", text.trim())
            return when (val res = runtime.performCanonicalRpc(envId, LiveGoatCoreClient.METHOD_START_THREAD, params, freshCid())) {
                is CoreValueResult.Failure -> res.toM4c()
                is CoreValueResult.Success -> loadSnapshot()
            }
        }
        val mapped = attachments.map {
            ComposerAttachment(
                id = it.id,
                name = it.name,
                kind = if (it.isImage) AttachmentKind.IMAGE else AttachmentKind.FILE,
                sizeLabel = it.sizeLabel,
                uriString = it.uriString,
                mimeType = it.mimeType,
                sizeBytes = it.sizeBytes,
            )
        }
        val scoped = HostScopedThreadId.format(envId, threadId)
        val result = actions.sendMessageWithOptions(scoped, text, ComposerSelection(), mapped)
        if (result is CoreActionResult.Rejected) {
            return M4CResult.Failure(M4CServiceError.RpcFailure(result.message))
        }
        if (result is CoreActionResult.Unavailable) {
            return M4CResult.Failure(M4CServiceError.RpcFailure(result.reason))
        }
        return loadSnapshot()
    }

    override suspend fun openNewChat(): M4CResult<GoatBotFullSnapshot> = runChatTabOp("open", null)

    override suspend fun reopenClosedChat(): M4CResult<GoatBotFullSnapshot> = runChatTabOp("reopen", null)

    override suspend fun selectChatTab(tabId: String, threadId: String): M4CResult<GoatBotFullSnapshot> {
        stateMutex.withLock {
            tabGeneration += 1L
            activeThreadId = threadId
            oldestSeq = null
            hasMoreHistory = false
            orderedEntries = emptyList()
        }
        return loadSnapshot()
    }

    private suspend fun runChatTabOp(op: String, threadId: String?): M4CResult<GoatBotFullSnapshot> {
        val (envId, _, profile) = resolveTarget()
            ?: return M4CResult.Failure(M4CServiceError.RpcFailure("Connect a computer first."))
        val resolvedBot = botId?.takeIf { it.isNotBlank() } ?: profile?.entry?.id ?: "goat-bot"
        val route = runtime.resolveRouteTarget(envId)
        if (route?.remoteMachine != null) {
            return M4CResult.Failure(M4CServiceError.RpcFailure("Chat tabs are only supported on directly paired computers."))
        }
        val transportEnv = route?.transportEnvironmentId ?: envId
        val action = JSONObject().put("op", op).apply {
            if (!threadId.isNullOrBlank()) put("threadId", threadId)
        }
        val params = JSONObject()
            .put("botId", resolvedBot)
            .put("action", action)
        return when (val res = runtime.performCanonicalRpc(transportEnv, "bot_chat_tab", params, UUID.randomUUID().toString())) {
            is CoreValueResult.Failure -> M4CResult.Failure(M4CServiceError.RpcFailure(res.message))
            is CoreValueResult.Success -> {
                val root = runCatching { JSONObject(res.value) }.getOrNull()
                val newThread = root?.string("threadId")
                    ?: root?.optJSONObject("tab")?.string("threadId")
                    ?: root?.optJSONObject("bot")?.string("sessionThreadId")
                if (!newThread.isNullOrBlank()) {
                    stateMutex.withLock {
                        tabGeneration += 1L
                        activeThreadId = newThread
                        oldestSeq = null
                        hasMoreHistory = false
                        orderedEntries = emptyList()
                    }
                }
                loadSnapshot()
            }
        }
    }

    override suspend fun stopActiveRun(): M4CResult<GoatBotFullSnapshot> {
        val (envId, _, profile) = resolveTarget()
            ?: return M4CResult.Failure(M4CServiceError.RpcFailure("Connect a computer first."))
        val threadId = stateMutex.withLock { currentThreadIdLocked(profile) } ?: return loadSnapshot()
        val route = runtime.resolveRouteTarget(envId)
        val transportEnv = route?.transportEnvironmentId ?: envId
        val params = JSONObject().put("threadId", threadId).apply {
            route?.remoteMachine?.let { (nodeId, name) ->
                put("machine", JSONObject().put("nodeId", nodeId).put("name", name))
            }
        }
        runtime.performCanonicalRpc(transportEnv, LiveGoatCoreClient.METHOD_STOP_THREAD, params, UUID.randomUUID().toString())
        return loadSnapshot()
    }

    override suspend fun resetSession(): M4CResult<GoatBotFullSnapshot> = openNewChat()

    override suspend fun readApproval(requestId: String): M4CResult<GoatBotApprovalRequest?> = M4CResult.Success(null)

    override suspend fun respondToApproval(requestId: String, optionId: String): M4CResult<GoatBotFullSnapshot> {
        val profile = resolveTarget()?.third
        val rawTid = stateMutex.withLock { currentThreadIdLocked(profile) } ?: requestId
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
        val profile = resolveTarget()?.third
        val rawTid = stateMutex.withLock { currentThreadIdLocked(profile) } ?: messageId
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

    override suspend fun resetBotMemory(): M4CResult<GoatBotFullSnapshot> {
        val params = JSONObject().put("botId", resolvedBotId())
        return when (val res = runtime.performCanonicalRpc(targetEnvId(), "reset_bot_memory", params, freshCid())) {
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
        stateMutex.withLock { hiddenSuggestions.add(suggestionId) }
        return loadSnapshot()
    }

    override suspend fun loadTaskPeek(taskId: String): M4CResult<GoatBotTaskPeek?> {
        val task = lastSnapshot?.workTasks?.firstOrNull { it.taskId == taskId } ?: return M4CResult.Success(null)
        return M4CResult.Success(GoatBotTaskPeek(taskId = task.taskId, activity = task.activityPreview, threads = task.threads))
    }

    private data class Quad<A, B, C, D>(val first: A, val second: B, val third: C, val fourth: D)

    companion object {
        private const val MAX_SAFE_WIRE_INTEGER: Long = 9_007_199_254_740_991L
        private const val PAGE_LIMIT: Int = 100
    }
}
