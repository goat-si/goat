// Local agent activity coordinator. This path stays after the mechanical split.
// Port of origin/goat2:apps/mobile/src/features/agent-awareness/localAgentActivityRuntime.ts
// and origin/goat2:apps/mobile/src/features/agent-awareness/localAgentActivityApp.ts.

import Foundation
#if canImport(WatchConnectivity) && os(iOS)
import WatchConnectivity
#endif

// MARK: - Capability & Simulator Guards

/// Evaluates whether Live Activity (ActivityKit) and Apple Watch (WatchConnectivity) drivers
/// may safely initialize in the current runtime environment (guarding simulators, XCTest hosts,
/// personal-team builds, and builds without `NSSupportsLiveActivities`).
public struct AdaptiveDriverCapabilities: Sendable, Equatable {
    public let isRunningUnderTests: Bool
    public let isSimulator: Bool
    public let isPersonalTeamBuild: Bool
    public let liveActivitiesSupported: Bool
    public let watchConnectivitySupported: Bool

    public init(
        isRunningUnderTests: Bool,
        isSimulator: Bool,
        isPersonalTeamBuild: Bool,
        liveActivitiesSupported: Bool,
        watchConnectivitySupported: Bool
    ) {
        self.isRunningUnderTests = isRunningUnderTests
        self.isSimulator = isSimulator
        self.isPersonalTeamBuild = isPersonalTeamBuild
        self.liveActivitiesSupported = liveActivitiesSupported
        self.watchConnectivitySupported = watchConnectivitySupported
    }

    public static func resolve(
        isRunningUnderTests: Bool,
        isSimulator: Bool,
        isPersonalTeamBuild: Bool,
        supportsActivityKitPlatform: Bool,
        plistDeclaresLiveActivities: Bool,
        supportsWatchConnectivityPlatform: Bool,
        watchSessionSupported: Bool
    ) -> AdaptiveDriverCapabilities {
        let runtimeEligible = !isRunningUnderTests && !isSimulator && !isPersonalTeamBuild
        return AdaptiveDriverCapabilities(
            isRunningUnderTests: isRunningUnderTests,
            isSimulator: isSimulator,
            isPersonalTeamBuild: isPersonalTeamBuild,
            liveActivitiesSupported: runtimeEligible && supportsActivityKitPlatform && plistDeclaresLiveActivities,
            watchConnectivitySupported: runtimeEligible && supportsWatchConnectivityPlatform && watchSessionSupported
        )
    }

    public static func current(
        environment: [String: String] = ProcessInfo.processInfo.environment,
        bundle: Bundle = .main
    ) -> AdaptiveDriverCapabilities {
        let isTest = NSClassFromString("XCTestCase") != nil
            || environment["XCTestConfigurationFilePath"] != nil
            || environment["XCTestBundlePath"] != nil
        #if targetEnvironment(simulator)
        let isSim = true
        #else
        let isSim = false
        #endif
        let isPersonalTeam = (bundle.object(forInfoDictionaryKey: "GoatPersonalTeamBuild") as? Bool) == true
        let plistLiveActivities = (bundle.object(forInfoDictionaryKey: "NSSupportsLiveActivities") as? Bool) == true
        #if canImport(ActivityKit) && os(iOS)
        let hasActivityKit = true
        #else
        let hasActivityKit = false
        #endif
        #if canImport(WatchConnectivity) && os(iOS)
        let hasWatchConnectivity = true
        let wcSupported = (!isTest && !isSim) ? WCSession.isSupported() : false
        #else
        let hasWatchConnectivity = false
        let wcSupported = false
        #endif
        return resolve(
            isRunningUnderTests: isTest,
            isSimulator: isSim,
            isPersonalTeamBuild: isPersonalTeam,
            supportsActivityKitPlatform: hasActivityKit,
            plistDeclaresLiveActivities: plistLiveActivities,
            supportsWatchConnectivityPlatform: hasWatchConnectivity,
            watchSessionSupported: wcSupported
        )
    }
}

/// Deterministic no-op Live Activity driver used when ActivityKit is unavailable or capability-gated.
@MainActor
public final class NoOpLiveActivityDriver: LiveActivityDriving {
    public init() {}
    public var isSupported: Bool { false }
    public func currentActivityIDs() -> [String] { [] }
    public func dismissEnded() async {}
    public func start(_ content: AgentActivityContent, staleDate: Date) -> String? { nil }
    public func update(_ id: String, content: AgentActivityContent, staleDate: Date) async {}
    public func end(_ id: String, policy: LiveActivityDismissalPolicy) async {}
}

