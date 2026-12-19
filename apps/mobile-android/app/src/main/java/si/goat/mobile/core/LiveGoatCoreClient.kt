package si.goat.mobile.core

import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.core.pairing.LivePairingHost
import si.goat.mobile.core.pairing.PairingHost
import si.goat.mobile.cutover.SecureSecretStore
import si.goat.mobile.lifecycle.GoatLifecycleParticipant
import si.goat.mobile.lifecycle.GoatMemoryTrimParticipant
import si.goat.mobile.lifecycle.MemoryPressureLevel
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap

/**
 * Real-hub `M1-INT` Megazord implementation of [GoatCoreClient] on Android.
 *
 * Implements all 5 priority E2E real-hub paths end-to-end against `NativeClientHandle`:
 * 1. Pairing (`PenPairingService` + `open_managed_socket` over Pen Noise IKpsk2)
 * 2. Thread list (hot-shell `shell-store.sqlite` paint + live `subscribe_cards`/`subscribe_inbox`)
 * 3. Thread feed (`set_active_surface` + `subscribe_thread` + `read_page` + `VisibleThreadDelta`)
 * 4. Message send (Rust send-first `ComposerOutboxHandle` + canonical `send_input` / reconnect flush)
 * 5. Inbox approvals & questions (canonical `resolve_request`, `snooze_thread`, `unsnooze_thread`, `mark_read`)
 */
