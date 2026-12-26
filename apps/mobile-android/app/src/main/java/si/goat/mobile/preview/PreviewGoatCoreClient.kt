package si.goat.mobile.preview

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import java.util.concurrent.atomic.AtomicInteger
import si.goat.mobile.core.rpc.currentQuote
import si.goat.mobile.features.prs.data.PreviewPullRequestCalls
import si.goat.mobile.features.prs.data.PreviewPullRequestHosts
import si.goat.mobile.features.prs.data.PullRequestCoreCalls
import si.goat.mobile.features.bots.chat.GoatBotFullFixtures
import si.goat.mobile.features.bots.chat.GoatBotFullService
import si.goat.mobile.features.bots.chat.previewRoutineService
import si.goat.mobile.features.settings.PreviewSettingsSuiteService
import si.goat.mobile.features.settings.SettingsSuiteService
import si.goat.mobile.core.auth.AppPreferences
import si.goat.mobile.core.auth.AppThemeMode
import si.goat.mobile.features.bots.BotCreationAvailability
import si.goat.mobile.features.bots.BotCreationProfile
import si.goat.mobile.features.bots.BotCreationResult
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.features.bots.BotRosterPhase
import si.goat.mobile.features.bots.BotRosterSnapshot
import si.goat.mobile.core.auth.ClientCacheSummary
import si.goat.mobile.features.threads.ComposerAttachHostCalls
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.DiffScope
import si.goat.mobile.features.devtools.DiffSnapshot
import si.goat.mobile.core.transport.FleetHubClient
import si.goat.mobile.features.git.GitHostCalls
import si.goat.mobile.features.bots.GoatBotLibraryClient
import si.goat.mobile.features.bots.GoatBotRosterClient
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.library.GoatLibraryClient
import si.goat.mobile.features.library.GoatMemoryClient
import si.goat.mobile.features.library.GoatRemoteMachinesSource
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.models.InboxBucket
import si.goat.mobile.features.inbox.InboxHandoffAction
import si.goat.mobile.core.models.InboxItem
import si.goat.mobile.core.models.InboxItemKind
import si.goat.mobile.features.inbox.InboxQuestionAnswer
import si.goat.mobile.features.inbox.InboxQueueClient
import si.goat.mobile.features.inbox.InboxQueueKind
import si.goat.mobile.features.inbox.InboxQueueSnapshot
import si.goat.mobile.features.inbox.InboxRequestRef
import si.goat.mobile.features.inbox.InboxSecretReply
import si.goat.mobile.core.models.LibrarySectionId
import si.goat.mobile.core.media.MediaHostCalls
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskFleetStartRequest
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.core.models.NewTaskStartRequest
import si.goat.mobile.features.notes.NotesHostCalls
import si.goat.mobile.core.auth.NotificationPrivacyMode
import si.goat.mobile.core.auth.PairingState
import si.goat.mobile.core.models.PaletteProject
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.devtools.PrActionKind
import si.goat.mobile.features.devtools.PrFilter
import si.goat.mobile.features.threads.PreviewComposerAttachHostCalls
import si.goat.mobile.features.git.PreviewGitHostCalls
import si.goat.mobile.core.media.PreviewMediaHostCalls
import si.goat.mobile.features.notes.PreviewNotesHostCalls
import si.goat.mobile.features.threads.ProviderApprovalDecision
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.core.models.ThreadMessageSearchMatch
import si.goat.mobile.features.threads.ThreadMoveDirection
import si.goat.mobile.core.models.ThreadPageCursor
import si.goat.mobile.features.threads.ThreadRequestCalls
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.threads.ThreadsIndexPageRequest
import si.goat.mobile.features.threads.ThreadsListActionsClient
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.threads.ThreadsTerminalClient
import si.goat.mobile.features.usage.UsageScopedTarget
import si.goat.mobile.features.usage.UsageWindowRequest
import si.goat.mobile.core.auth.Wave12GCloudCoreCalls
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.inbox.acceptsSecret
import si.goat.mobile.features.inbox.allowsHandoff
import si.goat.mobile.features.bots.newBotUnavailable
import si.goat.mobile.features.threads.previewThreadsTerminals
/**
 * Deterministic, purely in-memory [GoatCoreClient] strictly for automated tests and explicit
 * user-initiated Preview/Demo sessions.
 *
 * Default application launch remains [UnboundGoatCoreClient] until `M3-INT` links live UniFFI.
 */