/// Production driver factory instantiating `ActivityKitLiveActivityDriver` and
/// `WatchConnectivitySessionDriver` strictly behind `AdaptiveDriverCapabilities` guards.
@MainActor
public enum AdaptiveAgentActivityDriverFactory {
    public static func makeDefaultLiveActivityDriver(
        capabilities: AdaptiveDriverCapabilities = .current()
    ) -> any LiveActivityDriving {
        #if canImport(ActivityKit) && os(iOS)
        if capabilities.liveActivitiesSupported {
            return ActivityKitLiveActivityDriver()
        }
        #endif
        return NoOpLiveActivityDriver()
    }

    public static func makeDefaultWatchDriver(
        capabilities: AdaptiveDriverCapabilities = .current()
    ) -> (any WatchSessionDriving)? {
        #if canImport(WatchConnectivity) && os(iOS)
        if capabilities.watchConnectivitySupported {
            return WatchConnectivitySessionDriver()
        }
        #endif
        return nil
    }
}

/// Projects `WorkspaceSnapshot` into `LocalAgentActivityInput` for Live Activity & Apple Watch sync.
public enum WorkspaceAgentActivityProjector {
    public static func makeInput(
        from snapshot: WorkspaceSnapshot,
        liveActivitiesEnabled: Bool?,
        now: Date = Date()
    ) -> LocalAgentActivityInput {
        let connectedIDs = snapshot.machines
            .filter { $0.status == .online || $0.status == .degraded }
            .map(\.id)
        var projectTitlesByKey: [String: String] = [:]
        var shells: [LocalActivityShell] = []
        shells.reserveCapacity(snapshot.threads.count)
        for thread in snapshot.threads {
            let rawID = HostScopedThreadID.rawThreadID(from: thread.id)
            let projectTitle = thread.projectTitle?.trimmingCharacters(in: .whitespacesAndNewlines)
            let resolvedProject = (projectTitle?.isEmpty == false) ? projectTitle! : thread.projectName
            projectTitlesByKey["\(thread.machineID)\u{0}\(thread.projectID)"] = resolvedProject
            let runStatus: String? = switch thread.status {
            case .working, .waiting: "running"
            case .failed, .limited: "failed"
            case .approval, .input, .request, .ready: nil
            }
            let updatedAt = thread.updatedAt ?? now
            shells.append(
                LocalActivityShell(
                    environmentID: thread.machineID,
                    id: rawID,
                    projectID: thread.projectID,
                    title: thread.title,
                    archivedAt: thread.isArchived ? updatedAt : nil,
                    sideChatOf: thread.sideChatOfThreadID,
                    hasPendingApprovals: thread.status == .approval,
                    hasPendingUserInput: thread.status == .input,
                    latestRun: runStatus.map { LocalActivityRun(status: $0, completedAt: $0 == "failed" ? updatedAt : nil) },
                    updatedAt: updatedAt
                )
            )
        }
        var feedByEnv: [String: [LocalDecisionFeedItem]] = [:]
        for item in snapshot.inboxItems {
            let entry = LocalDecisionFeedItem(
                status: "open",
                routedTo: item.routedToParent ? "parent" : "person",
                pending: LocalDecisionPending(
                    threadID: HostScopedThreadID.rawThreadID(from: item.threadID),
                    requestID: item.id,
                    hasApproval: item.kind == .approval
                )
            )
            feedByEnv[item.machineID, default: []].append(entry)
        }
        return LocalAgentActivityCollector.collect(
            shells: shells,
            connectedEnvironmentIDs: connectedIDs,
            projectTitle: { envID, projectID in projectTitlesByKey["\(envID)\u{0}\(projectID)"] ?? "" },
            decisionFeed: { envID in feedByEnv[envID] ?? [] },
            liveActivitiesEnabled: liveActivitiesEnabled,
            now: now
        )
    }

