import Foundation
#if canImport(UserNotifications)
import UserNotifications
#endif

/// Production Swift 6 `GoatCoreClientProtocol` implementation wired directly to M1-INT
/// `NativeClientHandle` + `PenPairingService` via `NativeClientBridgeProtocol`.
///
/// Split cleanly across modular extensions (`+ThreadAndInbox`, `+Transport`, `DevSurfaces`)
/// covering all 5 priority real-hub E2E paths plus M4-A developer surfaces.
public final class LiveGoatCoreClient: GoatCoreClientProtocol, @unchecked Sendable {
    static let defaultRpcTimeoutMs: UInt64 = 15_000
    static let maxDrainBatchesPerPass = 64
    static let maxEarlyResponses = 128

    let bridge: any NativeClientBridgeProtocol
    let machineStore: NativePairedMachineStore
    let identity: GoatAppIdentity
    let frames = LiveGoatCoreClientFrames()
    let historyPages = ThreadHistoryPageStore()
    let fileTreeCache = LiveFileTreeCache()
    let presenceAndPush = LivePresenceAndPushState()
    let phoneAlertCoordinator = PhoneAlertCoordinator()
    let hotShellStore: NativeHotShellSnapshotStore
    var cachedHotShellSnapshot: NativeHotShellSnapshot?
    var hotShellLastPersistKey: String = ""
    var hotShellPersistWorkItem: DispatchWorkItem?
    var onPhoneAlertDeliveredForTesting: (@Sendable (PhoneAlertNotificationPayload) -> Void)?
    var phoneAlertAppActiveOverrideForTesting: Bool?
    var cachedDiffRefsByKey: [String: (from: String?, to: String?)] = [:]
    var cachedDiffFileMetaByKey: [String: (changeType: String, oldPath: String)] = [:]
    public let suspensionParticipant: NativeClientSuspensionParticipant
    let reconnectBaseDelaySeconds: TimeInterval
    let reconnectMaxDelaySeconds: TimeInterval
    let botSettingsHostStatusWaitTimeoutNanoseconds: UInt64
    /// The GOAT Bot computer this device saved or picked (goat.preferences), read by the non-claim Home resolver.
    var botPreferences: @MainActor @Sendable () -> SettingsPreferences? = { nil }
    let goatBotSelection: @Sendable () -> GoatBotDeviceSelection

    let lock = NSLock()
    let drainQueue = DispatchQueue(label: "si.goat.native.live-client.drain", qos: .userInitiated)
    let reconnectQueue = DispatchQueue(label: "si.goat.native.live-client.reconnect", qos: .utility)
    let workspaceNotifyQueue = DispatchQueue(label: "si.goat.native.live-client.workspace-notify", qos: .utility)
    var wakeToken: UInt64?
    var isDraining = false
    var drainPending = false
    var workspaceBurstWorkItem: DispatchWorkItem?
    var workspaceBurstGeneration: UInt64 = 0
    var workspaceBurstCoalesceNanoseconds: UInt64 = 60_000_000
    var cachedOfflineShellSummary: (fetchedAt: Date, byMachine: [String: NativeShellMachineCountRecord])?
    var offlineShellSummaryGeneration: UInt64 = 0
    static let offlineShellSummaryTTLSeconds: TimeInterval = 5.0
    var memoryStatusGraceAfterFilesNanoseconds: UInt64 = 250_000_000

    var pairedMachines: [String: PersistedPairedMachineRecord] = [:]
    var machineOrder: [String] = []
    var activeMachineID: String?
    var socketIDByEnv: [String: String] = [:]
    /// The thread surface a focused thread screen claimed (`ThreadFocusSurfaceClaims`); a thread load does not replace it.
    /// Guarded by `surfaceLock`, which also serializes publishing the surface. The client `lock` is not used there: the
    /// wake callback takes it, and the transport could call back while a surface is published.
    var focusedThreadSurface: NativeClientSurface?
    let surfaceLock = NSLock()
    var socketGenerationByEnv: [String: UInt64] = [:]
    var connectionStatusByEnv: [String: MachineConnectionStatus] = [:]
    var subscribedThreadsByEnv: [String: Set<String>] = [:]
    var maxSeqByScopedThread: [String: UInt64] = [:]
    var cachedBotsRawJSONByEnv: [String: String] = [:]
    var cachedRemotePoolBotsByHub: [String: (revisionKey: String, rawJSON: String)] = [:]
    var botsCacheGenerationByEnv: [String: UInt64] = [:]
    var composerConfigByScopedThread: [String: ComposerConfiguration] = [:]
    var outboxScopeByEntryID: [String: (environmentID: String, threadID: String, clientRequestID: String, payloadJSON: String)] = [:]
    var newThreadEnqueuedByMessageID: [String: GoatThreadRef] = [:]
    var uploadedAttachmentsByKey: [String: UploadedAttachmentWireMetadata] = [:]
    var uploadedAttachmentPreviewsByKey: [String: Data] = [:]
    var uploadedAttachmentPreviewOrder: [String] = []
    var uploadedAttachmentPreviewTotalBytes: Int = 0
    var pendingSocketIDByEnv: [String: String] = [:]
    var reconnectAttemptByEnv: [String: Int] = [:]
    var reconnectWorkItemByEnv: [String: DispatchWorkItem] = [:]
    var reconnectTokenByEnv: [String: UUID] = [:]
    var revokedEnvIDs: Set<String> = []
    var networkMonitorCancel: (@Sendable () -> Void)?
    var activePairingGeneration: UInt64 = 0
    var activePairingHandleID: String?
    var activePairingHandleGeneration: UInt64 = 0
    var lastConnectorsEnvironmentID: String?

    struct ReadRPCFlightKey: Hashable, Sendable {
        let environmentID: String
        let socketID: String
        let method: String
        let paramsJSON: String
    }

    final class SharedReadRPCFlight: @unchecked Sendable {
        let key: ReadRPCFlightKey
        var requestID: String?
        var waiters: [UUID: CheckedContinuation<String?, any Error>] = [:]
        var isSending: Bool = true
        var pendingRegistrations: Int = 0
        var completedResult: Result<String?, any Error>?
        var maxTimeoutMs: UInt64

        init(key: ReadRPCFlightKey, timeoutMs: UInt64) {
            self.key = key
            self.maxTimeoutMs = timeoutMs
        }
    }

    struct BotRefreshQueueItem {
        let envID: String
        let gen: UInt64
        let fromConnect: Bool
        var completions: [SingleShotSignal]
    }

    var pendingRPCs: [String: (environmentID: String, continuation: CheckedContinuation<String?, any Error>)] = [:]
    var inFlightReadRPCs: [ReadRPCFlightKey: SharedReadRPCFlight] = [:]
    var sharedFlightByRequestID: [String: SharedReadRPCFlight] = [:]
    var earlyRPCResponses: [String: Result<String?, any Error>] = [:]
    var earlyRPCOrder: [String] = []
    var inFlightMarkReadTasks: [String: Task<Void, any Error>] = [:]
    var markReadBackpressureRetryDelaysNs: [UInt64] = [150_000_000, 350_000_000]
    var subscriptionRetryDelaysNs: [UInt64] = [250_000_000, 500_000_000, 1_000_000_000]