class LiveGoatCoreClient(
    override val penChannel: PenChannel,
    private val bridge: NativeClientBridge,
    secretStore: SecureSecretStore? = null,
    ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
    private val clockMs: () -> Long = { System.currentTimeMillis() },
) : GoatCoreClient, GoatLifecycleParticipant, GoatMemoryTrimParticipant {

    private val threadFlows = ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>()
    private val streamingDeltaFlows = ConcurrentHashMap<String, MutableStateFlow<String>>()

    @Volatile
    private var lastForegroundSurface: NativeClientSurface = NativeClientSurface.Workspace

    private val _workspace = MutableStateFlow(
        WorkspaceSnapshot(
            connectionState = CoreConnectionState.Disconnected,
            activeEnvironmentName = null,
            accountInitial = "G",
            needsYouCount = 0,
            bots = emptyList(),
            threads = emptyList(),
            inboxItems = emptyList(),
            librarySections = UnboundGoatCoreClient.DEFAULT_LIBRARY_SECTIONS,
            hosts = emptyList(),
            cacheSummary = ClientCacheSummary(),
        ),
    )
    override val workspace: StateFlow<WorkspaceSnapshot> = _workspace.asStateFlow()

    private val _pairingState = MutableStateFlow<PairingState>(PairingState.Ready)
    override val pairingState: StateFlow<PairingState> = _pairingState.asStateFlow()

    private val _preferences = MutableStateFlow(AppPreferences())
    override val preferences: StateFlow<AppPreferences> = _preferences.asStateFlow()

    private lateinit var pairingController: LiveGoatCoreClientPairing

    private val runtime = LiveGoatCoreClientRuntime(
        penChannel = penChannel,
        bridge = bridge,
        workspaceFlow = _workspace,
        pairingFlow = _pairingState,
        threadFlows = threadFlows,
        streamingDeltaFlows = streamingDeltaFlows,
        hostLookup = { pairingController.getHost(it) },
        allHostsProvider = { pairingController.allHosts() },
        reconnectHostCallback = { host -> pairingController.openManagedSocketForHost(host) },
        ioDispatcher = ioDispatcher,
        clockMs = clockMs,
    )

    private val devSurfaces = LiveGoatCoreClientDevSurfaces(
        performRpc = { envId, method, params, cid -> runtime.performCanonicalRpc(envId, method, params, cid) },
        subscribeTopic = { scopeId, envId, topic, params -> runtime.subscribeOnHost(scopeId, envId, topic, params) },
        sendFireAndForget = { envId, frame -> runtime.sendFireAndForgetFrame(envId, frame) },
    )

    init {
        pairingController = LiveGoatCoreClientPairing(
            bridge = bridge,
            penChannel = penChannel,
            secretStore = secretStore,
            onPairingState = { _pairingState.value = it },
            onHostPaired = { host ->
                runtime.activeEnvironmentId = host.environmentId
                runtime.rebuildHostList()
            },
            onOpenManagedSocket = { host, identity -> runtime.openManagedSocket(host, identity) },
            ioDispatcher = ioDispatcher,
            clockMs = clockMs,
        )
        runCatching { bridge.subscribeWake { _, _ -> runtime.scheduleDrain() } }
        runtime.paintHotShellFromCache()
        runtime.scope.launch {
            val hosts = pairingController.loadPersistedHosts()
            if (hosts.isEmpty()) return@launch
            if (runtime.activeEnvironmentId == null) {
                runtime.activeEnvironmentId = hosts.first().environmentId
            }
            runtime.rebuildHostList()
            hosts.firstOrNull()?.let { host ->
                runCatching { pairingController.openManagedSocketForHost(host) }
            }
        }
        runtime.scheduleDrain()
    }

    override val pairingHost: PairingHost by lazy {
        LivePairingHost(
            scope = runtime.scope,
            workspaceFlow = workspace,
            pairingController = pairingController,
            isConnected = { envId -> runtime.isConnected(envId) },
            isAuthExpired = { _workspace.value.connectionState is CoreConnectionState.AuthExpired },
            onSelectHost = { envId -> switchActiveHost(envId) },
            onReconnectHost = { envId -> reconnectHostById(envId) },
            onForgetHost = { envId -> removeHost(envId) },
            clockMs = clockMs,
        )
    }

    private suspend fun reconnectHostById(envId: String): CoreActionResult {
        val host = pairingController.getHost(envId) ?: return CoreActionResult.Unavailable("Host metadata not found.")
        runtime.clearUserDisconnected(envId)
        return try {
            pairingController.openManagedSocketForHost(host)
            CoreActionResult.Accepted
        } catch (error: Throwable) {
            CoreActionResult.Unavailable("Reconnect failed (${error::class.simpleName}).")
        }
    }

    fun ffiMetricsSnapshot(): FfiBoundaryMetricsSnapshot =
        runCatching { bridge.ffiMetrics() }.getOrDefault(FfiBoundaryMetricsSnapshot())

    internal fun scheduleDrain() = runtime.scheduleDrain()

    // ---- Path 3: Thread Feed observation ----

    override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val flow = threadFlows.getOrPut(scoped.compositeId) {
            MutableStateFlow(runtime.defaultThreadSnapshot(scoped.compositeId))
        }
        if (scoped.environmentId.isNotEmpty() && scoped.threadId.isNotEmpty()) {
            val surface = NativeClientSurface.Thread(scoped.environmentId, scoped.threadId)
            lastForegroundSurface = surface
            runCatching { bridge.setActiveSurface(surface, clockMs()) }
            runtime.ensureThreadSubscribed(scoped)
        }
        return flow.asStateFlow()
    }

    override fun observeStreamingDelta(threadId: String): StateFlow<String> {
        val scoped = runtime.resolveScopedThreadId(threadId)
        return streamingDeltaFlows.getOrPut(scoped.compositeId) { MutableStateFlow("") }.asStateFlow()
    }

    // ---- Path 1 & 2: Workspace & Pairing ----

    override suspend fun refreshWorkspace(): CoreActionResult {
        val attached = runtime.resolveAttachedSocket(null)
            ?: return CoreActionResult.Unavailable("No paired host is connected.")
        runtime.onHostConnected(attached)
        runtime.paintHotShellFromCache()
        return CoreActionResult.Accepted
    }

    override suspend fun submitPairingLink(rawLink: String): CoreActionResult =
        pairingController.submitPairingLink(rawLink)

    override suspend fun switchActiveHost(hostId: String): CoreActionResult {
        val host = pairingController.getHost(hostId)
            ?: return CoreActionResult.Rejected("Unknown host '$hostId'.")
        runtime.activeEnvironmentId = host.environmentId
        runtime.rebuildHostList()
        if (!runtime.isConnected(host.environmentId)) {
            runCatching { pairingController.openManagedSocketForHost(host) }
        }
        return CoreActionResult.Accepted
    }

    override suspend fun reconnectActiveHost(): CoreActionResult {
        val envId = runtime.activeEnvironmentId ?: return CoreActionResult.Unavailable("No host selected.")
        return reconnectHostById(envId)
    }

    override suspend fun disconnectHost(hostId: String): CoreActionResult {
        runtime.markUserDisconnected(hostId)
        val attached = runtime.removeAttachedSocket(hostId)
        if (attached != null) {
            bridge.closePenSocket(attached.socketId, 1000, "user_disconnect")
            bridge.onSocketClosed(hostId, attached.socketId, attached.attachmentEpoch, 1000, "user_disconnect", clockMs())
        }
        runtime.rebuildHostList()
        return CoreActionResult.Accepted
    }

    override suspend fun removeHost(hostId: String): CoreActionResult {
        disconnectHost(hostId)
        pairingController.removeHost(hostId)
        runtime.frames.clearEnvironment(hostId)
        if (runtime.activeEnvironmentId == hostId) {
            runtime.activeEnvironmentId = pairingController.allHosts().firstOrNull()?.environmentId
        }
        runtime.rebuildHostList()
        return CoreActionResult.Accepted
    }

    override suspend fun launchBotQuickPrompt(botId: String, prompt: String): Pair<CoreActionResult, String?> {
        if (prompt.isBlank()) return CoreActionResult.Rejected("Enter a prompt to launch this bot.") to null
        return startThreadRpc(JSONObject().apply { put("kind", "bot"); put("botId", botId); put("text", prompt.trim()) })
    }

    override suspend fun createThread(title: String?, botId: String?): Pair<CoreActionResult, String?> {
        val params = JSONObject().apply {
            put("kind", if (!botId.isNullOrBlank()) "bot" else "user")
            if (!title.isNullOrBlank()) put("title", title.trim())
            if (!botId.isNullOrBlank()) put("botId", botId)
        }
        return startThreadRpc(params)
    }

    override suspend fun toggleThreadPin(threadId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val pinned = _workspace.value.threads.firstOrNull { it.id == scoped.compositeId }?.isPinned == true
        val method = if (pinned) METHOD_UNPIN_THREAD else METHOD_PIN_THREAD
        return rpcToAction(scoped.environmentId.ifBlank { null }, method, JSONObject().apply { put("threadId", scoped.threadId) })
    }

    override suspend fun setThreadArchived(threadId: String, archived: Boolean): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = JSONObject().apply {
            put("threadId", scoped.threadId)
            put("archived", archived)
        }
        return rpcToAction(scoped.environmentId.ifBlank { null }, METHOD_ARCHIVE_THREAD, params)
    }

    override suspend fun loadMoreThreads(): CoreActionResult {
        runtime.paintHotShellFromCache()
        return CoreActionResult.Accepted
    }

    // ---- Path 5: Inbox Approvals & Questions ----

    override suspend fun respondToInboxItem(itemId: String, approve: Boolean): CoreActionResult {
        val meta = runtime.inboxResolutionMeta(itemId)
        val threadTarget = if (meta == null) runtime.threadRequestTarget(itemId) else null
        val fallbackScoped = _workspace.value.inboxItems.firstOrNull { it.id == itemId }?.threadId?.let(runtime::resolveScopedThreadId)
        val envId = meta?.environmentId?.ifBlank { null } ?: threadTarget?.first?.ifBlank { null } ?: fallbackScoped?.environmentId?.ifBlank { null }
        val rawThreadId = meta?.threadId?.takeIf { it.isNotEmpty() } ?: threadTarget?.second?.takeIf { it.isNotEmpty() } ?: fallbackScoped?.threadId?.takeIf { it.isNotEmpty() }
            ?: return CoreActionResult.Rejected("Cannot resolve approval: thread context is unavailable.")
        val requestId = meta?.requestId?.takeIf { it.isNotEmpty() } ?: itemId
        val params = JSONObject().apply {
            put("threadId", rawThreadId); put("requestId", requestId); put("outcome", if (approve) "accept" else "decline")
        }
        return resolveRequestOrQueue(envId, rawThreadId, params)
    }

    override suspend fun answerInboxQuestion(itemId: String, answer: String): CoreActionResult {
        val trimmed = answer.trim()
        if (trimmed.isEmpty()) return CoreActionResult.Rejected("Enter an answer before submitting.")
        val meta = runtime.inboxResolutionMeta(itemId)
        val threadTarget = if (meta == null) runtime.threadRequestTarget(itemId) else null
        val fallbackScoped = _workspace.value.inboxItems.firstOrNull { it.id == itemId }?.threadId?.let(runtime::resolveScopedThreadId)
        val envId = meta?.environmentId?.ifBlank { null } ?: threadTarget?.first?.ifBlank { null } ?: fallbackScoped?.environmentId?.ifBlank { null }
        val rawThreadId = meta?.threadId?.takeIf { it.isNotEmpty() } ?: threadTarget?.second?.takeIf { it.isNotEmpty() } ?: fallbackScoped?.threadId?.takeIf { it.isNotEmpty() }
            ?: return CoreActionResult.Rejected("Cannot answer question: thread context is unavailable.")
        val requestId = meta?.requestId?.takeIf { it.isNotEmpty() } ?: itemId
        val matchedOptionId = meta?.options?.firstOrNull { (id, label) ->
            id.equals(trimmed, ignoreCase = true) || label.equals(trimmed, ignoreCase = true)
        }?.first
        val params = JSONObject().apply {
            put("threadId", rawThreadId)
            put("requestId", requestId)
            if (meta?.source == "decision" && matchedOptionId != null) {
                put("outcome", "decided")
                put("optionId", matchedOptionId)
                put("text", trimmed)
            } else {
                put("outcome", "answered")
                put("text", trimmed)
                if (!meta?.firstQuestionId.isNullOrBlank()) {
                    put("answers", JSONObject().apply { put(meta!!.firstQuestionId!!, trimmed) })
                }
            }
        }
        return resolveRequestOrQueue(envId, rawThreadId, params)
    }

    override suspend fun snoozeInboxItem(itemId: String, durationLabel: String): CoreActionResult {
        val scoped = _workspace.value.inboxItems.firstOrNull { it.id == itemId }?.threadId?.let(runtime::resolveScopedThreadId)
        val rawThreadId = scoped?.threadId?.takeIf { it.isNotEmpty() } ?: itemId
        val snoozedUntil = LiveGoatCoreClientProjections.formatRfc3339Utc(
            clockMs() + LiveGoatCoreClientProjections.parseSnoozeDurationMs(durationLabel),
        )
        val params = JSONObject().apply {
            put("threadId", rawThreadId)
            put("snoozedUntil", snoozedUntil)
        }
        return rpcToAction(scoped?.environmentId?.ifBlank { null }, METHOD_SNOOZE_THREAD, params)
    }

    override suspend fun unsnoozeInboxItem(itemId: String): CoreActionResult {
        val scoped = _workspace.value.inboxItems.firstOrNull { it.id == itemId }?.threadId?.let(runtime::resolveScopedThreadId)
        return rpcToAction(scoped?.environmentId?.ifBlank { null }, METHOD_UNSNOOZE_THREAD, JSONObject().apply {
            put("threadId", scoped?.threadId?.takeIf { it.isNotEmpty() } ?: itemId)
        })
    }

    override suspend fun markInboxItemRead(itemId: String): CoreActionResult {
        val scoped = _workspace.value.inboxItems.firstOrNull { it.id == itemId }?.threadId?.let(runtime::resolveScopedThreadId)
        val rawThreadId = scoped?.threadId?.takeIf { it.isNotEmpty() } ?: itemId
        val seqKey = scoped?.compositeId ?: HostScopedThreadId.format(runtime.activeEnvironmentId, rawThreadId)
        return rpcToAction(scoped?.environmentId?.ifBlank { null }, METHOD_MARK_READ, JSONObject().apply {
            put("threadId", rawThreadId)
            put("seq", runtime.latestSeqForThread(seqKey))
        })
    }

    override suspend fun markAllInboxRead(): CoreActionResult {
        _workspace.value.inboxItems.filter { !it.isRead }.forEach { markInboxItemRead(it.id) }
        return CoreActionResult.Accepted
    }

    // ---- Path 4: Send-First Rust Outbox Message Send ----

    override suspend fun sendMessage(threadId: String, text: String): CoreActionResult =
        sendMessageWithOptions(threadId, text, ComposerSelection(), emptyList())

    override suspend fun sendMessageWithOptions(
        threadId: String,
        text: String,
        selection: ComposerSelection,
        attachments: List<ComposerAttachment>,
    ): CoreActionResult {
        if (text.isBlank() && attachments.isEmpty()) {
            return CoreActionResult.Rejected("Message text cannot be empty.")
        }
        val scoped = runtime.resolveScopedThreadId(threadId)
        val envId = scoped.environmentId.ifBlank { runtime.activeEnvironmentId.orEmpty() }
        if (envId.isEmpty()) {
            return CoreActionResult.Unavailable("Pair a MacBook Pro host before sending messages.")
        }
        val entryId = "outbox-${UUID.randomUUID()}"
        val clientRequestId = "crq-${UUID.randomUUID()}"
        val payload = JSONObject().apply {
            put("threadId", scoped.threadId)
            put("text", text.trim())
            put("mode", LiveGoatCoreClientProjections.mapComposerModeToInputMode(selection.mode))
        }
        bridge.enqueueOutboxMessage(
            entryId = entryId,
            clientRequestId = clientRequestId,
            environmentId = envId,
            threadId = scoped.threadId,
            payloadJson = payload.toString(),
            nowMs = clockMs(),
            kind = NativeOutboxKind.THREAD_MESSAGE,
        )
        runtime.refreshOutboxSnapshots()

        val attached = runtime.resolveAttachedSocket(envId)
            ?: return CoreActionResult.QueuedOffline(entryId, "Queued in offline outbox; will send when host reconnects.")
        return runtime.dispatchReadyOutbox(attached, targetClientRequestId = clientRequestId, targetEntryId = entryId)
    }

    override suspend fun stopThreadRun(threadId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        return rpcToAction(scoped.environmentId.ifBlank { null }, METHOD_STOP_THREAD, JSONObject().apply { put("threadId", scoped.threadId) })
    }

    override suspend fun updateComposerSelection(threadId: String, selection: ComposerSelection): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        threadFlows.getOrPut(scoped.compositeId) {
            MutableStateFlow(runtime.defaultThreadSnapshot(scoped.compositeId))
        }.update { (it ?: runtime.defaultThreadSnapshot(scoped.compositeId)).copy(composerSelection = selection) }
        return CoreActionResult.Accepted
    }

    override suspend fun respondToInlineApproval(threadId: String, approvalId: String, approve: Boolean): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = JSONObject().apply {
            put("threadId", scoped.threadId)
            put("requestId", approvalId)
            put("outcome", if (approve) "accept" else "decline")
        }
        return resolveRequestOrQueue(scoped.environmentId.ifBlank { null }, scoped.threadId, params)
    }

    override suspend fun answerInlineAsk(threadId: String, askId: String, answer: String): CoreActionResult {
        if (answer.isBlank()) return CoreActionResult.Rejected("Select or type an answer first.")
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = JSONObject().apply {
            put("threadId", scoped.threadId)
            put("requestId", askId)
            put("outcome", "answered")
            put("text", answer.trim())
        }
        return resolveRequestOrQueue(scoped.environmentId.ifBlank { null }, scoped.threadId, params)
    }

    override suspend fun retryOutboxItem(threadId: String, outboxId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        bridge.retryOutboxEntry(outboxId, clockMs())
        runtime.refreshOutboxSnapshots()
        val attached = runtime.resolveAttachedSocket(scoped.environmentId.ifBlank { null })
            ?: return CoreActionResult.QueuedOffline(outboxId, "Queued for retry once host reconnects.")
        return runtime.dispatchReadyOutbox(attached, targetClientRequestId = null, targetEntryId = outboxId)
    }

    override suspend fun cancelOutboxItem(threadId: String, outboxId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        bridge.cancelOutboxEntry(outboxId, clockMs())
        runtime.refreshOutboxSnapshots()
        val envId = scoped.environmentId.ifBlank { runtime.activeEnvironmentId.orEmpty() }
        if (runtime.isConnected(envId)) {
            val params = JSONObject().apply {
                put("threadId", scoped.threadId)
                put("inputId", outboxId)
            }
            runtime.performCanonicalRpc(envId, METHOD_CANCEL_QUEUED, params, UUID.randomUUID().toString())
        }
        return CoreActionResult.Accepted
    }

    override suspend fun clearThreadUnreadBelow(threadId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        threadFlows[scoped.compositeId]?.update { it?.copy(unreadBelowCount = 0) }
        return CoreActionResult.Accepted
    }

    // ---- Preferences & Cache ----

    override suspend fun updateAppTheme(mode: AppThemeMode): CoreActionResult {
        _preferences.update { it.copy(themeMode = mode) }
        return CoreActionResult.Accepted
    }

    override suspend fun setThemeId(themeId: String): CoreActionResult {
        val normalized = AppPreferences.normalizeThemeId(themeId)
        _preferences.update { it.copy(themeId = normalized, dynamicColorEnabled = normalized == AppPreferences.MATERIAL_YOU_THEME_ID) }
        return CoreActionResult.Accepted
    }

    override suspend fun setDynamicColorEnabled(enabled: Boolean): CoreActionResult {
        _preferences.update { current ->
            val nextThemeId = when {
                enabled -> AppPreferences.MATERIAL_YOU_THEME_ID
                current.themeId == AppPreferences.MATERIAL_YOU_THEME_ID -> AppPreferences.DEFAULT_THEME_ID
                else -> current.themeId
            }
            current.copy(themeId = nextThemeId, dynamicColorEnabled = enabled)
        }
        return CoreActionResult.Accepted
    }

    override suspend fun setNotificationPrivacy(mode: NotificationPrivacyMode): CoreActionResult {
        _preferences.update { it.copy(notificationPrivacy = mode) }
        return CoreActionResult.Accepted
    }

    override suspend fun clearVolatileCache(): CoreActionResult {
        bridge.clearVolatileCache()
        _workspace.update {
            it.copy(cacheSummary = it.cacheSummary.copy(volatileBytes = 0L, durableMetadataPreserved = true, lastClearedLabel = "Just now"))
        }
        return CoreActionResult.Accepted
    }

    // ---- M4-A Developer Surfaces ----

    override suspend fun loadDiffSnapshot(threadId: String?, scope: DiffScope) = devSurfaces.loadDiffSnapshot(threadId, scope)
    override suspend fun loadDiffFile(threadId: String?, scope: DiffScope, path: String) = devSurfaces.loadDiffFile(threadId, scope, path)
    override suspend fun toggleDiffFileReviewed(threadId: String?, scope: DiffScope, path: String) = devSurfaces.toggleDiffFileReviewed(threadId, scope, path)
    override suspend fun loadDiffReviewComments(threadId: String?, path: String) = devSurfaces.loadDiffReviewComments(threadId, path)
    override suspend fun loadFilesSnapshot(threadId: String?, dirPath: String) = devSurfaces.loadFilesSnapshot(threadId, dirPath)
    override suspend fun setDirectoryExpanded(threadId: String?, dirPath: String, expanded: Boolean) = devSurfaces.loadFilesSnapshot(threadId, dirPath)
    override suspend fun loadFilePreview(threadId: String?, path: String, startLine: Int, endLine: Int) = devSurfaces.loadFilePreview(threadId, path, startLine, endLine)
    override suspend fun searchFiles(threadId: String?, query: String, limit: Int) = devSurfaces.searchFiles(threadId, query, limit)
    override suspend fun invalidateFilePath(threadId: String?, path: String) = devSurfaces.loadFilesSnapshot(threadId, path)
    override suspend fun loadTerminalSnapshot(threadId: String?) = devSurfaces.loadTerminalSnapshot(threadId)
    override suspend fun selectTerminalSession(sessionId: String) = devSurfaces.selectTerminalSession(sessionId)
    override suspend fun createTerminalSession(threadId: String?, cwd: String?, title: String?) = devSurfaces.createTerminalSession(threadId, cwd, title)
    override suspend fun sendTerminalInput(sessionId: String, input: String) = devSurfaces.sendTerminalInput(sessionId, input)
    override suspend fun clearTerminalScrollback(sessionId: String) = devSurfaces.clearTerminalScrollback(sessionId)
    override suspend fun reconnectTerminalSession(sessionId: String) = devSurfaces.reconnectTerminalSession(sessionId)
    override suspend fun closeTerminalSession(sessionId: String) = devSurfaces.closeTerminalSession(sessionId)
    override suspend fun loadPullRequests(filter: PrFilter) = devSurfaces.loadPullRequests(filter)
    override suspend fun loadPullRequestDetail(prId: String) = devSurfaces.loadPullRequestDetail(prId)
    override suspend fun setPullRequestWatched(prId: String, watched: Boolean) = devSurfaces.setPullRequestWatched(prId, watched)
    override suspend fun performPullRequestAction(prId: String, action: PrActionKind) = devSurfaces.performPullRequestAction(prId, action)

    // ---- Dual-SQLite 0xdead10cc Lifecycle & Memory Trim ----

    override fun willResignActive() { runCatching { bridge.willResignActive(clockMs()) } }

    override fun didEnterBackground() {
        runCatching {
            bridge.setActiveSurface(NativeClientSurface.Background, clockMs())
            bridge.quiesceAndClose(deadlineMs = 20L, nowMs = clockMs())
        }
    }

    override fun willEnterForeground() { runCatching { bridge.resumeWrites(clockMs()) } }

    override fun didBecomeActive() {
        runCatching { bridge.resumeWrites(clockMs()); bridge.setActiveSurface(lastForegroundSurface, clockMs()) }
        val activeEnv = runtime.activeEnvironmentId
        if (!activeEnv.isNullOrBlank() && !runtime.isConnected(activeEnv)) {
            val host = pairingController.getHost(activeEnv)
            if (host != null && _workspace.value.connectionState !is CoreConnectionState.AuthExpired) {
                runtime.scope.launch { runCatching { pairingController.openManagedSocketForHost(host) } }
            }
        }
        runtime.scheduleDrain()
    }

    override fun onUiHidden() { runCatching { bridge.trimMemory(keepActiveSurface = true) } }
    override fun onTrimMemory(androidLevel: Int, severity: MemoryPressureLevel) {
        runCatching { bridge.trimMemory(keepActiveSurface = severity != MemoryPressureLevel.CRITICAL) }
    }

    private suspend fun startThreadRpc(params: JSONObject): Pair<CoreActionResult, String?> =
        when (val res = runtime.performCanonicalRpc(null, METHOD_START_THREAD, params, UUID.randomUUID().toString())) {
            is CoreValueResult.Failure -> CoreActionResult.Unavailable(res.message) to null
            is CoreValueResult.Success -> {
                val createdId = runCatching { JSONObject(res.value).optString("threadId", "") }.getOrDefault("")
                val scopedId = createdId.takeIf { it.isNotEmpty() }?.let { HostScopedThreadId.format(runtime.activeEnvironmentId, it) }
                CoreActionResult.Accepted to scopedId
            }
        }

    private suspend fun rpcToAction(envId: String?, method: String, params: JSONObject): CoreActionResult =
        when (val res = runtime.performCanonicalRpc(envId, method, params, UUID.randomUUID().toString())) {
            is CoreValueResult.Success -> CoreActionResult.Accepted
            is CoreValueResult.Failure -> if (res.isUnavailable) CoreActionResult.Unavailable(res.message) else CoreActionResult.Rejected(res.message)
        }

    private suspend fun resolveRequestOrQueue(environmentId: String?, rawThreadId: String, params: JSONObject): CoreActionResult {
        val envId = environmentId ?: runtime.activeEnvironmentId.orEmpty()
        val cid = "crq-${UUID.randomUUID()}"
        if (envId.isNotEmpty() && !runtime.isConnected(envId)) {
            val outboxId = "approval-${UUID.randomUUID()}"
            val payload = JSONObject().apply { put("rpcMethod", METHOD_RESOLVE_REQUEST); put("params", params) }.toString()
            bridge.enqueueOutboxMessage(outboxId, cid, envId, rawThreadId, payload, clockMs(), NativeOutboxKind.OFFLINE_APPROVAL)
            return CoreActionResult.QueuedOffline(outboxId, "Queued offline approval; will deliver on reconnect.")
        }
        return rpcToAction(environmentId, METHOD_RESOLVE_REQUEST, params)
    }

    companion object {
        const val TOPIC_SUBSCRIBE_CARDS: String = "subscribe_cards"
        const val TOPIC_SUBSCRIBE_PROJECTS: String = "subscribe_projects"
        const val TOPIC_SUBSCRIBE_INBOX: String = "subscribe_inbox"
        const val TOPIC_SUBSCRIBE_FLEET: String = "subscribe_fleet"
        const val TOPIC_SUBSCRIBE_HOST_STATUS: String = "subscribe_host_status"
        const val TOPIC_SUBSCRIBE_THREAD: String = "subscribe_thread"

        const val METHOD_READ_PAGE: String = "read_page"
        const val METHOD_LIST_BOTS: String = "list_bots"
        const val METHOD_START_THREAD: String = "start_thread"
        const val METHOD_STOP_THREAD: String = "stop_thread"
        const val METHOD_PIN_THREAD: String = "pin_thread"
        const val METHOD_UNPIN_THREAD: String = "unpin_thread"
        const val METHOD_ARCHIVE_THREAD: String = "archive_thread"
        const val METHOD_SEND_INPUT: String = "send_input"
        const val METHOD_CANCEL_QUEUED: String = "cancel_queued"
        const val METHOD_RESOLVE_REQUEST: String = "resolve_request"
        const val METHOD_SNOOZE_THREAD: String = "snooze_thread"
        const val METHOD_UNSNOOZE_THREAD: String = "unsnooze_thread"
        const val METHOD_MARK_READ: String = "mark_read"
    }
}
