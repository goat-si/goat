import Foundation

/// Production Swift 6 `GoatCoreClientProtocol` implementation wired to `NativeClientHandle` +
/// `PenPairingService` via `NativeClientBridgeProtocol`.
public final class LiveGoatCoreClient: GoatCoreClientProtocol, @unchecked Sendable {
    static let defaultRpcTimeoutMs: UInt64 = 15_000
    static let maxDrainBatchesPerPass = 64
    static let maxEarlyResponses = 128

    let bridge: any NativeClientBridgeProtocol
    let machineStore: NativePairedMachineStore
    let machinePins: MachinePinStore
    let approvalKey: any QrApprovalSigningKeyProvider
    let socketKeys = SocketKeyBook()
    /// Replaced by tests only, before the client connects.
    var secretSealing: any SecretSealing = RustSecretSealing()
    var secretSigner: any SecretApprovalSigning
    let identity: GoatAppIdentity
    let frames: LiveGoatCoreClientFrames
    let historyPages = ThreadHistoryPageStore()
    let fileTreeCache = LiveFileTreeCache()
    let presenceAndPush = LivePresenceAndPushState()
    /// Replaced by tests only, before the client connects.
    var sealedPush: SealedPushProvisioner
    let phoneAlertCoordinator = PhoneAlertCoordinator()
    let hotShellStore: NativeHotShellSnapshotStore
    var cachedHotShellSnapshot: NativeHotShellSnapshot?
    /// The machines with saved threads when the app started.
    var machinesWithSavedCards: Set<String>?
    /// Threads that went while the saved first screen was out of memory.
    var goneFromSavedScreen: Set<String> = []
    var hotShellLastPersistKey = "", hotShellLastPreBuildKey = ""
    var pushCoalesceSentSocketIDs: Set<String> = []
    var onPhoneAlertDeliveredForTesting: (@Sendable (PhoneAlertNotificationPayload) -> Void)?
    var onTemporaryWebSessionAlertDeliveredForTesting: (@Sendable (HostTemporaryWebSessionAlertEvent) -> Void)?
    var recentTemporaryWebSessionAlerts: [HostTemporaryWebSessionAlertEvent] = []
    var phoneAlertAppActiveOverrideForTesting: Bool?
    var cachedDiffRefsByKey: [String: (from: String?, to: String?)] = [:]
    var cachedDiffFileMetaByKey: [String: (changeType: String, oldPath: String)] = [:]
    public let suspensionParticipant: NativeClientSuspensionParticipant
    let reconnectBaseDelaySeconds: TimeInterval, reconnectMaxDelaySeconds: TimeInterval
    let botSettingsHostStatusWaitTimeoutNanoseconds: UInt64
    var botPreferences: @MainActor @Sendable () -> SettingsPreferences? = { nil }
    let goatBotSelection: @Sendable () -> GoatBotDeviceSelection

    let lock = NSLock()
    let drainQueue = DispatchQueue(label: "si.goat.native.live-client.drain", qos: .userInitiated)
    let pairingCancelQueue = DispatchQueue(label: "si.goat.native.live-client.pairing-cancel", qos: .userInitiated)
    let pairingCancelGroup = DispatchGroup()
    let reconnectQueue = DispatchQueue(label: "si.goat.native.live-client.reconnect", qos: .utility)
    let workspaceNotifyQueue = DispatchQueue(label: "si.goat.native.live-client.workspace-notify", qos: .utility)
    let socketGovernor = LiveMobileSocketGovernor()
    var wakeToken: UInt64?, isDraining = false, drainPending = false
    var workspaceBurstWorkItem: DispatchWorkItem?, workspaceBurstWorkIsUrgent = false
    var workspaceBurstGeneration: UInt64 = 0
    var workspaceBurstCoalesceNanoseconds: UInt64 = 250_000_000
    var workspaceUrgentCoalesceNanoseconds: UInt64 = 40_000_000
    var lastWorkspaceBurstPostedUptimeNs: UInt64 = 0, workspaceStateGeneration: UInt64 = 0
    var cachedWorkspaceSnapshotKey: WorkspaceSnapshotCacheKey?, cachedWorkspaceSnapshot: WorkspaceSnapshot?
    var inFlightWorkspaceSnapshotFlightID: UInt64 = 0
    var inFlightWorkspaceSnapshotTask: (id: UInt64, key: WorkspaceSnapshotCacheKey, task: Task<WorkspaceSnapshot, Never>)?
    var hotShellLastPersistAt: Date = .distantPast
    var cachedOfflineShellSummary: (fetchedAt: Date, byMachine: [String: NativeShellMachineCountRecord])?
    var offlineShellSummaryGeneration: UInt64 = 0
    static let offlineShellSummaryTTLSeconds: TimeInterval = 5.0
    var memoryStatusGraceAfterFilesNanoseconds: UInt64 = 250_000_000

