package si.goat.mobile.features.bots

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.flow.flatMapLatest
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.merge
import kotlinx.coroutines.flow.update
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.features.bots.LiveGoatBotFullSupport.withRoute
import si.goat.mobile.features.bots.chat.BotRoutineContext
import si.goat.mobile.features.bots.chat.GoatBotApprovalRequest
import si.goat.mobile.features.bots.chat.GoatBotAvailability
import si.goat.mobile.features.bots.chat.GoatBotChatTab
import si.goat.mobile.features.bots.chat.GoatBotDraftAttachment
import si.goat.mobile.features.bots.chat.GoatBotFullService
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.chat.GoatBotHomeWorkLogic
import si.goat.mobile.features.bots.chat.GoatBotMemoryNote
import si.goat.mobile.features.bots.chat.GoatBotPeekActivityItem
import si.goat.mobile.features.bots.chat.GoatBotProactiveDraftChallenge
import si.goat.mobile.features.bots.chat.GoatBotProactiveSourceKind
import si.goat.mobile.features.bots.chat.GoatBotProactiveState
import si.goat.mobile.features.bots.chat.GoatBotProposal
import si.goat.mobile.features.bots.chat.GoatBotRoutine
import si.goat.mobile.features.bots.chat.GoatBotSuggestionId
import si.goat.mobile.features.bots.chat.GoatBotTaskPeek
import si.goat.mobile.features.bots.chat.GoatBotTaskSearchResult
import si.goat.mobile.features.bots.chat.GoatBotUserAttachment
import si.goat.mobile.features.bots.chat.GoatBotWorkTask
import si.goat.mobile.features.bots.chat.sha256HexUtf8
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskUpsertRequest
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.media.LiveAttachmentUpload
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.usage.LiveGoatCoreClientUsageAndCatalog
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.features.settings.LiveSettingsSuiteService

/**
 * Live [GoatBotFullService] backed by canonical GOAT 2 host RPCs for directly-paired hub bots and
 * remote Pool Hub bots (`machine` + `expectedPoolOwner` routing, signed attachment upload,
 * optimistic reconciliation, zero-RPC live thread updates, >32 `chatTabs`, scroll-up `read_page`
 * pagination, proposals, proactive actions, approvals/questions, and Pen-cached custom avatars).
 */
