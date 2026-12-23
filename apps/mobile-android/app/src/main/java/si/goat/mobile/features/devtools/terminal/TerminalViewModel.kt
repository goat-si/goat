package si.goat.mobile.features.devtools.terminal

import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.viewModelScope
import androidx.lifecycle.viewmodel.initializer
import androidx.lifecycle.viewmodel.viewModelFactory
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces
import si.goat.mobile.features.devtools.LiveTerminalStreamClient
import si.goat.mobile.features.devtools.PendingTerminalLaunchTarget
import si.goat.mobile.features.devtools.TerminalDimensions
import si.goat.mobile.features.devtools.TerminalSessionItem
import si.goat.mobile.features.devtools.TerminalSnapshot
import si.goat.mobile.features.devtools.TerminalStatus
import si.goat.mobile.features.devtools.applyResolvedWorktreePath
import si.goat.mobile.features.devtools.mergeCreatedSessionIntoSnapshot
import si.goat.mobile.features.devtools.openTerminalSessionForClient
import si.goat.mobile.features.devtools.preserveSessionWorktree
import si.goat.mobile.features.devtools.resolveProjectScriptLaunch
import si.goat.mobile.features.devtools.resolveTerminalOpenLocationForClient
import si.goat.mobile.features.devtools.restartLiveTerminalSession
import si.goat.mobile.features.devtools.takePendingTerminalLaunch
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.navigation.GoatTerminalTarget