    public static func resolveLiveActivitiesEnabled(
        preferencesStorage: any SettingsPreferenceStorage = UserDefaultsPreferenceStorage(),
        rustPreferences: RustPreferencesStore = .shared,
        isHydrated: Bool = true
    ) -> Bool? {
        guard isHydrated else { return nil }
        let rustEnabled = (try? rustPreferences.snapshot().liveActivitiesEnabled) ?? true
        guard rustEnabled else { return false }
        if let data = preferencesStorage.loadData(),
           let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
           let enabled = object["liveActivitiesEnabled"] as? Bool {
            return enabled
        }
        return true
    }
}

/// Lifecycle owner wired into `GoatAppBootstrap` that lazily starts `LocalAgentActivityCoordinator`
/// strictly post-cutover, binds `ActivityKitLiveActivityDriver` & `WatchConnectivitySessionDriver`
/// behind capability/simulator guards, flushes on background, refreshes on foreground/workspace
/// updates, and routes Watch approval replies back to `GoatCoreClientProtocol.resolveDecision`.
public final class BootstrapAgentActivityRuntime: @unchecked Sendable {
    private final class LifecycleParticipant: SuspensionQuiesceParticipant, @unchecked Sendable {
        private weak var runtime: BootstrapAgentActivityRuntime?
        init(runtime: BootstrapAgentActivityRuntime) { self.runtime = runtime }
        var openConnectionCount: Int { 0 }
        func pauseWrites() { runtime?.handleSceneDidEnterBackground() }
        func quiesceAndClose(generation: UInt64, deadlineMs: Int) { runtime?.handleSceneDidEnterBackground() }
        func willEnterForeground() {}
        func didBecomeActive() { runtime?.handleSceneDidBecomeActive() }
    }

    @MainActor
    private final class MainActorState {
        var didAttemptStart = false
        var stopped = false
        var coordinator: LocalAgentActivityCoordinator?
        var liveActivityBridge: GoatLiveActivityBridge?
        var watchBridge: GoatWatchCompanionBridge?
        var watchDriver: (any WatchSessionDriving)?
        var lastSnapshot: WorkspaceSnapshot?
        var refreshTask: Task<Void, Never>?
        var refreshPending = false

        nonisolated init() {}

        func stop() {
            stopped = true
            refreshPending = false
            refreshTask?.cancel()
            refreshTask = nil
            coordinator?.stop()
            coordinator = nil
            liveActivityBridge?.dispose()
            liveActivityBridge = nil
            watchBridge?.dispose()
            watchBridge = nil
            watchDriver?.invalidate()
            watchDriver = nil
            lastSnapshot = nil
        }
    }

    public let capabilities: AdaptiveDriverCapabilities
    private let lock = NSLock()
    private let lowPowerModeProvider: @Sendable () -> Bool
    private let notificationCenter: NotificationCenter
    private let liveActivityDriverFactory: @MainActor () -> any LiveActivityDriving
    private let watchDriverFactory: @MainActor () -> (any WatchSessionDriving)?
    private let schedulerFactory: @MainActor () -> any GoatTimerScheduling
    private let nowProvider: @MainActor () -> Date
    private let tokenProvider: @MainActor () -> String
    private let liveActivitiesEnabledProvider: @MainActor () -> Bool?
    private let clientProvider: @Sendable () -> (any GoatCoreClientProtocol)?
    private let mainActorState = MainActorState()

    private var started = false
    private var stopped = false
    private var workspaceObserver: (any NSObjectProtocol)?
    private var participant: LifecycleParticipant!

    public var suspensionParticipant: any SuspensionQuiesceParticipant { participant }

    public init(
        capabilities: AdaptiveDriverCapabilities = .current(),
        lowPowerModeProvider: @escaping @Sendable () -> Bool = { ProcessInfo.processInfo.isLowPowerModeEnabled },
        notificationCenter: NotificationCenter = .default,
        liveActivityDriverFactory: (@MainActor () -> any LiveActivityDriving)? = nil,
        watchDriverFactory: (@MainActor () -> (any WatchSessionDriving)?)? = nil,
        schedulerFactory: @escaping @MainActor () -> any GoatTimerScheduling = { GoatMainTimerScheduler() },
        now: @escaping @MainActor () -> Date = { Date() },
        newToken: @escaping @MainActor () -> String = { UUID().uuidString },
        liveActivitiesEnabledProvider: (@MainActor () -> Bool?)? = nil,
        clientProvider: @escaping @Sendable () -> (any GoatCoreClientProtocol)?
    ) {
        self.capabilities = capabilities
        self.lowPowerModeProvider = lowPowerModeProvider
        self.notificationCenter = notificationCenter
        self.liveActivityDriverFactory = liveActivityDriverFactory ?? {
            AdaptiveAgentActivityDriverFactory.makeDefaultLiveActivityDriver(capabilities: capabilities)
        }
        self.watchDriverFactory = watchDriverFactory ?? {
            AdaptiveAgentActivityDriverFactory.makeDefaultWatchDriver(capabilities: capabilities)
        }
        self.schedulerFactory = schedulerFactory
        self.nowProvider = now
        self.tokenProvider = newToken
        self.liveActivitiesEnabledProvider = liveActivitiesEnabledProvider ?? {
            WorkspaceAgentActivityProjector.resolveLiveActivitiesEnabled(
                isHydrated: SettingsPreferences.app.isHydrated
            )
        }
        self.clientProvider = clientProvider
        self.participant = LifecycleParticipant(runtime: self)
    }