internal class LiveGoatBotFullService(
    private val botId: String?,
    private val rosterEnvironmentId: String?,
    private val runtime: LiveGoatCoreClientRuntime,
    private val settingsService: LiveSettingsSuiteService,
    private val penHttp: LivePenHttp? = null,
    private val avatarCache: LiveBotAvatarCache = LiveBotAvatarCache(),
    private val uploader: ((String) -> LiveAttachmentUpload)? = null,
) : GoatBotFullService {

    private val hiddenSuggestions = ConcurrentHashMap.newKeySet<GoatBotSuggestionId>()
    private val remoteProfilesByKey = ConcurrentHashMap<String, List<LiveBotProfile>>()
    private val subscribedRemoteThreadSockets = ConcurrentHashMap<String, String>()
    private val loadedPageThreadSockets = ConcurrentHashMap<String, String>()
    private val uploadedAttachments = ConcurrentHashMap<String, JSONObject>()
    private val oldestSeqByThread = ConcurrentHashMap<String, Long>()
    private val hasMoreHistoryByThread = ConcurrentHashMap<String, Boolean>()
    private val optimisticMessages = ArrayList<OptimisticBotMessage>()
    private val activeScopedThreadFlow = MutableStateFlow<String?>(null)

    @Volatile private var cachedNotes: List<GoatBotMemoryNote> = emptyList()
    @Volatile private var cachedWorkTasks: List<GoatBotWorkTask> = emptyList()
    @Volatile private var cachedRoutines: List<GoatBotRoutine> = emptyList()
    @Volatile private var cachedProposals: List<GoatBotProposal> = emptyList()
    @Volatile private var cachedProactive: GoatBotProactiveState = GoatBotProactiveState()
    @Volatile private var activeChatTabThreadId: String? = null
    @Volatile private var localModelOverride: ComposerSelection? = null
    @Volatile private var lastSnapshot: GoatBotFullSnapshot? = null

    private fun freshCid(): String = "crq-${UUID.randomUUID()}"

    private fun resolveRoute(): BotTargetRoute =
        LiveGoatBotFullSupport.resolveRoute(botId, rosterEnvironmentId, runtime)

    private fun directProfile(route: BotTargetRoute): LiveBotProfile? {
        val envId = route.transportEnvId ?: return null
        val profiles = runtime.frames.botRoster.machines.value[envId]?.profiles?.values.orEmpty()
        if (profiles.isEmpty()) return null
        return if (botId.isNullOrBlank()) {
            profiles.firstOrNull { it.entry.isMain } ?: profiles.firstOrNull()
        } else {
            profiles.firstOrNull { it.entry.id == botId }
        }
    }

    private fun cachedRemoteProfile(route: BotTargetRoute): LiveBotProfile? {
        val transport = route.transportEnvId ?: return null
        val target = route.targetNodeId ?: return null
        return selectProfile(remoteProfilesByKey["$transport|$target"].orEmpty(), route)
    }

    private suspend fun resolveProfile(route: BotTargetRoute, refreshRemote: Boolean): LiveBotProfile? {
        if (!route.isRemoteHub) return directProfile(route)
        val transport = route.transportEnvId ?: return null
        val target = route.targetNodeId ?: return null
        val cacheKey = "$transport|$target"
        val cached = remoteProfilesByKey[cacheKey]
        // Only issue `list_bots { machine }` when target is the Ready Pool Hub (`P1-16`).
        val isReadyHub = route.expectedPoolOwner?.isReady == true && route.expectedPoolOwner.nodeId == target
        val list = if (!refreshRemote && cached != null) {
            cached
        } else if (isReadyHub) {
            val params = JSONObject().put("machine", runtime.machineRefJson(target))
            val res = runtime.performCanonicalRpc(transport, "list_bots", params, freshCid())
            if (res is CoreValueResult.Success) {
                LiveGoatBotFullSupport.parseRemoteBots(res.value).also { remoteProfilesByKey[cacheKey] = it }
            } else {
                cached.orEmpty()
            }
        } else {
            cached.orEmpty()
        }
        return selectProfile(list, route)
    }

    private fun selectProfile(list: List<LiveBotProfile>, route: BotTargetRoute): LiveBotProfile? {
        if (list.isEmpty()) return null
        return if (botId.isNullOrBlank()) {
            val poolMainId = route.hostStatus?.poolMain?.botId
            list.firstOrNull { it.entry.isMain }
                ?: poolMainId?.let { id -> list.firstOrNull { it.entry.id == id } }
                ?: list.firstOrNull()
        } else {
            list.firstOrNull { it.entry.id == botId }
        }
    }

    private fun resolvedBotId(route: BotTargetRoute, profile: LiveBotProfile?): String =
        profile?.entry?.id?.takeIf { it.isNotBlank() }
            ?: botId?.takeIf { it.isNotBlank() }
            ?: route.hostStatus?.poolMain?.botId?.takeIf { it.isNotBlank() }
            ?: "goat"

    private fun activeRawThreadId(route: BotTargetRoute, profile: LiveBotProfile?): String? {
        activeChatTabThreadId?.takeIf { it.isNotBlank() }?.let { return LiveGoatBotFullSupport.stripRawThreadId(it) }
        profile?.session?.takeIf { it.isNotBlank() }?.let { return LiveGoatBotFullSupport.stripRawThreadId(it) }
        val ws = runtime.workspaceFlow.value
        val matchedBot = if (botId.isNullOrBlank()) {
            ws.bots.firstOrNull { it.isMain && (route.effectiveEnvId == null || it.rosterEnvironmentId == route.effectiveEnvId) }
                ?: ws.bots.firstOrNull { it.isMain }
                ?: ws.bots.firstOrNull()
        } else {
            ws.bots.firstOrNull { it.id == botId && (route.effectiveEnvId == null || it.rosterEnvironmentId == route.effectiveEnvId) }
                ?: ws.bots.firstOrNull { it.id == botId }
        }
        matchedBot?.sessionThreadId?.takeIf { it.isNotBlank() }?.let { return LiveGoatBotFullSupport.stripRawThreadId(it) }
        val botKey = resolvedBotId(route, profile)
        return ws.threads.firstOrNull {
            (route.effectiveEnvId == null || it.environmentId == route.effectiveEnvId) && it.botId == botKey
        }?.let { LiveGoatBotFullSupport.stripRawThreadId(it.id) }
    }

    /** Mirrors Rust `BotProfile::open_chats()` (`bot.rs:540-550`): `sessionThreadId` first, then open `chatTabs`. */
    private fun buildOpenTabs(profile: LiveBotProfile?): List<GoatBotChatTab> {
        val seen = LinkedHashSet<String>()
        val result = ArrayList<GoatBotChatTab>()
        val session = profile?.session?.takeIf { it.isNotBlank() }?.let(LiveGoatBotFullSupport::stripRawThreadId)
        if (session != null && seen.add(session)) {
            result.add(GoatBotChatTab(tabId = session, title = "Chat 1", threadId = session, closedAt = null))
        }
        profile?.chatTabs.orEmpty().forEachIndexed { idx, tab ->
            val tid = LiveGoatBotFullSupport.stripRawThreadId(tab.threadId)
            if (tab.closedAt.isNullOrBlank() && tid.isNotBlank() && seen.add(tid)) {
                result.add(
                    GoatBotChatTab(
                        tabId = tab.tabId.ifBlank { tid },
                        title = tab.title.ifBlank { "Chat ${idx + 2}" },
                        threadId = tid,
                        closedAt = null,
                    ),
                )
            }
        }
        return result
    }

    private fun CoreValueResult.Failure.toM4c(): M4CResult.Failure =
        M4CResult.Failure(if (isUnavailable) M4CServiceError.Offline(message) else M4CServiceError.ValidationFailed(message))

    private suspend fun ensureThreadLoaded(route: BotTargetRoute, rawTid: String, forceReadPage: Boolean) {
        val scopedKey = HostScopedThreadId.format(route.effectiveEnvId, rawTid)
        activeScopedThreadFlow.value = scopedKey
        val transport = route.transportEnvId ?: return
        if (!runtime.isConnected(transport)) return
        val socketId = runtime.resolveAttachedSocket(transport)?.socketId ?: return
        if (!route.isRemoteHub) {
            runtime.ensureThreadSubscribed(HostScopedThreadId(transport, rawTid), loadInitialPage = false)
        } else if (subscribedRemoteThreadSockets.put(scopedKey, socketId) != socketId) {
            val subParams = JSONObject().put("threadId", rawTid).withRoute(route, runtime, includeExpectedPoolOwner = false)
            runtime.subscribeOnHost("bot-thread:$scopedKey", transport, LiveGoatCoreClient.TOPIC_SUBSCRIBE_THREAD, subParams)
        }
        if (forceReadPage || loadedPageThreadSockets.put(scopedKey, socketId) != socketId) {
            if (!fetchReadPageIntoFlow(route, rawTid, scopedKey, before = MAX_SAFE_WIRE_INTEGER, prependOlder = false)) {
                loadedPageThreadSockets.remove(scopedKey, socketId)
            }
        }
    }

    private suspend fun fetchReadPageIntoFlow(
        route: BotTargetRoute,
        rawTid: String,
        scopedKey: String,
        before: Long,
        prependOlder: Boolean,
    ): Boolean {
        val transport = route.transportEnvId ?: return false
        val params = JSONObject()
            .put("threadId", rawTid)
            .put("before", before)
            .put("limit", PAGE_LIMIT)
            .withRoute(route, runtime, includeExpectedPoolOwner = false)
        val res = runtime.performCanonicalRpc(transport, LiveGoatCoreClient.METHOD_READ_PAGE, params, null)
        if (res is CoreValueResult.Success) {
            val page = LiveGoatCoreClientProjections.parseThreadPage(res.value)
            val root = runCatching { JSONObject(res.value) }.getOrNull()
            val lines = root?.optJSONArray("lines") ?: root?.optJSONObject("page")?.optJSONArray("lines")
            if (lines != null && runtime.frames.threadModels.current(scopedKey).modelId.isEmpty()) {
                for (i in 0 until lines.length()) {
                    lines.optJSONObject(i)?.let { runtime.frames.threadModels.line(scopedKey, it) }
                }
            }
            val nextOldest = page.oldestSeq
            if (prependOlder) {
                val advanced = nextOldest != null && nextOldest < before
                if (advanced) oldestSeqByThread[scopedKey] = nextOldest!!
                // Guard against infinite pagination loop when host returns empty items or non-advancing cursor.
                hasMoreHistoryByThread[scopedKey] = page.hasMore && advanced && page.items.isNotEmpty() && (nextOldest ?: 0L) > 1L
            } else {
                if (nextOldest != null) oldestSeqByThread[scopedKey] = nextOldest
                hasMoreHistoryByThread[scopedKey] = page.hasMore && (nextOldest ?: 0L) > 1L
            }
            runtime.threadFlows.getOrPut(scopedKey) {
                MutableStateFlow(runtime.defaultThreadSnapshot(scopedKey))
            }.update { current ->
                val base = current ?: runtime.defaultThreadSnapshot(scopedKey)
                val mergedItems = if (prependOlder) {
                    val existingIds = base.items.mapTo(HashSet(base.items.size)) { it.id }
                    base.items + page.items.filter { it.id !in existingIds && existingIds.add(it.id) }
                } else if (page.items.isNotEmpty() || base.items.isEmpty()) {
                    page.items
                } else {
                    base.items
                }
                base.copy(
                    items = mergedItems,
                    runBoundaries = if (page.runBoundaries.isNotEmpty()) page.runBoundaries else base.runBoundaries,
                    isStreaming = if (!prependOlder && page.sawRunLifecycle) page.hasOpenRun else base.isStreaming,
                    isOffline = !runtime.isConnected(transport),
                )
            }
            return true
        }
        if (prependOlder) {
            hasMoreHistoryByThread[scopedKey] = false
        }
        return false
    }

    private fun resolveAvailableModels(route: BotTargetRoute): List<ComposerModelOption> {
        val catalog = runtime.frames.usageAndCatalog
        return route.targetNodeId?.let { catalog.availableModels(it) }.orEmpty()
            .ifEmpty { route.transportEnvId?.let { catalog.availableModels(it) }.orEmpty() }
    }

    override suspend fun loadSnapshot(): M4CResult<GoatBotFullSnapshot> = loadSnapshotInternal(forceReadPage = false)

    override suspend fun refreshFromLocalState(): M4CResult<GoatBotFullSnapshot> {
        val route = resolveRoute()
        val profile = if (route.isRemoteHub) cachedRemoteProfile(route) else directProfile(route)
        return M4CResult.Success(buildSnapshot(route, profile))
    }

    override suspend fun loadOlderHistory(): M4CResult<GoatBotFullSnapshot> {
        val route = resolveRoute()
        val profile = if (route.isRemoteHub) cachedRemoteProfile(route) else directProfile(route)
        val rawTid = activeRawThreadId(route, profile)
            ?: return M4CResult.Success(buildSnapshot(route, profile))
        val scopedKey = HostScopedThreadId.format(route.effectiveEnvId, rawTid)
        val before = oldestSeqByThread[scopedKey]
        val hasMore = hasMoreHistoryByThread[scopedKey] == true
        if (!hasMore || before == null || before <= 1L) {
            hasMoreHistoryByThread[scopedKey] = false
            return M4CResult.Success(buildSnapshot(route, profile))
        }
        fetchReadPageIntoFlow(route, rawTid, scopedKey, before = before, prependOlder = true)
        return M4CResult.Success(buildSnapshot(route, profile))
    }

    override suspend fun selectChatTab(tabId: String, threadId: String): M4CResult<GoatBotFullSnapshot> {
        val cleanTid = LiveGoatBotFullSupport.stripRawThreadId(threadId)
        if (cleanTid.isNotBlank()) {
            activeChatTabThreadId = cleanTid
            synchronized(optimisticMessages) { optimisticMessages.clear() }
        }
        return loadSnapshotInternal(forceReadPage = true)
    }

    private suspend fun loadSnapshotInternal(forceReadPage: Boolean): M4CResult<GoatBotFullSnapshot> {
        val route = resolveRoute()
        val transport = route.transportEnvId
        val connected = transport != null && runtime.isConnected(transport)
        val profile = resolveProfile(route, refreshRemote = route.isRemoteHub && connected)
        val botKey = resolvedBotId(route, profile)
        val rawTid = activeRawThreadId(route, profile)
        if (rawTid != null) {
            activeScopedThreadFlow.value = HostScopedThreadId.format(route.effectiveEnvId, rawTid)
        }
        if (connected) {
            val activeTransport = transport!!
            coroutineScope {
                val threadDeferred = if (rawTid != null) {
                    async { ensureThreadLoaded(route, rawTid, forceReadPage = forceReadPage) }
                } else {
                    null
                }
                if (route.isRemoteHub) {
                    // Closed-schema metadata RPCs (`list_scheduled_tasks`, `list_bot_notes`, `list_bot_work`,
                    // `list_bot_proposals`) and `subscribe_providers { machine }` (`P0-05` / `P1-16`) are strictly
                    // 1-hop on phones; never send remote `subscribe_providers`!
                    cachedNotes = emptyList()
                    cachedWorkTasks = emptyList()
                    cachedRoutines = emptyList()
                    cachedProposals = emptyList()
                    threadDeferred?.await()
                } else {
                    val notesDeferred = async {
                        runtime.performCanonicalRpc(
                            activeTransport,
                            "list_bot_notes",
                            JSONObject().put("botId", botKey),
                            freshCid(),
                        )
                    }
                    val workDeferred = async {
                        runtime.performCanonicalRpc(
                            activeTransport,
                            "list_bot_work",
                            JSONObject().put("botId", botKey),
                            freshCid(),
                        )
                    }
                    val schedDeferred = async {
                        runtime.performCanonicalRpc(
                            activeTransport,
                            "list_scheduled_tasks",
                            JSONObject(),
                            freshCid(),
                        )
                    }
                    val proposalsDeferred = async {
                        runtime.performCanonicalRpc(
                            activeTransport,
                            "list_bot_proposals",
                            JSONObject(),
                            freshCid(),
                        )
                    }
                    threadDeferred?.await()
                    (notesDeferred.await() as? CoreValueResult.Success)?.let {
                        cachedNotes = LiveGoatBotFullSupport.parseNotes(it.value)
                    }
                    (workDeferred.await() as? CoreValueResult.Success)?.let {
                        cachedWorkTasks = LiveGoatBotFullSupport.parseWorkTasks(it.value, environmentId = route.effectiveEnvId)
                    }
                    (schedDeferred.await() as? CoreValueResult.Success)?.let {
                        cachedRoutines = LiveGoatBotFullSupport.parseRoutines(it.value)
                    }
                    (proposalsDeferred.await() as? CoreValueResult.Success)?.let {
                        cachedProposals = LiveGoatBotFullSupport.parseProposals(it.value)
                    }
                }
            }
        }
        return M4CResult.Success(buildSnapshot(route, profile))
    }

    private fun buildSnapshot(route: BotTargetRoute, profile: LiveBotProfile?): GoatBotFullSnapshot {
        val transport = route.transportEnvId
        val ws = runtime.workspaceFlow.value
        val host = ws.hosts.firstOrNull { it.id == route.effectiveEnvId }
            ?: ws.hosts.firstOrNull { it.id == transport }
            ?: ws.hosts.firstOrNull()
        val connected = transport != null && runtime.isConnected(transport)
        val online = connected || host?.isOnline == true
        val rawTid = activeRawThreadId(route, profile)
        val scopedKey = rawTid?.let { HostScopedThreadId.format(route.effectiveEnvId, it) }
        if (scopedKey != null) activeScopedThreadFlow.value = scopedKey
        val availableModels = resolveAvailableModels(route)
        val primarySessionTid = profile?.session?.takeIf { it.isNotBlank() }?.let(LiveGoatBotFullSupport::stripRawThreadId)
        val isPrimarySessionThread = rawTid == null || primarySessionTid == null || rawTid == primarySessionTid
        val selectedModel = LiveGoatBotFullSupport.resolveSelectedModel(
            scopedKey = scopedKey,
            isPrimarySessionThread = isPrimarySessionThread,
            profile = profile,
            availableModels = availableModels,
            runtime = runtime,
            localOverride = localModelOverride,
            clearOverride = { localModelOverride = null },
        )
        val entries = LiveGoatBotFullSupport.projectEntries(
            scopedKey = scopedKey,
            rawTid = rawTid,
            runtime = runtime,
            optimisticMessages = optimisticMessages,
            proposals = cachedProposals,
        )
        val botSummary = if (botId.isNullOrBlank()) {
            ws.bots.firstOrNull { it.isMain && (route.effectiveEnvId == null || it.rosterEnvironmentId == route.effectiveEnvId) }
                ?: ws.bots.firstOrNull { it.isMain }
                ?: ws.bots.firstOrNull()
        } else {
            ws.bots.firstOrNull { it.id == botId }
        }
        val isMember = profile?.entry?.isMain == false || (!botId.isNullOrBlank() && botSummary?.isMain != true)
        val openTabs = buildOpenTabs(profile)
        val activeTabId = openTabs.firstOrNull { it.threadId == rawTid }?.tabId ?: openTabs.firstOrNull()?.tabId
        val canReopenClosed = !route.isRemoteHub && profile?.chatTabs?.any { !it.closedAt.isNullOrBlank() } == true
        val activeRunId = scopedKey?.let { key ->
            val threadRunning = runtime.threadFlows[key]?.value?.isStreaming == true
            val cardRunning = ws.threads.firstOrNull { it.id == key }?.isRunning == true
            if (threadRunning || cardRunning) key else null
        }
        val hasMore = scopedKey?.let { hasMoreHistoryByThread[it] } == true
        val botKey = resolvedBotId(route, profile)
        return GoatBotFullSnapshot(
            botName = profile?.entry?.name ?: botSummary?.name ?: "GOAT Bot",
            machineName = host?.name ?: ws.activeEnvironmentName ?: "Host",
            isOnline = online,
            entries = entries,
            routines = cachedRoutines,
            isMember = isMember,
            chatTabsSupported = !route.isRemoteHub,
            canReopenClosedChat = canReopenClosed,
            memoryNotes = cachedNotes,
            attachmentsSupported = rawTid != null && !route.isRemoteHub,
            canResetSession = !route.isRemoteHub,
            canResetBotMemory = !route.isRemoteHub,
            activeRunId = activeRunId,
            availableModels = availableModels,
            selectedModel = selectedModel,
            availability = if (online) GoatBotAvailability.READY else GoatBotAvailability.OFFLINE,
            environmentId = route.effectiveEnvId,
            computersCount = ws.hosts.size,
            hiddenSuggestions = hiddenSuggestions.toSet(),
            taskSearchSupported = true,
            workTasks = cachedWorkTasks,
            hasMoreHistory = hasMore,
            chatTabs = openTabs,
            activeChatTabId = activeTabId,
            avatar = profile?.entry?.avatar ?: botSummary?.avatar.orEmpty(),
            avatarColor = profile?.entry?.avatarColor ?: botSummary?.avatarColor,
            avatarImageUrl = profile?.entry?.avatarImageUrl ?: botSummary?.avatarImageUrl,
            avatarCrop = profile?.entry?.avatarCrop ?: botSummary?.avatarCrop,
            botId = botKey,
            activeThreadId = rawTid,
            proactive = cachedProactive,
        ).also { lastSnapshot = it }
    }

    override suspend fun sendMessage(text: String): M4CResult<GoatBotFullSnapshot> =
        sendMessageInternal(text = text, attachments = emptyList())

    override suspend fun uploadAttachments(
        attachments: List<GoatBotDraftAttachment>,
    ): M4CResult<List<GoatBotDraftAttachment>> {
        if (attachments.isEmpty()) return M4CResult.Success(emptyList())
        val route = resolveRoute()
        val transport = route.transportEnvId
            ?: return M4CResult.Failure(M4CServiceError.Offline("No host connected."))
        val profile = resolveProfile(route, refreshRemote = false)
        val rawTid = activeRawThreadId(route, profile)
            ?: return M4CResult.Failure(M4CServiceError.ValidationFailed("Bot session thread is not ready yet."))
        val socket = runtime.resolveAttachedSocket(transport)
            ?: return M4CResult.Failure(M4CServiceError.Offline("Connect this computer before uploading attachments."))
        for (draft in attachments) {
            val composerAtt = ComposerAttachment(
                id = draft.id,
                name = draft.name,
                kind = if (draft.isImage) AttachmentKind.IMAGE else AttachmentKind.FILE,
                sizeLabel = draft.sizeLabel,
                mimeType = draft.mimeType,
                sizeBytes = draft.sizeBytes,
                uriString = draft.uriString,
            )
            val wire = if (!draft.uriString.isNullOrBlank()) {
                val factory = uploader
                    ?: return M4CResult.Failure(M4CServiceError.ValidationFailed("Attachment upload is unavailable on this host."))
                try {
                    factory(socket.socketId).upload(transport, rawTid, composerAtt)
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (_: Exception) {
                    return M4CResult.Failure(M4CServiceError.ValidationFailed("Attachment upload failed. Try again."))
                }
            } else {
                LiveGoatCoreClientUsageAndCatalog.encodeAttachmentWire(composerAtt)
                    ?: return M4CResult.Failure(M4CServiceError.ValidationFailed("Attachment '${draft.name}' is missing required metadata."))
            }
            uploadedAttachments[draft.id] = wire
        }
        return M4CResult.Success(attachments)
    }

    override suspend fun sendMessageWithAttachments(
        text: String,
        attachments: List<GoatBotDraftAttachment>,
    ): M4CResult<GoatBotFullSnapshot> = sendMessageInternal(text = text, attachments = attachments)

    private suspend fun sendMessageInternal(
        text: String,
        attachments: List<GoatBotDraftAttachment>,
    ): M4CResult<GoatBotFullSnapshot> {
        val route = resolveRoute()
        val transport = route.transportEnvId
            ?: return M4CResult.Failure(M4CServiceError.Offline("No host connected."))
        val profile = resolveProfile(route, refreshRemote = route.isRemoteHub && cachedRemoteProfile(route) == null)
        val rawTid = activeRawThreadId(route, profile)
        val trimmed = text.trim()
        val cid = freshCid()
        val encodedAttachments = if (attachments.isNotEmpty()) {
            if (rawTid == null) {
                return M4CResult.Failure(M4CServiceError.ValidationFailed("Bot session thread is not ready for attachments."))
            }
            JSONArray().apply {
                for (draft in attachments) {
                    val wire = uploadedAttachments[draft.id]
                        ?: return M4CResult.Failure(M4CServiceError.ValidationFailed("Attachment '${draft.name}' must be uploaded before sending."))
                    put(wire)
                }
            }
        } else {
            null
        }
        val method = if (rawTid != null) LiveGoatCoreClient.METHOD_SEND_INPUT else LiveGoatCoreClient.METHOD_START_THREAD
        val params = if (rawTid != null) {
            JSONObject()
                .put("threadId", rawTid)
                .put("text", trimmed)
                .put("mode", "followup")
                .apply { if (encodedAttachments != null) put("attachments", encodedAttachments) }
                .withRoute(route, runtime, includeExpectedPoolOwner = true)
        } else {
            JSONObject()
                .put("kind", "bot")
                .put("botId", resolvedBotId(route, profile))
                .put("text", trimmed)
                .apply { if (encodedAttachments != null) put("attachments", encodedAttachments) }
                .withRoute(route, runtime, includeExpectedPoolOwner = false)
        }
        return when (val res = runtime.performCanonicalRpc(transport, method, params, cid)) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> {
                attachments.forEach { uploadedAttachments.remove(it.id) }
                val responseObj = runCatching { JSONObject(res.value) }.getOrNull()
                val serverInputId = responseObj?.string("inputId") ?: responseObj?.string("messageId")
                val userAttachments = attachments.map { att ->
                    GoatBotUserAttachment(
                        id = att.id,
                        name = att.name,
                        mimeType = att.mimeType,
                        sizeLabel = att.sizeLabel,
                        isImage = att.isImage,
                    )
                }
                if (trimmed.isNotEmpty() || userAttachments.isNotEmpty()) {
                    synchronized(optimisticMessages) {
                        optimisticMessages.add(
                            OptimisticBotMessage(
                                clientRequestId = cid,
                                serverInputId = serverInputId,
                                text = trimmed,
                                createdAtMs = runtime.clockMs(),
                                attachments = userAttachments,
                            ),
                        )
                    }
                }
                M4CResult.Success(buildSnapshot(route, profile))
            }
        }
    }

    override suspend fun resetSession(): M4CResult<GoatBotFullSnapshot> = openNewChat()

    /** Reads the live open approval from the active thread flow so biometric verification can confirm it hasn't changed (`S3-02`). */
    override suspend fun readApproval(requestId: String): M4CResult<GoatBotApprovalRequest?> {
        val route = resolveRoute()
        val profile = resolveProfile(route, refreshRemote = false)
        val rawTid = activeRawThreadId(route, profile) ?: return M4CResult.Success(null)
        val scopedKey = HostScopedThreadId.format(route.effectiveEnvId, rawTid)
        return M4CResult.Success(LiveGoatBotFullSupport.findOpenApproval(scopedKey, requestId, runtime))
    }

    /** Sends canonical Rust `RequestOutcome` (`accept`/`acceptForSession`/`acceptAlways`/`decline`/`cancel`) (`S3-02`). */
    override suspend fun respondToApproval(requestId: String, optionId: String): M4CResult<GoatBotFullSnapshot> {
        val route = resolveRoute()
        val profile = resolveProfile(route, refreshRemote = false)
        val rawTid = activeRawThreadId(route, profile) ?: requestId
        val params = JSONObject()
            .put("threadId", rawTid)
            .put("requestId", requestId)
            .apply {
                if (optionId in STANDARD_APPROVAL_OUTCOMES) {
                    put("outcome", optionId)
                } else {
                    put("outcome", "decided")
                    put("optionId", optionId)
                }
            }
            .withRoute(route, runtime, includeExpectedPoolOwner = false)
        return rpcThenSnapshot(route.transportEnvId, LiveGoatCoreClient.METHOD_RESOLVE_REQUEST, params)
    }

    override suspend fun resolveProposal(proposalId: String, accept: Boolean): M4CResult<GoatBotFullSnapshot> {
        val route = resolveRoute()
        if (route.isRemoteHub) {
            return M4CResult.Failure(M4CServiceError.ValidationFailed("Resolving bot proposals requires connecting directly to the Hub computer."))
        }
        val params = JSONObject().put("proposalId", proposalId).put("accept", accept)
        return rpcThenSnapshot(route.transportEnvId, "resolve_bot_proposal", params)
    }

    /** Sends canonical `resolve_request` with real `askId`, option text, and `answers: { [questionId]: optionText }` (`S3-03`). */
    override suspend fun answerQuestion(messageId: String, optionIndex: Int): M4CResult<GoatBotFullSnapshot> {
        val route = resolveRoute()
        val profile = resolveProfile(route, refreshRemote = false)
        val rawTid = activeRawThreadId(route, profile) ?: messageId
        val scopedKey = HostScopedThreadId.format(route.effectiveEnvId, rawTid)
        val threadSnap = runtime.threadFlows[scopedKey]?.value
        val matchedItem = threadSnap?.items?.firstOrNull {
            it.id == messageId || it.ask?.askId == messageId
        }
        val ask = matchedItem?.ask
        val realRequestId = ask?.askId?.takeIf { it.isNotBlank() } ?: messageId
        val questionId = ask?.questionId?.takeIf { it.isNotBlank() } ?: realRequestId
        val optionText = ask?.options?.getOrNull(optionIndex) ?: optionIndex.toString()
        val params = JSONObject()
            .put("threadId", rawTid)
            .put("requestId", realRequestId)
            .put("outcome", "answered")
            .put("text", optionText)
            .put("answers", JSONObject().put(questionId, optionText))
            .withRoute(route, runtime, includeExpectedPoolOwner = false)
        return rpcThenSnapshot(route.transportEnvId, LiveGoatCoreClient.METHOD_RESOLVE_REQUEST, params)
    }

    override suspend fun setRoutineEnabled(routineId: String, enabled: Boolean): M4CResult<GoatBotFullSnapshot> {
        val envId = resolveRoute().transportEnvId ?: return M4CResult.Failure(M4CServiceError.Offline("No host connected."))
        return when (val res = settingsService.setScheduledTaskEnabled(envId, routineId, enabled)) {
            is M4CResult.Failure -> res
            is M4CResult.Success -> loadSnapshot()
        }
    }

    override suspend fun runRoutineNow(routineId: String): M4CResult<GoatBotFullSnapshot> {
        val envId = resolveRoute().transportEnvId ?: return M4CResult.Failure(M4CServiceError.Offline("No host connected."))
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

    override suspend fun openNewChat(): M4CResult<GoatBotFullSnapshot> = switchChatTab("open")

    override suspend fun reopenClosedChat(): M4CResult<GoatBotFullSnapshot> = switchChatTab("reopen")

    override suspend fun closeChatTab(threadId: String): M4CResult<GoatBotFullSnapshot> {
        val cleanTid = LiveGoatBotFullSupport.stripRawThreadId(threadId)
        if (cleanTid.isBlank()) {
            return M4CResult.Failure(M4CServiceError.ValidationFailed("Missing chat tab thread id."))
        }
        return switchChatTab("close", closeThreadId = cleanTid)
    }

    private suspend fun switchChatTab(op: String, closeThreadId: String? = null): M4CResult<GoatBotFullSnapshot> {
        val route = resolveRoute()
        if (route.isRemoteHub) {
            // Rust `phone_policy.rs:177` marks remote `bot_chat_tab { machine: Some(_) }` as `LocalUiOnly` (`P0-05`).
            return M4CResult.Failure(M4CServiceError.ValidationFailed("Managing chat tabs requires connecting directly to the Hub computer."))
        }
        val profile = resolveProfile(route, refreshRemote = false)
        val action = JSONObject().put("op", op).apply {
            if (closeThreadId != null) put("threadId", closeThreadId)
        }
        val params = JSONObject().put("botId", resolvedBotId(route, profile))
            .put("action", action)
        return when (val res = runtime.performCanonicalRpc(route.transportEnvId, "bot_chat_tab", params, freshCid())) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> {
                if (op == "close" && activeChatTabThreadId == closeThreadId) {
                    activeChatTabThreadId = profile?.session?.let(LiveGoatBotFullSupport::stripRawThreadId)
                } else {
                    runCatching { JSONObject(res.value).string("threadId") }.getOrNull()?.let { nextTid ->
                        activeChatTabThreadId = LiveGoatBotFullSupport.stripRawThreadId(nextTid)
                        synchronized(optimisticMessages) { optimisticMessages.clear() }
                    }
                }
                loadSnapshotInternal(forceReadPage = true)
            }
        }
    }

    override suspend fun resetBotMemory(): M4CResult<GoatBotFullSnapshot> {
        val route = resolveRoute()
        if (route.isRemoteHub) {
            // Rust `phone_policy.rs:180` marks remote `reset_bot_memory { machine: Some(_) }` as `LocalUiOnly` (`P0-05`).
            return M4CResult.Failure(M4CServiceError.ValidationFailed("Resetting bot memory requires connecting directly to the Hub computer."))
        }
        val profile = resolveProfile(route, refreshRemote = false)
        val params = JSONObject().put("botId", resolvedBotId(route, profile))
        return rpcThenSnapshot(route.transportEnvId, "reset_bot_memory", params)
    }

    // ---- Proactive Bot (`proactive_action`; S3-08) ----

    override suspend fun loadProactiveBriefings(limit: Int): M4CResult<GoatBotProactiveState> =
        performProactiveAction(JSONObject().put("action", "list_briefings").put("limit", limit.coerceIn(1, 50)))

    override suspend fun runProactiveNow(forceIncludeRecent: Boolean): M4CResult<GoatBotProactiveState> =
        performProactiveAction(JSONObject().put("action", "run_now").put("forceIncludeRecent", forceIncludeRecent))

    override suspend fun dismissProactiveBriefing(briefingId: String): M4CResult<GoatBotProactiveState> =
        performProactiveAction(JSONObject().put("action", "dismiss_briefing").put("briefingId", briefingId))

    override suspend fun markProactiveBriefingRead(briefingId: String): M4CResult<GoatBotProactiveState> =
        performProactiveAction(JSONObject().put("action", "mark_briefing_read").put("briefingId", briefingId))

    override suspend fun snoozeProactiveItem(causeKey: String, untilMs: Long): M4CResult<GoatBotProactiveState> =
        performProactiveAction(JSONObject().put("action", "snooze_item").put("causeKey", causeKey).put("untilMs", untilMs))

    override suspend fun muteProactiveSource(
        kind: GoatBotProactiveSourceKind,
        sourceId: String,
        muted: Boolean,
    ): M4CResult<GoatBotProactiveState> =
        performProactiveAction(
            JSONObject()
                .put("action", "mute_source")
                .put("kind", kind.wire)
                .put("sourceId", sourceId)
                .put("muted", muted),
        )

    override suspend fun prepareProactiveDraftSend(draftId: String): M4CResult<GoatBotProactiveDraftChallenge> {
        val route = resolveRoute()
        if (route.isRemoteHub) {
            return M4CResult.Failure(M4CServiceError.ValidationFailed("Proactive actions require connecting directly to the Hub computer."))
        }
        val transport = route.transportEnvId ?: return M4CResult.Failure(M4CServiceError.Offline("No host connected."))
        val params = JSONObject().put("action", JSONObject().put("action", "prepare_draft_send").put("draftId", draftId))
        return when (val res = runtime.performCanonicalRpc(transport, "proactive_action", params, freshCid())) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> {
                val challenge = LiveGoatBotFullSupport.parseProactiveDraftChallenge(res.value)
                    ?: return M4CResult.Failure(M4CServiceError.ValidationFailed("Host did not return a draft approval challenge."))
                M4CResult.Success(challenge)
            }
        }
    }

    override suspend fun sendProactiveDraftConfirmed(
        draftId: String,
        approvalNonce: String,
        expectedChannelId: String,
        expectedThreadTs: String?,
        text: String,
    ): M4CResult<GoatBotProactiveState> {
        val actionObj = JSONObject()
            .put("action", "send_draft")
            .put("draftId", draftId)
            .put("approvalNonce", approvalNonce)
            .put("expectedChannelId", expectedChannelId)
            .put("text", text)
            .put("approvedTextSha256", sha256HexUtf8(text))
            .apply {
                if (!expectedThreadTs.isNullOrBlank()) put("expectedThreadTs", expectedThreadTs)
            }
        return performProactiveAction(actionObj)
    }

    override suspend fun discardProactiveDraft(draftId: String): M4CResult<GoatBotProactiveState> =
        performProactiveAction(JSONObject().put("action", "discard_draft").put("draftId", draftId))

    private suspend fun performProactiveAction(actionObj: JSONObject): M4CResult<GoatBotProactiveState> {
        val route = resolveRoute()
        if (route.isRemoteHub) {
            return M4CResult.Failure(M4CServiceError.ValidationFailed("Proactive actions require connecting directly to the Hub computer."))
        }
        val transport = route.transportEnvId ?: return M4CResult.Failure(M4CServiceError.Offline("No host connected."))
        val params = JSONObject().put("action", actionObj)
        return when (val res = runtime.performCanonicalRpc(transport, "proactive_action", params, freshCid())) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> {
                cachedProactive = LiveGoatBotFullSupport.parseProactiveResult(res.value, cachedProactive)
                M4CResult.Success(cachedProactive)
            }
        }
    }

    override suspend fun stopActiveRun(): M4CResult<GoatBotFullSnapshot> {
        val route = resolveRoute()
        val profile = resolveProfile(route, refreshRemote = false)
        val rawTid = activeRawThreadId(route, profile) ?: return refreshFromLocalState()
        val params = JSONObject().put("threadId", rawTid).withRoute(route, runtime, includeExpectedPoolOwner = false)
        return rpcThenSnapshot(route.transportEnvId, LiveGoatCoreClient.METHOD_STOP_THREAD, params)
    }

    override suspend fun createRoutine(prompt: String): M4CResult<GoatBotFullSnapshot> {
        val route = resolveRoute()
        if (route.isRemoteHub) {
            return M4CResult.Failure(M4CServiceError.ValidationFailed("Creating routines requires connecting directly to the Hub computer."))
        }
        val trimmed = prompt.trim()
        val params = JSONObject().apply {
            put("prompt", trimmed.ifEmpty { "Scheduled check-in" })
            trimmed.take(48).takeIf { it.isNotEmpty() }?.let { put("title", it) }
            put("schedule", JSONObject().put("type", "fixed_time").put("timeOfDay", "09:00"))
        }
        return rpcThenSnapshot(route.transportEnvId, "create_scheduled_task", params)
    }

    override suspend fun selectModel(selection: ComposerSelection): M4CResult<GoatBotFullSnapshot> {
        val route = resolveRoute()
        val transport = route.transportEnvId
            ?: return M4CResult.Failure(M4CServiceError.Offline("No host connected."))
        val profile = resolveProfile(route, refreshRemote = false)
        val modelId = selection.modelId.trim()
        if (modelId.isEmpty()) return M4CResult.Failure(M4CServiceError.ValidationFailed("Choose an available model."))
        val available = resolveAvailableModels(route)
        val matchingOptions = available.filter { it.id == modelId }
        val requestedInst = selection.providerInstanceId?.takeIf { it.isNotBlank() }
        val inst = when {
            matchingOptions.isNotEmpty() -> {
                matchingOptions.firstOrNull { it.providerInstanceId == requestedInst }?.providerInstanceId
                    ?: matchingOptions.firstOrNull { !it.providerInstanceId.isNullOrBlank() }?.providerInstanceId
            }
            else -> requestedInst
        }
            ?: route.targetNodeId?.let { runtime.frames.usageAndCatalog.providerInstanceId(it, modelId) }
            ?: runtime.frames.usageAndCatalog.providerInstanceId(transport, modelId)
            ?: return M4CResult.Failure(M4CServiceError.ValidationFailed("Choose an available model on this computer."))
        val wireEffort = LiveGoatCoreClientUsageAndCatalog.mapEffortToWire(selection.effort)
        val modelObj = JSONObject().put("instanceId", inst).put("model", modelId).apply {
            if (wireEffort != null) {
                put("options", JSONArray().put(JSONObject().put("id", "reasoningEffort").put("value", wireEffort)))
            }
        }
        val params = JSONObject().put("botId", resolvedBotId(route, profile))
            .put("defaultModelSelection", modelObj)
            .withRoute(route, runtime, includeExpectedPoolOwner = route.isRemoteHub)
        return when (val res = runtime.performCanonicalRpc(transport, "update_bot", params, freshCid())) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> {
                val parsedBot = runCatching { JSONObject(res.value).optJSONObject("bot") }.getOrNull()?.let(::parseLiveBotProfile)
                val parsedSel = parseBotModelSelectionJson(parsedBot?.modelJson)
                localModelOverride = if (parsedSel != null) {
                    ComposerSelection(
                        modelId = parsedSel.modelId,
                        modelLabel = selection.modelLabel.ifBlank { parsedSel.modelId },
                        effort = parsedSel.reasoningEffort.ifBlank { selection.effort },
                        mode = selection.mode,
                        providerInstanceId = parsedSel.instanceId,
                    )
                } else {
                    selection.copy(providerInstanceId = inst)
                }
                val activeTid = activeRawThreadId(route, parsedBot ?: profile)
                if (activeTid != null) {
                    val scopedKey = HostScopedThreadId.format(route.effectiveEnvId, activeTid)
                    runtime.frames.threadModels.apply(scopedKey, JSONObject().put("modelSelection", modelObj))
                }
                if (route.isRemoteHub && parsedBot != null && !route.targetNodeId.isNullOrBlank()) {
                    val key = "$transport|${route.targetNodeId}"
                    remoteProfilesByKey[key] = remoteProfilesByKey[key].orEmpty().filterNot { it.entry.id == parsedBot.entry.id } + parsedBot
                }
                M4CResult.Success(buildSnapshot(route, parsedBot ?: profile))
            }
        }
    }

    override suspend fun searchBotTasks(query: String): M4CResult<GoatBotTaskSearchResult> {
        val current = lastSnapshot ?: (loadSnapshot() as? M4CResult.Success)?.value
        return M4CResult.Success(GoatBotHomeWorkLogic.filterTasks(current?.workTasks.orEmpty(), query))
    }

    override suspend fun stopFollowingThread(environmentId: String, threadId: String): M4CResult<GoatBotFullSnapshot> =
        M4CResult.Failure(M4CServiceError.ValidationFailed("Stopping followed channel threads is not supported by this host."))

    override suspend fun hideSuggestion(suggestionId: GoatBotSuggestionId): M4CResult<GoatBotFullSnapshot> {
        hiddenSuggestions.add(suggestionId)
        return refreshFromLocalState()
    }

    override suspend fun loadTaskPeek(taskId: String): M4CResult<GoatBotTaskPeek?> {
        val task = lastSnapshot?.workTasks?.firstOrNull { it.taskId == taskId } ?: return M4CResult.Success(null)
        val activity = if (task.activityPreview.isNotEmpty()) {
            task.activityPreview
        } else {
            val ref = task.threads.firstOrNull()
            val scopedKey = ref?.let { HostScopedThreadId.format(it.environmentId.ifBlank { lastSnapshot?.environmentId }, it.threadId) }
            val items = scopedKey?.let { runtime.threadFlows[it]?.value?.items }.orEmpty()
            items.take(6).asReversed().mapNotNull { item ->
                item.body.takeIf { it.isNotBlank() }?.let { body ->
                    GoatBotPeekActivityItem.Message(key = item.id, text = body)
                }
            }
        }
        return M4CResult.Success(GoatBotTaskPeek(taskId = task.taskId, activity = activity, threads = task.threads))
    }

    override suspend fun loadAvatarImage(url: String): ByteArray? {
        val canonicalUrl = validateBotAvatarPath(url) ?: return null
        val http = penHttp ?: return null
        val route = resolveRoute()
        val transport = route.transportEnvId ?: return null
        if (!runtime.isConnected(transport)) return null
        val machineNodeId = route.targetNodeId?.takeIf { route.isRemoteHub && it.isNotBlank() }
        val cacheEnvId = route.effectiveEnvId ?: transport
        return try {
            avatarCache.getOrFetch(cacheEnvId, canonicalUrl) {
                http.image(transport, canonicalUrl, machineNodeId = machineNodeId)
            }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            null
        }
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    override fun observeUpdates(): Flow<Unit> = activeScopedThreadFlow.flatMapLatest { scopedKey ->
        val baseFlows = mutableListOf<Flow<Unit>>(
            runtime.frames.botRoster.machines.drop(1).map { Unit },
            runtime.frames.usageAndCatalog.providersVersion.drop(1).map { Unit },
        )
        if (scopedKey != null) {
            val threadFlow = runtime.threadFlows.getOrPut(scopedKey) {
                MutableStateFlow(runtime.defaultThreadSnapshot(scopedKey))
            }
            val deltaFlow = runtime.streamingDeltaFlows.getOrPut(scopedKey) {
                MutableStateFlow("")
            }
            baseFlows.add(threadFlow.drop(1).map { Unit })
            baseFlows.add(deltaFlow.drop(1).map { Unit })
        }
        merge(*baseFlows.toTypedArray())
    }

    private suspend fun rpcThenSnapshot(envId: String?, method: String, params: JSONObject): M4CResult<GoatBotFullSnapshot> =
        when (val res = runtime.performCanonicalRpc(envId, method, params, freshCid())) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> loadSnapshot()
        }

    companion object {
        private const val MAX_SAFE_WIRE_INTEGER: Long = 9_007_199_254_740_991L
        private const val PAGE_LIMIT: Int = 100
        private val STANDARD_APPROVAL_OUTCOMES = setOf(
            "accept",
            "acceptForSession",
            "acceptAlways",
            "decline",
            "cancel",
        )
    }
}