    var notificationPrivacy: NotificationPrivacyMode = .safeGeneric
    var appearancePreference: AppearancePreference = .system
    var lastClearedLabel: String?
    var reviewedDiffKeys: Set<String> = []
    var cachedTerminals: [String: TerminalSessionItem] = [:]
    var terminalRosterScanInFlight: Bool = false
    var terminalRosterLastScanAt: Date?
    var botsRefreshInFlightByEnv: Set<String> = []
    var connectBotsRefreshInFlightByEnv: Set<String> = []
    var connectBotsRefreshLastAttemptByEnv: [String: Date] = [:]
    var botsRefreshLastAttemptByEnv: [String: Date] = [:]
    var botRefreshActiveCount: Int = 0
    var botRefreshPendingQueue: [BotRefreshQueueItem] = []
    static let maxConcurrentBotRefreshes = 3
    static let botRefreshCooldownSeconds: TimeInterval = 10.0
    var remotePoolBotsRefreshInFlight: Bool = false
    var cachedUsageLedgerByEnv: [String: (fetchedAt: Date, rawJSON: String)] = [:]
    var cachedPRListPagesByKey: [String: (fetchedAt: Date, page: PullRequestListPage)] = [:]
    var cachedPRStatsByKey: [String: (fetchedAt: Date, counts: PullRequestDiffCounts)] = [:]
    static let maxCachedTerminals = 256
    static let maxCachedPullRequests = 256
    static let maxCachedDiffEntries = 256
    static let maxCachedScopedThreads = 512