    deinit {
        stop()
    }

    public var isStarted: Bool {
        lock.withLock { started && !stopped }
    }

    /// Starts the Live Activity + Watch bridges once post-cutover. Safe to call repeatedly.
    public func startIfNeeded() {
        let shouldStart = lock.withLock { () -> Bool in
            guard !started, !stopped else { return false }
            started = true
            return true
        }
        guard shouldStart else { return }
        let observer = notificationCenter.addObserver(
            forName: .goatLiveWorkspaceDidChange,
            object: nil,
            queue: nil
        ) { [weak self] _ in
            self?.scheduleRefreshFromClient()
        }
        let stoppedWhileRegistering = lock.withLock { () -> Bool in
            if stopped { return true }
            workspaceObserver = observer
            return false
        }
        if stoppedWhileRegistering {
            notificationCenter.removeObserver(observer)
            return
        }
        Task { @MainActor [weak self] in
            self?.startOnMainActorIfNeeded()
        }
    }

    private func removeWorkspaceObserverIfNeeded() {
        let observer = lock.withLock { () -> (any NSObjectProtocol)? in
            let obs = workspaceObserver
            workspaceObserver = nil
            return obs
        }
        if let observer {
            notificationCenter.removeObserver(observer)
        }
    }

    /// Deterministic async start hook for unit tests and foreground bootstrap handoff.
    @MainActor
    public func startOnMainActorIfNeeded() {
        let isStopped = lock.withLock { stopped }
        guard !isStopped, !mainActorState.stopped else { return }
        if !lock.withLock({ started }) {
            startIfNeeded()
        }
        guard !mainActorState.didAttemptStart else { return }
        mainActorState.didAttemptStart = true

        let liveDriver = liveActivityDriverFactory()
        let watchDriver = watchDriverFactory()
        guard liveDriver.isSupported || watchDriver != nil else {
            // Neither driver is supported in this runtime: detach workspace observer immediately so
            // background bursts never schedule idle MainActor tasks or snapshot loads.
            removeWorkspaceObserverIfNeeded()
            return
        }

        let scheduler = schedulerFactory()
        let lowPower = lowPowerModeProvider
        let now = nowProvider
        let liveEnabled = liveActivitiesEnabledProvider
        let liveBridge = GoatLiveActivityBridge(
            driver: liveDriver,
            scheduler: scheduler,
            now: now,
            isEnabled: { liveEnabled() == true },
            isLowPowerMode: { lowPower() }
        )
        let watchBridge: GoatWatchCompanionBridge? = watchDriver.map { driver in
            GoatWatchCompanionBridge(
                driver: driver,
                scheduler: scheduler,
                now: now,
                isLowPowerMode: { lowPower() }
            )
        }
        let clientProvider = self.clientProvider
        let coord = LocalAgentActivityCoordinator(
            liveActivity: liveBridge,
            watch: watchBridge,
            liveActivitySupported: { liveDriver.isSupported },
            hasLiveActivity: { !liveDriver.currentActivityIDs().isEmpty },
            now: now,
            newToken: tokenProvider,
            respondToApproval: { ref, hostDecision in
                guard let client = clientProvider() else {
                    // Retryable transient error (never WatchApprovalClosedError, which permanently suppresses retries).
                    throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Client not ready to deliver Watch approval."))
                }
                let action: InboxDecisionAction = (hostDecision == "accept") ? .approve : .deny
                do {
                    let decisionID = await InboxAnswerRef.decisionID(
                        environmentID: ref.environmentID, threadID: ref.threadID, requestID: ref.requestID, for: client
                    )
                    try await client.resolveDecision(decisionID: decisionID, action: action)
                } catch {
                    let text = "\(error.englishDescription) \(String(describing: error))".lowercased()
                    if text.contains("not found") || text.contains("already") || text.contains("closed") || text.contains("settled") {
                        throw WatchApprovalClosedError()
                    }
                    throw error
                }
            }
        )
        mainActorState.liveActivityBridge = liveBridge
        mainActorState.watchDriver = watchDriver
        mainActorState.watchBridge = watchBridge
        mainActorState.coordinator = coord
    }