    var pairedMachines: [String: PersistedPairedMachineRecord] = [:], machineOrder: [String] = []
    var activeMachineID: String?, socketIDByEnv: [String: String] = [:]
    private let localCatalogMetadataProvider: (any LocalCatalogMetadataProvider)?
    private let cutoverState: CutoverMigrationState
    /// Serializes hydration retries. Never taken while `lock` is held.
    private let machineHydrationRetryLock = NSLock()
    private var machineHydrationPending = false
    var focusedThreadSurface: NativeClientSurface?
    /// The thread as its screen asked for it. How it is reached can change while the screen is open.
    var focusedThread: FocusedThreadRequest?
    let surfaceLock = NSLock()
    var interruptedSocketIDByEnv: [String: String] = [:]
    var supersededSocketIDsByEnv: [String: [String]] = [:]
    var socketGenerationByEnv: [String: UInt64] = [:], connectionStatusByEnv: [String: MachineConnectionStatus] = [:]
    var subscribedThreadsByEnv: [String: Set<String>] = [:]
    var inFlightRemoteProviderHydrationTasks: [String: (token: UUID, task: Task<Void, Never>)] = [:]
    var maxSeqByScopedThread: [String: UInt64] = [:]
    var cachedBotsRawJSONByEnv: [String: String] = [:]
    var cachedRemotePoolBotsByHub: [String: (revisionKey: String, rawJSON: String)] = [:]
    var botsCacheGenerationByEnv: [String: UInt64] = [:]
    var composerConfigByScopedThread: [String: ComposerConfiguration] = [:]
    var outboxScopeByEntryID: [String: (environmentID: String, threadID: String, clientRequestID: String, payloadJSON: String)] = [:]
    var newThreadEnqueuedByMessageID: [String: GoatThreadRef] = [:]
    var uploadedAttachmentsByKey: [String: UploadedAttachmentWireMetadata] = [:]
    var uploadedAttachmentPreviewsByKey: [String: Data] = [:]
    var uploadedAttachmentPreviewOrder: [String] = [], uploadedAttachmentPreviewTotalBytes = 0
    var pendingSocketIDByEnv: [String: String] = [:], reconnectAttemptByEnv: [String: Int] = [:]
    var reconnectWorkItemByEnv: [String: DispatchWorkItem] = [:], reconnectTokenByEnv: [String: UUID] = [:]
    var revokedEnvIDs: Set<String> = [], networkMonitorCancel: (@Sendable () -> Void)?
    var activePairingGeneration: UInt64 = 0, activePairingHandleID: String?, activePairingHandleGeneration: UInt64 = 0
    var lastConnectorsEnvironmentID: String?
    let lastSideChats = LastSideChats()

    struct ReadRPCFlightKey: Hashable, Sendable {
        let environmentID: String, socketID: String, method: String, paramsJSON: String
    }

    final class SharedReadRPCFlight: @unchecked Sendable {
        let key: ReadRPCFlightKey
        var requestID: String?, waiters: [UUID: CheckedContinuation<String?, any Error>] = [:]
        var isSending = true, pendingRegistrations = 0, completedResult: Result<String?, any Error>?, maxTimeoutMs: UInt64
        init(key: ReadRPCFlightKey, timeoutMs: UInt64) { self.key = key; self.maxTimeoutMs = timeoutMs }
    }

    struct BotRefreshQueueItem { let envID: String; let gen: UInt64; let fromConnect: Bool; var completions: [SingleShotSignal] }

    var pendingRPCs: [String: (environmentID: String, socketID: String, continuation: CheckedContinuation<String?, any Error>)] = [:]
    var inFlightReadRPCs: [ReadRPCFlightKey: SharedReadRPCFlight] = [:]
    var sharedFlightByRequestID: [String: SharedReadRPCFlight] = [:]
    var earlyRPCResponses: [String: Result<String?, any Error>] = [:], earlyRPCOrder: [String] = []
    var inFlightMarkReadTasks: [String: Task<String?, any Error>] = [:]
    var markReadBackpressureRetryDelaysNs: [UInt64] = [150_000_000, 350_000_000]
    let heldFirstCards = HeldFirstCards()
    var subscriptionRetryDelaysNs: [UInt64] = [250_000_000, 500_000_000, 1_000_000_000]