class TerminalViewModel(
    private val threadId: String? = null,
    coreClient: GoatCoreClient,
    private val scope: CoroutineScope? = null,
    private val environmentId: String? = null,
    private val terminalTarget: GoatTerminalTarget? = null,
    private val terminalStore: RustTerminalStoreAdapter = RustTerminalStoreAdapter.create(),
) : ViewModel() {

    @Volatile
    private var activeClient: GoatCoreClient = coreClient
    private var clientEpoch = 1L
    private val activeScope: CoroutineScope get() = scope ?: viewModelScope

    private val _uiState = MutableStateFlow(TerminalUiState(liveInputEnabled = coreClient is LiveTerminalStreamClient))
    val uiState: StateFlow<TerminalUiState> = _uiState.asStateFlow()

    private var loadGeneration = 0L
    private val opQueue = ArrayDeque<SessionOp>()
    private val pausedFailedBySession = mutableMapOf<String, MutableList<SessionOp.SendInput>>()
    private val closedSessionIds = mutableSetOf<String>()
    private var opDrainJob: Job? = null
    private var streamObserveJob: Job? = null
    private var observedSessionId: String? = null
    private var activeSubscription: TerminalSubscription? = null
    private var resizeJob: Job? = null
    private var didApplyInitialTarget = false
    private var exitJob: Job? = null
    private var reattachJob: Job? = null
    private var closingSessionId: String? = null
    private var accessJob: Job? = null
    private val held = TerminalHeldInputs()
    /** Sessions seen running here. Only the end of one of these leaves the screen, never opening an ended one. */
    private val seenLive = mutableSetOf<String>()

    internal fun resolvedThreadKey(): String? {
        val raw = threadId?.trim()?.takeUnless { namesNoThread(it, environmentId) } ?: return null
        val parsed = HostScopedThreadId.parse(raw)
        if (parsed.threadId.isBlank()) return null
        val env = environmentId?.trim()?.takeIf { it.isNotEmpty() } ?: parsed.environmentId
        return if (env.isNotBlank()) activeClient.threadKey(env, parsed.threadId) else parsed.threadId
    }

    private fun resolvedEnvironmentId(session: TerminalSessionItem? = null): String? =
        session?.environmentId?.trim()?.takeIf { it.isNotEmpty() }
            ?: environmentId?.trim()?.takeIf { it.isNotEmpty() }
            ?: threadId?.let { HostScopedThreadId.parse(it).environmentId.takeIf { env -> env.isNotBlank() } }
            ?: activeClient.workspace.value.hosts.firstOrNull { it.isActive }?.id

    /** The host's ids are per computer, so every request also says which computer's terminal it is for. */
    internal fun address(sessionId: String): String =
        activeClient.terminalAddress(resolvedEnvironmentId(_uiState.value.sessions.firstOrNull { it.sessionId == sessionId }), sessionId)

    private fun isReattaching(sessionId: String): Boolean = _uiState.value.isReattaching(sessionId)

    private fun followAccess(client: GoatCoreClient) {
        accessJob?.cancel()
        accessJob = activeScope.launch {
            client.terminalAccess(resolvedEnvironmentId()).collect { access -> _uiState.update { it.copy(access = access) } }
        }
    }

    private fun unsubscribeActiveSubscription(client: GoatCoreClient = activeClient) {
        activeSubscription?.end(client)
        activeSubscription = null
    }

    private fun upsertPreservingWorktree(item: TerminalSessionItem) = terminalStore.upsertPreservingWorktree(item)

    private fun syncStoreFromSnapshot(snap: TerminalSnapshot, activeId: String? = snap.activeSessionId) = terminalStore.replaceAll(snap, activeId)

    internal fun attachClient(client: GoatCoreClient) {
        if (client === activeClient) return
        unsubscribeActiveSubscription(activeClient)
        activeClient = client
        clientEpoch += 1L
        forgetSessions()
        _uiState.update { it.detached(liveInput = client is LiveTerminalStreamClient) }
    }

    fun load() {
        val effectiveThreadKey = resolvedThreadKey() ?: run {
            _uiState.update { it.withBanner(null).copy(loadState = TerminalLoadState.Failed(TerminalStrings.openThreadToConnect)) }
            return
        }
        val gen = ++loadGeneration
        val epoch = clientEpoch
        val client = activeClient
        _uiState.update { it.copy(loadState = TerminalLoadState.Loading, bannerMessage = null, bannerIsError = false) }
        activeScope.launch {
            val res = client.loadTerminalSnapshot(effectiveThreadKey)
            // Asked after the answer: the live client may only be there by now.
            if (epoch == clientEpoch) followAccess(client)
            when (res) {
                is CoreValueResult.Failure -> {
                    if (gen != loadGeneration || epoch != clientEpoch) return@launch
                    _uiState.update { it.copy(loadState = TerminalLoadState.Failed(res.message)) }
                }
                is CoreValueResult.Success -> {
                    if (gen != loadGeneration || epoch != clientEpoch) return@launch
                    val target = if (!didApplyInitialTarget) terminalTarget else null
                    didApplyInitialTarget = true
                    val rawTid = HostScopedThreadId.parse(effectiveThreadKey).threadId
                    if (target is GoatTerminalTarget.ProjectScript) {
                        val syncedExisting = syncStoreFromSnapshot(res.value)
                        _uiState.update { it.copy(loadState = TerminalLoadState.Loaded(syncedExisting)) }
                        val launch = resolveProjectScriptLaunch(client, effectiveThreadKey, resolvedEnvironmentId(), rawTid, target.scriptId)
                        if (gen != loadGeneration || epoch != clientEpoch) return@launch
                        createSession(launch.cwd, launch.title, launch.worktreePath, launch.terminalId, launch.initialInput)
                        return@launch
                    }
                    val requestedExistingId = (target as? GoatTerminalTarget.Existing)?.terminalId?.takeIf { it.isNotBlank() }
                    val stagedExisting = requestedExistingId?.let { id ->
                        takePendingTerminalLaunch(PendingTerminalLaunchTarget(resolvedEnvironmentId().orEmpty(), rawTid, id))
                    }
                    if (requestedExistingId != null && stagedExisting != null && res.value.sessions.none { it.sessionId == requestedExistingId }) {
                        val syncedExisting = syncStoreFromSnapshot(res.value)
                        _uiState.update { it.copy(loadState = TerminalLoadState.Loaded(syncedExisting)) }
                        createSession(stagedExisting.cwd, stagedExisting.title, stagedExisting.worktreePath, requestedExistingId, stagedExisting.initialInput)
                        return@launch
                    }
                    val desiredActive = requestedExistingId?.takeIf { id -> res.value.sessions.any { it.sessionId == id } } ?: res.value.preferredLiveSessionId()
                    val resolvedSnapshot = syncStoreFromSnapshot(res.value, desiredActive)
                    closedSessionIds.removeAll(resolvedSnapshot.sessions.map { it.sessionId }.toSet())
                    val activeId = resolvedSnapshot.activeSessionId
                    _uiState.update { current ->
                        current.copy(
                            loadState = TerminalLoadState.Loaded(resolvedSnapshot),
                            commandInput = activeId?.let { current.draftsBySession[it] } ?: current.commandInput,
                        )
                    }
                    if (activeId != null) {
                        observeLiveSession(client, activeId, epoch, subscribeOnHost = true)
                        val stagedInput = stagedExisting?.initialInput
                        if (activeId == requestedExistingId && !stagedInput.isNullOrEmpty()) enqueueSendInput(activeId, stagedInput)
                    } else if (requestedExistingId != null) {
                        selectSession(requestedExistingId)
                    }
                }
            }
        }
    }

    fun selectSession(sessionId: String) {
        val gen = ++loadGeneration
        val epoch = clientEpoch
        val client = activeClient
        saveCurrentDraftAndClearBanner()
        val currentSnapshot = _uiState.value.snapshot
        if (client is LiveViewHostRpc && currentSnapshot != null && currentSnapshot.sessions.any { it.sessionId == sessionId }) {
            terminalStore.setActiveSession(sessionId)
            _uiState.update { it.withActiveSession(sessionId) }
            observeLiveSession(client, sessionId, epoch, subscribeOnHost = true, forceResubscribe = true)
            return
        }
        activeScope.launch {
            when (val res = client.selectTerminalSession(address(sessionId))) {
                is CoreValueResult.Failure -> if (gen == loadGeneration && epoch == clientEpoch) _uiState.update { it.withBanner(res.message, isError = true) }
                is CoreValueResult.Success -> {
                    if (gen != loadGeneration || epoch != clientEpoch) return@launch
                    var resolvedActiveId: String? = null
                    _uiState.update { current ->
                        val synced = syncStoreFromSnapshot(current.snapshotSelecting(sessionId, res.value))
                        resolvedActiveId = synced.activeSessionId
                        current.copy(
                            loadState = TerminalLoadState.Loaded(synced),
                            commandInput = resolvedActiveId?.let { current.draftsBySession[it] }.orEmpty(),
                        )
                    }
                    resolvedActiveId?.let { observeLiveSession(client, it, epoch, subscribeOnHost = false) }
                }
            }
        }
    }

    fun createSession(
        cwd: String? = null,
        title: String? = null,
        worktreePath: String? = null,
        terminalId: String? = null,
        initialInput: String? = null,
    ) {
        if (!_uiState.value.access.canOperate) return
        val effectiveThreadKey = resolvedThreadKey() ?: return _uiState.update { it.withBanner(TerminalStrings.openThreadToStart, isError = true) }
        val gen = ++loadGeneration
        val epoch = clientEpoch
        val client = activeClient
        val currentState = _uiState.value
        val targetEnvId = resolvedEnvironmentId(currentState.activeSession)
        val rawTid = HostScopedThreadId.parse(effectiveThreadKey).threadId
        val resolvedLocation = resolveTerminalOpenLocationForClient(
            client = client,
            targetEnvironmentId = targetEnvId,
            rawThreadId = rawTid,
            explicitCwd = cwd,
            explicitWorktreePath = worktreePath,
            requestedTerminalId = terminalId,
            sessions = currentState.sessions,
            activeSession = currentState.activeSession,
        )
        saveCurrentDraftAndClearBanner()
        activeScope.launch {
            when (
                val created = openTerminalSessionForClient(
                    client, effectiveThreadKey, targetEnvId, rawTid, title, terminalId, worktreePath, resolvedLocation,
                )
            ) {
                is CoreValueResult.Failure -> if (gen == loadGeneration && epoch == clientEpoch) _uiState.update { it.withBanner(created.message, isError = true) }
                is CoreValueResult.Success -> {
                    val createdSession = upsertPreservingWorktree(applyResolvedWorktreePath(created.value, resolvedLocation))
                    closedSessionIds.remove(createdSession.sessionId)
                    val nextSnap = mergeCreatedSessionIntoSnapshot(
                        client.loadTerminalSnapshot(effectiveThreadKey), _uiState.value.snapshot, createdSession,
                    )
                    if (gen != loadGeneration || epoch != clientEpoch) return@launch
                    val synced = syncStoreFromSnapshot(nextSnap, createdSession.sessionId)
                    _uiState.update { current ->
                        current.copy(
                            loadState = TerminalLoadState.Loaded(synced),
                            commandInput = current.draftsBySession[createdSession.sessionId].orEmpty(),
                        )
                    }
                    observeLiveSession(client, createdSession.sessionId, epoch, subscribeOnHost = true, forceResubscribe = true)
                    if (!initialInput.isNullOrEmpty()) enqueueSendInput(createdSession.sessionId, initialInput)
                }
            }
        }
    }

    fun openTuiSession(
        cols: Int = _uiState.value.localGrid?.cols ?: DEFAULT_TUI_COLS,
        rows: Int = _uiState.value.localGrid?.rows ?: DEFAULT_TUI_ROWS,
    ) {
        if (!_uiState.value.access.canOperate) return
        val key = resolvedThreadKey() ?: run { _uiState.update { it.copy(bannerMessage = TerminalStrings.tuiNeedsThread, bannerIsError = true) }; return }
        val gen = ++loadGeneration; val epoch = clientEpoch; val client = activeClient; val env = resolvedEnvironmentId(_uiState.value.activeSession)
        saveCurrentDraftAndClearBanner()
        activeScope.launch {
            when (val res = openTerminalTuiAndMerge(client, key, env, cols, rows, { _uiState.value.snapshot }, ::upsertPreservingWorktree)) {
                is CoreValueResult.Failure -> if (gen == loadGeneration && epoch == clientEpoch) _uiState.update { it.copy(bannerMessage = res.message, bannerIsError = true) }
                is CoreValueResult.Success -> if (gen == loadGeneration && epoch == clientEpoch) {
                    val (item, snap) = res.value; closedSessionIds.remove(item.sessionId)
                    val synced = syncStoreFromSnapshot(snap, item.sessionId)
                    _uiState.update { it.copy(loadState = TerminalLoadState.Loaded(synced), commandInput = it.draftsBySession[item.sessionId].orEmpty(), bannerMessage = TerminalStrings.tuiOpened(item.metadata.title), bannerIsError = false) }
                    observeLiveSession(client, item.sessionId, epoch, subscribeOnHost = true, forceResubscribe = true)
                }
            }
        }
    }

    private fun saveCurrentDraftAndClearBanner() = _uiState.update { it.withDraft(it.commandInput).withoutModifiers().withBanner(null) }

    fun toggleCtrlModifier() = toggleModifier(TerminalModifier.CTRL)
    fun toggleModifier(modifier: TerminalModifier) = _uiState.update {
        val next = modifier.takeIf { m -> it.pendingModifier != m }
        it.copy(ctrlModifierActive = next == TerminalModifier.CTRL, metaModifierActive = next == TerminalModifier.META)
    }
    fun toggleLiveInput() = _uiState.update { it.copy(liveInputEnabled = !it.liveInputEnabled, ctrlModifierActive = false, metaModifierActive = false) }
    fun consumeExitNavigation() = _uiState.update { it.copy(exitNavigationPending = false) }
    fun hostPlatform(): TerminalHostPlatform {
        val session = _uiState.value.activeSession
        val env = resolvedEnvironmentId(session)
        return TerminalInputModifiers.hostPlatform(session?.cwd, activeClient.workspace.value.hosts.firstOrNull { it.id == env }?.name)
    }
    fun toggleSoftWrap() = _uiState.update { it.copy(softWrapEnabled = !it.softWrapEnabled) }
    fun toggleBrowseMode() = _uiState.update { val next = !it.browseMode; it.copy(browseMode = next, ctrlModifierActive = !next && it.ctrlModifierActive, metaModifierActive = !next && it.metaModifierActive) }
    fun exitBrowseMode() = _uiState.update { it.copy(browseMode = false) }
    fun consumeScrollToBottom() = _uiState.update { it.copy(pendingScrollToBottomSessionId = null) }
    fun dismissBanner() = _uiState.update { it.copy(bannerMessage = null, bannerIsError = false, heldInputFull = false, heldInputDropped = false) }

    fun resizeActiveSession(cols: Int, rows: Int) {
        val state = _uiState.value
        val session = state.activeSession ?: return
        val client = activeClient as? LiveTerminalStreamClient ?: return
        val dims = TerminalDimensions(cols.coerceIn(20, 500), rows.coerceIn(5, 200))
        if (!state.access.canOperate) return
        _uiState.update { it.copy(localGrid = dims) }
        terminalStore.upsertItem(session)
        val outcome = terminalStore.requestResize(session.sessionId, dims, System.currentTimeMillis())
        if (outcome is RustTerminalResizeOutcome.Cancelled) { resizeJob?.cancel(); resizeJob = null; _uiState.update { it.copy(resizePending = false) }; return }
        if (outcome !is RustTerminalResizeOutcome.Debounced) return
        val debounceMs = state.snapshot?.resizeDebounceMs?.coerceAtLeast(0L) ?: 0L
        val epoch = clientEpoch
        val sessionId = session.sessionId
        val resolvedThreadId = session.threadId.ifBlank { resolvedThreadKey() }
        resizeJob?.cancel()
        _uiState.update { it.copy(resizePending = true) }
        resizeJob = activeScope.launch {
            if (debounceMs > 0L) delay(debounceMs)
            _uiState.update { it.copy(resizePending = false) }
            if (epoch != clientEpoch || sessionId in closedSessionIds) return@launch
            val commitDims = terminalStore.flushDueResizes(outcome.flushAtMs).firstOrNull { it.sessionId == sessionId }?.dimensions ?: dims
            val res = executeSafeOp { client.resizeTerminalSession(address(sessionId), commitDims.cols, commitDims.rows, resolvedThreadId) }
            if (epoch != clientEpoch || sessionId in closedSessionIds) return@launch
            if (res is CoreValueResult.Success) {
                _uiState.value.sessions.firstOrNull { it.sessionId == sessionId }?.takeIf { it.dimensions != res.value }
                    ?.let { replaceSession(it.copy(dimensions = res.value)) }
            }
        }
    }

    /** RN handleFitTerminalToPhone: gives the shared terminal this phone's grid again. */
    fun fitActiveSession() {
        val state = _uiState.value
        val session = state.activeSession ?: return
        val grid = state.localGrid?.takeIf { state.access.canOperate } ?: return
        val client = activeClient as? LiveTerminalStreamClient ?: return
        val epoch = clientEpoch
        activeScope.launch {
            val res = executeSafeOp { client.resizeTerminalSession(address(session.sessionId), grid.cols, grid.rows, session.threadId.ifBlank { resolvedThreadKey() }) }
            if (epoch == clientEpoch) when (res) {
                is CoreValueResult.Failure -> _uiState.update { it.copy(bannerMessage = res.message, bannerIsError = true) }
                is CoreValueResult.Success -> _uiState.value.sessions.firstOrNull { it.sessionId == session.sessionId }?.let { replaceSession(it.copy(dimensions = res.value)) }
            }
        }
    }

    private fun observeLiveSession(client: GoatCoreClient, sessionId: String, epoch: Long, subscribeOnHost: Boolean, forceResubscribe: Boolean = false) {
        val streamClient = client as? LiveTerminalStreamClient ?: return
        if (!forceResubscribe && observedSessionId == sessionId && streamObserveJob?.isActive == true) return
        if (observedSessionId != sessionId || forceResubscribe) unsubscribeActiveSubscription(client)
        observedSessionId = sessionId
        streamObserveJob?.cancel()
        streamObserveJob = activeScope.launch {
            suspend fun subscribe(): String? {
                var failure: String? = null
                val session = _uiState.value.sessions.firstOrNull { it.sessionId == sessionId }
                val rawTid = session?.threadId?.takeIf { it.isNotBlank() }
                    ?: threadId?.let { HostScopedThreadId.parse(it).threadId }?.takeIf { it.isNotBlank() }
                client.followTerminal(sessionId, session, rawTid, resolvedEnvironmentId(session)) { failure = it }?.let { activeSubscription = it }
                return failure
            }
            val output = client.terminalRawOutput(address(sessionId))
            launch {
                val machine = resolvedEnvironmentId(_uiState.value.activeSession)
                val showRefusal = { reason: String -> _uiState.update { it.withBanner(reason, isError = true) } }
                client.recoverRelayedTerminal(address(sessionId), machine, { activeSubscription?.let { it.transportEnvironmentId to it.subId } }, showRefusal) {
                    unsubscribeActiveSubscription(client)
                    subscribe() == null
                }
            }
            val failure = if (subscribeOnHost) subscribe() else null
            if (failure != null) {
                _uiState.update { it.withBanner(failure, isError = true) }
                output?.detached()
                if (output != null) launch {
                    subscribeWhenConnected(output) { subscribe() == null }
                    _uiState.update { if (it.bannerMessage == failure) it.withBanner(null) else it }
                }
            }
            output?.let { launch { it.attachment.collect { releaseHeldInput(sessionId) } } }
            streamClient.observeTerminalSession(address(sessionId)).filterNotNull().collect { liveItem ->
                if (epoch != clientEpoch || liveItem.sessionId in closedSessionIds) return@collect
                val wasDropped = _uiState.value.sessions.any { it.sessionId == sessionId && !it.status.isInteractive }
                replaceSession(liveItem)
                onLiveStatus(liveItem, wasDropped)
            }
        }
    }

    private fun onLiveStatus(item: TerminalSessionItem, wasDropped: Boolean) {
        if (item.status.isInteractive) {
            seenLive += item.sessionId
            exitJob?.cancel()
            _uiState.update { (if (wasDropped && it.bannerIsError) it.withBanner(null) else it).copy(exitNavigationPending = false) }
            releaseHeldInput(item.sessionId)
        } else if ((item.status == TerminalStatus.EXITED || item.status == TerminalStatus.CLOSED) && item.sessionId in seenLive) {
            exitJob?.cancel()
            dropHeldInput(item.sessionId)
            // The host sends the exited status before the reason, and the reason can say that a new shell follows.
            exitJob = activeScope.launch { delay(EXIT_REASON_GRACE_MS); leaveEndedSession(item.sessionId) }
        }
    }

    /**
     * RN useTerminalExitNavigation: shows another live terminal of the thread, else leaves the screen. A shell that
     * failed stays, so its last output can still be read; the banner offers Restart.
     */
    private fun leaveEndedSession(sessionId: String) {
        val state = _uiState.value
        val ended = state.activeSession?.takeIf { it.sessionId == sessionId && state.activeSessionEnded } ?: return
        if (sessionId == state.restartingSessionId || sessionId == closingSessionId || sessionId in closedSessionIds) return
        seenLive -= sessionId
        if ((ended.exitCode ?: 0) != 0) return
        val next = previousLiveTerminalId(state.sessions, sessionId)
        if (next == null) return _uiState.update { it.copy(exitNavigationPending = true) }
        selectSession(next)
        _uiState.update { it.copy(bannerMessage = TerminalStrings.endedShowingOther(ended.metadata.title), bannerIsError = false) }
    }

    /** Sends typed text to the shell at once. Returns true when a pending modifier made it a paste chord instead. */
    fun sendLiveInput(text: String): Boolean {
        val state = _uiState.value
        val session = state.activeSession ?: return false
        if (text.isEmpty() || !state.acceptsInput || state.browseMode) return false
        val modifier = state.pendingModifier
        val data = if (modifier == null) text else TerminalInputModifiers.resolve(text, modifier, hostPlatform())
        _uiState.update { it.copy(ctrlModifierActive = false, metaModifierActive = false, pendingScrollToBottomSessionId = session.sessionId) }
        if (data == null) return true
        enqueueSendInput(session.sessionId, data)
        return false
    }

    fun updateCommandInput(text: String) {
        val state = _uiState.value
        val session = state.activeSession
        if (state.pendingModifier != null && state.commandInput.isEmpty() && text.length == 1) {
            val encoded = if (state.metaModifierActive) "\u001B$text" else TerminalControlSequence.encodeCtrl(text[0])
            if (encoded != null && session != null && state.acceptsInput) {
                _uiState.update { it.withDraft("").withoutModifiers().copy(pendingScrollToBottomSessionId = session.sessionId) }
                enqueueSendInput(session.sessionId, encoded)
            } else {
                _uiState.update { it.withDraft(text).withoutModifiers() }
            }
            return
        }
        _uiState.update { it.withDraft(text) }
    }

    fun submitCommand() {
        val state = _uiState.value
        val session = state.activeSession?.takeIf { state.acceptsInput } ?: return
        val raw = state.commandInput
        _uiState.update { it.withDraft("").withBanner(null).copy(ctrlModifierActive = false, pendingScrollToBottomSessionId = session.sessionId) }
        enqueueSendInput(session.sessionId, terminalLinePayload(raw, state.ctrlModifierActive), restoreDraftOnFailure = raw.takeIf(String::isNotBlank))
    }

    fun sendQuickKey(key: TerminalQuickKey) {
        val session = _uiState.value.run { activeSession?.takeIf { acceptsInput } } ?: return
        val data = _uiState.value.pendingModifier?.let { TerminalInputModifiers.resolve(key.sequence, it, hostPlatform()) } ?: key.sequence
        _uiState.update { it.withoutModifiers().withBanner(null).copy(pendingScrollToBottomSessionId = session.sessionId) }
        enqueueSendInput(session.sessionId, data)
    }

    fun retryFailedInputs() {
        val session = _uiState.value.activeSession ?: return
        val paused = pausedFailedBySession.remove(session.sessionId)?.takeIf { it.isNotEmpty() } ?: return
        paused.forEach { opQueue.addLast(it.copy(clientEpoch = clientEpoch)) }
        _uiState.update { it.withoutFailedInputs(session.sessionId).copy(pendingScrollToBottomSessionId = session.sessionId) }
        ensureDrainRunning()
    }

    fun discardFailedInputs() {
        val id = _uiState.value.activeSession?.sessionId ?: return
        pausedFailedBySession.remove(id)
        _uiState.update { it.withoutFailedInputs(id) }
    }

    fun copyActiveSessionOutput(): String? {
        val session = _uiState.value.activeSession ?: return null
        val plain = session.outputLines.joinToString("\n") { TerminalAnsiParser.stripAnsi(it.text) }
        _uiState.update { it.withBanner(TerminalStrings.copied(session.metadata.title)) }
        return plain
    }

    fun clearScrollback() {
        val session = _uiState.value.run { activeSession?.takeIf { access.canOperate } } ?: return
        _uiState.update { it.copy(bannerMessage = null, bannerIsError = false) }
        opQueue.addLast(SessionOp.ClearScrollback(session.sessionId, clientEpoch))
        ensureDrainRunning()
    }

    fun reconnectActiveSession() {
        val state = _uiState.value
        val session = state.activeSession ?: return
        if (state.isReconnecting) return
        runCatching { terminalStore.beginReconnect(session.sessionId, session.reconnectGeneration + 1L) }
        _uiState.update { it.copy(isReconnecting = true, bannerMessage = null, bannerIsError = false) }
        opQueue.addLast(SessionOp.Reconnect(session.sessionId, clientEpoch))
        ensureDrainRunning()
    }

    fun requestRestartActiveSession() = _uiState.update { it.copy(pendingRestartSessionId = it.activeSession?.sessionId.takeIf { _ -> it.access.canOperate }) }
    fun cancelRestartSession() = _uiState.update { it.copy(pendingRestartSessionId = null) }

    /** Starts a new shell in place of this one. Input still waiting for the old shell is dropped with it. */
    fun confirmRestartSession() {
        val targetId = _uiState.value.pendingRestartSessionId ?: return
        cancelRestartSession()
        if (_uiState.value.restartingSessionId != null || !_uiState.value.access.canOperate) return
        dropHeldInput(targetId)
        opQueue.removeAll { it.sessionId == targetId }
        pausedFailedBySession.remove(targetId)
        _uiState.update { it.withoutFailedInputs(targetId).withBanner(null).copy(restartingSessionId = targetId) }
        opQueue.addLast(SessionOp.Restart(targetId, clientEpoch))
        ensureDrainRunning()
    }

    private suspend fun runRestart(client: GoatCoreClient, op: SessionOp.Restart) {
        val old = _uiState.value.sessions.firstOrNull { it.sessionId == op.sessionId }
        val result = old?.let { executeSafeOp { restartLiveTerminalSession(client, it, resolvedEnvironmentId(it)) } }
        if (op.clientEpoch != clientEpoch) return
        val restarted = (result as? CoreValueResult.Success)?.value
            ?: return _uiState.update { it.withBanner((result as? CoreValueResult.Failure)?.message, isError = true).copy(restartingSessionId = null) }
        val fresh = upsertPreservingWorktree(preserveSessionWorktree(old, restarted))
        closedSessionIds += op.sessionId
        closedSessionIds -= fresh.sessionId
        // Listing first records the new terminal's folder and title, and drops the old one everywhere.
        val listed = executeSafeOp { client.loadTerminalSnapshot(resolvedThreadKey()) }
        if (op.clientEpoch != clientEpoch) return
        val activeId = _uiState.value.activeSession?.sessionId
        val nextActive = if (activeId == null || activeId == op.sessionId) fresh.sessionId else activeId
        val merged = mergeCreatedSessionIntoSnapshot(listed, _uiState.value.snapshot, fresh)
        val synced = syncStoreFromSnapshot(merged.copy(sessions = merged.sessions.filterNot { it.sessionId in closedSessionIds }), nextActive)
        _uiState.update { it.copy(loadState = TerminalLoadState.Loaded(synced), restartingSessionId = null) }
        if (nextActive == fresh.sessionId) observeLiveSession(client, nextActive, op.clientEpoch, subscribeOnHost = true, forceResubscribe = true)
    }

    /** Asks first, unless the shell has ended and only its history would go. */
    fun requestKillActiveSession() {
        val session = _uiState.value.activeSession?.takeIf { _uiState.value.access.canOperate && it.sessionId != closingSessionId } ?: return
        _uiState.update { it.copy(pendingKillSessionId = session.sessionId) }
        if (session.status.hasEnded) confirmKillSession()
    }
    fun cancelKillSession() = _uiState.update { it.copy(pendingKillSessionId = null) }

    fun confirmKillSession() {
        val targetId = _uiState.value.pendingKillSessionId ?: return
        if (!_uiState.value.access.canOperate) return cancelKillSession()
        dropHeldInput(targetId)
        val gen = ++loadGeneration
        val epoch = clientEpoch
        val client = activeClient
        val closing = _uiState.value.sessions.firstOrNull { it.sessionId == targetId }
        closingSessionId = targetId
        _uiState.update { it.copy(pendingKillSessionId = null, bannerMessage = null, bannerIsError = false) }
        activeScope.launch {
            val res = client.closeTerminalSession(address(targetId))
            closingSessionId = null
            if (res is CoreValueResult.Success) closedSessionIds.add(targetId)
            when (res) {
                is CoreValueResult.Failure -> if (gen == loadGeneration && epoch == clientEpoch) _uiState.update { it.withBanner(res.message, isError = true) }
                is CoreValueResult.Success -> {
                    if (gen != loadGeneration || epoch != clientEpoch) return@launch
                    if (observedSessionId == targetId) {
                        unsubscribeActiveSubscription(client)
                        streamObserveJob?.cancel(); streamObserveJob = null; observedSessionId = null
                    }
                    terminalStore.closeSession(targetId)
                    terminalStore.removeSession(targetId)
                    opQueue.removeAll { it.sessionId == targetId }
                    pausedFailedBySession.remove(targetId)
                    val synced = syncStoreFromSnapshot(res.value.remainingAfter(closing))
                    val nextActiveId = synced.activeSessionId
                    _uiState.update { it.withClosedSession(targetId, synced).copy(exitNavigationPending = !synced.hasOpenTerminal) }
                    nextActiveId?.let { observeLiveSession(client, it, epoch, subscribeOnHost = true) }
                }
            }
        }
    }

    private fun rawOutput(sessionId: String) = activeClient.terminalRawOutput(address(sessionId))
    private fun attachment(sessionId: String) = rawOutput(sessionId)?.attachment?.value ?: TerminalRawOutput.Attachment()

    /** Keys typed now must wait: the terminal is away, or earlier keys still wait for it. */
    private fun mustHold(sessionId: String) = held.isHolding(sessionId) || isReattaching(sessionId) || !attachment(sessionId).current

    /** Keeps a paste for a terminal that is reconnecting: whether it fit, or null when it can be sent now. */
    fun holdWhileReconnecting(payload: String): Boolean? =
        _uiState.value.activeSession?.sessionId?.takeIf(::mustHold)?.let { holdInput(it, payload) }

    private fun holdInput(sessionId: String, payload: String): Boolean {
        val kept = held.hold(sessionId, payload, attachment(sessionId).shell)
        _uiState.update { it.copy(heldInputs = held.counts(), heldInputFull = !kept, heldInputDropped = false) }
        return kept
    }

    /** Sends what waited once the host has caught this phone up, unless another shell runs there now. */
    private fun releaseHeldInput(sessionId: String) {
        val now = attachment(sessionId)
        if (!now.current || !held.isHolding(sessionId) || isReattaching(sessionId)) return
        val inputs = held.release(sessionId, now.shell)
        inputs?.forEach { opQueue.addLast(SessionOp.SendInput(sessionId, clientEpoch, it)) }
        _uiState.update { it.copy(heldInputs = held.counts(), heldInputFull = false, heldInputDropped = inputs == null) }
        ensureDrainRunning()
    }

    private fun dropHeldInput(sessionId: String) {
        held.drop(sessionId)
        _uiState.update { it.copy(heldInputs = held.counts(), heldInputFull = false) }
    }

    /** What the terminal itself answers to a program's question. Too late to be of use after a reconnect. */
    fun sendTerminalReply(sessionId: String, data: String) {
        val session = _uiState.value.sessions.firstOrNull { it.sessionId == sessionId } ?: return
        if (!_uiState.value.access.canOperate || !session.status.isInteractive || mustHold(sessionId)) return
        opQueue.addLast(SessionOp.SendInput(sessionId, clientEpoch, data, isReply = true))
        ensureDrainRunning()
    }

    private fun enqueueSendInput(sessionId: String, payload: String, restoreDraftOnFailure: String? = null) {
        if (mustHold(sessionId)) { holdInput(sessionId, payload); return }
        val chunks = LiveGoatCoreClientDevSurfaces.chunkTerminalInputUtf16(payload).filter { it.isNotEmpty() }
        if (chunks.isEmpty()) return
        val items = chunks.mapIndexed { idx, chunk ->
            SessionOp.SendInput(sessionId, clientEpoch, chunk, if (idx == 0) restoreDraftOnFailure else null)
        }
        pausedFailedBySession[sessionId]?.takeIf { it.isNotEmpty() }?.let { paused ->
            paused.addAll(items)
            return _uiState.update { it.copy(failedQueuedInputsBySession = it.failedQueuedInputsBySession + (sessionId to paused.size)) }
        }
        items.forEach(opQueue::addLast)
        ensureDrainRunning()
    }

    private fun ensureDrainRunning() {
        if (opDrainJob?.isActive == true) return
        _uiState.update { it.copy(isSendingInput = opQueue.any { op -> op is SessionOp.SendInput }) }
        if (opQueue.isEmpty()) return
        opDrainJob = activeScope.launch {
            try {
                while (opQueue.isNotEmpty()) {
                    val op = opQueue.removeFirst()
                    if (op.clientEpoch != clientEpoch || op.sessionId in closedSessionIds) {
                        _uiState.update { it.copy(isReconnecting = it.isReconnecting && op !is SessionOp.Reconnect, restartingSessionId = it.restartingSessionId.takeIf { op !is SessionOp.Restart }) }
                        continue
                    }
                    val client = activeClient
                    when (op) {
                        is SessionOp.SendInput -> {
                            _uiState.update { it.copy(isSendingInput = true) }
                            val before = attachment(op.sessionId)
                            val result = executeSafeOp { client.sendTerminalInput(address(op.sessionId), rawOutput(op.sessionId)?.encodeKey(op.payload) ?: op.payload) }
                            if (op.clientEpoch != clientEpoch || op.sessionId in closedSessionIds) continue
                            when (result) {
                                is CoreValueResult.Failure -> handleSendFailure(op, result, before)
                                // The live stream reports a watched session itself; this answer is older than its echo.
                                is CoreValueResult.Success -> if (client !is LiveTerminalStreamClient || observedSessionId != op.sessionId) replaceSession(result.value)
                            }
                        }
                        is SessionOp.Restart -> runRestart(client, op)
                        is SessionOp.ClearScrollback -> {
                            val result = executeSafeOp { client.clearTerminalScrollback(address(op.sessionId)) }
                            if (op.clientEpoch != clientEpoch || op.sessionId in closedSessionIds) continue
                            when (result) {
                                is CoreValueResult.Failure -> _uiState.update { it.copy(bannerMessage = result.message, bannerIsError = true) }
                                is CoreValueResult.Success -> { replaceSession(result.value); _uiState.update { it.withBanner(TerminalStrings.cleared(result.value.metadata.title)) } }
                            }
                        }
                        is SessionOp.Reconnect -> {
                            val result = executeSafeOp { client.reconnectTerminalSession(address(op.sessionId)) }
                            if (op.clientEpoch != clientEpoch || op.sessionId in closedSessionIds) {
                                _uiState.update { it.copy(isReconnecting = false) }
                                continue
                            }
                            when (result) {
                                is CoreValueResult.Failure -> _uiState.update { it.withBanner(result.message, isError = true).copy(isReconnecting = false) }
                                is CoreValueResult.Success -> {
                                    replaceSessionAfterReconnect(op.sessionId, result.value)
                                    // Still reattaching: the banner goes once the host reports the shell or its output.
                                    val done = result.value.status.isInteractive
                                    _uiState.update { it.withBanner(if (done) TerminalStrings.reconnected(result.value.metadata.title) else null).copy(isReconnecting = false) }
                                    observeLiveSession(client, result.value.sessionId, op.clientEpoch, subscribeOnHost = true, forceResubscribe = true)
                                    if (done) releaseHeldInput(result.value.sessionId) else reportStalledReconnect(result.value.sessionId)
                                }
                            }
                        }
                    }
                }
            } finally {
                opDrainJob = null
                _uiState.update { it.copy(isSendingInput = false, heldInputs = held.counts()) }
            }
        }
    }

    /** The host can refuse the subscription without a word on this terminal, so silence is reported too. */
    private fun reportStalledReconnect(sessionId: String) {
        reattachJob?.cancel()
        reattachJob = activeScope.launch {
            delay(REATTACH_TIMEOUT_MS)
            val stalled = _uiState.value.activeSession?.let { it.sessionId == sessionId && it.status == TerminalStatus.RECONNECTING } == true
            if (stalled) _uiState.update { it.withBanner(TerminalStrings.reconnectStalled, isError = true) }
        }
    }

    private fun replaceSessionAfterReconnect(oldSessionId: String, restarted: TerminalSessionItem) {
        val prev = _uiState.value.sessions.firstOrNull { it.sessionId == oldSessionId || it.sessionId == restarted.sessionId }
        val clamped = upsertPreservingWorktree(preserveSessionWorktree(prev, restarted))
        runCatching { terminalStore.completeReconnect(clamped.sessionId, clamped.reconnectGeneration, clamped.reconnectGeneration, 0L) }
        val newId = clamped.sessionId
        closedSessionIds.remove(newId)
        if (newId != oldSessionId) {
            terminalStore.removeSession(oldSessionId)
            held.move(oldSessionId, newId, attachment(newId).shell)
            pausedFailedBySession.remove(oldSessionId)?.let { oldPaused ->
                pausedFailedBySession[newId] = oldPaused.mapTo(mutableListOf()) { it.copy(sessionId = newId) }
            }
            val migrated = opQueue.map { if (it.sessionId == oldSessionId) it.movedTo(newId) else it }
            opQueue.clear()
            opQueue.addAll(migrated)
        }
        _uiState.update { it.withReplacedSession(oldSessionId, clamped) }
        terminalStore.setActiveSession(_uiState.value.snapshot?.activeSessionId)
    }

    private suspend fun <T> executeSafeOp(block: suspend () -> CoreValueResult<T>): CoreValueResult<T> = runTerminalOp({ activeScope.isActive }, block)

    private fun handleSendFailure(failedItem: SessionOp.SendInput, failure: CoreValueResult.Failure, before: TerminalRawOutput.Attachment) {
        if (failedItem.sessionId in closedSessionIds) return
        val remaining = mutableListOf(failedItem)
        opQueue.filterIsInstance<SessionOp.SendInput>().filterTo(remaining) { it.sessionId == failedItem.sessionId }
        opQueue.removeAll(remaining.toSet())
        remaining.removeAll { it.isReply }
        val output = rawOutput(failedItem.sessionId)
        if (failure.isUnavailable && output != null) {
            // The phone attaches again on its own. Only that shows which shell is there now.
            output.detached(before)
            if (remaining.isNotEmpty()) held.putBack(failedItem.sessionId, remaining.map { it.payload }, before.shell)
            _uiState.update { it.copy(heldInputs = held.counts()) }
            return releaseHeldInput(failedItem.sessionId)
        }
        if (remaining.isEmpty()) return
        val errorMessage = failure.message
        val current = _uiState.value
        val activeDraftEmpty = current.activeSession?.sessionId != failedItem.sessionId || current.commandInput.isEmpty()
        if (remaining.size == 1 && failedItem.restoreDraftOnFailure != null &&
            current.draftsBySession[failedItem.sessionId].isNullOrEmpty() && activeDraftEmpty
        ) {
            _uiState.update { it.withRestoredDraft(failedItem.sessionId, failedItem.restoreDraftOnFailure, errorMessage) }
        } else {
            val bucket = pausedFailedBySession.getOrPut(failedItem.sessionId) { mutableListOf() }.apply { addAll(remaining) }
            _uiState.update { it.withFailedInputs(failedItem.sessionId, bucket.size, errorMessage) }
        }
    }

    public override fun onCleared() {
        unsubscribeActiveSubscription()
        forgetSessions()
        super.onCleared()
    }

    private fun forgetSessions() {
        listOf(opDrainJob, streamObserveJob, resizeJob, exitJob, reattachJob, accessJob).forEach { it?.cancel() }
        opDrainJob = null; streamObserveJob = null; resizeJob = null; observedSessionId = null
        terminalStore.clear(); opQueue.clear(); pausedFailedBySession.clear(); closedSessionIds.clear(); held.clear(); seenLive.clear()
    }

    private fun replaceSession(updated: TerminalSessionItem) {
        if (updated.sessionId in closedSessionIds) return
        val prev = _uiState.value.sessions.firstOrNull { it.sessionId == updated.sessionId }
        val clamped = upsertPreservingWorktree(preserveSessionWorktree(prev, updated))
        _uiState.update { it.withSession(clamped) }
    }

    companion object {
        /** Longer than the gap between a terminal's exited status and the frame that says why it ended. */
        internal const val EXIT_REASON_GRACE_MS = 300L
        internal const val REATTACH_TIMEOUT_MS = 10_000L

        fun factory(
            threadId: String?,
            coreClient: GoatCoreClient,
            environmentId: String? = null,
            terminalTarget: GoatTerminalTarget? = null,
        ): ViewModelProvider.Factory = viewModelFactory {
            initializer { TerminalViewModel(threadId, coreClient, null, environmentId, terminalTarget) }
        }
    }
}