    @MainActor
    public func publish(snapshot: WorkspaceSnapshot) async {
        startOnMainActorIfNeeded()
        guard let coordinator = mainActorState.coordinator else { return }
        mainActorState.lastSnapshot = snapshot
        let input = WorkspaceAgentActivityProjector.makeInput(
            from: snapshot,
            liveActivitiesEnabled: liveActivitiesEnabledProvider(),
            now: nowProvider()
        )
        await coordinator.publish(input)
    }

    @MainActor
    public func handleSceneDidBecomeActiveAsync() async {
        startOnMainActorIfNeeded()
        guard let coordinator = mainActorState.coordinator else { return }
        if let client = clientProvider(), let fresh = try? await client.loadWorkspaceSnapshot() {
            guard !mainActorState.stopped else { return }
            mainActorState.lastSnapshot = fresh
        }
        guard let snapshot = mainActorState.lastSnapshot, !mainActorState.stopped else { return }
        let input = WorkspaceAgentActivityProjector.makeInput(
            from: snapshot,
            liveActivitiesEnabled: liveActivitiesEnabledProvider(),
            now: nowProvider()
        )
        await coordinator.appDidBecomeActive(input)
    }

    @MainActor
    public func handleSceneDidEnterBackgroundAsync() async {
        guard let coordinator = mainActorState.coordinator else { return }
        await coordinator.appDidEnterBackground()
    }

    public func handleSceneDidBecomeActive() {
        guard isStarted else { return }
        Task { @MainActor [weak self] in
            await self?.handleSceneDidBecomeActiveAsync()
        }
    }

    public func handleSceneDidEnterBackground() {
        guard isStarted else { return }
        Task { @MainActor [weak self] in
            await self?.handleSceneDidEnterBackgroundAsync()
        }
    }

    /// Coalesced single-flight workspace refresh: never loads snapshots when no driver is active
    /// and never overlaps concurrent `loadWorkspaceSnapshot()` calls out of order.
    public func scheduleRefreshFromClient() {
        guard isStarted else { return }
        Task { @MainActor [weak self] in
            self?.enqueueCoalescedRefreshOnMainActor()
        }
    }

    @MainActor
    private func enqueueCoalescedRefreshOnMainActor() {
        startOnMainActorIfNeeded()
        guard mainActorState.coordinator != nil, !mainActorState.stopped else { return }
        if mainActorState.refreshTask != nil {
            mainActorState.refreshPending = true
            return
        }
        mainActorState.refreshTask = Task { @MainActor [weak self] in
            while let self, !Task.isCancelled, !self.mainActorState.stopped, self.mainActorState.coordinator != nil {
                self.mainActorState.refreshPending = false
                if let client = self.clientProvider(),
                   let snapshot = try? await client.loadWorkspaceSnapshot(),
                   !Task.isCancelled,
                   !self.mainActorState.stopped {
                    await self.publish(snapshot: snapshot)
                }
                if !self.mainActorState.refreshPending {
                    break
                }
            }
            self?.mainActorState.refreshTask = nil
        }
    }

    public func stop() {
        let observer = lock.withLock { () -> (any NSObjectProtocol)? in
            stopped = true
            let obs = workspaceObserver
            workspaceObserver = nil
            return obs
        }
        if let observer {
            notificationCenter.removeObserver(observer)
        }
        // Capture `mainActorState` directly (never `self`) so `deinit` and post-release teardown
        // deterministically stop the coordinator, dispose bridges, and invalidate `watchDriver`.
        let state = mainActorState
        Task { @MainActor in
            state.stop()
        }
    }