    /// Shows the least until the saved choice arrives at app start (SettingsNotificationPrivacySync).
    var notificationPrivacy: NotificationPrivacyMode = .safeGeneric
    var appearancePreference: AppearancePreference = .system
    var lastClearedLabel: String?, reviewedDiffKeys: Set<String> = []
    var cachedTerminals: [String: TerminalSessionItem] = [:]
    var terminalRosterScanInFlight = false, terminalRosterLastScanAt: Date?, terminalRosterNeedsScanOnFirstCards = false
    var botsRefreshInFlightByEnv: Set<String> = [], connectBotsRefreshInFlightByEnv: Set<String> = []
    var connectBotsRefreshLastAttemptByEnv: [String: Date] = [:], botsRefreshLastAttemptByEnv: [String: Date] = [:]
    var botRefreshActiveCount = 0, botRefreshPendingQueue: [BotRefreshQueueItem] = []
    static let maxConcurrentBotRefreshes = 3, botRefreshCooldownSeconds: TimeInterval = 10.0
    var remotePoolBotsRefreshInFlight = false, remotePoolBotsRefreshTask: Task<Void, Never>?
    var remotePoolHubRetryDelaysNs: [UInt64] = [2_000_000_000, 5_000_000_000, 10_000_000_000]
    var remotePoolHubRetryAttemptByHub: [String: Int] = [:], remotePoolHubRetryTaskByHub: [String: Task<Void, Never>] = [:]
    var remotePoolHubRetryTokenByHub: [String: UUID] = [:], remotePoolHubRetryPendingHubs: Set<String> = []
    var remotePoolHubRetryExhaustedKeyByHub: [String: String] = [:]
    var cachedUsageLedgerByEnv: [String: (fetchedAt: Date, rawJSON: String)] = [:]
    var cachedPRListPagesByKey: [String: (fetchedAt: Date, page: PullRequestListPage)] = [:]
    var cachedPRStatsByKey: [String: (fetchedAt: Date, counts: PullRequestDiffCounts)] = [:]
    static let maxCachedTerminals = 256, maxCachedPullRequests = 256, maxCachedScopedThreads = 512

    var cachedPullRequests: [String: PrSummaryItem] = [:], cachedReviewCommentsList: [PrReviewCommentItem] = []
    var outboxEmptyConfirmedEnvs: Set<String> = [], outboxGenerationByEnv: [String: UInt64] = [:]
    var outboxDrainInFlightByEnv: Set<String> = [], outboxDrainPendingByEnv: Set<String> = []
    var lastDrainedSocketIDByEnv: [String: String] = [:]
    var botHydrationGraceNanoseconds: UInt64 = 250_000_000
    var drainBatchActive = false, drainPendingWorkspaceNotification = false, drainPendingTerminalsNotification = false
    var perfShellCardsQueryCount = 0, perfShellSummaryQueryCount = 0, perfWorkspaceNotificationCount = 0

    public init(
        bridge: any NativeClientBridgeProtocol,
        identity: GoatAppIdentity = .current(),
        machineStore: NativePairedMachineStore? = nil,
        localCatalogMetadataProvider: (any LocalCatalogMetadataProvider)? = nil,
        cutoverState: CutoverMigrationState = .noLegacyData,
        reconnectBaseDelaySeconds: TimeInterval = 1.0,
        reconnectMaxDelaySeconds: TimeInterval = 30.0,
        botSettingsHostStatusWaitTimeoutNanoseconds: UInt64 = 3_000_000_000,
        enableNetworkMonitor: Bool = true,
        hotShellStore: NativeHotShellSnapshotStore? = nil,
        cardCursorStore: LiveCardCursorStore? = nil,
        waitingReadsFile: URL? = nil,
        goatBotSelection: @escaping @Sendable () -> GoatBotDeviceSelection = { .none }
    ) {
        self.bridge = bridge
        self.identity = identity
        self.sealedPush = .live(identity: identity)
        let machineStore = machineStore ?? NativePairedMachineStore(accessGroup: identity.keychainAccessGroup)
        self.machineStore = machineStore
        self.machinePins = MachinePinStore(backend: machineStore.keychainBackend, accessGroup: identity.keychainAccessGroup)
        let approvalKey = KeychainQrApprovalSigningKeyProvider(backend: machineStore.keychainBackend, accessGroup: identity.keychainAccessGroup)
        self.approvalKey = approvalKey
        self.secretSigner = OwnerCheckedApprovalSigner(key: approvalKey, owner: DeviceOwnerAuthorizer())
        self.hotShellStore = hotShellStore ?? (enableNetworkMonitor ? .liveDefault(bundleIdentifier: identity.bundleIdentifier) : .inMemory())
        let cursorStore = cardCursorStore ?? (enableNetworkMonitor ? .liveDefault(bundleIdentifier: identity.bundleIdentifier) : .inMemory())
        self.frames = LiveGoatCoreClientFrames(
            cardCursorStore: cursorStore,
            waitingReads: waitingReadsFile == nil && enableNetworkMonitor
                ? .live(bundleIdentifier: identity.bundleIdentifier) : LiveThreadReadQueue(fileURL: waitingReadsFile)
        )
        self.cachedHotShellSnapshot = self.hotShellStore.readSync()
        if let saved = self.cachedHotShellSnapshot { self.frames.catalog.awaitSavedMachines(saved.machines.map(\.id)) }
        self.suspensionParticipant = NativeClientSuspensionParticipant(bridge: bridge)
        self.reconnectBaseDelaySeconds = max(0.01, reconnectBaseDelaySeconds)
        self.reconnectMaxDelaySeconds = max(self.reconnectBaseDelaySeconds, reconnectMaxDelaySeconds)
        self.botSettingsHostStatusWaitTimeoutNanoseconds = botSettingsHostStatusWaitTimeoutNanoseconds
        self.goatBotSelection = goatBotSelection
        self.localCatalogMetadataProvider = localCatalogMetadataProvider
        self.cutoverState = cutoverState

        let hydrated = CutoverMachineHydrator.hydrateIfNeeded(
            cutoverState: cutoverState, store: self.machineStore, localCatalogMetadataProvider: localCatalogMetadataProvider
        )
        machineHydrationPending = hydrated.needsRetry
        for rec in hydrated.machines {
            pairedMachines[rec.environmentID] = rec; machineOrder.append(rec.environmentID)
            connectionStatusByEnv[rec.environmentID] = .offline
            frames.catalog.recordLocalNodeID(rec.environmentID, forTransport: rec.environmentID)
        }
        historyPages.threadOnScreen = { [weak self] in self?.focusedThreadTarget()?.cacheScopedID }
        activeMachineID = hydrated.activeMachineID.flatMap { pairedMachines[$0] != nil ? $0 : nil } ?? machineOrder.first
        if let homeID = activeMachineID { _ = socketGovernor.setHomeEnvironmentID(homeID); bridge.syncSupervisorHomeHost(homeID) }
        socketGovernor.setTimerEvictionHandler { [weak self] evicted in self?.applyGovernorEvictions([evicted]) }
        suspensionParticipant.setBackgroundStateChangedHandler { [weak self] bg in
            self?.socketGovernor.setBackgrounded(bg)
            if !bg { self?.retryMachineHydrationOnForeground() }
        }
        self.wakeToken = try? bridge.subscribeWake { [weak self] in self?.scheduleDrain() }
        wireFrameCallbacks()
        let accessGroup = self.identity.keychainAccessGroup, keychainBackend = self.machineStore.keychainBackend
        presenceAndPush.setCloudEntitlementReader { LivePresenceAndPushState.readCloudEntitlementFallback(accountID: $0, accessGroup: accessGroup, backend: keychainBackend) }
        LiveSubscriptionHub.shared.ensureHookInstalled(for: self)
        if enableNetworkMonitor { startNetworkPathMonitoring() }
    }

