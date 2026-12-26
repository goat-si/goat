import Foundation
import SwiftUI
import XCTest
#if canImport(AppKit)
import AppKit
#endif
@testable import GoatMobileiOSCore

@MainActor
private final class Build19RecordingHapticDriver: GoatHapticFeedbackDriver {
    var preparedEvents: [GoatHapticEvent] = []
    var triggeredEvents: [GoatHapticEvent] = []

    func prepare(for event: GoatHapticEvent) {
        preparedEvents.append(event)
    }

    func trigger(_ event: GoatHapticEvent) {
        triggeredEvents.append(event)
    }
}

@MainActor
private final class Build19SpyLiveActivityDriver: LiveActivityDriving {
    var isSupported: Bool
    var activeIDs: [String] = []
    var startedContents: [AgentActivityContent] = []
    var updatedContents: [(id: String, content: AgentActivityContent)] = []
    var endedIDs: [(id: String, policy: LiveActivityDismissalPolicy)] = []
    var dismissEndedCount = 0
    private var nextID = 0

    init(isSupported: Bool = true) {
        self.isSupported = isSupported
    }

    func currentActivityIDs() -> [String] { activeIDs }

    func dismissEnded() async {
        dismissEndedCount += 1
    }

    func start(_ content: AgentActivityContent, staleDate: Date) -> String? {
        nextID += 1
        let id = "la-\(nextID)"
        activeIDs.append(id)
        startedContents.append(content)
        return id
    }

    func update(_ id: String, content: AgentActivityContent, staleDate: Date) async {
        updatedContents.append((id, content))
    }

    func end(_ id: String, policy: LiveActivityDismissalPolicy) async {
        activeIDs.removeAll { $0 == id }
        endedIDs.append((id, policy))
    }
}

@MainActor
private final class Build19SpyWatchDriver: WatchSessionDriving {
    var isSupported: Bool
    var state: WatchSessionState
    var pushedJSONs: [String] = []
    var acknowledgements: [(replyID: String, accepted: Bool, status: String)] = []
    var invalidateCount = 0
    private(set) var replyListener: (@MainActor (WatchIncomingReply) -> Void)?

    init(
        isSupported: Bool = true,
        state: WatchSessionState = WatchSessionState(supported: true, paired: true, watchAppInstalled: true, reachable: true)
    ) {
        self.isSupported = isSupported
        self.state = state
    }

    func sessionState() async -> WatchSessionState { state }

    func updateApplicationContext(_ json: String) async -> Bool {
        pushedJSONs.append(json)
        return true
    }

    func setApprovalReplyListener(_ listener: (@MainActor (WatchIncomingReply) -> Void)?) {
        replyListener = listener
    }

    func acknowledgeApprovalReply(replyID: String, accepted: Bool, status: String) async {
        acknowledgements.append((replyID, accepted, status))
    }

    func invalidate() {
        invalidateCount += 1
    }

    func simulateIncomingReply(_ payload: [String: Any], transport: WatchReplyTransport = .interactiveMessage) {
        replyListener?(WatchIncomingReply(payload: payload, transport: transport))
    }
}

@MainActor
private final class Build19ManualTimerScheduler: GoatTimerScheduling {
    private var nextID = 0
    private var scheduled: [Int: @MainActor () -> Void] = [:]

    func schedule(after delay: TimeInterval, _ action: @escaping @MainActor () -> Void) -> GoatScheduledTimer {
        nextID += 1
        let id = nextID
        scheduled[id] = action
        return GoatScheduledTimer(id: id)
    }

    func cancel(_ timer: GoatScheduledTimer) {
        scheduled.removeValue(forKey: timer.id)
    }

    func fireAll() {
        let actions = scheduled.values
        scheduled.removeAll()
        for action in actions { action() }
    }
}

private final class Build19ApprovalSpyClient: GoatCoreClientForwarding, LiveActivityActionServing, @unchecked Sendable {
    private let lock = NSLock()
    private let fallback = UnconfiguredGoatCoreClient()
    private var _snapshot: WorkspaceSnapshot
    private var _loadCount = 0
    private var _resolvedDecisions: [(decisionID: String, action: InboxDecisionAction)] = []

    init(snapshot: WorkspaceSnapshot) {
        self._snapshot = snapshot
    }

    func forwardingTarget(operation: String) async throws -> any GoatCoreClientProtocol { fallback }
    var readyForwardingTarget: (any GoatCoreClientProtocol)? { fallback }

    var loadCount: Int {
        lock.withLock { _loadCount }
    }

    var resolvedDecisions: [(decisionID: String, action: InboxDecisionAction)] {
        lock.withLock { _resolvedDecisions }
    }

    func setSnapshot(_ snapshot: WorkspaceSnapshot) {
        lock.withLock { _snapshot = snapshot }
    }

    func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot {
        lock.withLock {
            _loadCount += 1
            return _snapshot
        }
    }

    func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws {
        lock.withLock { _resolvedDecisions.append((decisionID, action)) }
    }

    func liveActivityRunID(environmentID: String, threadID: String) -> String? { nil }
    func hidesInboxRequests(environmentID: String) -> Bool { false }
    func isAttached(environmentID: String) -> Bool { true }