    var cachedPullRequests: [String: PrSummaryItem] = [:]
    var cachedReviewCommentsList: [PrReviewCommentItem] = []
    var outboxEmptyConfirmedEnvs: Set<String> = []
    var outboxGenerationByEnv: [String: UInt64] = [:]
    var outboxDrainInFlightByEnv: Set<String> = []
    var outboxDrainPendingByEnv: Set<String> = []
    var lastDrainedSocketIDByEnv: [String: String] = [:]
    var botHydrationGraceNanoseconds: UInt64 = 250_000_000
    var drainBatchActive: Bool = false
    var drainPendingWorkspaceNotification: Bool = false
    var drainPendingTerminalsNotification: Bool = false
    var perfShellCardsQueryCount: Int = 0
    var perfShellSummaryQueryCount: Int = 0
    var perfWorkspaceNotificationCount: Int = 0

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
        goatBotSelection: @escaping @Sendable () -> GoatBotDeviceSelection = { .none }
    ) {
        self.bridge = bridge
        self.identity = identity
        self.machineStore = machineStore ?? NativePairedMachineStore(accessGroup: identity.keychainAccessGroup)
        self.hotShellStore = hotShellStore ?? (enableNetworkMonitor
            ? NativeHotShellSnapshotStore.liveDefault(bundleIdentifier: identity.bundleIdentifier)
            : NativeHotShellSnapshotStore.inMemory())
        self.cachedHotShellSnapshot = self.hotShellStore.readSync()
        self.suspensionParticipant = NativeClientSuspensionParticipant(bridge: bridge)
        self.reconnectBaseDelaySeconds = max(0.01, reconnectBaseDelaySeconds)
        self.reconnectMaxDelaySeconds = max(self.reconnectBaseDelaySeconds, reconnectMaxDelaySeconds)
        self.botSettingsHostStatusWaitTimeoutNanoseconds = botSettingsHostStatusWaitTimeoutNanoseconds
        self.goatBotSelection = goatBotSelection

        let hydrated = CutoverMachineHydrator.hydrateIfNeeded(
            cutoverState: cutoverState,
            store: self.machineStore,
            localCatalogMetadataProvider: localCatalogMetadataProvider
        )
        for record in hydrated.machines {
            pairedMachines[record.environmentID] = record
            machineOrder.append(record.environmentID)
            connectionStatusByEnv[record.environmentID] = .offline
            // Register host `environmentID` (thisMachine.nodeId), NEVER Pen QR `record.nodeID` (`P2-07`).
            frames.catalog.recordLocalNodeID(record.environmentID, forTransport: record.environmentID)
        }
        activeMachineID = hydrated.activeMachineID.flatMap { pairedMachines[$0] != nil ? $0 : nil } ?? machineOrder.first

        self.wakeToken = try? bridge.subscribeWake { [weak self] in
            self?.scheduleDrain()
        }
        frames.onPhoneHello = { [weak self] envID, socketID in
            self?.handlePhoneHelloConnected(environmentID: envID, socketID: socketID)
            self?.scheduleOutboxDrainOnReconnect(environmentID: envID, socketID: socketID)
        }
        frames.onWorkspaceChanged = { [weak self] in
            self?.notifyWorkspaceChanged()
        }
        frames.onWorkspaceChangedBurst = { [weak self] in
            self?.notifyWorkspaceChangedCoalesced()
        }
        frames.onOfflineSummaryInvalidated = { [weak self] in
            self?.lock.withLock { self?.invalidateOfflineShellSummaryLocked() }
        }
        frames.shouldNotifyCardThreadChanged = { [weak self] envID, rawThreadID in
            self?.isThreadObservedForCardNotifications(environmentID: envID, rawThreadID: rawThreadID) ?? false
        }
        frames.onThreadChanged = { [weak self] envID, rawThreadID in
            self?.notifyThreadChanged(environmentID: envID, rawThreadID: rawThreadID)
        }
        frames.botSettings.onTerminalStateChanged = { [weak self] envID, termID, status, exitCode in
            guard let self else { return }
            self.updateCachedTerminalStatus(environmentID: envID, sessionID: termID, status: status, exitCode: exitCode)
            self.notifyTerminalsChanged()
        }
        frames.onPushTargetUpdated = { [weak self] envID, target in
            self?.handlePushTargetAdvertised(environmentID: envID, target: target)
        }
        frames.onNotificationDismissed = { [weak self] envID, socketID, event in
            self?.handleNotificationDismissedFrame(environmentID: envID, socketID: socketID, event: event)
        }
        frames.onPhoneAlert = { [weak self] envID, socketID, event in
            self?.handlePhoneAlertFrame(environmentID: envID, socketID: socketID, event: event)
        }
        if let uniFFI = bridge as? UniFFINativeClientBridge {
            uniFFI.setParsedInboundFrameHandler { [weak self] envID, socketID, rawJSON, preParsed in
                guard let self else { return }
                guard self.isCurrentSocket(environmentID: envID, socketID: socketID) else { return }
                self.forwardExtendedRuntimeFrames(environmentID: envID, rawJSON: rawJSON, preParsedRoot: preParsed?.dict)
                self.frames.handleInboundFrame(
                    environmentID: envID,
                    socketID: socketID,
                    rawJSON: rawJSON,
                    preParsedRoot: preParsed?.dict,
                    machineNameLookup: { self.machineDisplayName(for: $0) }
                )
            }
        } else {
            bridge.setInboundFrameHandler { [weak self] envID, socketID, rawJSON in
                guard let self else { return }
                guard self.isCurrentSocket(environmentID: envID, socketID: socketID) else { return }
                let parsedRoot = LiveGoatCoreClientProjections.parseJSONObject(rawJSON)
                self.forwardExtendedRuntimeFrames(environmentID: envID, rawJSON: rawJSON, preParsedRoot: parsedRoot)
                self.frames.handleInboundFrame(
                    environmentID: envID,
                    socketID: socketID,
                    rawJSON: rawJSON,
                    preParsedRoot: parsedRoot,
                    machineNameLookup: { self.machineDisplayName(for: $0) }
                )
            }
        }
        if enableNetworkMonitor {
            startNetworkPathMonitoring()
        }
    }

    deinit {
        frames.botSettings.cancelAllHostStatusWaiters()
        stopReconnectAndNetworkMonitoring()
        let (openPairingHandle, pendingBotSignals, pendingBurstWork) = lock.withLock { () -> (String?, [SingleShotSignal], DispatchWorkItem?) in
            let handle = activePairingHandleID
            activePairingHandleID = nil
            activePairingHandleGeneration = 0
            let signals = botRefreshPendingQueue.flatMap(\.completions)
            botRefreshPendingQueue.removeAll()
            let burst = workspaceBurstWorkItem
            workspaceBurstWorkItem = nil
            workspaceBurstGeneration &+= 1
            return (handle, signals, burst)
        }
        pendingBurstWork?.cancel()
        for sig in pendingBotSignals {
            sig.signal()
        }
        if let openPairingHandle {
            bridge.pairClose(handleID: openPairingHandle)
        }
        bridge.setInboundFrameHandler(nil)
        if let token = wakeToken {
            bridge.unsubscribeWake(token: token)
        }
    }

    public func ffiMetricsSnapshot() -> FfiBoundaryMetricsSnapshot {
        bridge.metricsSnapshot()
    }

    // MARK: - Path 1 & 2: Workspace, Pairing, Machines & Threads

    public func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot {
        // Never clobber an active `focusedThreadSurface` back to `.workspace` on 80ms workspace refreshes (`IOS-P0-6`).
        surfaceLock.withLock {
            let surface = focusedThreadSurface ?? .workspace
            bridge.setActiveSurface(surface)
            suspensionParticipant.recordForegroundSurface(surface)
        }

        let offlineMachines = lock.withLock { () -> [PersistedPairedMachineRecord] in
            machineOrder.compactMap { envID in
                guard socketIDByEnv[envID] == nil,
                      pendingSocketIDByEnv[envID] == nil,
                      reconnectWorkItemByEnv[envID] == nil,
                      !revokedEnvIDs.contains(envID) else {
                    return nil
                }
                return pairedMachines[envID]
            }
        }
        if !offlineMachines.isEmpty {
            connectMachinesWithStagger(offlineMachines)
        }

        // Hydrate bots asynchronously in bounded background tasks so `loadWorkspaceSnapshot()`
        // returns promptly (<=250ms grace window for LAN/tests, <1ms once cached) instead of stalling across 19+ machines.
        await scheduleBackgroundBotHydrationIfNeeded()

        return buildWorkspaceSnapshot(shellCards: nil)
    }

    func handlePhoneAlertFrame(environmentID: String, socketID: String, event: HostPhoneAlertEvent) {
        _ = socketID
        guard phoneAlertCoordinator.claimAlertEvent(event.eventID) else { return }
        let (privacy, appActiveOverride, testDeliver) = lock.withLock {
            (notificationPrivacy, phoneAlertAppActiveOverrideForTesting, onPhoneAlertDeliveredForTesting)
        }
        let presence = presenceAndPush.currentPresence()
        let appActive = appActiveOverride ?? (presence.focused && presence.visible)
        let pushRegistered = presenceAndPush.pushTarget(for: environmentID) != nil
        guard PhoneAlertCoordinator.shouldShowAlert(event, appActive: appActive, pushRegistered: pushRegistered) else {
            return
        }
        let scopedID = HostScopedThreadID.format(environmentID: environmentID, threadID: event.threadID)
        let threadTitle = frames.liveThreads().first(where: { $0.id == scopedID })?.title
        let payload = PhoneAlertCoordinator.buildPayload(
            alert: event,
            privacy: privacy,
            threadTitle: threadTitle
        )
        NotificationCenter.default.post(
            name: .goatLivePhoneAlertDidReceive,
            object: payload
        )
        if let testDeliver {
            testDeliver(payload)
            return
        }
        #if canImport(UserNotifications)
        if Bundle.main.bundleURL.pathExtension == "app" {
            let content = UNMutableNotificationContent()
            content.title = payload.title
            content.body = payload.body
            content.sound = .default
            content.threadIdentifier = payload.collapseID
            content.userInfo = payload.userInfo
            let request = UNNotificationRequest(identifier: payload.identifier, content: content, trigger: nil)
            UNUserNotificationCenter.current().add(request, withCompletionHandler: nil)
        }
        #endif
    }

    final class SingleShotSignal: @unchecked Sendable {
        private let lock = NSLock()
        private var signaled = false
        private var continuation: CheckedContinuation<Void, Never>?

        func signal() {
            let cont: CheckedContinuation<Void, Never>? = lock.withLock {
                guard !signaled else { return nil }
                signaled = true
                let pending = continuation
                continuation = nil
                return pending
            }
            cont?.resume()
        }

        func wait() async {
            await withCheckedContinuation { (cont: CheckedContinuation<Void, Never>) in
                let shouldResumeNow = lock.withLock { () -> Bool in
                    if signaled { return true }
                    continuation = cont
                    return false
                }
                if shouldResumeNow {
                    cont.resume()
                }
            }
        }
    }

    /// Shared cap-3 / 10s-cooldown bot hydration scheduler used by connect-triggered
    /// `refreshBotsAsync` so 21-host connects never fire 21 concurrent `list_bots` RPCs.
    func enqueueBotHydration(
        envIDs: [String],
        fromConnect: Bool,
        completionSignal: SingleShotSignal? = nil
    ) -> Bool {
        guard !envIDs.isEmpty else { return false }
        let now = Date()
        // Check live/cached bot presence OUTSIDE `self.lock` (never parse JSON under lock).
        let cachedRawByEnv: [String: String] = lock.withLock {
            var map: [String: String] = [:]
            for envID in envIDs {
                if let raw = cachedBotsRawJSONByEnv[envID] { map[envID] = raw }
            }
            return map
        }
        var filtered: [String] = []
        for envID in envIDs {
            let botSnap = frames.botSettings.snapshot(for: envID)
            let hasLiveCardBots = botSnap.botsSnapshotReady || !botSnap.botsByID.isEmpty
            if hasLiveCardBots { continue }
            if !fromConnect, let raw = cachedRawByEnv[envID],
               !frames.parsedBotBundle(bundleKey: "env:\(envID)", rawJSON: raw).isEmpty {
                continue
            }
            filtered.append(envID)
        }
        guard !filtered.isEmpty else { return false }

        let (startedItems, didEnqueue): ([BotRefreshQueueItem], Bool) = lock.withLock {
            let activeID = activeMachineID
            var enqueuedOrAttached = false
            for envID in filtered {
                guard socketIDByEnv[envID] != nil else { continue }
                let isActiveHost = (envID == activeID)
                if fromConnect {
                    guard !connectBotsRefreshInFlightByEnv.contains(envID),
                          !botsRefreshInFlightByEnv.contains(envID) else { continue }
                    if let lastAttempt = connectBotsRefreshLastAttemptByEnv[envID] ?? botsRefreshLastAttemptByEnv[envID],
                       now.timeIntervalSince(lastAttempt) < Self.botRefreshCooldownSeconds {
                        continue
                    }
                    connectBotsRefreshInFlightByEnv.insert(envID)
                    connectBotsRefreshLastAttemptByEnv[envID] = now
                } else {
                    if let queuedIdx = botRefreshPendingQueue.firstIndex(where: { $0.envID == envID }) {
                        if let completionSignal {
                            botRefreshPendingQueue[queuedIdx].completions.append(completionSignal)
                        }
                        if isActiveHost && queuedIdx > 0 {
                            let prioritized = botRefreshPendingQueue.remove(at: queuedIdx)
                            botRefreshPendingQueue.insert(prioritized, at: 0)
                        }
                        enqueuedOrAttached = true
                        continue
                    }
                    guard !botsRefreshInFlightByEnv.contains(envID) else { continue }
                    if let lastAttempt = botsRefreshLastAttemptByEnv[envID],
                       now.timeIntervalSince(lastAttempt) < Self.botRefreshCooldownSeconds {
                        continue
                    }
                    botsRefreshInFlightByEnv.insert(envID)
                    botsRefreshLastAttemptByEnv[envID] = now
                }
                let nextGen = (botsCacheGenerationByEnv[envID] ?? 0) &+ 1
                botsCacheGenerationByEnv[envID] = nextGen
                let item = BotRefreshQueueItem(
                    envID: envID,
                    gen: nextGen,
                    fromConnect: fromConnect,
                    completions: completionSignal.map { [$0] } ?? []
                )
                if isActiveHost {
                    botRefreshPendingQueue.insert(item, at: 0)
                } else {
                    botRefreshPendingQueue.append(item)
                }
                enqueuedOrAttached = true
            }
            guard enqueuedOrAttached else { return ([], false) }
            return (dequeueBotRefreshItemsLocked(), true)
        }
        for item in startedItems {
            launchBotRefreshWorker(item)
        }
        return didEnqueue
    }

    private func dequeueBotRefreshItemsLocked() -> [BotRefreshQueueItem] {
        var ready: [BotRefreshQueueItem] = []
        while botRefreshActiveCount < Self.maxConcurrentBotRefreshes, !botRefreshPendingQueue.isEmpty {
            let next = botRefreshPendingQueue.removeFirst()
            botRefreshActiveCount += 1
            ready.append(next)
        }
        return ready
    }

    private func launchBotRefreshWorker(_ item: BotRefreshQueueItem) {
        Task.detached(priority: .utility) { [weak self] in
            guard let self else {
                for sig in item.completions { sig.signal() }
                return
            }
            let raw = try? await self.performCanonicalRPC(
                environmentID: item.envID,
                method: "list_bots",
                paramsJSON: "{}",
                clientRequestID: UUID().uuidString,
                timeoutMs: 3_000
            )
            let (updated, nextItems) = self.lock.withLock { () -> (Bool, [BotRefreshQueueItem]) in
                if item.fromConnect {
                    self.connectBotsRefreshInFlightByEnv.remove(item.envID)
                    if let raw, raw.contains("\"bots\"") {
                        self.botsRefreshLastAttemptByEnv[item.envID] = Date()
                    } else if raw == nil {
                        self.botsRefreshLastAttemptByEnv[item.envID] = Date()
                    }
                } else {
                    self.botsRefreshInFlightByEnv.remove(item.envID)
                }
                var didUpdate = false
                if let raw, self.botsCacheGenerationByEnv[item.envID] == item.gen {
                    self.cachedBotsRawJSONByEnv[item.envID] = raw
                    didUpdate = true
                }
                self.botRefreshActiveCount = max(0, self.botRefreshActiveCount - 1)
                let more = self.dequeueBotRefreshItemsLocked()
                return (didUpdate, more)
            }
            if updated {
                self.notifyWorkspaceChanged()
            }
            for sig in item.completions { sig.signal() }
            for nextItem in nextItems {
                self.launchBotRefreshWorker(nextItem)
            }
        }
    }

    private func scheduleBackgroundBotHydrationIfNeeded() async {
        // Local `list_bots {}` without `machine` is `LocalUiOnly` on paired phone sockets (`P0-23`);
        // local bots arrive via `subscribe_cards` (`bot_changed` / `bot_removed`). Only fetch remote
        // Pool Hub bots (`list_bots { machine }`, exempted in `phone.rs:841-846`).
        var hydrationTasks: [Task<Void, Never>] = []
        // Always prune stale remote Pool Hub bots synchronously before snapshotting so clearing
        // `poolOwner` immediately drops phantom bots, then hydrate any new remote Pool Hub revision
        // with a short non-blocking grace window (instant on fast/local hubs, backgrounded if slow).
        pruneStaleRemotePoolBots()
        let hasPendingRemotePoolHub = hasRemotePoolHubBotsToFetch()
        if hasPendingRemotePoolHub {
            let shouldFetchPoolHub: Bool = lock.withLock {
                guard !remotePoolBotsRefreshInFlight else { return false }
                remotePoolBotsRefreshInFlight = true
                return true
            }
            if shouldFetchPoolHub {
                let poolTask = Task.detached(priority: .utility) { [weak self] in
                    guard let self else { return }
                    defer { self.lock.withLock { self.remotePoolBotsRefreshInFlight = false } }
                    let changed = await self.fetchRemotePoolHubBotsIfNeeded()
                    if changed {
                        self.notifyWorkspaceChanged()
                    }
                }
                hydrationTasks.append(poolTask)
            }
        }
        if !hydrationTasks.isEmpty {
            let pendingTasks = hydrationTasks
            let graceNs = lock.withLock { botHydrationGraceNanoseconds }
            let signal = SingleShotSignal()
            // True non-blocking race: returns as soon as either all fast/LAN hydration tasks finish
            // or the grace timer expires, while slow WAN RPCs continue in background and notify on completion.
            let timerTask = Task.detached(priority: .utility) {
                if graceNs > 0 {
                    try? await Task.sleep(nanoseconds: graceNs)
                }
                signal.signal()
            }
            Task.detached(priority: .utility) {
                for task in pendingTasks {
                    await task.value
                }
                timerTask.cancel()
                signal.signal()
            }
            await withTaskCancellationHandler {
                await signal.wait()
            } onCancel: {
                timerTask.cancel()
                signal.signal()
            }
        }
    }

    // MARK: - Extended Runtime Frame Forwarding (`P0-10`, `P0-11`)

    private func forwardExtendedRuntimeFrames(
        environmentID: String,
        rawJSON: String,
        preParsedRoot: [String: Any]? = nil
    ) {
        guard let root = preParsedRoot ?? LiveGoatCoreClientProjections.parseJSONObject(rawJSON),
              let frameType = root["type"] as? String else {
            return
        }
        switch frameType {
        case "thread_caught_up":
            frames.botSettings.runtimeStore.handleFrame(frameType, root: root, environmentID: environmentID)
            if let rawThreadID = (root["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
               !rawThreadID.isEmpty,
               let folded = root["foldedTurns"] as? [[String: Any]], !folded.isEmpty {
                let targetEnv = ((root["machine"] as? [String: Any])?["nodeId"] as? String)?
                    .trimmingCharacters(in: .whitespacesAndNewlines)
                let resolvedEnv = (targetEnv?.isEmpty == false ? targetEnv! : environmentID)
                let scoped = HostScopedThreadID.format(environmentID: resolvedEnv, threadID: rawThreadID)
                historyPages.recordFoldedTurns(scopedThreadID: scoped, foldedTurns: folded)
                if let remoteNode = targetEnv, !remoteNode.isEmpty, remoteNode != environmentID {
                    let remoteScoped = HostScopedThreadID.format(
                        environmentID: environmentID,
                        threadID: "goat2-remote:\(remoteNode):\(rawThreadID)"
                    )
                    historyPages.recordFoldedTurns(scopedThreadID: remoteScoped, foldedTurns: folded)
                }
            }
        case "item_started", "pull_request_changed", "pull_request_refreshes":
            frames.botSettings.runtimeStore.handleFrame(frameType, root: root, environmentID: environmentID)
        default:
            break
        }
    }

    // MARK: - Automatic Offline Outbox Auto-Drain on Host Reconnect (`IOS-P0-7`)

    func scheduleOutboxDrainOnReconnect(environmentID envID: String, socketID: String) {
        let shouldLaunch: Bool = lock.withLock {
            let resolvedSocket = socketID.isEmpty ? (socketIDByEnv[envID] ?? "") : socketID
            guard !resolvedSocket.isEmpty,
                  socketIDByEnv[envID] != nil,
                  !revokedEnvIDs.contains(envID) else {
                return false
            }
            guard lastDrainedSocketIDByEnv[envID] != resolvedSocket else {
                return false
            }
            lastDrainedSocketIDByEnv[envID] = resolvedSocket
            outboxEmptyConfirmedEnvs.remove(envID)
            return true
        }
        guard shouldLaunch else { return }
        Task.detached(priority: .userInitiated) { [weak self] in
            await self?.drainPendingOutbox(environmentID: envID)
        }
    }

    func drainPendingOutbox(environmentID envID: String) async {
        let acquired: Bool = lock.withLock {
            if outboxDrainInFlightByEnv.contains(envID) {
                outboxDrainPendingByEnv.insert(envID)
                return false
            }
            outboxDrainInFlightByEnv.insert(envID)
            return true
        }
        guard acquired else { return }

        defer {
            let needsFollowUp: Bool = lock.withLock {
                outboxDrainInFlightByEnv.remove(envID)
                return outboxDrainPendingByEnv.remove(envID) != nil
            }
            if needsFollowUp {
                Task.detached(priority: .userInitiated) { [weak self] in
                    await self?.drainPendingOutbox(environmentID: envID)
                }
            }
        }

        let startGen = lock.withLock { outboxGenerationByEnv[envID] ?? 0 }
        guard lock.withLock({ socketIDByEnv[envID] != nil && !revokedEnvIDs.contains(envID) }) else {
            return
        }
        guard let rawEntries = try? bridge.listOutbox(environmentID: envID, scopeID: "") else {
            return
        }
        let drainableStatuses: Set<String> = ["queued", "retry_scheduled", "pending", "ready"]
        let pending = rawEntries
            .filter { drainableStatuses.contains($0.status.lowercased()) }
            .sorted { lhs, rhs in
                if lhs.createdAtMs != rhs.createdAtMs { return lhs.createdAtMs < rhs.createdAtMs }
                return lhs.entryID < rhs.entryID
            }

        if pending.isEmpty {
            lock.withLock {
                if (outboxGenerationByEnv[envID] ?? 0) == startGen {
                    outboxEmptyConfirmedEnvs.insert(envID)
                }
            }
            return
        }

        var blockedScopes = Set<String>()
        var anyDelivered = false
        for record in pending {
            guard lock.withLock({ socketIDByEnv[envID] != nil && !revokedEnvIDs.contains(envID) }) else {
                break
            }
            if !record.scopeID.isEmpty && blockedScopes.contains(record.scopeID) {
                continue
            }
            let method: String
            let newThreadMsgID = Self.newThreadMessageID(entryID: record.entryID)
            switch record.kind {
            case .offlineApproval:
                method = "resolve_request"
            case .threadMessage:
                method = newThreadMsgID != nil ? "start_thread" : "send_input"
            }

            do {
                let rpcJSON = try await performCanonicalRPC(
                    environmentID: envID,
                    method: method,
                    paramsJSON: record.payloadJSON,
                    clientRequestID: record.clientRequestID
                )
                // On cold-restart SQLite entries, `lifetime_attempts == 0` causes Rust `ack_delivered`
                // to throw `Conflict`; fall back to `cancelOutbox(entryID:)` so delivered rows never wedge.
                do {
                    try bridge.ackOutboxDelivered(clientRequestID: record.clientRequestID)
                } catch {
                    _ = try? bridge.cancelOutbox(entryID: record.entryID)
                }
                anyDelivered = true
                if let msgID = newThreadMsgID {
                    let obj = LiveGoatCoreClientProjections.parseJSONObject(rpcJSON)
                    let resolvedTID = (obj?["threadId"] as? String)
                        ?? ((obj?["thread"] as? [String: Any])?["threadId"] as? String)
                        ?? record.scopeID
                    let ref = GoatThreadRef(environmentId: envID, threadId: resolvedTID)
                    lock.withLock { newThreadEnqueuedByMessageID[msgID] = ref }
                    notifyPendingOutboxChanged()
                } else {
                    lock.withLock { _ = outboxScopeByEntryID.removeValue(forKey: record.entryID) }
                    if !record.scopeID.isEmpty {
                        notifyThreadChanged(environmentID: envID, rawThreadID: record.scopeID)
                    }
                }
            } catch GoatCoreError.environmentOffline {
                break
            } catch {
                // Preserve per-scope FIFO order: do not send later messages in the same thread behind a failed head.
                if !record.scopeID.isEmpty {
                    blockedScopes.insert(record.scopeID)
                }
            }
        }

        if anyDelivered {
            notifyWorkspaceChanged()
        }
        if let remaining = try? bridge.listOutbox(environmentID: envID, scopeID: ""), remaining.isEmpty {
            lock.withLock {
                if (outboxGenerationByEnv[envID] ?? 0) == startGen {
                    outboxEmptyConfirmedEnvs.insert(envID)
                }
            }
        }
    }

    public func selectMachine(id: String) async throws -> WorkspaceSnapshot {
        let (machineToConnect, shouldPersistActive): (PersistedPairedMachineRecord?, Bool) = try lock.withLock {
            if let found = pairedMachines[id] {
                activeMachineID = id
                if let queuedIdx = botRefreshPendingQueue.firstIndex(where: { $0.envID == id }), queuedIdx > 0 {
                    let prioritized = botRefreshPendingQueue.remove(at: queuedIdx)
                    botRefreshPendingQueue.insert(prioritized, at: 0)
                }
                return (found, true)
            }
            let connected = Set(socketIDByEnv.keys)
            if let peer = frames.catalog.fleetPeer(nodeID: id, connectedTransports: connected) {
                activeMachineID = peer.nodeID
                // Never persist a transient fleet peer ID into Keychain activeMachineID.
                return (pairedMachines[peer.transportEnvironmentID], false)
            }
            throw GoatCoreError.rpcFailure(message: "Machine '\(id)' is not paired.")
        }
        if shouldPersistActive {
            machineStore.saveActiveMachineID(id)
        }
        if let machine = machineToConnect, lock.withLock({
            socketIDByEnv[machine.environmentID] == nil
                && pendingSocketIDByEnv[machine.environmentID] == nil
                && reconnectWorkItemByEnv[machine.environmentID] == nil
                && !revokedEnvIDs.contains(machine.environmentID)
        }) {
            _ = try? connectMachineSocket(machine)
        }
        return try await loadWorkspaceSnapshot()
    }

    public func reconnectMachine(id: String) async throws -> MachineSummary {
        let machine = try lock.withLock { () -> PersistedPairedMachineRecord in
            guard let found = pairedMachines[id] else {
                throw GoatCoreError.rpcFailure(message: "Machine '\(id)' is not paired.")
            }
            return found
        }
        resetReconnectBackoff(for: id)
        if let oldSocket = lock.withLock({
            let sock = socketIDByEnv.removeValue(forKey: id) ?? pendingSocketIDByEnv.removeValue(forKey: id)
            lastDrainedSocketIDByEnv.removeValue(forKey: id)
            invalidateOfflineShellSummaryLocked()
            return sock
        }) {
            bridge.closeManagedSocket(socketID: oldSocket, reason: "reconnect")
            lock.withLock { _ = subscribedThreadsByEnv.removeValue(forKey: id) }
        }
        try connectMachineSocket(machine)
        let liveStatus = lock.withLock { connectionStatusByEnv[id] ?? .connecting }
        return machine.toMachineSummary(status: liveStatus, activeThreadCount: 0)
    }

    public func removeMachine(id: String) async throws -> WorkspaceSnapshot {
        let oldSockets: [String] = lock.withLock {
            pairedMachines.removeValue(forKey: id)
            machineOrder.removeAll { $0 == id }
            connectionStatusByEnv.removeValue(forKey: id)
            subscribedThreadsByEnv.removeValue(forKey: id)
            cachedBotsRawJSONByEnv.removeValue(forKey: id)
            cachedRemotePoolBotsByHub.removeValue(forKey: id)
            if let hubOwner = frames.catalog.poolOwner(for: id) {
                cachedRemotePoolBotsByHub.removeValue(forKey: hubOwner.nodeID)
            }
            botsCacheGenerationByEnv[id] = (botsCacheGenerationByEnv[id] ?? 0) &+ 1
            reconnectWorkItemByEnv.removeValue(forKey: id)?.cancel()
            reconnectTokenByEnv.removeValue(forKey: id)
            reconnectAttemptByEnv.removeValue(forKey: id)
            revokedEnvIDs.remove(id)
            outboxEmptyConfirmedEnvs.remove(id)
            outboxGenerationByEnv[id] = (outboxGenerationByEnv[id] ?? 0) &+ 1
            lastDrainedSocketIDByEnv.removeValue(forKey: id)
            invalidateOfflineShellSummaryLocked()
            if activeMachineID == id { activeMachineID = machineOrder.first }
            if lastConnectorsEnvironmentID == id { lastConnectorsEnvironmentID = nil }
            var socks: [String] = []
            if let activeSock = socketIDByEnv.removeValue(forKey: id) { socks.append(activeSock) }
            if let pendingSock = pendingSocketIDByEnv.removeValue(forKey: id) { socks.append(pendingSock) }
            return socks
        }
        for oldSocket in oldSockets {
            bridge.closeManagedSocket(socketID: oldSocket, reason: "removed")
        }
        frames.clearEnvironment(id)
        historyPages.clearEnvironment(id)
        clearCachedTerminals(environmentID: id)
        notifyTerminalsChanged()
        fileTreeCache.clearEnvironment(id)
        presenceAndPush.clearEnvironment(id)
        lock.withLock {
            cachedUsageLedgerByEnv.removeValue(forKey: id)
            cachedPRListPagesByKey.removeAll()
            cachedPRStatsByKey.removeAll()
            if let existingHotShell = cachedHotShellSnapshot {
                let pruned = existingHotShell.removingMachine(id: id)
                cachedHotShellSnapshot = pruned
                hotShellLastPersistKey = ""
                hotShellStore.writeAsync(pruned)
            }
            // If activeMachineID pointed to a fleet peer whose only transport was the removed hub, reset it.
            if let active = activeMachineID, pairedMachines[active] == nil,
               frames.catalog.fleetPeer(nodeID: active, connectedTransports: Set(socketIDByEnv.keys)) == nil {
                activeMachineID = machineOrder.first
            }
        }
        pruneStaleRemotePoolBots()
        failPendingRPCs(for: id, error: GoatCoreError.environmentOffline(environmentID: id))
        persistMachinesSnapshot()
        let persistedActive = lock.withLock { activeMachineID.flatMap { pairedMachines[$0] != nil ? $0 : nil } }
        machineStore.saveActiveMachineID(persistedActive)
        return try await loadWorkspaceSnapshot()
    }

    public func pairMachine(input: PairingMethodInput) async throws -> MachineSummary {
        try await pairMachineInternal(input: input, externalIsCurrent: nil, onVerificationCode: nil)
    }

    public func pairPenLink(
        _ link: String,
        isCurrent: (@Sendable () -> Bool)? = nil,
        onVerificationCode: @escaping @Sendable (String) -> Void
    ) async throws -> MachineSummary {
        try await pairMachineInternal(input: .pairingURI(link), externalIsCurrent: isCurrent, onVerificationCode: onVerificationCode)
    }

    public func cancelActivePenPairing() {
        let handleToClose = lock.withLock { () -> String? in
            activePairingGeneration &+= 1
            let handle = activePairingHandleID
            activePairingHandleID = nil
            activePairingHandleGeneration = 0
            return handle
        }
        if let handleToClose {
            bridge.pairClose(handleID: handleToClose)
        }
    }

    private func beginPairingAttempt(externalIsCurrent: (@Sendable () -> Bool)?) throws -> UInt64 {
        let (attemptGen, staleHandle) = try lock.withLock { () -> (UInt64, String?) in
            guard !Task.isCancelled, externalIsCurrent?() ?? true else {
                throw CancellationError()
            }
            activePairingGeneration &+= 1
            let next = activePairingGeneration
            let handle = activePairingHandleID
            activePairingHandleID = nil
            activePairingHandleGeneration = 0
            return (next, handle)
        }
        if let staleHandle {
            bridge.pairClose(handleID: staleHandle)
        }
        return attemptGen
    }

    private func cancelPairingAttemptIfCurrent(_ attemptGen: UInt64) {
        let handleToClose = lock.withLock { () -> String? in
            guard activePairingGeneration == attemptGen else { return nil }
            activePairingGeneration &+= 1
            guard activePairingHandleGeneration == attemptGen else { return nil }
            let handle = activePairingHandleID
            activePairingHandleID = nil
            activePairingHandleGeneration = 0
            return handle
        }
        if let handleToClose {
            bridge.pairClose(handleID: handleToClose)
        }
    }

    private func isPairingAttemptCurrent(
        _ attemptGen: UInt64,
        externalIsCurrent: (@Sendable () -> Bool)? = nil
    ) -> Bool {
        guard externalIsCurrent?() ?? true else { return false }
        return lock.withLock { activePairingGeneration == attemptGen }
    }

    private func registerOpenedPairingHandle(
        _ handleID: String,
        generation: UInt64,
        externalIsCurrent: (@Sendable () -> Bool)?
    ) -> Bool {
        lock.withLock {
            guard activePairingGeneration == generation, externalIsCurrent?() ?? true else {
                return false
            }
            activePairingHandleID = handleID
            activePairingHandleGeneration = generation
            return true
        }
    }

    private func clearOpenedPairingHandle(_ handleID: String, generation: UInt64) -> Bool {
        lock.withLock {
            guard activePairingHandleID == handleID, activePairingHandleGeneration == generation else {
                return false
            }
            activePairingHandleID = nil
            activePairingHandleGeneration = 0
            return true
        }
    }

    private func pairMachineInternal(
        input: PairingMethodInput,
        externalIsCurrent: (@Sendable () -> Bool)?,
        onVerificationCode: (@Sendable (String) -> Void)?
    ) async throws -> MachineSummary {
        let attemptGen = try beginPairingAttempt(externalIsCurrent: externalIsCurrent)
        let rawInput: String
        switch input {
        case .qrPayload(let value), .pairingURI(let value), .manualCode(let value):
            rawInput = value
        }
        let compiledRelays = bridge.compiledRelays()
        let parsed = try PairingLinkParser.parse(rawInput, compiledRelays: compiledRelays)
        switch parsed {
        case .penQR(let qr):
            let bridgeRef = bridge
            let storeRef = machineStore
            let record = try await withTaskCancellationHandler {
                try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<PersistedPairedMachineRecord, any Error>) in
                    DispatchQueue.global(qos: .userInitiated).async {
                        do {
                            let paired = try LiveGoatCoreClientPairing.pairWithPenQR(
                                qr: qr,
                                bridge: bridgeRef,
                                store: storeRef,
                                onSasCode: { code in
                                    guard self.isPairingAttemptCurrent(attemptGen, externalIsCurrent: externalIsCurrent) else { return }
                                    onVerificationCode?(code)
                                },
                                isCurrent: { self.isPairingAttemptCurrent(attemptGen, externalIsCurrent: externalIsCurrent) },
                                onHandleOpened: { handleID in
                                    self.registerOpenedPairingHandle(
                                        handleID,
                                        generation: attemptGen,
                                        externalIsCurrent: externalIsCurrent
                                    )
                                },
                                onHandleClosed: { handleID in
                                    self.clearOpenedPairingHandle(handleID, generation: attemptGen)
                                }
                            )
                            continuation.resume(returning: paired)
                        } catch {
                            if !self.isPairingAttemptCurrent(attemptGen, externalIsCurrent: externalIsCurrent) {
                                continuation.resume(throwing: CancellationError())
                            } else {
                                continuation.resume(throwing: error)
                            }
                        }
                    }
                }
            } onCancel: {
                self.cancelPairingAttemptIfCurrent(attemptGen)
            }
            let (evictedEnvIDs, evictedSockets) = try lock.withLock { () -> ([String], [String]) in
                guard activePairingGeneration == attemptGen,
                      !Task.isCancelled,
                      externalIsCurrent?() ?? true else {
                    throw CancellationError()
                }
                var closedSockets: [String] = []
                let stale = pairedMachines.values
                    .filter { $0.nodeID == record.nodeID && $0.environmentID != record.environmentID }
                    .map(\.environmentID)
                for oldEnv in stale {
                    pairedMachines.removeValue(forKey: oldEnv)
                    machineOrder.removeAll { $0 == oldEnv }
                    connectionStatusByEnv.removeValue(forKey: oldEnv)
                    subscribedThreadsByEnv.removeValue(forKey: oldEnv)
                    cachedBotsRawJSONByEnv.removeValue(forKey: oldEnv)
                    reconnectWorkItemByEnv.removeValue(forKey: oldEnv)?.cancel()
                    reconnectTokenByEnv.removeValue(forKey: oldEnv)
                    reconnectAttemptByEnv.removeValue(forKey: oldEnv)
                    revokedEnvIDs.remove(oldEnv)
                    if let oldActive = socketIDByEnv.removeValue(forKey: oldEnv) { closedSockets.append(oldActive) }
                    if let oldPending = pendingSocketIDByEnv.removeValue(forKey: oldEnv) { closedSockets.append(oldPending) }
                }
                if pairedMachines[record.environmentID] != nil {
                    if let oldActive = socketIDByEnv.removeValue(forKey: record.environmentID) { closedSockets.append(oldActive) }
                    if let oldPending = pendingSocketIDByEnv.removeValue(forKey: record.environmentID) { closedSockets.append(oldPending) }
                }
                pairedMachines[record.environmentID] = record
                if !machineOrder.contains(record.environmentID) {
                    machineOrder.append(record.environmentID)
                }
                activeMachineID = record.environmentID
                connectionStatusByEnv[record.environmentID] = .connecting
                reconnectWorkItemByEnv.removeValue(forKey: record.environmentID)?.cancel()
                reconnectTokenByEnv.removeValue(forKey: record.environmentID)
                reconnectAttemptByEnv.removeValue(forKey: record.environmentID)
                revokedEnvIDs.remove(record.environmentID)
                return (stale, closedSockets)
            }
            for oldSock in evictedSockets {
                bridge.closeManagedSocket(socketID: oldSock, reason: "replaced")
            }
            for oldEnv in evictedEnvIDs {
                frames.clearEnvironment(oldEnv)
            }
            persistMachinesSnapshot()
            machineStore.saveActiveMachineID(record.environmentID)
            try connectMachineSocket(record)
            notifyWorkspaceChanged()
            let liveStatus = lock.withLock { connectionStatusByEnv[record.environmentID] ?? .connecting }
            return record.toMachineSummary(status: liveStatus, activeThreadCount: 0)

        case .pairingURI(_, _), .manualCode(_):
            throw GoatCoreError.invalidPairingInput(
                reason: "Scan or paste a GOAT Pen QR pairing link (`goat2://pair?pen=...`) to pair with a real host."
            )
        }
    }

    public func launchBotPrompt(botID: String, prompt: String, modelID: String?) async throws -> ThreadSummary {
        let trimmed = prompt.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Enter a prompt before launching.")
        }
        let envID = try resolveEnvironmentID(explicit: nil)
        let payload: [String: Any] = [
            "kind": "bot",
            "botId": botID,
            "text": trimmed,
        ]
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "start_thread",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let obj = LiveGoatCoreClientProjections.parseJSONObject(raw)
        let threadID = (obj?["threadId"] as? String) ?? (obj?["id"] as? String) ?? UUID().uuidString
        return ThreadSummary(
            id: HostScopedThreadID.format(environmentID: envID, threadID: threadID),
            title: String(trimmed.prefix(48)),
            projectName: (obj?["projectName"] as? String) ?? "",
            machineName: machineDisplayName(for: envID),
            previewText: "",
            runState: .running,
            unreadCount: 0,
            isPinned: false,
            isArchived: false,
            isOwnedAgent: true,
            machineID: envID,
            status: .working,
            projectID: (obj?["projectId"] as? String) ?? "",
            projectTitle: obj?["projectName"] as? String,
            updatedAt: Date(),
            botSession: true
        )
    }

    public func searchThreads(query: ThreadSearchQuery) async throws -> ThreadPageResult {
        switch await searchThreadsViaServerOutcome(query: query) {
        case .page(let serverResult):
            return serverResult
        case .failed(let error):
            throw error
        case .unavailableFallback:
            break
        }
        // C-Gate P1-2: `cardsByEnv` is keyed by transport environment ID, while relayed fleet peer cards
        // carry their own `summary.machineID`. Filter by `summary.machineID` so fleet peer queries return
        // relayed cards instead of `[]`.
        let liveThreads: [ThreadSummary]
        if let machineID = query.machineID, !machineID.isEmpty {
            liveThreads = frames.liveThreads().filter { $0.machineID == machineID }
        } else {
            liveThreads = frames.liveThreads()
        }
        let caughtUpConnectedEnvs = frames.caughtUpCardEnvironments()
        var threads: [ThreadSummary]
        if !liveThreads.isEmpty {
            // Preserve cached hot-shell cards for machines that have not yet delivered live cards
            // or `cards_caught_up` so partial 1/21 connects never wipe other machines' cards.
            let liveEnvIDs = Set(liveThreads.map(\.machineID))
            let authoritativeEnvs = liveEnvIDs.union(caughtUpConnectedEnvs)
            let liveIDs = Set(liveThreads.map(\.id))
            let cachedRemainder = hydratedHotShellThreads(machineIDFilter: query.machineID).filter {
                !authoritativeEnvs.contains($0.machineID) && !liveIDs.contains($0.id)
            }
            threads = liveThreads + cachedRemainder
        } else {
            let cards = (try? bridge.queryShellCards(environmentID: query.machineID, limit: UInt32(max(query.limit, 50)))) ?? []
            var hydrated = cards.map { card in
                LiveGoatCoreClientProjections.projectThreadSummary(from: card, machineNameLookup: machineDisplayName(for:))
            }
            let sqliteEnvIDs = Set(hydrated.map(\.machineID)).union(caughtUpConnectedEnvs)
            let sqliteIDs = Set(hydrated.map(\.id))
            let hotShellRemainder = hydratedHotShellThreads(machineIDFilter: query.machineID).filter {
                !sqliteEnvIDs.contains($0.machineID) && !sqliteIDs.contains($0.id)
            }
            hydrated.append(contentsOf: hotShellRemainder)
            threads = hydrated
        }
        if !query.includeArchived { threads = threads.filter { !$0.isArchived } }
        if query.ownedAgentsOnly { threads = threads.filter(\.isOwnedAgent) }
        if let states = query.runStates, !states.isEmpty {
            threads = threads.filter { states.contains($0.runState) }
        } else if let state = query.runState {
            threads = threads.filter { $0.runState == state }
        }
        let needle = query.query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if !needle.isEmpty {
            threads = threads.filter {
                $0.title.lowercased().contains(needle)
                    || $0.previewText.lowercased().contains(needle)
                    || $0.projectName.lowercased().contains(needle)
            }
        }
        let page = Array(threads.prefix(max(1, query.limit)))
        return ThreadPageResult(items: page, nextCursor: nil, hasMore: threads.count > page.count, totalCount: threads.count)
    }

    public func setThreadPinned(threadID: String, isPinned: Bool) async throws -> ThreadSummary {
        let target = try resolveThreadListTarget(for: threadID, remoteCapability: \.remoteThreadCommands)
        var params: [String: Any] = ["threadId": target.rawThreadID]
        if isPinned {
            let ownerMachineID = target.remoteMachineNodeID ?? target.transportEnvironmentID
            let firstPinnedKey = frames.pinnedEntriesInOrder(forMachineID: ownerMachineID).first?.pinOrderKey
            params["orderKey"] = Self.pinOrderKeyBetween(before: nil, after: firstPinnedKey)
                ?? Self.pinOrderKeyBetween(before: nil, after: nil)
                ?? "n"
        }
        if let machine = target.remoteMachineWire { params["machine"] = machine }
        _ = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: isPinned ? "pin_thread" : "unpin_thread",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
        return try await fetchThreadSummary(
            environmentID: target.remoteMachineNodeID ?? target.transportEnvironmentID,
            rawThreadID: target.rawThreadID,
            fallbackPinned: isPinned,
            fallbackArchived: nil
        )
    }

    public func setThreadArchived(threadID: String, isArchived: Bool) async throws -> ThreadSummary {
        let target = try resolveThreadListTarget(for: threadID, remoteCapability: \.remoteDeleteArchive)
        var params: [String: Any] = [
            "threadId": target.rawThreadID,
            "archived": isArchived,
        ]
        if let machine = target.remoteMachineWire { params["machine"] = machine }
        _ = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "archive_thread",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
        return try await fetchThreadSummary(
            environmentID: target.remoteMachineNodeID ?? target.transportEnvironmentID,
            rawThreadID: target.rawThreadID,
            fallbackPinned: nil,
            fallbackArchived: isArchived
        )
    }
}