    private func wireFrameCallbacks() {
        frames.inboxComputers = { [weak self] in self?.pairedInboxComputers() ?? [] }
        frames.onPhoneHello = { [weak self] envID, socketID in
            self?.handlePhoneHelloConnected(environmentID: envID, socketID: socketID)
            self?.scheduleOutboxDrainOnReconnect(environmentID: envID, socketID: socketID)
            if self?.frames.supportsPushSeal(for: envID) == true { self?.syncPendingPushRegistrations() }
        }
        frames.onPushCapabilityAdvertised = { [weak self] envID, socketID in self?.sendPushCoalesceIfSupported(environmentID: envID, socketID: socketID) }
        frames.onInboundActivity = { [weak self] envID in self?.socketGovernor.touchDirectActivity(environmentID: envID) }
        frames.onWorkspaceChanged = { [weak self] in self?.notifyWorkspaceChangedCoalesced(urgent: false) }
        frames.onWorkspaceChangedBurst = { [weak self] in self?.notifyWorkspaceChangedCoalesced(urgent: false) }
        frames.onWorkspaceChangedUrgent = { [weak self] in self?.notifyWorkspaceChangedCoalesced(urgent: true) }
        frames.onOfflineSummaryInvalidated = { [weak self] in self?.lock.withLock { self?.invalidateOfflineShellSummaryLocked() } }
        frames.shouldNotifyCardThreadChanged = { [weak self] envID, rawID in self?.isThreadObservedForCardNotifications(environmentID: envID, rawThreadID: rawID) ?? false }
        frames.onThreadChanged = { [weak self] envID, rawID in self?.notifyThreadChanged(environmentID: envID, rawThreadID: rawID) }
        frames.botSettings.runtimeStore.onReasoningStarted = { [weak self] envID, rawID in self?.notifyThreadChanged(environmentID: envID, rawThreadID: rawID) }
        frames.onCardsCaughtUp = { [weak self] envID in
            guard let self else { return }
            let notify = self.lock.withLock { () -> Bool in
                guard self.terminalRosterNeedsScanOnFirstCards, !self.frames.liveThreads(environmentID: envID).isEmpty else { return false }
                self.terminalRosterNeedsScanOnFirstCards = false; return true
            }
            if notify { self.notifyTerminalsChanged() }
        }
        frames.onWaitingReadsDue = { [weak self] in self?.resumeWaitingReads() }
        frames.onCardsRemoved = { [weak self] in self?.forgetOnSavedScreen($0) }
        frames.onMainListDue = { [weak self] envID, isAnswer in
            if isAnswer { self?.startMainListFill(environmentID: envID) } else { self?.continueMainListFill() }
        }
        frames.onHostStatusPoolOwnerUpdated = { [weak self] envID, owner in self?.handleHostStatusPoolOwnerUpdated(environmentID: envID, owner: owner) }
        frames.onProvidersUpdated = { [weak self] envID in self?.handleRemoteProvidersUpdated(environmentID: envID) }
        frames.groupsAndJobs.onJobsSupported = { [weak self] envID, socketID in self?.subscribeExternalJobs(environmentID: envID, socketID: socketID) }
        frames.groupsAndJobs.onAnswerComplete = { [weak self] in self?.dropUnansweredSavedCards(environmentID: $0, answered: $1, machines: $2, keeping: self?.frames.fleetPages.supportsZeroIdle(for: $0) == true ? .mainList : .none) }
        frames.botSettings.onTerminalStateChanged = { [weak self] envID, termID, status, exitCode in
            self?.updateCachedTerminalStatus(environmentID: envID, sessionID: termID, status: status, exitCode: exitCode)
            self?.notifyTerminalsChanged()
        }
        frames.onPushTargetUpdated = { [weak self] envID, target in self?.handlePushTargetAdvertised(environmentID: envID, target: target) }
        frames.onPushSealKey = { [weak self] envID, sockID, answer in self?.handlePushSealKeyAnswer(environmentID: envID, socketID: sockID, answer: answer) }
        frames.onNotificationDismissed = { [weak self] envID, sockID, ev in self?.handleNotificationDismissedFrame(environmentID: envID, socketID: sockID, event: ev) }
        frames.onPhoneAlert = { [weak self] envID, sockID, ev in self?.handlePhoneAlertFrame(environmentID: envID, socketID: sockID, event: ev) }
        frames.onTemporaryWebSessionAlert = { [weak self] envID, alert in self?.handleTemporaryWebSessionAlertFrame(environmentID: envID, alert: alert) }
    }

