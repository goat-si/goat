package si.goat.mobile.features.bots

import si.goat.mobile.features.threads.optionAt
import si.goat.mobile.features.threads.answerValue
import si.goat.mobile.features.threads.answeredWith
import si.goat.mobile.features.threads.InlineAskPayload
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.flow.flatMapLatest
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.merge
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.flow.withIndex
import org.json.JSONObject
import si.goat.mobile.features.bots.LiveGoatBotFullSupport.withRoute
import si.goat.mobile.features.bots.chat.GoatBotSendContext
import si.goat.mobile.features.bots.chat.BotRoutineContext
import si.goat.mobile.features.bots.chat.GoatBotApprovalRequest
import si.goat.mobile.features.bots.chat.GoatBotAvailability
import si.goat.mobile.features.bots.chat.GoatBotDraftAttachment
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotFilePreview
import si.goat.mobile.features.bots.chat.GoatBotFilesListingResult
import si.goat.mobile.features.bots.chat.GoatBotFullService
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.chat.GoatBotHomeWorkLogic
import si.goat.mobile.features.bots.chat.GoatBotLibraryFile
import si.goat.mobile.features.bots.chat.GoatBotLink
import si.goat.mobile.features.bots.chat.GoatBotMemoryNote
import si.goat.mobile.features.bots.chat.GoatBotPeekActivityItem
import si.goat.mobile.features.bots.chat.GoatBotProactiveDraftChallenge
import si.goat.mobile.features.bots.chat.GoatBotProactiveSourceKind
import si.goat.mobile.features.bots.chat.GoatBotProactiveState
import si.goat.mobile.features.bots.chat.GoatBotProposal
import si.goat.mobile.features.bots.chat.GoatBotRoutine
import si.goat.mobile.features.bots.chat.GoatBotSessionCleared
import si.goat.mobile.features.bots.chat.GoatBotSuggestionId
import si.goat.mobile.features.bots.chat.GoatBotTaskPeek
import si.goat.mobile.features.bots.chat.GoatBotTaskSearchResult
import si.goat.mobile.features.bots.chat.GoatBotUserText
import si.goat.mobile.features.bots.face.chatFaceInput
import si.goat.mobile.features.bots.work.LiveBotWorkTasks
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.text
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskUpsertRequest
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicLong
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.ServerQueueAndHoldStore
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.R
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.media.LiveAttachmentUpload
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.features.settings.LiveSettingsSuiteService

