package si.goat.mobile.core

import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import org.json.JSONObject
import si.goat.mobile.features.goatbotfull.*
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import java.util.UUID

/**
 * Live [GoatBotFullService] backed by the bot's `sessionThreadId` and `chatTabs` on [LiveGoatCoreClient]:
 * - Loads real conversation history via `read_page` with full scroll-up pagination (`loadOlderHistory`)
 * - Sends text + uploaded attachments via `send_input`
 * - Supports >32 `chatTabs` (`BotProfile.chatTabs` + prepended `sessionThreadId`, zero client cap)
 * - Uses closed-frame `bot_chat_tab { botId, action: { op, threadId? } }` (disabled for relayed bots)
 * - Serializes state updates with [stateMutex] + [tabGeneration] so concurrent tab switches never bleed pages.
 */
internal class LiveGoatBotFullService(
    private val botId: String?,
    private val rosterEnvironmentId: String?,
    private val runtime: LiveGoatCoreClientRuntime,
    private val actions: LiveGoatCoreClientActions,
    private val workspace: kotlinx.coroutines.flow.StateFlow<WorkspaceSnapshot>,
) : GoatBotFullService {

    private val stateMutex = Mutex()
    private var tabGeneration: Long = 0L
    private var activeThreadId: String? = null
    private var oldestSeq: Long? = null
    private var hasMoreHistory: Boolean = false
    private var orderedEntries: List<GoatBotEntry> = emptyList()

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
        val online = runtime.isConnected(envId)
        val isRelayed = runtime.resolveRouteTarget(envId)?.remoteMachine != null
        val openTabs = buildOpenTabs(profile)
        val hasClosedTabs = profile?.chatTabs.orEmpty().any { it.closedAt != null }
        val activeTid = currentThreadIdLocked(profile)
        val activeTabId = openTabs.firstOrNull { it.threadId == activeTid }?.tabId ?: openTabs.firstOrNull()?.tabId
        val models = runtime.frames.usageAndCatalog.availableModels(envId)
        val selectedModel = activeTid?.let {
            runtime.frames.threadModels.current(HostScopedThreadId.format(envId, it))
        } ?: models.firstOrNull()?.let { ComposerSelection(modelId = it.id, modelLabel = it.label) }
        return GoatBotFullSnapshot(
            botName = profile?.entry?.name ?: "GOAT Bot",
            machineName = machineName,
            environmentId = envId,
            isOnline = online,
            entries = orderedEntries,
            routines = emptyList(),
            availableModels = models,
            selectedModel = selectedModel,
            chatTabsSupported = !isRelayed,
            canReopenClosedChat = !isRelayed && hasClosedTabs,
            canFindInChat = true,
            attachmentsSupported = true,
            maxUploadBytes = 50L * 1024L * 1024L,
            computersCount = workspace.value.hosts.size,
            isMember = profile?.entry?.isMain == false,
            hasMoreHistory = hasMoreHistory,
            chatTabs = openTabs,
            activeChatTabId = activeTabId,
        )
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

    override suspend fun loadSnapshot(): M4CResult<GoatBotFullSnapshot> {
        val (envId, machineName, profile) = resolveTarget()
            ?: return M4CResult.Failure(M4CServiceError.RpcFailure("Connect a computer to chat with GOAT Bot."))
        val (threadId, expectedGen) = stateMutex.withLock {
            currentThreadIdLocked(profile) to tabGeneration
        }
        if (!threadId.isNullOrBlank() && runtime.isConnected(envId)) {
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
            ?: return M4CResult.Failure(M4CServiceError.RpcFailure("Bot session is not ready yet."))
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
        val resolvedBotId = botId ?: profile?.entry?.id
            ?: return M4CResult.Failure(M4CServiceError.RpcFailure("Bot profile unavailable."))
        val route = runtime.resolveRouteTarget(envId)
        if (route?.remoteMachine != null) {
            return M4CResult.Failure(M4CServiceError.RpcFailure("Chat tabs are only supported on directly paired computers."))
        }
        val transportEnv = route?.transportEnvironmentId ?: envId
        val action = JSONObject().put("op", op).apply {
            if (!threadId.isNullOrBlank()) put("threadId", threadId)
        }
        val params = JSONObject()
            .put("botId", resolvedBotId)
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

    override suspend fun respondToApproval(requestId: String, optionId: String): M4CResult<GoatBotFullSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("respondToApproval"))

    override suspend fun resolveProposal(proposalId: String, accept: Boolean): M4CResult<GoatBotFullSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("resolveProposal"))

    override suspend fun answerQuestion(messageId: String, optionIndex: Int): M4CResult<GoatBotFullSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("answerQuestion"))

    override suspend fun setRoutineEnabled(routineId: String, enabled: Boolean): M4CResult<GoatBotFullSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("setRoutineEnabled"))

    override suspend fun runRoutineNow(routineId: String): M4CResult<GoatBotFullSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("runRoutineNow"))

    private data class Quad<A, B, C, D>(val first: A, val second: B, val third: C, val fourth: D)

    companion object {
        private const val MAX_SAFE_WIRE_INTEGER: Long = 9_007_199_254_740_991L
        private const val PAGE_LIMIT: Int = 100
    }
}