    deinit {
        frames.botSettings.cancelAllHostStatusWaiters()
        stopReconnectAndNetworkMonitoring()
        let (handle, signals, burst, tasks, refreshTask) = lock.withLock { () -> (String?, [SingleShotSignal], DispatchWorkItem?, [Task<Void, Never>], Task<Void, Never>?) in
            let h = activePairingHandleID; activePairingHandleID = nil; activePairingHandleGeneration = 0
            let sigs = botRefreshPendingQueue.flatMap(\.completions); botRefreshPendingQueue.removeAll()
            let b = workspaceBurstWorkItem; workspaceBurstWorkItem = nil; workspaceBurstGeneration &+= 1
            let t = Array(remotePoolHubRetryTaskByHub.values) + inFlightRemoteProviderHydrationTasks.values.map(\.task)
            remotePoolHubRetryTaskByHub.removeAll(); inFlightRemoteProviderHydrationTasks.removeAll()
            remotePoolHubRetryTokenByHub.removeAll(); remotePoolHubRetryPendingHubs.removeAll()
            let r = remotePoolBotsRefreshTask; remotePoolBotsRefreshTask = nil; remotePoolBotsRefreshInFlight = false
            return (h, sigs, b, t, r)
        }
        burst?.cancel(); refreshTask?.cancel(); tasks.forEach { $0.cancel() }; signals.forEach { $0.signal() }
        if let handle {
            let bridgeRef = bridge
            pairingCancelQueue.async {
                _ = try? bridgeRef.pairHttp(handleID: handle, method: "POST", path: "/api/pen/pair/cancel", bodyText: nil, timeoutMs: 5_000)
                bridgeRef.pairClose(handleID: handle)
            }
        }
        bridge.setInboundFrameHandler(nil)
        if let token = wakeToken { bridge.unsubscribeWake(token: token) }
    }

    public func ffiMetricsSnapshot() -> FfiBoundaryMetricsSnapshot { bridge.metricsSnapshot() }

    // MARK: - Saved computers after a failed Keychain read (RN `catalog-store.ts:469-545`)

    /// The Keychain has not answered yet, so the saved computers are unknown. The list being empty does not mean none are saved.
    public var hasPendingHydrationRetry: Bool { lock.withLock { machineHydrationPending } }

    /// False until the saved computers were read once. Writing the list before that would replace them.
    public var canPersistMachineCatalog: Bool { !hasPendingHydrationRetry }

    /// Reads the saved computers again when an earlier read failed. Computers paired in the meantime are kept and saved
    /// together with them. Returns true when this call restored the list.
    @discardableResult
    func retryMachineHydrationIfNeeded() -> Bool {
        guard hasPendingHydrationRetry else { return false }
        let pairedMeanwhile: Bool? = machineHydrationRetryLock.withLock {
            guard hasPendingHydrationRetry else { return nil }
            let hydrated = CutoverMachineHydrator.hydrateIfNeeded(
                cutoverState: cutoverState, store: machineStore, localCatalogMetadataProvider: localCatalogMetadataProvider
            )
            return hydrated.needsRetry ? nil : adoptHydratedMachines(hydrated)
        }
        guard let pairedMeanwhile else { return false }
        if pairedMeanwhile { persistMachinesSnapshot() }
        notifyWorkspaceChangedCoalesced(urgent: true)
        return true
    }