/** A bot chat keeps the owner's identity even when a different paired computer carries its RPCs. */
internal class LiveGoatBotFullService(
    private val botId: String?,
    private val rosterEnvironmentId: String?,
    private val runtime: LiveGoatCoreClientRuntime,
    private val settingsService: LiveSettingsSuiteService,
    private val penHttp: LivePenHttp? = null,
    private val avatarCache: LiveBotAvatarCache = LiveBotAvatarCache(),
    private val uploader: ((String) -> LiveAttachmentUpload)? = null,
    private val sessionAdapter: RustWave2BotSessionAdapter = RustWave2BotSessionAdapter.create(),
) : GoatBotFullService, GoatBotStreamingTailSource {
    @OptIn(ExperimentalCoroutinesApi::class)
    override val projectionDispatcher: CoroutineDispatcher =
        if (runtime.ioDispatcher === Dispatchers.IO) Dispatchers.Default.limitedParallelism(1) else runtime.ioDispatcher

    override fun observeStreamingEntry(): Flow<GoatBotEntry.Bot?> =
        LiveGoatBotFullSupport.observeStreamingTail(activeScopedThreadFlow, runtime, projectionDispatcher)

    private val hiddenSuggestions = ConcurrentHashMap.newKeySet<GoatBotSuggestionId>()
    private val remoteProfilesByKey = ConcurrentHashMap<String, List<LiveBotProfile>>()
    private val subscribedRemoteThreadSockets = ConcurrentHashMap<String, String>()
    private val uploadedAttachments = ConcurrentHashMap<String, LiveGoatBotSendAndProactive.UploadedAttachment>()
    private val sessionClearedMarkersByThread = ConcurrentHashMap<String, MutableList<ThreadFeedItem>>()
    private val optimisticMessages = ArrayList<OptimisticBotMessage>()
    private val activeScopedThreadFlow = MutableStateFlow<String?>(null)
    private val activeTabEpoch = AtomicLong(0L)
    private val pages = LiveGoatBotThreadPages(runtime, subscribedRemoteThreadSockets, sessionClearedMarkersByThread)

    @Volatile private var cachedNotes: List<GoatBotMemoryNote> = emptyList()
    private val work = LiveBotWorkTasks()
    @Volatile private var cachedRoutines: List<GoatBotRoutine> = emptyList()
    @Volatile private var routinesError: String? = null
    @Volatile private var cachedProposals: List<GoatBotProposal> = emptyList()
    @Volatile private var cachedLibraryFiles: List<GoatBotLibraryFile> = emptyList()
    @Volatile private var cachedLibraryTruncated: Boolean = false
    @Volatile private var cachedLibrarySupported: Boolean = true
    @Volatile private var cachedProactive: GoatBotProactiveState = GoatBotProactiveState()
    private val chatChoice = LiveGoatBotChatChoice()
    @Volatile private var lastPoolRoute: BotTargetRoute? = null
    @Volatile private var lastThread: Pair<String?, String>? = null
    @Volatile private var pendingModelOverride: PendingBotModelOverride? = null
    @Volatile private var pendingDeferredSwitch: PendingBotDeferredSwitch? = null
    @Volatile private var lastSnapshot: GoatBotFullSnapshot? = null
    private val modelSelectGeneration = AtomicLong(0L)

    private val readMarks = LiveGoatBotReadMarks(runtime)

    private fun freshCid(): String = "crq-${UUID.randomUUID()}"

    private fun resolveRoute(): BotTargetRoute {
        val route = LiveGoatBotFullSupport.resolveRoute(botId, rosterEnvironmentId, runtime)
        val socket = route.transportEnvId?.let { runtime.attachedSockets[it] }
        val currentStatus = socket != null && route.hostStatus?.sourceSocketId == socket.socketId
        if (currentStatus) lastPoolRoute = route.takeIf { it.isRemoteHub || it.hostStatus?.poolOwner != null }
        val listedMember = botId?.let { currentBotList(route)?.profiles?.get(it) }?.entry?.isMain == false
        return LiveGoatBotRouting.withConfirmedOwner(route, lastPoolRoute, socket != null, currentStatus, listedMember, runtime)
    }

    /** The bots the computer named on the connection that is open now. */
    private fun currentBotList(route: BotTargetRoute): BotMachine? = route.transportEnvId?.let { environment ->
        runtime.frames.botRoster.machines.value[environment]?.takeIf { it.socket == runtime.attachedSockets[environment]?.socketId }
    }

    private fun directProfile(route: BotTargetRoute): LiveBotProfile? {
        val envId = route.transportEnvId ?: return null
        val profiles = runtime.frames.botRoster.machines.value[envId]?.profiles?.values.orEmpty()
        if (!botId.isNullOrBlank()) return profiles.firstOrNull { it.entry.id == botId }
        return profiles.firstOrNull { it.entry.isMain }
    }

    private fun cachedRemoteProfile(route: BotTargetRoute): LiveBotProfile? {
        val transport = route.transportEnvId ?: return null
        val target = route.targetNodeId ?: return null
        val cached = remoteProfilesByKey["$transport|$target"]?.takeIf { it.isNotEmpty() }
            ?: runtime.frames.botRoster.machines.value[target]?.profiles?.values?.toList().orEmpty()
        return selectProfile(cached, route)
    }

    private suspend fun resolveProfile(route: BotTargetRoute, refreshRemote: Boolean, settlesChat: Boolean = false): LiveBotProfile? {
        if (!route.isRemoteHub) return directProfile(route)
        val transport = route.transportEnvId ?: return null
        val target = route.targetNodeId ?: return null
        val cacheKey = "$transport|$target"
        val cached = remoteProfilesByKey[cacheKey]?.takeIf { it.isNotEmpty() }
            ?: runtime.frames.botRoster.machines.value[target]?.profiles?.values?.toList()?.takeIf { it.isNotEmpty() }
        // Only issue `list_bots { machine }` when target is the Ready Pool Hub (`P1-16`).
        val isReadyHub = route.expectedPoolOwner?.isReady == true && route.expectedPoolOwner.nodeId == target
        val list = if (!refreshRemote && cached != null) {
            cached
        } else if (isReadyHub) {
            val params = JSONObject().put("machine", runtime.machineRefJson(target))
            val asked = chatChoice.asked
            when (val res = runtime.performCanonicalRpc(transport, "list_bots", params, freshCid(), timeoutMs = 15_000L)) {
                is CoreValueResult.Success -> LiveGoatBotFullSupport.parseRemoteBots(res.value).also {
                    remoteProfilesByKey[cacheKey] = it
                    if (settlesChat) chatChoice.settle(asked, selectProfile(it, route))
                }
                is CoreValueResult.Failure -> {
                    si.goat.mobile.core.models.GoatCoreLog.w("Bot chat remote list_bots failed hub=$target via=$transport: ${res.message}")
                    cached.orEmpty()
                }
            }
        } else cached.orEmpty()
        return selectProfile(list, route)
    }

    private fun selectProfile(list: List<LiveBotProfile>, route: BotTargetRoute): LiveBotProfile? {
        if (list.isEmpty()) return null
        return if (botId.isNullOrBlank()) {
            val poolMainId = route.hostStatus?.poolMain?.botId
            list.firstOrNull { it.entry.isMain }
                ?: poolMainId?.let { id -> list.firstOrNull { it.entry.id == id } }
        } else {
            list.firstOrNull { it.entry.id == botId }
        }
    }

    private fun resolvedBotId(route: BotTargetRoute, profile: LiveBotProfile?): String =
        profile?.entry?.id?.takeIf { it.isNotBlank() }
            ?: botId?.takeIf { it.isNotBlank() }
            ?: route.hostStatus?.poolMain?.botId?.takeIf { it.isNotBlank() }
            ?: "goat"

    /** The computer takes its bot list along when it goes away, but a message written then still needs the thread. */
    private fun activeRawThreadId(route: BotTargetRoute, profile: LiveBotProfile?): String? =
        currentRawThreadId(route, profile)?.also { lastThread = route.effectiveEnvId to it }

    private fun currentRawThreadId(route: BotTargetRoute, profile: LiveBotProfile?): String? {
        namedRawThreadId(route, profile)?.let { return it }
        // A computer that lists its bots and no main has none. Its former main may be a member now.
        if (botId.isNullOrBlank() && profile == null && !route.isRemoteHub && currentBotList(route)?.ready == true) return null
        val ws = runtime.workspaceFlow.value
        // The thread list may name another chat of the bot first, so the one that was open wins.
        lastThread?.takeIf { profile == null && it.first == route.effectiveEnvId }?.let { return it.second }
        val botKey = resolvedBotId(route, profile)
        return ws.threads.firstOrNull {
            (route.effectiveEnvId == null || it.environmentId == route.effectiveEnvId) && it.botId == botKey
        }?.let { LiveGoatBotFullSupport.stripRawThreadId(it.id) }
    }

    /** The chat that was picked, or the one the bot itself names. */
    private fun namedRawThreadId(route: BotTargetRoute, profile: LiveBotProfile?): String? = (
        chatChoice.threadId?.takeIf { it.isNotBlank() }
            ?: profile?.session?.takeIf { it.isNotBlank() }
            ?: LiveGoatBotFullSupport.matchWorkspaceBot(runtime.workspaceFlow.value.bots, botId, route.effectiveEnvId)?.sessionThreadId?.takeIf { it.isNotBlank() }
        )?.let(LiveGoatBotFullSupport::stripRawThreadId)

    private fun CoreValueResult.Failure.toM4c(): M4CResult.Failure =
        M4CResult.Failure(if (isUnavailable) M4CServiceError.Offline(message) else M4CServiceError.ValidationFailed(message))

    private fun resolveAvailableModels(route: BotTargetRoute): List<ComposerModelOption> {
        val catalog = runtime.frames.usageAndCatalog
        return route.targetNodeId?.let { catalog.availableModels(it) }.orEmpty()
            .ifEmpty { route.transportEnvId?.let { catalog.availableModels(it) }.orEmpty() }
    }

    /** What this phone saved of the chat, so it shows before the computer answers. */
    override suspend fun loadSavedSnapshot(): GoatBotFullSnapshot? {
        val route = resolveRoute()
        val profile = if (route.isRemoteHub) cachedRemoteProfile(route) else directProfile(route)
        val rawTid = activeRawThreadId(route, profile) ?: return null
        kotlinx.coroutines.withContext(runtime.ioDispatcher) { pages.showSaved(route, rawTid) } // A long saved page is no work for the main thread.
        return buildSnapshot(route, profile).takeIf { it.entries.isNotEmpty() }
    }

    private suspend fun openThread(route: BotTargetRoute, rawTid: String, forceReadPage: Boolean) {
        activeScopedThreadFlow.value = HostScopedThreadId.format(route.effectiveEnvId, rawTid)
        kotlinx.coroutines.withContext(runtime.ioDispatcher) { pages.open(route, rawTid, forceReadPage) }
    }

    override suspend fun loadSnapshot(): M4CResult<GoatBotFullSnapshot> = loadSnapshotInternal(forceReadPage = false)

    override suspend fun refreshSnapshot(): M4CResult<GoatBotFullSnapshot> = loadSnapshotInternal(forceReadPage = true)

    override suspend fun loadBotFiles(): M4CResult<GoatBotFilesListingResult> {
        val route = resolveRoute()
        val res = LiveGoatBotFilesClient.listBotFiles(route, runtime, ::freshCid)
        if (res is M4CResult.Success) {
            cachedLibraryFiles = res.value.files
            cachedLibraryTruncated = res.value.truncated
            cachedLibrarySupported = res.value.supported
        }
        return res
    }

    override suspend fun readBotFilePreview(file: GoatBotLibraryFile): M4CResult<GoatBotFilePreview> =
        LiveGoatBotFilesClient.readBotFilePreview(resolveRoute(), file, runtime, ::freshCid)

    override suspend fun refreshFromLocalState(): M4CResult<GoatBotFullSnapshot> {
        val route = resolveRoute()
        val profile = if (route.isRemoteHub) cachedRemoteProfile(route) else directProfile(route).also { chatChoice.settle(chatChoice.asked, it) }
        activeRawThreadId(route, profile)?.let { LiveGoatBotRelay.followOnScreen(route, it, subscribedRemoteThreadSockets, runtime) }
        return M4CResult.Success(buildSnapshot(route, profile))
    }

    override suspend fun loadOlderHistory(): M4CResult<GoatBotFullSnapshot> {
        val route = resolveRoute()
        val profile = if (route.isRemoteHub) cachedRemoteProfile(route) else directProfile(route)
        val rawTid = activeRawThreadId(route, profile)
            ?: return M4CResult.Success(buildSnapshot(route, profile))
        val scopedKey = HostScopedThreadId.format(route.effectiveEnvId, rawTid)
        val ok = kotlinx.coroutines.withContext(runtime.ioDispatcher) { pages.loadOlder(route, rawTid, scopedKey) } ?: return M4CResult.Success(buildSnapshot(route, profile))
        return if (ok) {
            M4CResult.Success(buildSnapshot(route, profile))
        } else {
            M4CResult.Failure(M4CServiceError.Offline("Could not load earlier messages."))
        }
    }

    override suspend fun selectChatTab(tabId: String, threadId: String): M4CResult<GoatBotFullSnapshot> { activeTabEpoch.incrementAndGet()
        val cleanTid = LiveGoatBotFullSupport.stripRawThreadId(threadId)
        if (cleanTid.isNotBlank()) {
            chatChoice.pick(cleanTid)
            forgetUnsentChanges()
        }
        return loadSnapshotInternal(forceReadPage = true)
    }

    private fun forgetUnsentChanges() {
        pendingModelOverride = null
        pendingDeferredSwitch = null
        synchronized(optimisticMessages) { optimisticMessages.clear() }
    }

    override suspend fun openChat(threadId: String): M4CResult<GoatBotFullSnapshot> {
        val asked = LiveGoatBotFullSupport.stripRawThreadId(threadId).takeIf { it.isNotBlank() }
        chatChoice.ask(asked)
        // What was written in the chat before belongs there.
        val before = lastSnapshot?.activeThreadId
        if (before != null && asked != null && asked != before) forgetUnsentChanges()
        return loadSnapshotInternal(forceReadPage = false)
    }

    private suspend fun loadSnapshotInternal(forceReadPage: Boolean): M4CResult<GoatBotFullSnapshot> {
        val route = resolveRoute()
        val hasArrived = { loaded: M4CResult<GoatBotFullSnapshot> -> (loaded as? M4CResult.Success)?.value?.let { it.isOnline && !it.historyFailed } == true }
        return runtime.fastRecovery.watching(route.transportEnvId, hasArrived) { loadSnapshotOver(route, forceReadPage) }
    }

    private suspend fun loadSnapshotOver(route: BotTargetRoute, forceReadPage: Boolean): M4CResult<GoatBotFullSnapshot> = coroutineScope {
        val transport = route.transportEnvId
        val connected = transport != null && runtime.isDirectlyConnected(transport)
        val directHubEnv = LiveGoatBotRouting.resolveDirectHubEnvironmentId(route, runtime)
        // A Hub behind this computer can take long to list its bots. The chat it named last is followed meanwhile.
        val expectedTid = if (connected && route.isRemoteHub) namedRawThreadId(route, cachedRemoteProfile(route)) else null
        val expectedThread = expectedTid?.let { async { openThread(route, it, forceReadPage) } }
        val profile = resolveProfile(route, refreshRemote = route.isRemoteHub && connected, settlesChat = true)
        if (!route.isRemoteHub) chatChoice.settle(chatChoice.asked, profile)
        val botKey = resolvedBotId(route, profile)
        val rawTid = activeRawThreadId(route, profile)
        if (rawTid != expectedTid) expectedThread?.cancel()
        if (rawTid != null) {
            activeScopedThreadFlow.value = HostScopedThreadId.format(route.effectiveEnvId, rawTid)
        }
        // A message kept from an earlier run of the app shows even while the computer is away.
        if (!connected && rawTid != null) openThread(route, rawTid, forceReadPage)
        if (connected) {
            coroutineScope {
                val threadDeferred = if (rawTid == expectedTid) expectedThread else rawTid?.let { async { openThread(route, it, forceReadPage) } }
                if (directHubEnv == null) {
                    cachedNotes = emptyList()
                    work.forgetLedger()
                    cachedRoutines = emptyList()
                    routinesError = null
                    cachedProposals = emptyList()
                    cachedLibraryFiles = emptyList()
                    cachedLibraryTruncated = false
                    cachedLibrarySupported = false
                    threadDeferred?.await()
                } else {
                    val notesDeferred = async { runtime.performCanonicalRpc(directHubEnv, "list_bot_notes", JSONObject().put("botId", botKey), freshCid()) }
                    val workDeferred = async { runtime.performCanonicalRpc(directHubEnv, "list_bot_work", JSONObject().put("botId", botKey), freshCid()) }
                    val schedDeferred = async { runtime.performCanonicalRpc(directHubEnv, "list_scheduled_tasks", JSONObject(), freshCid()) }
                    val proposalsDeferred = async { runtime.performCanonicalRpc(directHubEnv, "list_bot_proposals", JSONObject(), freshCid()) }
                    val filesDeferred = async { LiveGoatBotFilesClient.listBotFiles(route, runtime, ::freshCid) }
                    threadDeferred?.await()
                    (notesDeferred.await() as? CoreValueResult.Success)?.let { cachedNotes = LiveGoatBotFullSupport.parseNotes(it.value) }
                    (workDeferred.await() as? CoreValueResult.Success)?.let { work.listed(it.value, directHubEnv) }
                    when (val listed = schedDeferred.await()) {
                        is CoreValueResult.Failure -> routinesError = listed.message
                        is CoreValueResult.Success -> {
                            cachedRoutines = LiveGoatBotFullSupport.parseRoutines(listed.value, sessionAdapter, directHubEnv)
                            routinesError = null
                        }
                    }
                    (proposalsDeferred.await() as? CoreValueResult.Success)?.let { cachedProposals = LiveGoatBotFullSupport.parseProposals(it.value) }
                    (filesDeferred.await() as? M4CResult.Success)?.let { listing ->
                        cachedLibraryFiles = listing.value.files
                        cachedLibraryTruncated = listing.value.truncated
                        cachedLibrarySupported = listing.value.supported
                    }
                }
            }
        }
        if (connected && rawTid != null && pages.showsNewest(HostScopedThreadId.format(route.effectiveEnvId, rawTid))) readMarks.retry(route, rawTid)
        M4CResult.Success(buildSnapshot(route, profile))
    }

    private fun buildSnapshot(
        route: BotTargetRoute,
        profile: LiveBotProfile?,
        allowClearOverride: Boolean = true,
        expectedTabEpoch: Long = activeTabEpoch.get(),
    ): GoatBotFullSnapshot {
        val transport = route.deliveryHost(runtime)
        val ws = runtime.workspaceFlow.value
        val host = ws.hosts.firstOrNull { it.id == route.effectiveEnvId }
            ?: ws.hosts.firstOrNull { it.id == transport }
            ?: ws.hosts.firstOrNull()
        val connected = transport != null && runtime.isDirectlyConnected(transport)
        val online = connected || (transport != null && host?.id == transport && host.isOnline)
        val rawTid = activeRawThreadId(route, profile)
        val scopedKey = rawTid?.let { HostScopedThreadId.format(route.effectiveEnvId, it) }
        if (scopedKey != null && activeTabEpoch.get() == expectedTabEpoch) activeScopedThreadFlow.value = scopedKey
        val availableModels = resolveAvailableModels(route)
        val primarySessionTid = profile?.session?.takeIf { it.isNotBlank() }?.let(LiveGoatBotFullSupport::stripRawThreadId)
        val isPrimarySessionThread = rawTid == null || primarySessionTid == null || rawTid == primarySessionTid
        val selectedModel = LiveGoatBotModelSelection.resolveSelectedModel(
            scopedKey = scopedKey,
            isPrimarySessionThread = isPrimarySessionThread,
            profile = profile,
            availableModels = availableModels,
            runtime = runtime,
            pendingOverride = pendingModelOverride,
            clearOverride = { gen -> if (allowClearOverride && pendingModelOverride?.generation == gen) pendingModelOverride = null },
            envIdForDescriptors = route.effectiveEnvId ?: transport,
            fallbackEnvId = transport,
        )
        val entries = LiveGoatBotFullSupport.projectEntries(scopedKey, rawTid, runtime, optimisticMessages, cachedProposals)
        val directHubEnv = LiveGoatBotRouting.resolveDirectHubEnvironmentId(route, runtime)
        val canRelay = LiveGoatBotRelay.carrier(route, runtime) != null
        val attachmentRelayUnavailable = route.isRemoteHub &&
            (!connected || uploader == null || rawTid.isNullOrBlank() || route.attachmentOwner == null)
        val botSummary = LiveGoatBotFullSupport.matchWorkspaceBot(ws.bots, botId, route.effectiveEnvId)
        val isMember = profile?.entry?.isMain == false || (!botId.isNullOrBlank() && botId != "goat" && botSummary?.isMain != true)
        val tabs = RustWave2BotSessionAdapter.projectOpenTabs(profile)
        val titles = ws.tabTitles(tabs, route.effectiveEnvId, profile?.entry?.name)
        val openTabs = tabs.map { tab ->
            val fallback = if (tabs.size == 1) profile?.entry?.name else null
            tab.copy(title = titles[tab.threadId] ?: fallback ?: tab.title)
        }
        val activeTabId = openTabs.firstOrNull { it.threadId == rawTid }?.tabId ?: openTabs.firstOrNull()?.tabId?.takeIf { chatChoice.asked == null }
        val canReopenClosed = canRelay && profile?.chatTabs?.any { !it.closedAt.isNullOrBlank() } == true
        val activeRunId = scopedKey?.let { key ->
            val threadRunning = runtime.threadFlows[key]?.value?.isStreaming == true
            val cardRunning = ws.threads.firstOrNull { it.id == key }?.isRunning == true
            if (threadRunning || cardRunning) key else null
        }
        val deferredSwitch = LiveGoatBotModelSelection.resolveDeferredSwitch(
            scopedKey = scopedKey,
            isPrimarySessionThread = isPrimarySessionThread,
            activeRunId = activeRunId,
            profile = profile,
            availableModels = availableModels,
            runtime = runtime,
            pendingDeferred = pendingDeferredSwitch,
            clearDeferred = { pendingDeferredSwitch = null },
        )
        val hasMore = scopedKey?.let(pages::hasMore) == true
        val botKey = resolvedBotId(route, profile).also { work.update(runtime, route.effectiveEnvId, directHubEnv, it, scopedKey, profile.chatThreadIds(rawTid)) }
        val activeWork = LiveGoatBotFullSupport.buildActiveWork(work.tasks, ws.threads, botKey, rawTid, route.effectiveEnvId)
        return GoatBotFullSnapshot(
            botName = profile?.entry?.name ?: botSummary?.name ?: "GOAT Bot",
            machineName = host?.name ?: ws.activeEnvironmentName ?: "Host",
            isOnline = online,
            entries = entries,
            routines = cachedRoutines,
            routinesKnown = routinesError == null,
            routinesError = routinesError,
            isMember = isMember,
            chatTabsSupported = canRelay,
            canReopenClosedChat = canReopenClosed,
            libraryFiles = cachedLibraryFiles,
            librarySupported = cachedLibrarySupported,
            libraryTruncated = cachedLibraryTruncated,
            memoryNotes = cachedNotes,
            attachmentsSupported = !attachmentRelayUnavailable && rawTid != null && (connected || transport != null && uploader != null),
            attachmentRelayUnavailable = attachmentRelayUnavailable,
            canResetSession = rawTid != null && canRelay,
            addressesBots = !route.isRemoteHub,
            canResetBotMemory = canRelay,
            activeRunId = activeRunId,
            availableModels = availableModels,
            selectedModel = selectedModel,
            deferredModelSwitch = deferredSwitch,
            canQueueOffline = rawTid != null && transport != null,
            followUpDefault = LiveGoatBotParityCalls.followUpDefault(settingsService),
            availability = if (online) GoatBotAvailability.READY else GoatBotAvailability.OFFLINE,
            environmentId = route.effectiveEnvId,
            computersCount = ws.hosts.size,
            hiddenSuggestions = hiddenSuggestions.toSet(),
            taskSearchSupported = true,
            workTasks = work.tasks,
            hasMoreHistory = hasMore,
            historyFailed = scopedKey?.let(pages::failed) == true,
            chatTabs = openTabs,
            activeChatTabId = activeTabId,
            avatar = profile?.entry?.avatar ?: botSummary?.avatar.orEmpty(),
            avatarColor = profile?.entry?.avatarColor ?: botSummary?.avatarColor,
            avatarImageUrl = profile?.entry?.avatarImageUrl ?: botSummary?.avatarImageUrl,
            avatarCrop = profile?.entry?.avatarCrop ?: botSummary?.avatarCrop,
            face = scopedKey?.let { chatFaceInput(ws.threads, it) },
            botId = botKey,
            activeThreadId = rawTid,
            proactive = cachedProactive,
            activeWork = activeWork,
            botPurpose = profile?.entry?.purpose,
        ).let { LiveGoatBotParityCalls.withHostLink(it, route, profile, runtime) }.also { lastSnapshot = it }
    }

    override suspend fun sendMessage(text: String): M4CResult<GoatBotFullSnapshot> =
        sendMessageInternal(text = text, attachments = emptyList())

    override suspend fun uploadAttachments(attachments: List<GoatBotDraftAttachment>) = uploadInternal(attachments, null)

    override suspend fun uploadAttachments(attachments: List<GoatBotDraftAttachment>, context: GoatBotSendContext) = uploadInternal(attachments, context)

    private suspend fun uploadInternal(attachments: List<GoatBotDraftAttachment>, context: GoatBotSendContext?): M4CResult<List<GoatBotDraftAttachment>> {
        val route = resolveRoute()
        val rawTid = activeRawThreadId(route, resolveProfile(route, refreshRemote = false))
        return LiveGoatBotSendAndProactive.uploadAttachments(
            attachments, route, rawTid, runtime, uploader, uploadedAttachments, settingsService.contextProvider()?.resources, context,
        )
    }

    override suspend fun sendMessageWithAttachments(text: String, attachments: List<GoatBotDraftAttachment>) = sendMessageInternal(text, attachments)

    override suspend fun sendMessageWithContext(text: String, attachments: List<GoatBotDraftAttachment>, context: GoatBotSendContext) =
        sendMessageInternal(text, attachments, context)

    private suspend fun sendMessageInternal(text: String, attachments: List<GoatBotDraftAttachment>, context: GoatBotSendContext? = null): M4CResult<GoatBotFullSnapshot> {
        val route = resolveRoute()
        val profile = resolveProfile(route, refreshRemote = route.isRemoteHub && cachedRemoteProfile(route) == null)
        val rawTid = activeRawThreadId(route, profile)
        if (rawTid == null && profile == null && botId.isNullOrBlank() && route.hostStatus?.poolMain == null) {
            // A former main keeps its id as a member, so the usual id of a main names nobody until the computer does.
            return M4CResult.Failure(M4CServiceError.ValidationFailed("Bot session thread is not ready yet."))
        }
        return LiveGoatBotSendAndProactive.sendMessage(
            text = text, attachments = attachments, route = route, profile = profile,
            botKey = resolvedBotId(route, profile), rawTid = rawTid,
            runtime = runtime, uploadedAttachments = uploadedAttachments,
            optimisticMessages = optimisticMessages, freshCid = ::freshCid,
            buildResult = { buildSnapshot(route, profile) },
            context = context,
        )
    }

    override suspend fun resetSession(): M4CResult<GoatBotFullSnapshot> {
        val route = resolveRoute()
        val carrier = LiveGoatBotRelay.carrier(route, runtime) ?: return needsDirectHub("Resetting bot session")
        val profile = resolveProfile(route, refreshRemote = false)
        val rawTid = activeRawThreadId(route, profile)
            ?: return M4CResult.Failure(M4CServiceError.ValidationFailed("Bot session thread is not ready yet."))
        val cid = freshCid()
        // The relay checks the Hub thread itself, so this frame carries the machine alone (phone_roster.rs).
        val params = carrier.address(LiveGoatBotFrameBuilders.clearSessionParams(sessionAdapter, cid, rawTid), withOwner = false)
        return when (val res = runtime.performCanonicalRpc(carrier.environmentId, "clear_session", params, cid)) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> {
                val scopedKey = HostScopedThreadId.format(route.effectiveEnvId, rawTid)
                val maxSeq = runtime.threadFlows[scopedKey]?.value?.items?.mapNotNull { it.seq }?.maxOrNull() ?: 0L
                val marker = GoatBotSessionCleared.parseClearSessionRpcResult(res.value, maxSeq + 1L, runtime.clockMs())
                val bucket = sessionClearedMarkersByThread.getOrPut(scopedKey) { ArrayList() }
                synchronized(bucket) { if (bucket.none { it.id == marker.id }) bucket.add(marker) }
                LiveGoatBotFrameBuilders.appendSessionClearedMarkerToFlow(runtime, scopedKey, marker)
                loadSnapshotInternal(forceReadPage = true)
            }
        }
    }

    /** Reads the live open approval from the active thread flow so biometric verification can confirm it hasn't changed (`S3-02`). */
    override suspend fun readApproval(requestId: String): M4CResult<GoatBotApprovalRequest?> {
        val route = resolveRoute()
        val profile = resolveProfile(route, refreshRemote = false)
        val rawTid = activeRawThreadId(route, profile) ?: return M4CResult.Success(null)
        val scopedKey = HostScopedThreadId.format(route.effectiveEnvId, rawTid)
        return M4CResult.Success(LiveGoatBotFullSupport.findOpenApproval(scopedKey, requestId, runtime))
    }

    override suspend fun respondToApproval(requestId: String, optionId: String): M4CResult<GoatBotFullSnapshot> {
        val route = resolveRoute()
        val rawTid = activeRawThreadId(route, resolveProfile(route, refreshRemote = false)) ?: requestId
        val decision = if (optionId in STANDARD_APPROVAL_OUTCOMES) optionId else "decided"
        val params = LiveGoatBotFrameBuilders.respondApprovalParams(sessionAdapter, freshCid(), rawTid, requestId, decision, optionId)
            .withRoute(route, runtime, includeExpectedPoolOwner = false)
        return rpcThenSnapshot(route.transportEnvId, LiveGoatCoreClient.METHOD_RESOLVE_REQUEST, params)
    }

    private fun directHubEnvOrNull(): String? = LiveGoatBotRouting.resolveDirectHubEnvironmentId(resolveRoute(), runtime)

    private fun needsDirectHub(action: String): M4CResult.Failure {
        val route = resolveRoute()
        if (!route.isRemoteHub) return M4CResult.Failure(M4CServiceError.Offline("No host connected."))
        return M4CResult.Failure(M4CServiceError.ValidationFailed("$action requires connecting directly to ${LiveGoatBotRouting.hubDisplayName(route, runtime)}."))
    }

    override suspend fun resolveProposal(proposalId: String, accept: Boolean): M4CResult<GoatBotFullSnapshot> {
        val targetEnv = directHubEnvOrNull() ?: return needsDirectHub("Resolving bot proposals")
        return rpcThenSnapshot(targetEnv, "resolve_bot_proposal", JSONObject().put("proposalId", proposalId).put("accept", accept))
    }

    override suspend fun answerQuestion(messageId: String, optionIndex: Int) = sendAnswer(messageId) { ask -> ask.optionAt(optionIndex)?.let { ask.answeredWith(it.answerValue()) } }

    override suspend fun answerQuestionFreeform(messageId: String, text: String) = sendAnswer(messageId, isOwnWords = true) { ask -> text.trim().takeIf { it.isNotEmpty() }?.let(ask::answeredWith) }

    override suspend fun answerQuestionForm(messageId: String, answers: Map<String, List<String>>) = sendAnswer(messageId) { answers.takeIf { it.isNotEmpty() } }

    private suspend fun sendAnswer(messageId: String, isOwnWords: Boolean = false, answersTo: (InlineAskPayload) -> Map<String, List<String>>?): M4CResult<GoatBotFullSnapshot> {
        val route = resolveRoute()
        return LiveGoatBotSendAndProactive.sendAnswer(route, activeRawThreadId(route, resolveProfile(route, refreshRemote = false)) ?: messageId, messageId, isOwnWords, runtime, freshCid(), answersTo) ?: loadSnapshot()
    }

    override suspend fun markVisited(threadId: String, visitedAtMillis: Long) {
        val rawTid = LiveGoatBotFullSupport.stripRawThreadId(threadId)
        if (rawTid.isBlank()) return
        val route = resolveRoute()
        readMarks.read(route, rawTid, visitedAtMillis, pages.showsNewest(HostScopedThreadId.format(route.effectiveEnvId, rawTid)))
    }

    override suspend fun setRoutineEnabled(routineId: String, enabled: Boolean): M4CResult<GoatBotFullSnapshot> {
        val targetEnv = directHubEnvOrNull() ?: return needsDirectHub("Managing routines")
        return when (val res = settingsService.setScheduledTaskEnabled(targetEnv, routineId, enabled)) {
            is M4CResult.Failure -> res; is M4CResult.Success -> loadSnapshot()
        }
    }

    override suspend fun runRoutineNow(routineId: String): M4CResult<GoatBotFullSnapshot> {
        val targetEnv = directHubEnvOrNull() ?: return needsDirectHub("Running routines")
        return when (val res = settingsService.runScheduledTaskNow(targetEnv, routineId)) {
            is M4CResult.Failure -> res; is M4CResult.Success -> loadSnapshot()
        }
    }

    override suspend fun saveCheckIn(context: BotRoutineContext, request: ScheduledTaskUpsertRequest): M4CResult<GoatBotFullSnapshot> {
        val targetEnv = directHubEnvOrNull() ?: return needsDirectHub("Managing routines")
        return when (val res = settingsService.upsertScheduledTask(targetEnv, request)) {
            is M4CResult.Failure -> res; is M4CResult.Success -> loadSnapshot()
        }
    }

    override suspend fun deleteRoutine(context: BotRoutineContext, routineId: String): M4CResult<GoatBotFullSnapshot> {
        val targetEnv = directHubEnvOrNull() ?: return needsDirectHub("Managing routines")
        return when (val res = settingsService.deleteScheduledTask(targetEnv, routineId)) {
            is M4CResult.Failure -> res; is M4CResult.Success -> loadSnapshot()
        }
    }

    override suspend fun openNewChat() = switchChatTab("open")
    override suspend fun reopenClosedChat() = switchChatTab("reopen")
    override suspend fun closeChatTab(threadId: String): M4CResult<GoatBotFullSnapshot> {
        val cleanTid = LiveGoatBotFullSupport.stripRawThreadId(threadId)
        return if (cleanTid.isBlank()) M4CResult.Failure(M4CServiceError.ValidationFailed("Missing chat tab thread id."))
        else switchChatTab("close", closeThreadId = cleanTid)
    }

    override suspend fun renameChatTab(threadId: String, title: String): M4CResult<GoatBotFullSnapshot> {
        val route = resolveRoute()
        val params = JSONObject().put("threadId", LiveGoatBotFullSupport.stripRawThreadId(threadId)).put("title", title.trim())
            .withRoute(route, runtime, includeExpectedPoolOwner = false)
        return rpcThenSnapshot(route.transportEnvId, "rename_thread", params)
    }

    private suspend fun switchChatTab(op: String, closeThreadId: String? = null): M4CResult<GoatBotFullSnapshot> { activeTabEpoch.incrementAndGet()
        val route = resolveRoute()
        val carrier = LiveGoatBotRelay.carrier(route, runtime) ?: return needsDirectHub("Managing chat tabs")
        val profile = resolveProfile(route, refreshRemote = false)
        val cid = freshCid()
        val params = runCatching {
            LiveGoatBotFrameBuilders.botChatTabParams(
                sessionAdapter, cid, resolvedBotId(route, profile), op, closeThreadId,
                profile?.session?.let(LiveGoatBotFullSupport::stripRawThreadId),
            )
        }.getOrElse { return M4CResult.Failure(M4CServiceError.ValidationFailed(it.message ?: "Invalid chat tab operation.")) }
        return when (val res = runtime.performCanonicalRpc(carrier.environmentId, "bot_chat_tab", carrier.address(params, withOwner = true), cid)) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> {
                if (op == "close" && chatChoice.threadId == closeThreadId) {
                    chatChoice.pick(profile?.session?.let(LiveGoatBotFullSupport::stripRawThreadId))
                } else {
                    runCatching { JSONObject(res.value).string("threadId") }.getOrNull()?.let { nextTid ->
                        chatChoice.pick(LiveGoatBotFullSupport.stripRawThreadId(nextTid))
                        synchronized(optimisticMessages) { optimisticMessages.clear() }
                    }
                }
                loadSnapshotInternal(forceReadPage = true)
            }
        }
    }

    override suspend fun resetBotMemory(): M4CResult<GoatBotFullSnapshot> {
        val route = resolveRoute()
        val carrier = LiveGoatBotRelay.carrier(route, runtime) ?: return needsDirectHub("Resetting bot memory")
        val profile = resolveProfile(route, refreshRemote = false)
        val params = LiveGoatBotFrameBuilders.resetBotMemoryParams(sessionAdapter, freshCid(), resolvedBotId(route, profile))
        return rpcThenSnapshot(carrier.environmentId, "reset_bot_memory", carrier.address(params, withOwner = true))
    }

    // ---- Proactive Bot (`proactive_action`; S3-08) ----

    override suspend fun loadProactiveBriefings(limit: Int) = performProactiveAction(JSONObject().put("action", "list_briefings").put("limit", limit.coerceIn(1, 50)))
    override suspend fun runProactiveNow(forceIncludeRecent: Boolean) = performProactiveAction(JSONObject().put("action", "run_now").put("forceIncludeRecent", forceIncludeRecent))
    override suspend fun dismissProactiveBriefing(briefingId: String) = performProactiveAction(JSONObject().put("action", "dismiss_briefing").put("briefingId", briefingId))
    override suspend fun markProactiveBriefingRead(briefingId: String) = performProactiveAction(JSONObject().put("action", "mark_briefing_read").put("briefingId", briefingId))
    override suspend fun snoozeProactiveItem(causeKey: String, untilMs: Long) = performProactiveAction(JSONObject().put("action", "snooze_item").put("causeKey", causeKey).put("untilMs", untilMs))
    override suspend fun muteProactiveSource(kind: GoatBotProactiveSourceKind, sourceId: String, muted: Boolean) = performProactiveAction(JSONObject().put("action", "mute_source").put("kind", kind.wire).put("sourceId", sourceId).put("muted", muted))
    override suspend fun discardProactiveDraft(draftId: String) = performProactiveAction(JSONObject().put("action", "discard_draft").put("draftId", draftId))
    override suspend fun prepareProactiveDraftSend(draftId: String): M4CResult<GoatBotProactiveDraftChallenge> = LiveGoatBotSendAndProactive.prepareProactiveDraftSend(draftId, resolveRoute(), runtime, ::freshCid)
    override suspend fun sendProactiveDraftConfirmed(draftId: String, approvalNonce: String, expectedChannelId: String, expectedThreadTs: String?, text: String): M4CResult<GoatBotProactiveState> =
        performProactiveAction(LiveGoatBotSendAndProactive.buildConfirmDraftAction(draftId, approvalNonce, expectedChannelId, expectedThreadTs, text))

    private suspend fun performProactiveAction(actionObj: JSONObject): M4CResult<GoatBotProactiveState> =
        LiveGoatBotSendAndProactive.performProactiveAction(actionObj, resolveRoute(), runtime, cachedProactive, ::freshCid) {
            cachedProactive = it
        }

    override suspend fun stopActiveRun(): M4CResult<GoatBotFullSnapshot> {
        val route = resolveRoute()
        val rawTid = activeRawThreadId(route, resolveProfile(route, refreshRemote = false)) ?: return refreshFromLocalState()
        return rpcThenSnapshot(route.transportEnvId, LiveGoatCoreClient.METHOD_STOP_THREAD, JSONObject().put("threadId", rawTid).withRoute(route, runtime, includeExpectedPoolOwner = false))
    }

    override suspend fun createRoutine(prompt: String): M4CResult<GoatBotFullSnapshot> {
        val targetEnv = directHubEnvOrNull() ?: return needsDirectHub("Creating routines")
        val params = LiveGoatBotFrameBuilders.createRoutineParams(sessionAdapter, freshCid(), prompt)
        return rpcThenSnapshot(targetEnv, "create_scheduled_task", params)
    }

    override suspend fun selectModel(selection: ComposerSelection): M4CResult<GoatBotFullSnapshot> {
        val route = resolveRoute()
        val profile = resolveProfile(route, refreshRemote = false)
        val rawTid = activeRawThreadId(route, profile)
        val primarySessionTid = profile?.session?.takeIf { it.isNotBlank() }?.let(LiveGoatBotFullSupport::stripRawThreadId)
        val isPrimarySessionThread = rawTid == null || primarySessionTid == null || rawTid == primarySessionTid
        return LiveGoatBotModelSelection.performSelectModel(
            selection = selection,
            route = route,
            profile = profile,
            botKey = resolvedBotId(route, profile),
            rawTid = rawTid,
            isPrimarySessionThread = isPrimarySessionThread,
            available = resolveAvailableModels(route),
            runtime = runtime,
            generationCounter = modelSelectGeneration,
            freshCid = ::freshCid,
            onCacheRemoteProfile = { parsedBot ->
                val transport = route.transportEnvId
                if (transport != null && !route.targetNodeId.isNullOrBlank()) {
                    val key = "$transport|${route.targetNodeId}"
                    remoteProfilesByKey[key] = remoteProfilesByKey[key].orEmpty()
                        .filterNot { it.entry.id == parsedBot.entry.id } + parsedBot
                }
            },
            onSetOverride = { pendingModelOverride = it },
            onClearOverrideIfGeneration = { gen -> if (pendingModelOverride?.generation == gen) pendingModelOverride = null },
            onSetDeferred = { pendingDeferredSwitch = it }, pendingOverride = pendingModelOverride,
            relayedModeRefusal = { settingsService.text(R.string.b25_bot_mode_direct_only, "Connect to this computer directly to change the permission mode.") },
            buildResult = { nextProfile -> buildSnapshot(route, nextProfile, allowClearOverride = false) },
        )
    }

    override suspend fun searchBotTasks(query: String): M4CResult<GoatBotTaskSearchResult> =
        M4CResult.Success(GoatBotHomeWorkLogic.filterTasks((lastSnapshot ?: (loadSnapshot() as? M4CResult.Success)?.value)?.workTasks.orEmpty(), query))

    override suspend fun stopFollowingThread(environmentId: String, threadId: String): M4CResult<GoatBotFullSnapshot> =
        M4CResult.Failure(M4CServiceError.ValidationFailed("Stopping followed channel threads is not supported by this host."))

    override suspend fun hideSuggestion(suggestionId: GoatBotSuggestionId): M4CResult<GoatBotFullSnapshot> {
        hiddenSuggestions.add(suggestionId)
        return refreshFromLocalState()
    }

    override suspend fun loadTaskPeek(taskId: String): M4CResult<GoatBotTaskPeek?> {
        val task = lastSnapshot?.workTasks?.firstOrNull { it.taskId == taskId } ?: return M4CResult.Success(null)
        val activity = task.activityPreview.ifEmpty {
            val ref = task.threads.firstOrNull()
            val scopedKey = ref?.let { HostScopedThreadId.format(it.environmentId.ifBlank { lastSnapshot?.environmentId }, it.threadId) }
            scopedKey?.let { runtime.threadFlows[it]?.value?.items }.orEmpty().take(6).asReversed().mapNotNull { item ->
                item.body.takeIf { it.isNotBlank() }?.let { GoatBotPeekActivityItem.Message(item.id, GoatBotUserText.shown(it)) }
            }
        }
        return M4CResult.Success(GoatBotTaskPeek(task.taskId, activity, task.threads))
    }

    override suspend fun loadAvatarImage(url: String): ByteArray? {
        val canonicalUrl = validateBotAvatarPath(url) ?: return null
        val http = penHttp ?: return null
        val route = resolveRoute()
        val transport = route.transportEnvId ?: return null
        if (!runtime.isDirectlyConnected(transport)) return null
        val machineNodeId = route.targetNodeId?.takeIf { route.isRemoteHub && it.isNotBlank() }
        return try {
            avatarCache.getOrFetch(route.effectiveEnvId ?: transport, canonicalUrl) { http.image(transport, canonicalUrl, machineNodeId = machineNodeId) }
        } catch (c: CancellationException) { throw c } catch (_: Exception) { null }
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    override fun observeUpdates(): Flow<Unit> = activeScopedThreadFlow.withIndex().flatMapLatest { (index, scopedKey) ->
        // The state of an open chat is news as well: it may have moved before this listened to it, and a chat that is opened
        // again shows from it.
        fun Flow<*>.news(): Flow<Unit> = (if (index > 0 || scopedKey != null) this else drop(1)).map { }
        val rawActiveId = scopedKey?.let(LiveGoatBotFullSupport::stripRawThreadId)
        val envId = scopedKey?.let { HostScopedThreadId.parse(it).environmentId.ifBlank { null } } ?: rosterEnvironmentId
        val workspaceUpdates = runtime.workspaceFlow.map { ws ->
            // A title can arrive after the run ends, including on another open tab.
            Triple(
                LiveGoatBotFullSupport.activeWorkSignature(ws.threads, botId ?: "goat", rawActiveId, envId),
                scopedKey?.let { chatFaceInput(ws.threads, it) },
                lastSnapshot?.let { ws.tabTitles(it.chatTabs, envId, it.botName) },
            )
        }.distinctUntilChanged().news()
        val base = mutableListOf(
            runtime.frames.botRoster.machines.drop(1).map { Unit }, runtime.frames.botRoster.syncVersion.drop(1).map { Unit },
            runtime.frames.fleetVersion.drop(1).map { Unit }, runtime.frames.usageAndCatalog.providersVersion.drop(1).map { Unit }, workspaceUpdates, runtime.frames.botWorkByBotKey.drop(1).map { Unit }, runtime.frames.proactiveStatusByEnv.drop(1).map { Unit },
        )
        if (scopedKey != null) {
            base.add(runtime.threadFlows.getOrPut(scopedKey) { MutableStateFlow(runtime.defaultThreadSnapshot(scopedKey)) }.news())
            base.add(ServerQueueAndHoldStore.observe(scopedKey).news())
        }
        merge(*base.toTypedArray())
    }

    override fun observeLink(): Flow<GoatBotLink> =
        // A new socket may be up before its status and its bot list confirm the computer that carries this chat.
        combine(runtime.fastRecovery.isForeground, runtime.fastRecovery.connections, runtime.frames.fleetVersion, runtime.frames.botRoster.machines) { isForeground, connections, _, _ ->
            GoatBotLink(isForeground, resolveRoute().transportEnvId?.let(connections::get) ?: 0L)
        }.distinctUntilChanged()

    private suspend fun rpcThenSnapshot(envId: String?, method: String, params: JSONObject): M4CResult<GoatBotFullSnapshot> =
        when (val res = runtime.performCanonicalRpc(envId, method, params, freshCid())) {
            is CoreValueResult.Failure -> res.toM4c(); is CoreValueResult.Success -> loadSnapshot()
        }

    companion object {
        private val STANDARD_APPROVAL_OUTCOMES = setOf("accept", "acceptForSession", "acceptAlways", "decline", "cancel")
    }
}