    func performLiveActivityAction(_ action: LiveActivityAction, willSend: @Sendable () throws -> Void) async throws {
        switch action {
        case .answer(_, _, let shown, let approve):
            try willSend()
            try await resolveDecision(decisionID: shown.itemID, action: approve ? .approve : .deny)
        case .stop:
            try willSend()
        }
    }
}

final class Build19HapticsOverridesDriversTests: XCTestCase {
    // MARK: - 1. iOS P0-2: Root \.goatHaptics Injection

    @MainActor
    func testRootAppViewInjectsNonNilGoatHapticsEnvironmentAndHonorsPreferenceAndReduceMotion() throws {
        let root = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
        let rootViewSource = try String(
            contentsOf: root.appendingPathComponent("Sources/App/GoatAppRootView.swift"),
            encoding: .utf8
        )
        XCTAssertTrue(
            rootViewSource.contains(".environment(\\.goatHaptics,"),
            "GoatAppRootView must inject a live GoatHaptics instance into \\.goatHaptics"
        )

        let driver = Build19RecordingHapticDriver()
        let haptics = GoatHaptics(
            driver: driver,
            isEnabled: true,
            respectsReduceMotion: true,
            reduceMotionProvider: { false }
        )

        // Verify preference resolution honors goat.preferences JSON and ignores unrelated RustPreferencesStore patches (C-Gate P1-1).
        let prefStorageFalse = MemoryPreferenceStorage(data: Data(#"{"hapticsEnabled":false,"liveActivitiesEnabled":false}"#.utf8))
        let prefStorageTrue = MemoryPreferenceStorage(data: Data(#"{"hapticsEnabled":true,"liveActivitiesEnabled":true}"#.utf8))
        let rustStore = RustPreferencesStore()
        XCTAssertFalse(
            GoatHaptics.resolvePreferredEnabled(preferencesJSON: prefStorageFalse.loadData(), rustPreferences: rustStore),
            "hapticsEnabled:false in goat.preferences JSON must disable haptics"
        )
        rustStore.applyPatch(["theme": "dark", "locale": "ko"])
        XCTAssertFalse(
            GoatHaptics.resolvePreferredEnabled(preferencesJSON: prefStorageFalse.loadData(), rustPreferences: rustStore),
            "Unrelated theme/locale RustPreferencesStore patches must NOT override persisted hapticsEnabled:false"
        )
        XCTAssertEqual(
            WorkspaceAgentActivityProjector.resolveLiveActivitiesEnabled(
                preferencesStorage: prefStorageFalse,
                rustPreferences: rustStore,
                isHydrated: true
            ),
            false,
            "Unrelated theme/locale RustPreferencesStore patches must NOT override persisted liveActivitiesEnabled:false"
        )
        rustStore.applyPatch(["hapticsEnabled": false, "liveActivitiesEnabled": false])
        XCTAssertFalse(
            GoatHaptics.resolvePreferredEnabled(preferencesJSON: prefStorageTrue.loadData(), rustPreferences: rustStore),
            "Explicit RustPreferencesStore patch to false must disable haptics"
        )
        XCTAssertEqual(
            WorkspaceAgentActivityProjector.resolveLiveActivitiesEnabled(
                preferencesStorage: prefStorageTrue,
                rustPreferences: rustStore,
                isHydrated: true
            ),
            false
        )
        rustStore.applyPatch(["hapticsEnabled": true, "liveActivitiesEnabled": true])
        XCTAssertTrue(
            GoatHaptics.resolvePreferredEnabled(preferencesJSON: prefStorageTrue.loadData(), rustPreferences: rustStore)
        )
        let prefStorage = prefStorageFalse

        // Mount a real SwiftUI probe under GoatRootHapticsModifier to assert live \.goatHaptics delivery.
        #if canImport(AppKit)
        final class CaptureBox {
            var capturedHaptics: GoatHaptics?
        }
        struct ProbeView: View {
            @Environment(\.goatHaptics) private var envHaptics
            let box: CaptureBox
            var body: some View {
                let _ = { box.capturedHaptics = envHaptics }()
                Color.clear
            }
        }
        let capture = CaptureBox()
        let hosted = NSHostingView(
            rootView: ProbeView(box: capture)
                .modifier(GoatRootHapticsModifier(
                    haptics: haptics,
                    syncGlobalPreference: false,
                    preferencesStorage: prefStorage,
                    rustPreferences: rustStore
                ))
        )
        hosted.frame = NSRect(x: 0, y: 0, width: 100, height: 100)
        hosted.layoutSubtreeIfNeeded()
        XCTAssertTrue(capture.capturedHaptics === haptics, "Child view must receive non-nil root GoatHaptics")
        // Mounting applies the machine's own Reduce Motion setting, which is on for some CI images. Set it here.
        haptics.syncPreferences(isEnabled: true, accessibilityReduceMotion: false)
        capture.capturedHaptics?.selectionTick()
        XCTAssertEqual(driver.triggeredEvents, [.selectionTick])
        #endif

        // Verify Reduce Motion accessibility suppression & recovery via syncPreferences.
        haptics.syncPreferences(isEnabled: true, accessibilityReduceMotion: true)
        XCTAssertTrue(haptics.isSuppressed)
        haptics.confirmAction()
        XCTAssertEqual(driver.triggeredEvents.count, 1, "Reduce Motion must suppress haptics")

        haptics.syncPreferences(isEnabled: true, accessibilityReduceMotion: false)
        XCTAssertFalse(haptics.isSuppressed)
        haptics.confirmAction()
        XCTAssertEqual(driver.triggeredEvents, [.selectionTick, .confirmAction])

        haptics.syncPreferences(isEnabled: false, accessibilityReduceMotion: false)
        XCTAssertTrue(haptics.isSuppressed)
        haptics.errorNotice()
        XCTAssertEqual(driver.triggeredEvents.count, 2, "Disabled user preference must suppress haptics")

        // Explicit `false` accessibility override takes precedence over `reduceMotionProvider() == true` (C-Gate P2-5).
        let alwaysReduceMotionHaptics = GoatHaptics(
            driver: driver,
            isEnabled: true,
            respectsReduceMotion: true,
            reduceMotionProvider: { true }
        )
        XCTAssertTrue(alwaysReduceMotionHaptics.isSuppressed)
        alwaysReduceMotionHaptics.syncPreferences(accessibilityReduceMotion: false)
        XCTAssertFalse(alwaysReduceMotionHaptics.isSuppressed)
    }

    // MARK: - 2. seq 755 P0-2: SettingsMachineDeviceOverridesStore Transport Wiring

    private func makeTestMachine(
        envID: String,
        nodeID: String,
        name: String,
        relays: [String] = ["https://relay.goat.si"],
        direct: [String] = []
    ) -> PersistedPairedMachineRecord {
        PersistedPairedMachineRecord(
            environmentID: envID,
            nodeID: nodeID,
            displayName: name,
            remoteNoisePubB64: "pub-\(nodeID)",
            relays: relays,
            direct: direct,
            hostAddress: direct.first ?? relays.first ?? nodeID,
            routeKindRaw: direct.isEmpty ? ConnectionRouteKind.penRelay.rawValue : ConnectionRouteKind.directLAN.rawValue
        )
    }

    @MainActor
    func testMachineOverridesControlLiveConnectionResolutionAndFailover() async throws {
        let suiteName = "si.goat.tests.b19.overrides.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suiteName))
        defaults.removePersistentDomain(forName: suiteName)
        defer { defaults.removePersistentDomain(forName: suiteName) }

        let center = NotificationCenter()
        let overrides = SettingsMachineDeviceOverridesStore(
            defaults: defaults,
            keyPrefix: "b19.test.",
            notificationCenter: center
        )
        overrides.setEnabled(false, for: "env-a")
        overrides.saveDirectAddresses(
            [
                SettingsDirectAddressEntry(address: "192.168.1.50:4040", subtitle: "LAN", isUserAdded: true),
                SettingsDirectAddressEntry(address: "mac-b.tail123.ts.net:4040", subtitle: "MagicDNS", isUserAdded: true),
                SettingsDirectAddressEntry(address: "10.0.0.2:4040", subtitle: "Duplicate", isUserAdded: true),
            ],
            for: "env-b"
        )
        overrides.setSelectedHubID("env-b")

        let keychain = InMemoryKeychainForRealHub()
        let store = NativePairedMachineStore(backend: keychain, overridesSource: overrides.source)
        let machineA = makeTestMachine(envID: "env-a", nodeID: "node-a", name: "Mac A")
        let machineB = makeTestMachine(envID: "env-b", nodeID: "node-b", name: "Mac B", direct: ["10.0.0.2:4040"])
        store.savePairedMachines([machineA, machineB])
        store.saveActiveMachineID("env-a")

        XCTAssertEqual(store.loadActiveMachineID(), "env-b", "storedHubId must take precedence over stale activeMachineID")
        XCTAssertFalse(store.isMachineEnabled("env-a"))
        XCTAssertTrue(store.isMachineEnabled("env-b"))

        let effectiveB = store.effectiveRecord(for: machineB)
        XCTAssertEqual(effectiveB.direct, ["192.168.1.50:4040", "mac-b.tail123.ts.net:4040", "10.0.0.2:4040"])
        XCTAssertEqual(effectiveB.routeKindRaw, ConnectionRouteKind.tailscaleDirect.rawValue)

        let bridge = FakeNativeClientBridge()
        let client = LiveGoatCoreClient(
            bridge: bridge,
            identity: .preview,
            machineStore: store,
            enableNetworkMonitor: false
        )
        _ = try await client.loadWorkspaceSnapshot()

        XCTAssertEqual(
            bridge.openedSockets.map(\.nodeID),
            ["node-b"],
            "Disabled env-a must not dial and selected Hub env-b must dial as Home Hub"
        )
        XCTAssertEqual(
            bridge.openedSockets.first?.direct,
            ["192.168.1.50:4040", "mac-b.tail123.ts.net:4040", "10.0.0.2:4040"],
            "Custom direct addresses from SettingsMachineDeviceOverridesStore must be merged into socket open"
        )
        XCTAssertEqual(bridge.openedSockets.first?.relays, ["https://relay.goat.si"])

        // Explicit direct dial against disabled env-a must be refused cleanly.
        try client.connectMachineSocket(machineA, demand: .explicitDirect)
        XCTAssertEqual(bridge.openedSockets.count, 1, "Disabled machine must refuse even explicit direct dials")

        // Updating custom direct addresses on connected env-b closes old socket with full teardown and re-dials (C-Gate P1-4).
        let initialSocketB = try XCTUnwrap(bridge.openedSockets.first?.socketID)
        bridge.triggerWake(with: NativeChangeBatch(changes: [
            .socketStateChanged(environmentID: "env-b", socketID: initialSocketB, state: "connected", detail: nil),
        ], hasMore: false))
        await client.waitForDrainIdle()
        client.lock.withLock { _ = client.pushCoalesceSentSocketIDs.insert(initialSocketB) }
        overrides.saveDirectAddresses(
            [SettingsDirectAddressEntry(address: "192.168.1.99:4040", subtitle: "LAN", isUserAdded: true)],
            for: "env-b"
        )
        client.applyMachineDeviceOverrides(changeKind: .directAddresses, affectedEnvironmentID: "env-b")
        XCTAssertTrue(bridge.closedSockets.contains(initialSocketB), "Old socket must close on custom direct address update")
        XCTAssertFalse(
            client.lock.withLock { client.pushCoalesceSentSocketIDs.contains(initialSocketB) },
            "Direct-address redial must run performSocketClosedTeardown to clear socket-scoped state"
        )
        XCTAssertEqual(bridge.openedSockets.last?.nodeID, "node-b")
        XCTAssertEqual(bridge.openedSockets.last?.direct, ["192.168.1.99:4040", "10.0.0.2:4040"])

        // Re-enabling env-a and switching Hub to env-a evicts env-b and dials env-a as Home Hub.
        let secondSocketB = try XCTUnwrap(bridge.openedSockets.last?.socketID)
        overrides.setEnabled(true, for: "env-a")
        overrides.setSelectedHubID("env-a")
        client.applyMachineDeviceOverrides(changeKind: .selectedHub, affectedEnvironmentID: "env-a")
        XCTAssertTrue(bridge.closedSockets.contains(secondSocketB), "Switching Hub must evict previous Home Hub socket")
        XCTAssertEqual(client.socketGovernor.currentHomeEnvironmentID, "env-a")
        XCTAssertEqual(bridge.openedSockets.last?.nodeID, "node-a")

        // Disabling ALL paired machines evicts active socket, clears activeMachineID, and dials zero hosts (C-Gate P2-2).
        let socketA = try XCTUnwrap(bridge.openedSockets.last?.socketID)
        let dialCountBeforeDisableAll = bridge.openedSockets.count
        overrides.setEnabled(false, for: "env-a")
        overrides.setEnabled(false, for: "env-b")
        client.applyMachineDeviceOverrides(changeKind: .enabled, affectedEnvironmentID: "env-a")
        XCTAssertTrue(bridge.closedSockets.contains(socketA))
        XCTAssertNil(client.socketGovernor.currentHomeEnvironmentID)
        XCTAssertNil(client.lock.withLock { client.activeMachineID }, "activeMachineID must clear when every paired host is disabled")
        XCTAssertEqual(bridge.openedSockets.count, dialCountBeforeDisableAll)
        _ = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(bridge.openedSockets.count, dialCountBeforeDisableAll, "Zero sockets may open when all hosts are disabled")
    }

    @MainActor
    func testLiveMobileSocketGovernorEnforcesDisabledAndHubReplacement() {
        let governor = LiveMobileSocketGovernor()
        _ = governor.setHomeEnvironmentID("env-a")
        XCTAssertEqual(
            governor.requestDial(environmentID: "env-a", socketID: "s-a", routeKind: .relay, demand: .homeOrExisting),
            .allow(role: .home, evicted: [])
        )
        governor.confirmConnected(environmentID: "env-a", socketID: "s-a")

        // Switching Home Hub to env-b evicts env-a from Home slot.
        let hubEvicted = governor.setHomeEnvironmentID("env-b")
        XCTAssertEqual(hubEvicted.map(\.environmentID), ["env-a"])
        XCTAssertEqual(hubEvicted.map(\.reason), [.replaced])
        XCTAssertEqual(governor.currentHomeEnvironmentID, "env-b")

        XCTAssertEqual(
            governor.requestDial(environmentID: "env-b", socketID: "s-b", routeKind: .relay, demand: .homeOrExisting),
            .allow(role: .home, evicted: [])
        )

        // Disabling env-b evicts it with .hostDisabled and blocks subsequent dials + auto-reconnect.
        let disabledEvicted = governor.syncDisabledEnvironments(["env-b"])
        XCTAssertEqual(disabledEvicted.map(\.environmentID), ["env-b"])
        XCTAssertEqual(disabledEvicted.map(\.reason), [.hostDisabled])
        XCTAssertFalse(governor.shouldAutoReconnect(environmentID: "env-b"))
        XCTAssertEqual(
            governor.requestDial(environmentID: "env-b", socketID: "s-b2", routeKind: .relay, demand: .explicitDirect),
            .denyDisabled
        )
        _ = governor.setHomeEnvironmentID("env-b")
        XCTAssertNil(governor.currentHomeEnvironmentID, "Disabled host must never become Home Hub")
    }

    @MainActor
    func testBootstrapForwardsLiveOverrideNotificationsToResolvedLiveClient() async throws {
        let suiteName = "si.goat.tests.b19.bootstrap.overrides.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suiteName))
        defaults.removePersistentDomain(forName: suiteName)
        defer { defaults.removePersistentDomain(forName: suiteName) }

        let center = NotificationCenter()
        let overrides = SettingsMachineDeviceOverridesStore(
            defaults: defaults,
            keyPrefix: "b19.boot.",
            notificationCenter: center
        )
        let keychain = InMemoryKeychainForRealHub()
        let seedStore = NativePairedMachineStore(backend: keychain, overridesSource: overrides.source)
        seedStore.savePairedMachines([
            makeTestMachine(envID: "env-a", nodeID: "node-a", name: "Mac A"),
            makeTestMachine(envID: "env-b", nodeID: "node-b", name: "Mac B"),
        ])
        seedStore.saveActiveMachineID("env-a")

        let tempDir = FileManager.default.temporaryDirectory.appendingPathComponent("b19-boot-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: tempDir) }

        final class BridgeHolder: @unchecked Sendable { var bridge: FakeNativeClientBridge? }
        let holder = BridgeHolder()
        let overridesQueue = DispatchQueue(label: "si.goat.tests.b19.overrides-queue")

        let bootstrap = GoatAppBootstrap(
            identity: .preview,
            protectedDataGate: ProtectedDataGate(provider: MutableProtectedDataProvider(initial: true)),
            taskRunner: NoOpBgTaskRunner(),
            keychainBackend: keychain,
            cacheDirectoryOverride: tempDir,
            bridgeFactory: { _, _, _ in
                let b = FakeNativeClientBridge()
                holder.bridge = b
                return b
            },
            notificationCenter: center,
            machineOverridesSource: overrides.source,
            machineOverridesQueue: overridesQueue
        )

        _ = await bootstrap.awaitCutoverMigration(waitForUnlock: false)
        _ = try await bootstrap.coreClient.loadWorkspaceSnapshot()
        let bridge = try XCTUnwrap(holder.bridge)
        XCTAssertEqual(bridge.openedSockets.map(\.nodeID), ["node-a"])
        let sockA = try XCTUnwrap(bridge.openedSockets.first?.socketID)

        // Mutating SettingsMachineDeviceOverridesStore notifies GoatAppBootstrap -> live transport immediately!
        overrides.setEnabled(false, for: "env-a")
        await withCheckedContinuation { continuation in
            overridesQueue.async { continuation.resume() }
        }
        XCTAssertTrue(bridge.closedSockets.contains(sockA), "Disabling env-a in Settings must close its live socket")
        XCTAssertEqual(bridge.openedSockets.last?.nodeID, "node-b", "Disabling active Hub must promote and dial standby env-b")
    }

    // MARK: - 3. seq 755 / 786 P1: ActivityKit & WatchConnectivity Bootstrap Wiring

    func testBootstrapCapabilitiesGuardSimulatorsAndTestsWithoutCrash() async throws {
        let root = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
        let adaptiveSource = try String(
            contentsOf: root.appendingPathComponent("Sources/Features/Adaptive/LiveActivityAndWatchBridge.swift"),
            encoding: .utf8
        )
        XCTAssertTrue(adaptiveSource.contains("ActivityKitLiveActivityDriver("))
        XCTAssertTrue(adaptiveSource.contains("WatchConnectivitySessionDriver("))

        // Under XCTest, current() must fail closed so tests/simulators stay clean and zero-crash.
        let current = AdaptiveDriverCapabilities.current()
        XCTAssertTrue(current.isRunningUnderTests)
        XCTAssertFalse(current.liveActivitiesSupported)
        XCTAssertFalse(current.watchConnectivitySupported)

        // Verify every capability guard matrix case explicitly.
        let deviceReady = AdaptiveDriverCapabilities.resolve(
            isRunningUnderTests: false,
            isSimulator: false,
            isPersonalTeamBuild: false,
            supportsActivityKitPlatform: true,
            plistDeclaresLiveActivities: true,
            supportsWatchConnectivityPlatform: true,
            watchSessionSupported: true
        )
        XCTAssertTrue(deviceReady.liveActivitiesSupported)
        XCTAssertTrue(deviceReady.watchConnectivitySupported)

        let simulatorBlocked = AdaptiveDriverCapabilities.resolve(
            isRunningUnderTests: false,
            isSimulator: true,
            isPersonalTeamBuild: false,
            supportsActivityKitPlatform: true,
            plistDeclaresLiveActivities: true,
            supportsWatchConnectivityPlatform: true,
            watchSessionSupported: true
        )
        XCTAssertFalse(simulatorBlocked.liveActivitiesSupported)
        XCTAssertFalse(simulatorBlocked.watchConnectivitySupported)

        let missingPlistBlocked = AdaptiveDriverCapabilities.resolve(
            isRunningUnderTests: false,
            isSimulator: false,
            isPersonalTeamBuild: false,
            supportsActivityKitPlatform: true,
            plistDeclaresLiveActivities: false,
            supportsWatchConnectivityPlatform: true,
            watchSessionSupported: true
        )
        XCTAssertFalse(missingPlistBlocked.liveActivitiesSupported)
        XCTAssertTrue(missingPlistBlocked.watchConnectivitySupported)

        let personalTeamBlocked = AdaptiveDriverCapabilities.resolve(
            isRunningUnderTests: false,
            isSimulator: false,
            isPersonalTeamBuild: true,
            supportsActivityKitPlatform: true,
            plistDeclaresLiveActivities: true,
            supportsWatchConnectivityPlatform: true,
            watchSessionSupported: true
        )
        XCTAssertFalse(personalTeamBlocked.liveActivitiesSupported)
        XCTAssertFalse(personalTeamBlocked.watchConnectivitySupported)

        // Default GoatAppBootstrap starts and handles lifecycle transitions cleanly with zero crash.
        let tempDir = FileManager.default.temporaryDirectory.appendingPathComponent("b19-cap-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: tempDir) }
        let bootstrap = GoatAppBootstrap(
            identity: .preview,
            protectedDataGate: ProtectedDataGate(provider: MutableProtectedDataProvider(initial: true)),
            taskRunner: NoOpBgTaskRunner(),
            keychainBackend: InMemoryKeychainForRealHub(),
            cacheDirectoryOverride: tempDir,
            bridgeFactory: { _, _, _ in FakeNativeClientBridge() }
        )
        _ = await bootstrap.awaitCutoverMigration(waitForUnlock: false)
        _ = try await bootstrap.coreClient.loadWorkspaceSnapshot()
        XCTAssertTrue(bootstrap.agentActivityRuntime.isStarted)
        bootstrap.handleScenePhaseTransition(.background)
        bootstrap.handleScenePhaseTransition(.active)
    }

    @MainActor
    func testBootstrapWiresLiveActivityAndWatchDriversAcrossLifecycleAndApprovals() async throws {
        let fixedNow = Date(timeIntervalSince1970: 1_750_000_000)
        let machine = MachineSummary(
            id: "env-1",
            name: "Mac Studio",
            transportLabel: "Direct LAN",
            status: .online,
            activeThreadCount: 2
        )
        let runningThread = ThreadSummary(
            id: "env-1::thr-run",
            title: "Build release",
            projectName: "GOAT",
            machineName: "Mac Studio",
            previewText: "",
            runState: .running,
            unreadCount: 0,
            isPinned: false,
            isArchived: false,
            isOwnedAgent: true,
            machineID: "env-1",
            status: .working,
            projectID: "proj-1",
            projectTitle: "GOAT",
            updatedAt: fixedNow
        )
        let approvalThread = ThreadSummary(
            id: "env-1::thr-app",
            title: "Run deploy script",
            projectName: "GOAT",
            machineName: "Mac Studio",
            previewText: "",
            runState: .needsApproval,
            unreadCount: 1,
            isPinned: false,
            isArchived: false,
            isOwnedAgent: true,
            machineID: "env-1",
            status: .approval,
            projectID: "proj-1",
            projectTitle: "GOAT",
            updatedAt: fixedNow
        )
        let approvalItem = InboxDecisionItem(
            id: "req-approve-1",
            threadID: "env-1::thr-app",
            kind: .approval,
            title: "Approve shell command",
            summary: "deploy.sh",
            requiresBiometricApproval: false,
            machineID: "env-1",
            approval: InboxApprovalRequest(detail: "deploy.sh")
        )
        let snapshot = WorkspaceSnapshot(
            accountInitials: "JU",
            activeMachine: machine,
            machines: [machine],
            bots: [],
            threads: [runningThread, approvalThread],
            inboxItems: [approvalItem],
            librarySections: []
        )

        let spyClient = Build19ApprovalSpyClient(snapshot: snapshot)
        let liveDriver = Build19SpyLiveActivityDriver(isSupported: true)
        let watchDriver = Build19SpyWatchDriver(isSupported: true)
        let scheduler = Build19ManualTimerScheduler()
        var tokenCounter = 0

        let runtime = BootstrapAgentActivityRuntime(
            capabilities: AdaptiveDriverCapabilities(
                isRunningUnderTests: false,
                isSimulator: false,
                isPersonalTeamBuild: false,
                liveActivitiesSupported: true,
                watchConnectivitySupported: true
            ),
            lowPowerModeProvider: { false },
            notificationCenter: NotificationCenter(),
            liveActivityDriverFactory: { liveDriver },
            watchDriverFactory: { watchDriver },
            schedulerFactory: { scheduler },
            now: { fixedNow },
            newToken: {
                tokenCounter += 1
                return "watch-tok-\(tokenCounter)"
            },
            liveActivitiesEnabledProvider: { true },
            clientProvider: { spyClient }
        )
        runtime.actionServiceProvider = { spyClient }
        runtime.isDeviceUnlockedProvider = { true }

        let tempDir = FileManager.default.temporaryDirectory.appendingPathComponent("b19-drivers-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: tempDir) }
        let bootstrap = GoatAppBootstrap(
            identity: .preview,
            protectedDataGate: ProtectedDataGate(provider: MutableProtectedDataProvider(initial: true)),
            taskRunner: NoOpBgTaskRunner(),
            keychainBackend: InMemoryKeychainForRealHub(),
            cacheDirectoryOverride: tempDir,
            bridgeFactory: { _, _, _ in FakeNativeClientBridge() },
            agentActivityRuntime: runtime
        )

        _ = await bootstrap.awaitCutoverMigration(waitForUnlock: false)
        _ = try await bootstrap.coreClient.loadWorkspaceSnapshot()
        XCTAssertTrue(bootstrap.agentActivityRuntime.isStarted)

        // Publish workspace snapshot -> Live Activity starts & Watch context syncs with issued approval token.
        await runtime.publish(snapshot: snapshot)
        XCTAssertEqual(liveDriver.startedContents.count, 1)
        XCTAssertEqual(liveDriver.startedContents.first?.activeCount, 2)
        XCTAssertEqual(liveDriver.startedContents.first?.activities.map(\.threadID), ["thr-app", "thr-run"])

        XCTAssertEqual(watchDriver.pushedJSONs.count, 1)
        let pushedJSON = try XCTUnwrap(watchDriver.pushedJSONs.first)
        XCTAssertTrue(pushedJSON.contains("\"approvalId\":\"req-approve-1\""))
        XCTAssertTrue(pushedJSON.contains("\"actionToken\":\"watch-tok-1\""))

        // Coalesced update followed by background transition flushes Live Activity immediately.
        let updatedThread = ThreadSummary(
            id: "env-1::thr-run",
            title: "Build release step 2",
            projectName: "GOAT",
            machineName: "Mac Studio",
            previewText: "",
            runState: .running,
            unreadCount: 0,
            isPinned: false,
            isArchived: false,
            isOwnedAgent: true,
            machineID: "env-1",
            status: .working,
            projectID: "proj-1",
            projectTitle: "GOAT",
            updatedAt: fixedNow
        )
        let updatedSnapshot = WorkspaceSnapshot(
            accountInitials: "JU",
            activeMachine: machine,
            machines: [machine],
            bots: [],
            threads: [updatedThread, approvalThread],
            inboxItems: [approvalItem],
            librarySections: []
        )
        spyClient.setSnapshot(updatedSnapshot)
        await runtime.publish(snapshot: updatedSnapshot)
        XCTAssertEqual(liveDriver.updatedContents.count, 0, "Non-urgent progress change within coalesce window waits for flush")
        await runtime.handleSceneDidEnterBackgroundAsync()
        XCTAssertEqual(liveDriver.updatedContents.count, 1, "Background lifecycle must flush pending Live Activity update")
        XCTAssertEqual(liveDriver.updatedContents.first?.content.activities.last?.threadTitle, "Build release step 2")

        let expectedShownTextHash = WatchApprovalSecurityPolicy.shownTextHash("Approve shell command · deploy.sh")

        // Queued transferUserInfo (.backgroundUserInfo) approve MUST fail closed (VULN-7 P0-2).
        watchDriver.simulateIncomingReply([
            "v": 1,
            "replyId": "reply-queued",
            "approvalId": "req-approve-1",
            "actionToken": "watch-tok-1",
            "decision": "approve",
            "environmentId": "env-1",
            "threadId": "thr-app",
            "nonce": "nonce-queued",
            "issuedAtMs": Int64(fixedNow.timeIntervalSince1970 * 1000),
            "shownTextHash": expectedShownTextHash,
        ], transport: .backgroundUserInfo)
        for _ in 0..<20 where watchDriver.acknowledgements.isEmpty {
            await Task.yield()
        }
        XCTAssertEqual(spyClient.resolvedDecisions.count, 0)
        XCTAssertEqual(watchDriver.acknowledgements.first?.replyID, "reply-queued")
        XCTAssertEqual(watchDriver.acknowledgements.first?.accepted, false)
        XCTAssertEqual(watchDriver.acknowledgements.first?.status, "rejected_invalid")

        // Live interactive Watch approval reply with matching shownTextHash routes through
        // LiveActivityActionServing -> resolveDecision(.approve) and acks Watch.
        watchDriver.simulateIncomingReply([
            "v": 1,
            "replyId": "reply-1",
            "approvalId": "req-approve-1",
            "actionToken": "watch-tok-1",
            "decision": "approve",
            "environmentId": "env-1",
            "threadId": "thr-app",
            "nonce": "nonce-1",
            "issuedAtMs": Int64(fixedNow.timeIntervalSince1970 * 1000),
            "shownTextHash": expectedShownTextHash,
        ], transport: .interactiveMessage)
        for _ in 0..<20 where spyClient.resolvedDecisions.isEmpty || watchDriver.acknowledgements.count < 2 {
            await Task.yield()
        }
        XCTAssertEqual(spyClient.resolvedDecisions.count, 1)
        XCTAssertEqual(spyClient.resolvedDecisions.first?.decisionID, "req-approve-1")
        XCTAssertEqual(spyClient.resolvedDecisions.first?.action, .approve)
        XCTAssertEqual(watchDriver.acknowledgements.last?.replyID, "reply-1")
        XCTAssertEqual(watchDriver.acknowledgements.last?.accepted, true)
        XCTAssertEqual(watchDriver.acknowledgements.last?.status, "applied")

        // Foreground resume refreshes & deinit tears down MainActor bridges and invalidates Watch driver (C-Gate P1-2).
        await runtime.handleSceneDidBecomeActiveAsync()
        runtime.stopOnMainActor()
        XCTAssertEqual(watchDriver.invalidateCount, 1)
        XCTAssertNil(watchDriver.replyListener)

        // Verify deinit teardown on a live runtime deterministically invalidates Watch driver without `stopOnMainActor()`.
        let deinitWatchDriver = Build19SpyWatchDriver(isSupported: true)
        do {
            let scopedRuntime = BootstrapAgentActivityRuntime(
                capabilities: AdaptiveDriverCapabilities(
                    isRunningUnderTests: false,
                    isSimulator: false,
                    isPersonalTeamBuild: false,
                    liveActivitiesSupported: false,
                    watchConnectivitySupported: true
                ),
                lowPowerModeProvider: { false },
                notificationCenter: NotificationCenter(),
                liveActivityDriverFactory: { NoOpLiveActivityDriver() },
                watchDriverFactory: { deinitWatchDriver },
                schedulerFactory: { Build19ManualTimerScheduler() },
                now: { fixedNow },
                newToken: { "tok-deinit" },
                liveActivitiesEnabledProvider: { true },
                clientProvider: { spyClient }
            )
            await scopedRuntime.publish(snapshot: snapshot)
            XCTAssertNotNil(deinitWatchDriver.replyListener)
        }
        for _ in 0..<20 where deinitWatchDriver.invalidateCount == 0 {
            await Task.yield()
        }
        XCTAssertEqual(deinitWatchDriver.invalidateCount, 1, "deinit must deterministically dispose MainActor state and invalidate Watch driver")
        XCTAssertNil(deinitWatchDriver.replyListener)

        // Verify unsupported runtime skips loadWorkspaceSnapshot() on workspace change bursts (C-Gate P1-3).
        let center = NotificationCenter()
        let loadCountBeforeBurst = spyClient.loadCount
        let inactiveRuntime = BootstrapAgentActivityRuntime(
            capabilities: AdaptiveDriverCapabilities.current(),
            notificationCenter: center,
            liveActivityDriverFactory: { NoOpLiveActivityDriver() },
            watchDriverFactory: { nil },
            clientProvider: { spyClient }
        )
        inactiveRuntime.startOnMainActorIfNeeded()
        center.post(name: .goatLiveWorkspaceDidChange, object: nil)
        center.post(name: .goatLiveWorkspaceDidChange, object: nil)
        for _ in 0..<10 { await Task.yield() }
        XCTAssertEqual(spyClient.loadCount, loadCountBeforeBurst, "Inactive driver runtime must not invoke loadWorkspaceSnapshot() on workspace bursts")

        // Verify nil client during Watch approval reply returns retryable failure (not closed) (C-Gate P2-4).
        let retryWatchDriver = Build19SpyWatchDriver(isSupported: true)
        let nilClientRuntime = BootstrapAgentActivityRuntime(
            capabilities: AdaptiveDriverCapabilities(
                isRunningUnderTests: false,
                isSimulator: false,
                isPersonalTeamBuild: false,
                liveActivitiesSupported: false,
                watchConnectivitySupported: true
            ),
            notificationCenter: NotificationCenter(),
            liveActivityDriverFactory: { NoOpLiveActivityDriver() },
            watchDriverFactory: { retryWatchDriver },
            schedulerFactory: { Build19ManualTimerScheduler() },
            now: { fixedNow },
            newToken: { "tok-retry" },
            liveActivitiesEnabledProvider: { true },
            clientProvider: { nil }
        )
        await nilClientRuntime.publish(snapshot: snapshot)
        retryWatchDriver.simulateIncomingReply([
            "v": 1,
            "replyId": "reply-retry",
            "approvalId": "req-approve-1",
            "actionToken": "tok-retry",
            "decision": "approve",
            "environmentId": "env-1",
            "threadId": "thr-app",
            "nonce": "nonce-retry",
            "issuedAtMs": Int64(fixedNow.timeIntervalSince1970 * 1000),
        ])
        for _ in 0..<20 where retryWatchDriver.acknowledgements.isEmpty {
            await Task.yield()
        }
        XCTAssertEqual(retryWatchDriver.acknowledgements.first?.replyID, "reply-retry")
        XCTAssertEqual(retryWatchDriver.acknowledgements.first?.accepted, false, "Transient nil client must not permanently close Watch approval token")
        nilClientRuntime.stopOnMainActor()
    }
}