    /// Returns true when computers were paired before the saved ones could be read.
    private func adoptHydratedMachines(_ hydrated: CutoverHydrationResult) -> Bool {
        let (added, pairedMeanwhile) = lock.withLock { () -> ([String], Bool) in
            let newer = machineOrder
            let newerNodeIDs = Set(newer.compactMap { pairedMachines[$0]?.nodeID })
            let saved = hydrated.machines.filter { pairedMachines[$0.environmentID] == nil && !newerNodeIDs.contains($0.nodeID) }
            for rec in saved {
                pairedMachines[rec.environmentID] = rec
                connectionStatusByEnv[rec.environmentID] = .offline
            }
            machineOrder = saved.map(\.environmentID) + newer
            if activeMachineID == nil {
                activeMachineID = hydrated.activeMachineID.flatMap { pairedMachines[$0] != nil ? $0 : nil } ?? machineOrder.first
            }
            machineHydrationPending = false
            invalidateOfflineShellSummaryLocked()
            workspaceStateGeneration &+= 1
            return (saved.map(\.environmentID), !newer.isEmpty)
        }
        for id in added { frames.catalog.recordLocalNodeID(id, forTransport: id) }
        return pairedMeanwhile
    }

    private func retryMachineHydrationOnForeground() {
        guard hasPendingHydrationRetry else { return }
        reconnectQueue.async { [weak self] in
            guard let self, self.retryMachineHydrationIfNeeded() else { return }
            self.connectMachinesWithStagger(self.governedHomeMachineForAutoConnect(), immediateWaveSize: 1)
        }
    }

    public func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot {
        retryMachineHydrationIfNeeded()
        surfaceLock.withLock {
            let surface = focusedThreadSurface ?? .workspace
            bridge.setActiveSurface(surface)
            suspensionParticipant.recordForegroundSurface(surface)
        }
        let home = governedHomeMachineForAutoConnect()
        if !home.isEmpty { connectMachinesWithStagger(home, immediateWaveSize: 1) }
        await scheduleBackgroundBotHydrationIfNeeded()
        return await buildWorkspaceSnapshotAsync(shellCards: nil)
    }