class PreviewGoatCoreClient private constructor(
    override val penChannel: PenChannel,
    private val pullRequestHosts: PreviewPullRequestHosts,
) : GoatCoreClient, FleetHubClient, GoatBotRosterClient, InboxQueueClient, ThreadRequestCalls,
    Wave12GCloudCoreCalls by PreviewWave12GCloud(),
    GoatRichContentHost by PreviewRichContentHost(),
    PullRequestCoreCalls by PreviewPullRequestCalls(pullRequestHosts),
    GitHostCalls by PreviewGitHostCalls(),
    NotesHostCalls by PreviewNotesHostCalls(),
    MediaHostCalls by PreviewMediaHostCalls(),
    ThreadsTerminalClient, ThreadsListClient, ThreadsListActionsClient,
    GoatRemoteMachinesSource,
    GoatLibraryClient by PreviewLibraryStore(), GoatMemoryClient by PreviewLibraryStore(),
    GoatBotLibraryClient by PreviewBotLibraryStore(),
    ComposerAttachHostCalls by PreviewComposerAttachHostCalls() {
    constructor(penChannel: PenChannel = PenChannel.RELEASE) : this(penChannel, PreviewPullRequestHosts())
    private val _inboxQueue = MutableStateFlow(previewInboxQueue())
    override val inboxQueue: StateFlow<InboxQueueSnapshot> = _inboxQueue.asStateFlow()
    fun setPreviewInboxQueue(snapshot: InboxQueueSnapshot) = synchronized(_inboxQueue) { _inboxQueue.value = snapshot }
    override suspend fun respondInboxApproval(ref: InboxRequestRef, decision: String): CoreActionResult =
        previewRespondInboxApproval(_inboxQueue, ref, decision)
    override suspend fun answerInboxQuestions(ref: InboxRequestRef, answers: Map<String, InboxQuestionAnswer>): CoreActionResult =
        previewAnswerInboxQuestions(_inboxQueue, ref, answers)
    override suspend fun answerInboxDecision(ref: InboxRequestRef, optionId: String): CoreActionResult =
        previewInboxCardAction(_inboxQueue, ref, { it.kind == InboxQueueKind.DECISION && it.decisionOptions.any { option -> option.id == optionId } })
    override suspend fun respondInboxHandoff(ref: InboxRequestRef, action: InboxHandoffAction): CoreActionResult =
        previewInboxCardAction(_inboxQueue, ref, { it.allowsHandoff(action) }, opened = action == InboxHandoffAction.OPENED)
    override suspend fun openInboxSecret(ref: InboxRequestRef): CoreActionResult =
        previewInboxCardAction(_inboxQueue, ref, {
            it.kind == InboxQueueKind.SECRET && it.secretCanAnswer && it.secretPendingHandoff
        }, opened = true)
    override suspend fun answerInboxSecret(ref: InboxRequestRef, answer: InboxSecretReply): CoreActionResult =
        previewInboxCardAction(_inboxQueue, ref, { it.acceptsSecret(answer) })
    override val remoteMachines: StateFlow<Map<String, String>> = MutableStateFlow(mapOf("remote-preview" to "Remote preview"))
    private val previewCreation = PreviewBotCreation()
    override fun botCreationCapabilities(environmentId: String) = previewCreation.capabilities
    override fun botCreationModels(environmentId: String) = previewCreation.models
    override suspend fun generateBotAvatar(environmentId: String, prompt: String) = previewCreation.generate(prompt)
    override suspend fun uploadBotAvatar(environmentId: String, bytes: ByteArray, mimeType: String) = previewCreation.upload(bytes, mimeType)
    override suspend fun botAvatarImage(environmentId: String, url: String) = previewCreation.image(url)
    override suspend fun createBotWithProfile(environmentId: String, profile: BotCreationProfile, requestId: String): CoreValueResult<BotCreationResult> {
        val previous = previewCreation.profileFor(requestId)
        if (previous != null && previous != profile) return CoreValueResult.Failure("Request id already used for a different bot.")
        if (profile.modelId != null && previewCreation.models.none { it.id == profile.modelId }) return CoreValueResult.Failure("Unknown model.")
        if (profile.avatarImageUrl != null && !previewCreation.hasImage(profile.avatarImageUrl)) return CoreValueResult.Failure("Avatar image unavailable.")
        val result = createBot(environmentId, profile.name, profile.purpose, profile.avatar, requestId)
        if (result is CoreValueResult.Success) {
            previewCreation.rememberProfile(requestId, profile)
            profile.modelId?.let { model ->
                val label = previewCreation.models.first { it.id == model }.label
                threadStore.observeThread(result.value.sessionThreadId).value?.let { threadStore.putThread(it.threadId, it.copy(modelLabel = label)) }
            }
            fun update(roster: BotRosterSnapshot) = roster.copy(entries = roster.entries.map {
                if (it.id == result.value.id) it.copy(avatarColor = profile.color, avatarImageUrl = profile.avatarImageUrl, avatarCrop = profile.avatarCrop) else it
            })
            if (_botRoster.value.environmentId == environmentId) _botRoster.update(::update)
            else previewRosters[environmentId]?.let { previewRosters[environmentId] = update(it) }
        }
        return result
    }
    private val previewRosters = mutableMapOf<String, BotRosterSnapshot>()
    private val botCreateRequests = mutableMapOf<String, Pair<List<String>, BotCreationResult>>()
    private val _botRoster = MutableStateFlow(previewBotRoster())
    override val botRoster: StateFlow<BotRosterSnapshot> = _botRoster.asStateFlow()
    /** Overrides the preview-only roster for deterministic state captures. */
    fun setPreviewBotRoster(snapshot: BotRosterSnapshot) { _botRoster.value = snapshot }
    override fun selectBotRosterMachine(id: String?): CoreActionResult {
        val machine = _workspace.value.hosts.find { it.id == id } ?: if (id == null) _workspace.value.hosts.firstOrNull() else null
        if (machine == null) return CoreActionResult.Rejected("Unavailable until a computer with GOAT Bot connects")
        _botRoster.value.environmentId?.let { previewRosters[it] = _botRoster.value }
        val next = previewRosters[machine.id] ?: previewBotRoster()
        _botRoster.value = next.copy(environmentId = machine.id, computerLabel = machine.name, connected = machine.isOnline)
        return CoreActionResult.Accepted
    }
    override fun botCreationAvailability(id: String): BotCreationAvailability {
        val host = _workspace.value.hosts.find { it.id == id }
            ?: return BotCreationAvailability(false, "Unavailable until a computer with GOAT Bot connects")
        if (!host.isOnline) return BotCreationAvailability(false, "Unavailable while ${host.name} is offline")
        val roster = if (_botRoster.value.environmentId == id) _botRoster.value else previewRosters[id] ?: previewBotRoster()
        val reason = newBotUnavailable(roster.copy(environmentId = id, computerLabel = host.name, connected = true))
        return BotCreationAvailability(reason == null, reason)
    }
    override suspend fun retryBotRoster(): CoreActionResult { _botRoster.update { it.copy(phase = BotRosterPhase.READY, error = null, displayOnlyRefresh = false) }; return CoreActionResult.Accepted }
    override suspend fun createBot(environmentId: String, name: String, purpose: String, avatar: String, requestId: String): CoreValueResult<BotCreationResult> {
        synchronized(botCreateRequests) {
            val payload = listOf(environmentId, name, purpose, avatar)
            botCreateRequests[requestId]?.let { (previous, bot) ->
                return if (previous == payload) CoreValueResult.Success(bot) else CoreValueResult.Failure("Request id already used for a different bot.")
            }
            val target = _workspace.value.hosts.find { it.id == environmentId }
                ?: return CoreValueResult.Failure("Unavailable until a computer with GOAT Bot connects", true)
            if (!target.isOnline) return CoreValueResult.Failure("Unavailable while ${target.name} is offline", true)
            val availability = botCreationAvailability(environmentId)
            if (!availability.canCreate) return CoreValueResult.Failure(requireNotNull(availability.reason), true)
            if (name.isBlank()) return CoreValueResult.Failure("The bot needs a name.")
            val entry = BotRosterEntry("preview-bot-${sequence.incrementAndGet()}", name.trim(), purpose = purpose, avatar = avatar, hasSession = true)
            if (_botRoster.value.environmentId == environmentId) _botRoster.update { it.copy(entries = it.entries + entry) }
            else {
                val host = _workspace.value.hosts.first { it.id == environmentId }
                val roster = previewRosters[environmentId] ?: previewBotRoster().copy(environmentId = environmentId, computerLabel = host.name)
                previewRosters[environmentId] = roster.copy(entries = roster.entries + entry)
            }
            val created = BotCreationResult(entry.id, "preview-session-${entry.id}")
            threadStore.putThread(created.sessionThreadId, ThreadDetailSnapshot(
                threadId = created.sessionThreadId, title = entry.name, environmentName = target.name,
                modelLabel = "Claude Sonnet 4", isStreaming = false, items = emptyList(),
            ))
            botCreateRequests[requestId] = payload to created
            return CoreValueResult.Success(created)
        }
    }
    private val _fleetHubId = MutableStateFlow(PreviewFixtures.initialHosts.firstOrNull { it.isActive }?.id)
    override val fleetHubId: StateFlow<String?> = _fleetHubId.asStateFlow()
    override suspend fun setFleetHub(id: String): CoreActionResult {
        if (_workspace.value.hosts.none { it.id == id }) return CoreActionResult.Rejected("Host not found.")
        _fleetHubId.value = id
        return CoreActionResult.Accepted
    }
    override val pairingHost: si.goat.mobile.features.pairing.pairing.PairingHost = si.goat.mobile.features.pairing.pairing.PreviewPairingHost()
    private val sequence = AtomicInteger(100)
    // Demo Settings and GoatBot services: one stable instance each, so state survives screen changes.
    override val settingsSuite: PreviewSettingsSuiteService by lazy { PreviewSettingsSuiteService() }
    private val goatBotServices = HashMap<kotlin.Pair<String?, String?>, GoatBotFullService>()
    override fun goatBotFull(botId: String?, rosterEnvironmentId: String?): GoatBotFullService =
        synchronized(goatBotServices) {
            goatBotServices.getOrPut(botId to rosterEnvironmentId) {
                val botName = botId?.let { id -> _workspace.value.bots.firstOrNull { it.id == id }?.name }
                    ?: GoatBotFullFixtures.BOT_NAME
                previewRoutineService(GoatBotFullFixtures.snapshot(System.currentTimeMillis()).copy(
                    botName = botName, isMember = botId != null, environmentId = rosterEnvironmentId ?: "env-studio",
                    avatar = (listOf(_botRoster.value) + previewRosters.values).firstNotNullOfOrNull { roster ->
                        roster.entries.firstOrNull { it.id == botId }?.avatar
                    }.orEmpty(),
                ), settingsSuite, botId)
            }
        }
    private var loadedExtraPage = false
    private val _preferences = MutableStateFlow(AppPreferences())
    override val preferences: StateFlow<AppPreferences> = _preferences.asStateFlow()
    private val _pairingState = MutableStateFlow<PairingState>(
        PairingState.Paired(
            environmentName = "Mac Studio (Office)",
            routeKind = ConnectionRouteKind.DIRECT_LAN,
        ),
    )
    override val pairingState: StateFlow<PairingState> = _pairingState.asStateFlow()
    private val _workspace = MutableStateFlow(buildInitialWorkspace())
    override val workspace: StateFlow<WorkspaceSnapshot> = _workspace.asStateFlow()
    fun setPreviewWorkspace(snapshot: WorkspaceSnapshot) { _workspace.value = snapshot }
    init {
        // Pull request calls answer for this workspace's machines, online as the workspace says.
        pullRequestHosts.attach { _workspace.value.hosts }
    }
    internal val threadStore = PreviewThreadStore(
        sequence = sequence,
        activeEnvironmentProvider = { _workspace.value.activeEnvironmentName.orEmpty() },
        isOfflineProvider = { _workspace.value.isOffline },
        isConnectedProvider = { _workspace.value.connectionState is CoreConnectionState.Connected },
        findThreadSummary = { id -> _workspace.value.threads.find { it.id == id } },
        markThreadStoppedInWorkspace = { threadId ->
            _workspace.update { ws ->
                ws.copy(
                    threads = ws.threads.map {
                        if (it.id == threadId) it.copy(isRunning = false) else it
                    },
                )
            }
        },
    )
    private val threadRequests = PreviewThreadRequests(threadStore) { item, thread, label ->
        resolveInboxDecision(item, thread, label)
    }
    private val hostStore = PreviewHostStore(
        penChannel = penChannel,
        sequence = sequence,
        workspace = _workspace,
        pairingState = _pairingState,
        onOfflineChanged = { offline -> threadStore.setOfflineFlag(offline) },
    )
    internal val devSurfaceStore = PreviewDevSurfaceStore(
        sequence = sequence,
        activeEnvironmentProvider = { _workspace.value.activeEnvironmentName.orEmpty() },
        isOfflineProvider = { _workspace.value.isOffline },
    )
    private val threadsListStore = PreviewThreadsListStore(
        workspaceProvider = { _workspace.value },
        loadMorePageAction = { loadMoreThreads() },
        updateThreadsAction = { transform -> _workspace.update { it.copy(threads = transform(it.threads)) } },
        archiveThreadAction = { id -> setThreadArchived(id, archived = true) },
        stopThreadRunAction = { id -> stopThreadRun(id) },
    )
    override val threadsListMetadata get() = threadsListStore.threadsListMetadata
    override val pendingThreadDrafts get() = threadsListStore.pendingThreadDrafts
    override val supportedActionCalls get() = threadsListStore.supportedActionCalls
    override suspend fun loadThreadsIndexPage(request: ThreadsIndexPageRequest) = threadsListStore.loadThreadsIndexPage(request)
    override suspend fun markThreadsRead(threadIds: List<String>, visitedAtEpochMs: Long) = threadsListStore.markThreadsRead(threadIds, visitedAtEpochMs)
    override suspend fun acknowledgeThreadWoke(threadId: String, visitedAtEpochMs: Long) = threadsListStore.acknowledgeThreadWoke(threadId, visitedAtEpochMs)
    override suspend fun loadShellSummaryCounts() = threadsListStore.loadShellSummaryCounts()
    override suspend fun settleThread(threadId: String) = threadsListStore.settleThread(threadId)
    override suspend fun unsettleThread(threadId: String) = threadsListStore.unsettleThread(threadId)
    override suspend fun snoozeThread(threadId: String, snoozedUntilEpochMs: Long, wakeLabel: String?) = threadsListStore.snoozeThread(threadId, snoozedUntilEpochMs, wakeLabel)
    override suspend fun unsnoozeThread(threadId: String) = threadsListStore.unsnoozeThread(threadId)
    override suspend fun stopThread(threadId: String) = threadsListStore.stopThread(threadId)
    override suspend fun markThreadRead(threadId: String, visitedAtEpochMs: Long) = threadsListStore.markThreadRead(threadId, visitedAtEpochMs)
    override suspend fun markThreadUnread(threadId: String) = threadsListStore.markThreadUnread(threadId)
    override suspend fun renameThread(threadId: String, title: String) = threadsListStore.renameThread(threadId, title)
    override suspend fun deleteThread(threadId: String) = threadsListStore.deleteThread(threadId)
    override suspend fun archiveThread(threadId: String) = threadsListStore.archiveThread(threadId)
    override suspend fun pinThread(threadId: String, restoreOrderKey: String?) = threadsListStore.pinThread(threadId, restoreOrderKey)
    override suspend fun unpinThread(threadId: String) = threadsListStore.unpinThread(threadId)
    override suspend fun moveThread(threadId: String, direction: ThreadMoveDirection) = threadsListStore.moveThread(threadId, direction)
    override suspend fun setThreadAutoSettle(threadId: String, enabled: Boolean) = threadsListStore.setThreadAutoSettle(threadId, enabled)
    override suspend fun turnThreadIntoProject(threadId: String) = threadsListStore.turnThreadIntoProject(threadId)
    override suspend fun regenerateThreadTitle(threadId: String) = threadsListStore.regenerateThreadTitle(threadId)
    override suspend fun forkThread(threadId: String, newWorktree: Boolean) = threadsListStore.forkThread(threadId, newWorktree)
    override suspend fun discardPendingDraft(draftKey: String) = threadsListStore.discardPendingDraft(draftKey)
    override suspend fun readSoftDeleteReceipts(environmentId: String) = threadsListStore.readSoftDeleteReceipts(environmentId)

    override suspend fun loadThreadsTerminals() = previewThreadsTerminals(devSurfaceStore, _workspace.value)
    override suspend fun closeTerminal(environmentId: String, threadId: String, terminalId: String) = devSurfaceStore.closeListedTerminal(terminalId)

    private val usageStore = PreviewUsageStore(isOfflineProvider = { _workspace.value.isOffline })
    override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> =
        threadStore.observeThread(threadId)

    private val newTaskStore = PreviewNewTaskStore(
        hosts = PreviewFixtures.initialHosts,
        createThread = { title -> createThread(title = title).second },
        sendFirstMessage = { threadId, text, selection, attachments -> sendMessageWithOptions(threadId, text, selection, attachments) },
        placeThread = { threadId, environmentId, environmentName, projectName ->
            _workspace.update { ws ->
                ws.copy(
                    threads = ws.threads.map {
                        if (it.id == threadId) it.copy(environmentId = environmentId, environmentName = environmentName, projectName = projectName) else it
                    },
                )
            }
        },
    )

    override val supportsNewTaskCatalog: Boolean = true

    override val newTaskCatalog: StateFlow<NewTaskCatalog> get() = newTaskStore.catalog

    override suspend fun loadNewTaskModels(environmentId: String, projectId: String) = newTaskStore.models(environmentId, projectId)

    override suspend fun loadNewTaskBranches(environmentId: String, projectId: String, query: String, cursor: String?) =
        newTaskStore.branches(environmentId, projectId, query, cursor)

    override suspend fun checkoutNewTaskBranch(environmentId: String, projectId: String, branch: String) =
        newTaskStore.checkout(environmentId, projectId, branch)

    override suspend fun startNewTask(request: NewTaskStartRequest) = newTaskStore.start(request)

    override suspend fun rememberNewTaskProject(ref: NewTaskProjectRef) = newTaskStore.remember(ref)

    override suspend fun findPullRequestThread(environmentId: String, projectId: String, repository: String, number: Int) =
        newTaskStore.pullRequestThread(environmentId, repository, number)

    override suspend fun loadPullRequestHead(environmentId: String, projectId: String, repository: String, number: Int) =
        newTaskStore.pullRequestHead(repository, number)

    override suspend fun prepareFleetStartAttachments(transportEnvironmentId: String, requestId: String, attachments: List<ComposerAttachment>) =
        newTaskStore.uploadForFleet(attachments)

    override suspend fun startFleetThread(request: NewTaskFleetStartRequest) = newTaskStore.startOnFleet(request)

    override suspend fun reconnectNewTaskEnvironment(environmentId: String) = newTaskStore.reconnect(environmentId)

    override suspend fun openNewTaskFleetMachine(transportEnvironmentId: String, machineEnvironmentId: String) =
        newTaskStore.openFleetMachine(machineEnvironmentId)

    override suspend fun rememberNewTaskExecutionMachine(hostEnvironmentId: String, machineEnvironmentId: String) = CoreActionResult.Accepted

    override fun observeStreamingDelta(threadId: String): StateFlow<String> =
        threadStore.observeStreamingDelta(threadId)
    fun emitStreamingDelta(threadId: String, delta: String) =
        threadStore.emitStreamingDelta(threadId, delta)
    internal fun updatePreviewSnapshot(snapshot: ThreadDetailSnapshot) =
        threadStore.updatePreviewSnapshot(snapshot)
    fun setOfflineMode(offline: Boolean) = hostStore.setOfflineMode(offline)
    fun simulateConnectionState(state: CoreConnectionState) = hostStore.simulateConnectionState(state)
    override suspend fun refreshWorkspace(): CoreActionResult =
        if (_workspace.value.isOffline) {
            CoreActionResult.Unavailable("Offline: showing cached workspace snapshot.")
        } else {
            CoreActionResult.Accepted
        }
    override suspend fun submitPairingLink(rawLink: String): CoreActionResult =
        hostStore.submitPairingLink(rawLink)
    override suspend fun switchActiveHost(hostId: String): CoreActionResult =
        hostStore.switchActiveHost(hostId)
    override suspend fun reconnectActiveHost(): CoreActionResult =
        hostStore.reconnectActiveHost()
    override suspend fun disconnectHost(hostId: String): CoreActionResult =
        hostStore.disconnectHost(hostId)
    override suspend fun removeHost(hostId: String): CoreActionResult =
        hostStore.removeHost(hostId)
    override suspend fun createThread(
        title: String?,
        botId: String?,
    ): Pair<CoreActionResult, String?> {
        val threadId = "thread-new-${sequence.incrementAndGet()}"
        val resolvedTitle = title?.trim()?.takeIf { it.isNotEmpty() } ?: "New thread"
        val envName = _workspace.value.activeEnvironmentName ?: "Mac Studio (Office)"
        val summary = ThreadSummary(
            id = threadId,
            title = resolvedTitle,
            projectName = "goat",
            environmentName = envName,
            updatedRelativeLabel = "now",
            isOwnedByMe = true,
            botId = botId,
            updatedEpochMs = 1_700_001_000_000L + sequence.get(),
        )
        _workspace.update { current -> current.copy(threads = listOf(summary) + current.threads) }
        threadStore.observeThread(threadId)
        return CoreActionResult.Accepted to threadId
    }
    override suspend fun toggleThreadPin(threadId: String): CoreActionResult {
        if (_workspace.value.threads.none { it.id == threadId }) {
            return CoreActionResult.Rejected("Thread not found.")
        }
        _workspace.update { current ->
            current.copy(
                threads = current.threads.map {
                    if (it.id == threadId) it.copy(isPinned = !it.isPinned) else it
                },
            )
        }
        return CoreActionResult.Accepted
    }
    override suspend fun setThreadArchived(threadId: String, archived: Boolean): CoreActionResult {
        if (_workspace.value.threads.none { it.id == threadId }) {
            return CoreActionResult.Rejected("Thread not found.")
        }
        _workspace.update { current ->
            val updated = current.threads.map {
                if (it.id == threadId) {
                    it.copy(isArchived = archived, isPinned = if (archived) false else it.isPinned)
                } else {
                    it
                }
            }
            val archivedCount = updated.count { it.isArchived }
            current.copy(
                threads = updated,
                librarySections = current.librarySections.map { sec ->
                    if (sec.id == LibrarySectionId.ARCHIVE) sec.copy(itemCount = archivedCount) else sec
                },
            )
        }
        return CoreActionResult.Accepted
    }
    override suspend fun loadMoreThreads(): CoreActionResult {
        if (loadedExtraPage) return CoreActionResult.Accepted
        loadedExtraPage = true
        _workspace.update { current ->
            val existingIds = current.threads.mapTo(HashSet()) { it.id }
            val additions = PreviewFixtures.extraThreadsPageTwo.filterNot { it.id in existingIds }
            current.copy(
                threads = current.threads + additions,
                threadPagination = ThreadPageCursor(nextCursor = null, hasMore = false),
            )
        }
        return CoreActionResult.Accepted
    }
    override suspend fun respondToInboxItem(itemId: String, approve: Boolean): CoreActionResult {
        val target = _workspace.value.inboxItems.find { it.id == itemId }
            ?: return CoreActionResult.Rejected("Inbox item not found.")
        if (!target.requiresAction) {
            return CoreActionResult.Rejected("Inbox item already resolved.")
        }
        if (target.kind == InboxItemKind.APPROVAL) {
            threadRequests.respondToInlineApproval(target.threadId, itemId, approve)
        }
        resolveInboxDecision(itemId, target.threadId, if (approve) "Approved" else "Denied")
        return CoreActionResult.Accepted
    }
    override suspend fun answerInboxQuestion(itemId: String, answer: String): CoreActionResult {
        val trimmed = answer.trim()
        if (trimmed.isEmpty()) return CoreActionResult.Rejected("Enter an answer before submitting.")
        val target = _workspace.value.inboxItems.find { it.id == itemId }
            ?: return CoreActionResult.Rejected("Inbox item not found.")
        if (!target.requiresAction) {
            return CoreActionResult.Rejected("Question already answered.")
        }
        if (target.kind == InboxItemKind.QUESTION) {
            threadRequests.answerInlineAsk(target.threadId, itemId, trimmed)
        }
        resolveInboxDecision(itemId, target.threadId, "Answered: $trimmed")
        return CoreActionResult.Accepted
    }
    override suspend fun snoozeInboxItem(itemId: String, durationLabel: String): CoreActionResult {
        if (_workspace.value.inboxItems.none { it.id == itemId }) {
            return CoreActionResult.Rejected("Inbox item not found.")
        }
        updateInbox { items ->
            items.map { item ->
                if (item.id == itemId) {
                    item.copy(bucket = InboxBucket.SNOOZED, snoozedUntilLabel = durationLabel)
                } else {
                    item
                }
            }
        }
        return CoreActionResult.Accepted
    }
    override suspend fun unsnoozeInboxItem(itemId: String): CoreActionResult {
        if (_workspace.value.inboxItems.none { it.id == itemId }) {
            return CoreActionResult.Rejected("Inbox item not found.")
        }
        updateInbox { items ->
            items.map { item ->
                if (item.id == itemId) {
                    val target = when {
                        item.requiresAction -> InboxBucket.NEEDS_YOU
                        item.kind == InboxItemKind.RUN_ACTIVE -> InboxBucket.RUNNING
                        else -> InboxBucket.UNREAD_DONE
                    }
                    item.copy(bucket = target, snoozedUntilLabel = null)
                } else {
                    item
                }
            }
        }
        return CoreActionResult.Accepted
    }
    override suspend fun markInboxItemRead(itemId: String): CoreActionResult {
        if (_workspace.value.inboxItems.none { it.id == itemId }) {
            return CoreActionResult.Rejected("Inbox item not found.")
        }
        updateInbox { items ->
            items.map { item -> if (item.id == itemId) item.copy(isRead = true) else item }
        }
        return CoreActionResult.Accepted
    }
    override suspend fun markAllInboxRead(): CoreActionResult {
        updateInbox { items ->
            items.map { item ->
                if (item.bucket == InboxBucket.UNREAD_DONE) item.copy(isRead = true) else item
            }
        }
        return CoreActionResult.Accepted
    }
    override suspend fun sendMessage(threadId: String, text: String): CoreActionResult {
        val currentSelection = observeThread(threadId).value?.composerSelection ?: ComposerSelection()
        return threadStore.sendMessageWithOptions(threadId, text, currentSelection, emptyList())
    }
    override suspend fun sendMessageWithOptions(
        threadId: String,
        text: String,
        selection: ComposerSelection,
        attachments: List<ComposerAttachment>,
    ): CoreActionResult = threadStore.sendMessageWithOptions(threadId, text, selection, attachments, quote = currentQuote())
    override suspend fun stopThreadRun(threadId: String): CoreActionResult =
        threadStore.stopThreadRun(threadId)
    override suspend fun updateComposerSelection(
        threadId: String,
        selection: ComposerSelection,
    ): CoreActionResult = threadStore.updateComposerSelection(threadId, selection)
    override suspend fun respondToApproval(threadId: String, requestId: String, decision: ProviderApprovalDecision) =
        threadRequests.respondToApproval(threadId, requestId, decision)
    override suspend fun submitUserInput(threadId: String, requestId: String, answers: Map<String, List<String>>) =
        threadRequests.submitUserInput(threadId, requestId, answers)
    override suspend fun dismissUserInput(threadId: String, requestId: String) =
        threadRequests.dismissUserInput(threadId, requestId)
    override suspend fun submitUserInputWithAttachments(
        threadId: String,
        requestId: String,
        answers: Map<String, List<String>>,
        attachmentsByQuestionId: Map<String, List<ComposerAttachment>>,
    ) = threadRequests.submitUserInputWithAttachments(threadId, requestId, answers, attachmentsByQuestionId)
    override suspend fun dismissInlineAsk(threadId: String, askId: String) =
        threadRequests.dismissInlineAsk(threadId, askId)
    override suspend fun loadOlderThreadHistory(threadId: String): CoreActionResult =
        threadStore.loadOlderThreadHistory(threadId)
    override suspend fun forkThreadFromMessage(threadId: String, messageId: String): Pair<CoreActionResult, String?> =
        forkPreviewMessage(threadId, messageId)
    override suspend fun respondToInlineApproval(
        threadId: String,
        approvalId: String,
        approve: Boolean,
    ): CoreActionResult {
        val result = threadRequests.respondToInlineApproval(threadId, approvalId, approve)
        if (result is CoreActionResult.Accepted) {
            resolveInboxDecision(approvalId, threadId, if (approve) "Approved" else "Denied")
        }
        return result
    }
    override suspend fun answerInlineAsk(
        threadId: String,
        askId: String,
        answer: String,
        attachments: List<ComposerAttachment>,
    ): CoreActionResult {
        val result = threadRequests.answerInlineAsk(threadId, askId, answer, attachments)
        if (result is CoreActionResult.Accepted) {
            val summary = answer.trim().ifEmpty {
                "${attachments.size} attachment${if (attachments.size == 1) "" else "s"}"
            }
            resolveInboxDecision(askId, threadId, "Answered: $summary")
        }
        return result
    }
    override suspend fun retryOutboxItem(threadId: String, outboxId: String): CoreActionResult =
        threadStore.retryOutboxItem(threadId, outboxId)
    override suspend fun cancelOutboxItem(threadId: String, outboxId: String): CoreActionResult =
        threadStore.cancelOutboxItem(threadId, outboxId)
    override suspend fun clearThreadUnreadBelow(threadId: String): CoreActionResult =
        threadStore.clearThreadUnreadBelow(threadId)

    override suspend fun updateAppTheme(mode: AppThemeMode): CoreActionResult {
        _preferences.update { it.copy(themeMode = mode) }
        return CoreActionResult.Accepted
    }

    override suspend fun setThemeId(themeId: String): CoreActionResult {
        _preferences.update { it.withThemeId(themeId) }
        return CoreActionResult.Accepted
    }

    override suspend fun setThemeIdForAppearance(darkTheme: Boolean, themeId: String): CoreActionResult {
        _preferences.update { it.withThemeIdForAppearance(darkTheme, themeId) }
        return CoreActionResult.Accepted
    }

    override suspend fun setDynamicColorEnabled(enabled: Boolean): CoreActionResult {
        _preferences.update { it.withDynamicColorEnabled(enabled) }
        return CoreActionResult.Accepted
    }

    override suspend fun setNotificationPrivacy(mode: NotificationPrivacyMode): CoreActionResult {
        _preferences.update { it.copy(notificationPrivacy = mode) }
        return CoreActionResult.Accepted
    }

    override suspend fun clearVolatileCache(): CoreActionResult {
        threadStore.clearVolatileMessageCaches()
        _workspace.update { current ->
            current.copy(
                cacheSummary = ClientCacheSummary(
                    volatileBytes = 0L,
                    cachedThreadsCount = 0,
                    cachedMessagesCount = 0,
                    durableMetadataPreserved = true,
                    lastClearedLabel = "Just now",
                ),
            )
        }
        return CoreActionResult.Accepted
    }

    override suspend fun loadDiffSnapshot(threadId: String?, scope: DiffScope): CoreValueResult<DiffSnapshot> =
        devSurfaceStore.loadDiffSnapshot(scope)

    override suspend fun loadDiffFile(threadId: String?, scope: DiffScope, path: String) =
        devSurfaceStore.loadDiffFile(scope, path)

    override suspend fun toggleDiffFileReviewed(threadId: String?, scope: DiffScope, path: String) =
        devSurfaceStore.toggleDiffFileReviewed(scope, path)

    override suspend fun loadDiffReviewComments(threadId: String?, path: String) =
        devSurfaceStore.loadDiffReviewComments(path)

    override suspend fun loadFilesSnapshot(threadId: String?, dirPath: String) =
        devSurfaceStore.loadFilesSnapshot(dirPath)

    override suspend fun setDirectoryExpanded(threadId: String?, dirPath: String, expanded: Boolean) =
        devSurfaceStore.setDirectoryExpanded(dirPath, expanded)

    override suspend fun loadFilePreview(threadId: String?, path: String, startLine: Int, endLine: Int) =
        devSurfaceStore.loadFilePreview(path, startLine, endLine)

    override suspend fun searchFiles(threadId: String?, query: String, limit: Int) =
        devSurfaceStore.searchFiles(query, limit)

    override suspend fun invalidateFilePath(threadId: String?, path: String) =
        devSurfaceStore.invalidateFilePath(path)

    override suspend fun loadTerminalSnapshot(threadId: String?) = devSurfaceStore.loadTerminalSnapshot()

    override suspend fun selectTerminalSession(sessionId: String) = devSurfaceStore.selectTerminalSession(sessionId)

    override suspend fun createTerminalSession(threadId: String?, cwd: String?, title: String?) =
        devSurfaceStore.createTerminalSession(threadId, cwd, title)

    override suspend fun sendTerminalInput(sessionId: String, input: String) =
        devSurfaceStore.sendTerminalInput(sessionId, input)

    override suspend fun clearTerminalScrollback(sessionId: String) =
        devSurfaceStore.clearTerminalScrollback(sessionId)

    override suspend fun reconnectTerminalSession(sessionId: String) =
        devSurfaceStore.reconnectTerminalSession(sessionId)

    override suspend fun closeTerminalSession(sessionId: String) = devSurfaceStore.closeTerminalSession(sessionId)

    override suspend fun loadPullRequests(filter: PrFilter) = devSurfaceStore.loadPullRequests(filter)

    override suspend fun loadPullRequestDetail(prId: String) = devSurfaceStore.loadPullRequestDetail(prId)

    override suspend fun setPullRequestWatched(prId: String, watched: Boolean) =
        devSurfaceStore.setPullRequestWatched(prId, watched)

    override suspend fun performPullRequestAction(prId: String, action: PrActionKind) =
        devSurfaceStore.performPullRequestAction(prId, action)

    override suspend fun loadUsageSummary(window: UsageWindowRequest, environmentIds: Set<String>?, refresh: Boolean) =
        usageStore.loadUsageSummary(window, environmentIds)

    override suspend fun loadScopedUsageLedger(target: UsageScopedTarget, refresh: Boolean) =
        usageStore.loadScopedUsageLedger(target)

    override suspend fun refreshUsageLimits(environmentIds: Set<String>?) =
        usageStore.refreshUsageLimits(environmentIds)

    override suspend fun consumeUsageResetCredit(environmentId: String, accountId: String, creditId: String?) =
        usageStore.consumeResetCredit(environmentId, accountId, creditId)

    override suspend fun enableCursorKeychainUsage(environmentId: String) =
        usageStore.enableCursorKeychainUsage(environmentId)

    override suspend fun loadFleetUsageSnapshot() = usageStore.loadFleetUsageSnapshot()

    override suspend fun loadPaletteProjects(): CoreValueResult<List<PaletteProject>> =
        CoreValueResult.Success(PreviewPaletteData.projects(_workspace.value))

    override suspend fun searchThreadMessages(
        environmentIds: List<String>,
        query: String,
    ): CoreValueResult<List<ThreadMessageSearchMatch>> =
        CoreValueResult.Success(PreviewPaletteData.searchMessages(_workspace.value, environmentIds, query))

    override suspend fun hostMemoryAvailable(environmentId: String): CoreValueResult<Boolean> =
        CoreValueResult.Success(_workspace.value.hosts.any { it.id == environmentId })

    private fun resolveInboxDecision(itemId: String, threadId: String, resolvedLabel: String) {
        _workspace.update { current ->
            val updatedInbox = current.inboxItems.map { item ->
                if (item.id == itemId) {
                    item.copy(
                        requiresAction = false,
                        bucket = InboxBucket.UNREAD_DONE,
                        isRead = true,
                        resolvedLabel = resolvedLabel,
                    )
                } else {
                    item
                }
            }
            val stillNeedsAttention = updatedInbox.any {
                it.threadId == threadId && it.bucket == InboxBucket.NEEDS_YOU
            } || threadStore.hasPendingDecisions(threadId)
            current.copy(
                inboxItems = updatedInbox,
                needsYouCount = updatedInbox.count { it.bucket == InboxBucket.NEEDS_YOU },
                threads = current.threads.map { thread ->
                    if (thread.id == threadId) thread.copy(needsAttention = stillNeedsAttention) else thread
                },
            )
        }
    }

    private fun updateInbox(transform: (List<InboxItem>) -> List<InboxItem>) {
        _workspace.update { current ->
            val updated = transform(current.inboxItems)
            current.copy(
                inboxItems = updated,
                needsYouCount = updated.count { it.bucket == InboxBucket.NEEDS_YOU },
            )
        }
    }
}