    @MainActor
    public func stopOnMainActor() {
        let observer = lock.withLock { () -> (any NSObjectProtocol)? in
            stopped = true
            let obs = workspaceObserver
            workspaceObserver = nil
            return obs
        }
        if let observer {
            notificationCenter.removeObserver(observer)
        }
        mainActorState.stop()
    }
}

// MARK: - Coordinator

@MainActor
public final class LocalAgentActivityCoordinator {
    public private(set) var lastWatchSnapshot: WatchSnapshotInput?

    private let liveActivity: any LiveActivityPublishing
    private let watch: GoatWatchCompanionBridge?
    private let liveActivitySupported: @MainActor () -> Bool
    private let hasLiveActivity: @MainActor () -> Bool
    private let now: @MainActor () -> Date
    private let newToken: @MainActor () -> String
    private let respondToApproval: @MainActor (LocalApprovalRef, String) async throws -> Void

    private var stopped = false
    private var cardShown: Bool
    private var lastWatchKey: WatchSnapshotInput?
    private var issuer = WatchApprovalTokenIssuer()
    private var approvalReplies: WatchApprovalReplyHandler?

    public init(
        liveActivity: any LiveActivityPublishing,
        watch: GoatWatchCompanionBridge? = nil,
        liveActivitySupported: @escaping @MainActor () -> Bool,
        hasLiveActivity: @escaping @MainActor () -> Bool,
        now: @escaping @MainActor () -> Date,
        newToken: @escaping @MainActor () -> String,
        respondToApproval: @escaping @MainActor (LocalApprovalRef, String) async throws -> Void
    ) {
        self.liveActivity = liveActivity
        self.watch = watch
        self.liveActivitySupported = liveActivitySupported
        self.hasLiveActivity = hasLiveActivity
        self.now = now
        self.newToken = newToken
        self.respondToApproval = respondToApproval
        self.cardShown = liveActivitySupported() && hasLiveActivity()
        self.approvalReplies = nil
        guard let watch else { return }
        let handler = WatchApprovalReplyHandler(
            now: { [weak self] in
                let date: Date
                if let self {
                    date = await self.currentDate()
                } else {
                    date = Date()
                }
                return Int64(date.timeIntervalSince1970 * 1000)
            },
            onApprovalDecision: { [weak self] reply in
                guard let self else { throw WatchApprovalClosedError() }
                try await self.handleWatchDecision(reply)
            }
        )
        approvalReplies = handler
        watch.startListening(handler: handler, onOutcome: { _ in })
    }

    public func publish(_ input: LocalAgentActivityInput) async {
        guard !stopped else { return }
        let nowDate = now()
        let activity = LocalAgentActivity.build(threads: input.threads, now: nowDate)
        let decision = LiveActivityCardPolicy.decide(
            content: activity,
            preference: input.liveActivitiesEnabled,
            supported: liveActivitySupported(),
            cardShown: cardShown
        )
        cardShown = decision.cardShown
        switch decision.action {
        case .none:
            break
        case .end(let policy):
            await liveActivity.clear(policy)
        case .publish(let content):
            await liveActivity.publish(content)
        }
        let actions = issuer.reissue(input.approvals, newToken: { self.newToken() })
        let snapshot = LocalAgentActivity.watchSnapshot(activity: activity, approvals: actions, now: nowDate)
        lastWatchSnapshot = snapshot
        guard let watch else { return }
        var comparable = snapshot
        comparable.updatedAtMs = 0
        if lastWatchKey == comparable {
            return
        }
        lastWatchKey = comparable
        _ = await watch.syncSnapshot(snapshot)
    }

    public func appDidEnterBackground() async {
        await liveActivity.flush()
    }

    public func appDidBecomeActive(_ input: LocalAgentActivityInput) async {
        lastWatchKey = nil
        await publish(input)
    }

    public func handleWatchDecision(_ reply: WatchApprovalReply) async throws {
        if stopped {
            throw WatchApprovalNotWaitingError()
        }
        guard let ref = issuer.action(matching: reply) else {
            throw WatchApprovalNotWaitingError()
        }
        try await respondToApproval(ref, reply.decision.hostDecision)
    }

    public func stop() {
        guard !stopped else { return }
        stopped = true
        issuer = WatchApprovalTokenIssuer()
        approvalReplies = nil
        watch?.dispose()
    }

    private func currentDate() -> Date {
        now()
    }
}