    public func launchBotPrompt(botID: String, prompt: String, modelID: String?) async throws -> ThreadSummary {
        let trimmed = prompt.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Enter a prompt before launching.")) }
        let envID = try resolveEnvironmentID(explicit: nil)
        let raw = try await performCanonicalRPC(
            environmentID: envID, method: "start_thread",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["kind": "bot", "botId": botID, "text": trimmed]),
            clientRequestID: UUID().uuidString
        )
        let obj = LiveGoatCoreClientProjections.parseJSONObject(raw)
        let threadID = (obj?["threadId"] as? String) ?? (obj?["id"] as? String) ?? UUID().uuidString
        return ThreadSummary(
            id: HostScopedThreadID.format(environmentID: envID, threadID: threadID), title: String(trimmed.prefix(48)),
            projectName: (obj?["projectName"] as? String) ?? "", machineName: machineDisplayName(for: envID),
            previewText: "", runState: .running, unreadCount: 0, isPinned: false, isArchived: false, isOwnedAgent: true,
            machineID: envID, status: .working, projectID: (obj?["projectId"] as? String) ?? "",
            projectTitle: obj?["projectName"] as? String, updatedAt: Date(), botSession: true, botID: botID
        )
    }

    private func appendingUncoveredHotShell(
        to base: [ThreadSummary], machineFilter: String?, caughtUpEnvs: Set<String>,
        extraFilter: (ThreadSummary) -> Bool = { _ in true }
    ) -> (combined: [ThreadSummary], addedCount: Int) {
        let authEnvs = Set(base.map(\.machineID)).union(caughtUpEnvs), seenIDs = Set(base.map(\.id))
        let extra = hydratedHotShellThreads(machineIDFilter: machineFilter).filter {
            !authEnvs.contains($0.machineID) && !seenIDs.contains($0.id) && extraFilter($0)
        }
        return (base + extra, extra.count)
    }

    public func searchThreads(query: ThreadSearchQuery) async throws -> ThreadPageResult {
        switch await searchThreadsViaServerOutcome(query: query) {
        case .page(let serverResult): return serverResult
        case .failed(let error): throw error
        case .unavailableFallback: break
        }
        let pageLimit = max(1, query.limit)
        let needle = query.query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let activeStates: Set<ThreadRunState>? = {
            if let s = query.runStates, !s.isEmpty { return Set(s) }
            return query.runState.map { [$0] }
        }()
        let hasStateFilter = activeStates != nil
        let machineFilter = query.machineID.flatMap { $0.isEmpty ? nil : $0 }
        let allLive = frames.liveThreads()
        let liveThreads = machineFilter.map { f in allLive.filter { $0.machineID == f } } ?? allLive
        let caughtUpEnvs = frames.caughtUpCardEnvironments()

        if liveThreads.isEmpty, query.rootOnly, !hasStateFilter, needle.isEmpty, !query.includeArchived, !query.ownedAgentsOnly {
            let pageResult = (try? bridge.queryShellCardsPage(environmentID: machineFilter, rootOnly: true, limit: UInt32(clamping: pageLimit)))
                ?? NativeShellCardPageResult(cards: [], hasMore: false, totalRoots: nil)
            let projectedBase = savedThreads(pageResult.cards)
                .filter { !$0.isArchived && $0.isVisibleBrowseRoot(inMachineID: machineFilter) }
            let merged = appendingUncoveredHotShell(to: projectedBase, machineFilter: machineFilter, caughtUpEnvs: caughtUpEnvs) {
                !$0.isArchived && $0.isVisibleBrowseRoot(inMachineID: machineFilter)
            }
            let page = Array(merged.combined.prefix(pageLimit))
            let hasMore = pageResult.hasMore || merged.combined.count > page.count
            let totalCount = !hasMore ? page.count
                : (pageResult.totalRoots.map { ($0 + merged.addedCount) > page.count ? ($0 + merged.addedCount) : 0 }
                    ?? (pageResult.hasMore ? 0 : merged.combined.count))
            return ThreadPageResult(items: page, nextCursor: nil, hasMore: hasMore, totalCount: totalCount)
        }

        var candidates: [ThreadSummary], crossMachinePool: [ThreadSummary], bridgeHasMore = false
        if !liveThreads.isEmpty {
            candidates = appendingUncoveredHotShell(to: liveThreads, machineFilter: machineFilter, caughtUpEnvs: caughtUpEnvs).combined
            if query.rootOnly, !hasStateFilter, needle.isEmpty { candidates += savedRowsToRead(machineFilter: machineFilter, besides: candidates) }
            crossMachinePool = (machineFilter != nil && query.rootOnly && hasStateFilter)
                ? appendingUncoveredHotShell(to: allLive, machineFilter: nil, caughtUpEnvs: caughtUpEnvs).combined : candidates
        } else {
            let fetchLimit = (hasStateFilter || !needle.isEmpty) ? max(pageLimit, 512) : max(pageLimit, 50)
            let pageResult = (try? bridge.queryShellCardsPage(environmentID: machineFilter, rootOnly: false, limit: UInt32(clamping: fetchLimit)))
                ?? NativeShellCardPageResult(cards: [], hasMore: false, totalRoots: nil)
            bridgeHasMore = pageResult.hasMore
            let hydrated = savedThreads(pageResult.cards)
            candidates = appendingUncoveredHotShell(to: hydrated, machineFilter: machineFilter, caughtUpEnvs: caughtUpEnvs).combined
            if machineFilter != nil && query.rootOnly && hasStateFilter {
                let allCards = savedThreads((try? bridge.queryShellCardsPage(environmentID: nil, rootOnly: false, limit: UInt32(clamping: fetchLimit)))?.cards ?? [])
                crossMachinePool = appendingUncoveredHotShell(to: allCards, machineFilter: nil, caughtUpEnvs: caughtUpEnvs).combined
            } else { crossMachinePool = candidates }
        }
        if !query.includeArchived { candidates = candidates.filter { !$0.isArchived }; crossMachinePool = crossMachinePool.filter { !$0.isArchived } }
        if query.ownedAgentsOnly { candidates = candidates.filter(\.isOwnedAgent); crossMachinePool = crossMachinePool.filter(\.isOwnedAgent) }

        var threads: [ThreadSummary]
        if let states = activeStates {
            let matching = candidates.filter { states.contains($0.runState) }
            let crossMatches = (machineFilter != nil && query.rootOnly)
                ? crossMachinePool.filter { $0.machineID != machineFilter && !$0.isTopLevelRoot && states.contains($0.runState) } : []
            threads = query.rootOnly
                ? Self.rootRowsWithActiveLaunchers(matching: matching + crossMatches, localCandidates: candidates, allCandidates: crossMachinePool, machineID: machineFilter)
                : matching
        } else {
            threads = query.rootOnly ? candidates.filter { $0.isVisibleBrowseRoot(inMachineID: machineFilter) } : candidates
        }

        if !needle.isEmpty {
            threads = threads.filter { $0.title.lowercased().contains(needle) || $0.previewText.lowercased().contains(needle) || $0.projectName.lowercased().contains(needle) }
        } else {
            threads = sortBrowsePageThreads(threads)
        }
        let page = Array(threads.prefix(pageLimit))
        let hasMore = bridgeHasMore || threads.count > page.count
        return ThreadPageResult(items: page, nextCursor: nil, hasMore: hasMore, totalCount: (bridgeHasMore && threads.count <= page.count) ? 0 : threads.count)
    }

    private static func rootRowsWithActiveLaunchers(
        matching: [ThreadSummary], localCandidates: [ThreadSummary], allCandidates: [ThreadSummary], machineID: String?
    ) -> [ThreadSummary] {
        func index(_ list: [ThreadSummary]) -> ([String: ThreadSummary], [String: ThreadSummary]) {
            var byID: [String: ThreadSummary] = [:], byScoped: [String: ThreadSummary] = [:]
            byID.reserveCapacity(list.count); byScoped.reserveCapacity(list.count)
            for t in list {
                byID[t.id] = t
                byScoped[HostScopedThreadID.format(environmentID: t.machineID, threadID: HostScopedThreadID.rawThreadID(from: t.id))] = t
            }
            return (byID, byScoped)
        }
        // Without a machine filter both lists are the same threads; index them once, and only when a child needs its launcher.
        lazy var local = index(localCandidates)
        lazy var all = machineID == nil ? local : index(allCandidates)
        var result: [ThreadSummary] = [], seen = Set<String>()
        for thread in matching {
            let inTarget = machineID == nil || thread.machineID == machineID
            if inTarget && thread.isVisibleBrowseRoot(inMachineID: machineID) {
                if seen.insert(thread.id).inserted { result.append(thread) }
            } else if let launcher = ThreadSummary.rootLauncher(
                for: thread, byID: inTarget ? local.0 : all.0, byScopedKey: inTarget ? local.1 : all.1
            ), (machineID == nil || launcher.machineID == machineID), seen.insert(launcher.id).inserted {
                result.append(launcher)
            }
        }
        return result
    }

    private func sortBrowsePageThreads(_ threads: [ThreadSummary]) -> [ThreadSummary] {
        guard threads.count > 1 else { return threads }
        let now = Date(), nowMs = Int64(now.timeIntervalSince1970 * 1000.0)
        let (lifecycles, visitedMsByID) = frames.threadList.allLifecycleRecordsAndLocalVisitedMs()
        let pinOrderKeys = frames.allPinOrderKeysByScopedID()
        let parentByChildID = Dictionary(ThreadListPartition.parentLinks(threads).map { ($0.childID, $0.parentID) }, uniquingKeysWith: { first, _ in first })
        var parentAttention = Set<String>(), parentWorking = Set<String>()
        for child in threads {
            guard let parentID = parentByChildID[child.id] else { continue }
            let cRec = lifecycles[child.id]
            if child.status == .approval || child.status == .input || cRec?.needsInput == true || cRec?.hasChildAttention == true {
                parentAttention.insert(parentID)
            } else if child.status == .working || child.status == .waiting || cRec?.isWorking == true || cRec?.isWaiting == true {
                let isRemote = child.organizedParent == .unspecified && isRemoteDelegatedChild(
                    launchedByKind: child.launchOrigin?.kind, via: child.launchOrigin?.via,
                    launcherEnvironmentID: child.launchOrigin?.environmentID, isSubagentLineage: child.parentThreadID != nil
                )
                if !isRemote { parentWorking.insert(parentID) }
            }
        }

        func browseTier(_ t: ThreadSummary) -> Int {
            if t.sideChatOfThreadID != nil { return 7 }
            let rec = lifecycles[t.id]
            let raised = rec.map { LiveThreadListCatalogStore.raisedHandWhileSnoozed($0) } ?? false
            if !raised && (rec?.snoozedUntil.map { $0 > now } ?? false) { return 5 }
            let attn = t.status == .approval || t.status == .input || rec?.needsInput == true || rec?.hasChildAttention == true
                || t.childCounts.needsYou > 0 || parentAttention.contains(t.id)
            let work = t.status == .working || t.status == .waiting || rec?.isWorking == true || rec?.isWaiting == true
                || t.childCounts.running > 0 || parentWorking.contains(t.id)
            let isFoldedChild = t.organizedParent == .unspecified && (
                t.parentThreadID != nil || (t.launchOrigin.map {
                    foldsUnderLauncherRow(launchedByKind: $0.kind, via: $0.via, launcherEnvironmentID: $0.environmentID, isSubagentLineage: t.parentThreadID != nil, pinned: t.isPinned)
                } ?? false)
            )
            if isFoldedChild { return attn ? 0 : 7 }
            if attn { return 0 }
            if work { return 1 }
            let woke = rec.map { LiveThreadListCatalogStore.isWoke($0, localVisitedMs: visitedMsByID[t.id], raisedHand: raised, nowMs: nowMs) } ?? false
            if t.unreadCount > 0 || woke { return 2 }
            if rec?.settled == true { return 6 }
            return t.isPinned ? 3 : 4
        }

        return threads.enumerated().map { ($0.offset, $0.element, browseTier($0.element)) }.sorted { l, r in
            if l.2 != r.2 { return l.2 < r.2 }
            switch l.2 {
            case 3:
                switch (pinOrderKeys[l.1.id], pinOrderKeys[r.1.id]) {
                case let (a?, b?) where a != b: return a < b
                case (_?, nil): return true
                case (nil, _?): return false
                default: break
                }
            case 5:
                let lw = lifecycles[l.1.id]?.snoozedUntil ?? .distantFuture, rw = lifecycles[r.1.id]?.snoozedUntil ?? .distantFuture
                if lw != rw { return lw < rw }
            case 6:
                let lu = l.1.updatedAt?.timeIntervalSince1970 ?? 0, ru = r.1.updatedAt?.timeIntervalSince1970 ?? 0
                if lu != ru { return lu > ru }
            default: break
            }
            let lp = (l.1.lastPromptAt ?? l.1.updatedAt)?.timeIntervalSince1970 ?? 0
            let rp = (r.1.lastPromptAt ?? r.1.updatedAt)?.timeIntervalSince1970 ?? 0
            return lp != rp ? (lp > rp) : (l.0 < r.0)
        }.map(\.1)
    }
}
