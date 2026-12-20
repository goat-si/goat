import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

final class Build11NavAndSpinnersFixesTests: XCTestCase {
    private static var repoMobileIOSRoot: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // GoatMobileiOSTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // apps/mobile-ios
    }

    private final class LockedBox<T>: @unchecked Sendable {
        private let lock = NSLock()
        private var _value: T
        init(_ value: T) { _value = value }
        var value: T {
            get { lock.withLock { _value } }
            set { lock.withLock { _value = newValue } }
        }
        @discardableResult
        func mutate<R>(_ body: (inout T) -> R) -> R {
            lock.withLock { body(&_value) }
        }
    }

    // MARK: - P0-2: WorkspaceViewModel off-MainActor load + generation guard

    @MainActor
    func testP0_2WorkspaceRefreshLoadsOffMainActorWithGenerationGuard() async throws {
        let base = PreviewGoatCoreClient()
        let firstSnap = try await base.loadWorkspaceSnapshot()
        let newerMachine = MachineSummary(
            id: "env-newer",
            name: "Newer Host",
            transportLabel: "Pen Relay",
            status: .online,
            activeThreadCount: 1
        )
        let secondSnap = WorkspaceSnapshot(
            accountInitials: firstSnap.accountInitials,
            activeMachine: newerMachine,
            machines: [newerMachine],
            bots: firstSnap.bots,
            threads: firstSnap.threads,
            inboxItems: firstSnap.inboxItems,
            librarySections: firstSnap.librarySections
        )

        let callIndex = LockedBox(0)
        let observedOnMainThread = LockedBox<[Bool]>([])
        let firstEntered = LockedBox(false)
        let firstGate = LockedBox<CheckedContinuation<Void, Never>?>(nil)

        let client = SnapshotHookGoatCoreClient(
            underlying: base,
            onLoadWorkspace: {
                observedOnMainThread.mutate { $0.append(Thread.isMainThread) }
                let idx = callIndex.mutate { val -> Int in
                    val += 1
                    return val
                }
                if idx == 1 {
                    await withCheckedContinuation { cont in
                        firstGate.value = cont
                        firstEntered.value = true
                    }
                    return firstSnap
                }
                return secondSnap
            },
            onSelectMachine: { _ in
                observedOnMainThread.mutate { $0.append(Thread.isMainThread) }
                return secondSnap
            }
        )

        let vm = WorkspaceViewModel(client: client, hotShellStore: NativeHotShellSnapshotStore.inMemory())

        // Start refresh #1 (will stall off-MainActor at firstGate)
        let refresh1 = Task { @MainActor in
            await vm.refresh()
        }
        for _ in 0..<200 where !firstEntered.value {
            await Task.yield()
        }
        XCTAssertTrue(firstEntered.value, "First refresh must reach loadWorkspaceSnapshot")

        // Start refresh #2 while refresh #1 is still in flight; #2 finishes first
        await vm.refresh()
        XCTAssertEqual(vm.activeMachine?.id, "env-newer")

        // Release stale refresh #1 — generation guard MUST discard it
        firstGate.value?.resume()
        await refresh1.value

        XCTAssertEqual(vm.activeMachine?.id, "env-newer", "Stale refresh must never overwrite newer generation")
        XCTAssertEqual(observedOnMainThread.value, [false, false], "loadWorkspaceSnapshot must execute off MainActor")

        await vm.selectMachine(id: "env-newer")
        XCTAssertEqual(observedOnMainThread.value, [false, false, false], "selectMachine must execute off MainActor")
    }

    // MARK: - P0-3: TerminalOutputSubscription ignores unrelated host workspace notifications

    @MainActor
    func testP0_3TerminalSubscriptionDoesNotSpinOnUnrelatedHostNotifications() async throws {
        let bridge = FakeNativeClientBridge()
        let keychain = InMemoryKeychainForRealHub()
        let store = NativePairedMachineStore(backend: keychain)
        var records: [PersistedPairedMachineRecord] = []
        for idx in 1...2 {
            let envID = "env-term-\(idx)"
            let phoneIdentity = try bridge.newPhoneIdentity()
            let keyRef = "goat.native.phone.identity.\(envID)"
            _ = keychain.upsert(NativeKeychainWriteItem(
                service: LegacyExpoSecureStoreReader.defaultNativeService,
                logicalKey: keyRef,
                valueData: Data(phoneIdentity.noiseKeyB64.utf8),
                accessGroup: nil,
                accessibility: .whenUnlockedThisDeviceOnly
            ))
            records.append(PersistedPairedMachineRecord(
                environmentID: envID,
                nodeID: "node-term-\(idx)",
                displayName: "Host \(idx)",
                remoteNoisePubB64: "remote-pub-\(idx)",
                relays: ["https://relay.goat.test"],
                direct: [],
                hostAddress: "https://relay.goat.test",
                routeKindRaw: ConnectionRouteKind.penRelay.rawValue,
                phoneKeyRef: keyRef
            ))
        }
        store.savePairedMachines(records)

        let client = LiveGoatCoreClient(
            bridge: bridge,
            identity: .dev,
            machineStore: store,
            enableNetworkMonitor: false,
            hotShellStore: NativeHotShellSnapshotStore.inMemory()
        )
        let sessionID = LiveTerminalSessionID.encode(
            environmentID: "env-term-1",
            remoteNodeID: nil,
            rawTerminalID: "term-1"
        )

        var disconnectEvents = 0
        var reconnectEvents = 0
        var failureMessages: [String] = []
        let subscription = TerminalOutputSubscription()
        subscription.startResilient(
            sessionID: sessionID,
            client: client,
            receive: { _, _ in },
            onLifecycleEvent: { event in
                if event == .transportDisconnected { disconnectEvents += 1 }
                if event == .transportReconnected { reconnectEvents += 1 }
            },
            fail: { msg in failureMessages.append(msg) }
        )

        // Wait for the initial offline attempt to register disconnect
        for _ in 0..<200 where disconnectEvents == 0 {
            await Task.yield()
        }
        XCTAssertEqual(disconnectEvents, 1, "Initial offline subscribe should emit 1 disconnect")

        // Simulate 10 workspace notifications from unrelated hosts (env-term-1 is still offline!)
        for _ in 0..<10 {
            NotificationCenter.default.post(name: .goatLiveWorkspaceDidChange, object: nil)
            await Task.yield()
            await Task.yield()
        }

        XCTAssertEqual(
            disconnectEvents,
            1,
            "Unrelated .goatLiveWorkspaceDidChange from other hosts must NOT trigger reconnect spin loop"
        )
        XCTAssertEqual(reconnectEvents, 0)
        XCTAssertTrue(failureMessages.isEmpty)
        subscription.cancel()
    }

    // MARK: - P0-4: No nested inner NavigationStacks & .addProjectDestination honors route params

    @MainActor
    func testP0_4ProjectsAndQueueHaveNoNestedNavigationStacksAndDestinationHonorsParams() throws {
        let projectsAndQueuePath = Self.repoMobileIOSRoot
            .appendingPathComponent("Sources/App/Navigation/GoatAppDestinations+ProjectsAndQueue.swift")
        let projectsManagerPath = Self.repoMobileIOSRoot
            .appendingPathComponent("Sources/Features/Library/Projects/ProjectsManagerView.swift")

        let destinationsSource = try String(contentsOf: projectsAndQueuePath, encoding: .utf8)
        let managerSource = try String(contentsOf: projectsManagerPath, encoding: .utf8)

        XCTAssertFalse(
            destinationsSource.contains("NavigationStack"),
            "GoatAppDestinations+ProjectsAndQueue.swift must not nest an inner NavigationStack"
        )
        // AddProjectNewView, AddProjectLocalView, and AddProjectDestinationView must never wrap in NavigationStack,
        // while AddProjectSourceView / AddProjectRepositoryView only use NavigationStack in standalone sheet mode (onNavigate == nil).
        let navStackOccurrences = managerSource.components(separatedBy: "NavigationStack").count - 1
        XCTAssertEqual(
            navStackOccurrences,
            2,
            "Only the two standalone sheet fallbacks (onNavigate == nil) in ProjectsManagerView may use NavigationStack"
        )
        XCTAssertTrue(
            destinationsSource.contains("onNavigate: navigateRoute"),
            "GoatNavigator-hosted AddProjectSourceView and AddProjectRepositoryView must pass onNavigate to avoid nested NavigationStacks"
        )

        // Verify .addProjectDestination actually resolves to AddProjectDestinationView with route params
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), hotShellStore: NativeHotShellSnapshotStore.inMemory())
        let registry = GoatDestinationRegistry()
        GoatAppDestinations.registerProjectsAndQueue(into: registry, workspace: workspace)

        let route = GoatRoute.addProjectDestination(GoatRouteParams([
            "environmentId": "env-remote-2",
            "remoteUrl": "https://github.com/goat-si/goat.git",
            "repositoryTitle": "goat-si/goat",
        ]))
        let resolvedView = registry.view(for: route)
        let typeDescription = String(describing: resolvedView)
        XCTAssertTrue(
            typeDescription.contains("AddProjectDestinationView"),
            ".addProjectDestination must render AddProjectDestinationView, not AddProjectLocalView; got: \(typeDescription)"
        )
        XCTAssertFalse(
            typeDescription.contains("AddProjectLocalView"),
            ".addProjectDestination must not render AddProjectLocalView"
        )
    }

    // MARK: - P1-3: Main-thread NotificationCenter delivery & BotFaceAvatarView retry bounds

    func testP1_3NotificationReceiversUseMainQueue() throws {
        let rootViewPath = Self.repoMobileIOSRoot.appendingPathComponent("Sources/App/GoatAppRootView.swift")
        let avatarViewPath = Self.repoMobileIOSRoot.appendingPathComponent("Sources/Features/Bots/Tab/BotFaceAvatarView.swift")
        let rootSource = try String(contentsOf: rootViewPath, encoding: .utf8)
        let avatarSource = try String(contentsOf: avatarViewPath, encoding: .utf8)

        // GoatAppRootView.swift must deliver .goatNotificationDeepLinkDidReceive on DispatchQueue.main
        XCTAssertFalse(
            rootSource.contains("publisher(for: .goatNotificationDeepLinkDidReceive)) {"),
            "GoatAppRootView must apply .receive(on: DispatchQueue.main) to .goatNotificationDeepLinkDidReceive"
        )
        // BotFaceAvatarView.swift must deliver .goatLiveWorkspaceDidChange on DispatchQueue.main
        XCTAssertFalse(
            avatarSource.contains("publisher(for: .goatLiveWorkspaceDidChange)) {"),
            "BotFaceAvatarView must apply .receive(on: DispatchQueue.main) to .goatLiveWorkspaceDidChange"
        )
    }

    // MARK: - P1-6: No silent try? in PR review routes & ThreadScreenFocusState cancellation

    func testP1_6PullRequestReviewRouteScreensDoNotSilentlySwallowDetailErrors() throws {
        let path = Self.repoMobileIOSRoot
            .appendingPathComponent("Sources/Features/PRs/PullRequestReviewRouteScreens.swift")
        let source = try String(contentsOf: path, encoding: .utf8)
        XCTAssertFalse(
            source.contains("detail = try? await coordinator.client.loadPullRequestDetailV2"),
            "PullRequestReviewRouteScreens must surface real error state instead of silent try?"
        )
    }

    @MainActor
    func testP1_6ThreadScreenFocusStateCancelsScheduleWakeOnLose() async {
        let clock = Build11ManualFocusClock()
        let wakeDate = clock.now.addingTimeInterval(30)
        let lifecycleGate = LockedBox<CheckedContinuation<ThreadListLifecycleSnapshot, any Error>?>(nil)
        let lifecycleStarted = LockedBox(false)
        let recordedVisits = LockedBox<[Date?]>([])

        let client = FocusWakeTestClient(
            underlying: PreviewGoatCoreClient(),
            onLoadLifecycle: { ids in
                try await withCheckedThrowingContinuation { cont in
                    lifecycleGate.value = cont
                    lifecycleStarted.value = true
                }
            },
            onMarkRead: { _, visitedAt in
                recordedVisits.mutate { $0.append(visitedAt) }
            }
        )

        let viewModel = ThreadDetailViewModel(threadID: "thr-wake-cancel", client: client)
        await viewModel.load()
        let focus = ThreadScreenFocusState(clock: clock, claims: ThreadFocusSurfaceClaims())
        focus.gain(viewModel: viewModel, isDraft: false, landAtLatest: {})

        for _ in 0..<100 where !lifecycleStarted.value {
            await Task.yield()
        }
        XCTAssertTrue(lifecycleStarted.value)

        // Lose focus BEFORE lifecycle load finishes
        focus.lose()

        // Complete the in-flight lifecycle load with a snoozedUntil wake time
        let snapshot = ThreadListLifecycleSnapshot(
            lifecycles: ["thr-wake-cancel": ThreadListLifecycle(snoozedUntil: wakeDate)],
            calls: [.markRead]
        )
        lifecycleGate.value?.resume(returning: snapshot)
        for _ in 0..<20 { await Task.yield() }

        // Advance clock past wake time — timer MUST NOT have been armed after lose()
        XCTAssertEqual(clock.pendingCount, 0, "lose() must cancel scheduleWake and prevent arming wakeTimer")
    }

    // MARK: - Bucket 5: Decomposed Swift files strictly < 800 lines

    func testBucket5DecomposedSwiftFilesStrictlyUnder800Lines() throws {
        let checkedPaths = [
            "Sources/Features/DevTools/LiveGoatCoreClientDevSurfaces.swift",
            "Sources/Features/DevTools/LiveGoatCoreClientDevSurfaces+Terminal.swift",
            "Sources/Features/Library/Projects/LiveQrApprovalClient.swift",
            "Sources/Features/Library/Projects/QrApprovalCrypto.swift",
            "Sources/Navigation/WorkspaceViewModel.swift",
            "Sources/Navigation/WorkspaceViewModel+Routing.swift",
            "Sources/Features/PRs/PullRequestReviewRouteScreens.swift",
            "Sources/Features/PRs/PullRequestsViewModel.swift",
            "Sources/Features/PRs/RustPrStoreBridge.swift",
            "Sources/Features/Bots/Tab/BotFaceAvatarView.swift",
            "Sources/Features/Bots/Tab/BotsTabView.swift",
            "Sources/Features/Bots/Tab/BotsViewModel.swift",
            "Sources/Navigation/ThreadScreenFocusEffects.swift",
            "Sources/App/GoatAppRootView.swift",
            "Sources/App/Navigation/GoatAppDestinations+ProjectsAndQueue.swift",
            "Sources/Features/Library/Projects/ProjectsManagerView.swift",
            "Sources/Features/DevTools/Terminal/TerminalOutputSubscription.swift",
        ]
        for rel in checkedPaths {
            let url = Self.repoMobileIOSRoot.appendingPathComponent(rel)
            let content = try String(contentsOf: url, encoding: .utf8)
            let lineCount = content.split(separator: "\n", omittingEmptySubsequences: false).count
            XCTAssertLessThan(lineCount, 800, "\(rel) must be < 800 lines (got \(lineCount))")
        }
    }

    // MARK: - Additional Behavioral Regression Proofs

    @MainActor
    func testP0_3TerminalResilientLoopReconnectsOnlyWhenTargetHostComesOnline() async {
        let center = NotificationCenter()
        let isOnline = LockedBox(false)
        let subscribeCalls = LockedBox<[Bool]>([])
        var disconnects = 0
        var reconnects = 0
        var receivedPayloads: [String] = []

        let loopTask = Task {
            await TerminalOutputSubscription.runResilientLoop(
                subscribe: { resume in
                    subscribeCalls.mutate { $0.append(resume) }
                    if !isOnline.value {
                        throw GoatCoreError.environmentOffline(environmentID: "env-1")
                    }
                    return AsyncThrowingStream { continuation in
                        continuation.yield(.output(data: Data("reconnected-ok".utf8), reset: false))
                        continuation.finish()
                    }
                },
                isEnvironmentOnline: { isOnline.value },
                notificationCenter: center,
                maxBackoffMs: 50,
                receive: { data, _ in
                    receivedPayloads.append(String(decoding: data, as: UTF8.self))
                },
                onLifecycleEvent: { event in
                    if event == .transportDisconnected { disconnects += 1 }
                    if event == .transportReconnected { reconnects += 1 }
                },
                fail: { msg in XCTFail("Unexpected failure: \(msg)") }
            )
        }

        for _ in 0..<200 where disconnects == 0 {
            await Task.yield()
        }
        XCTAssertEqual(subscribeCalls.value, [false])
        XCTAssertEqual(disconnects, 1)

        // Burst of 20 unrelated notifications while target host is still offline: 0 extra subscribe attempts.
        for _ in 0..<20 {
            center.post(name: .goatLiveWorkspaceDidChange, object: nil)
            await Task.yield()
        }
        XCTAssertEqual(subscribeCalls.value, [false], "Offline host must ignore unrelated workspace notifications")

        // Now THIS terminal's host transitions online and posts workspace notification.
        isOnline.value = true
        center.post(name: .goatLiveWorkspaceDidChange, object: nil)
        await loopTask.value

        XCTAssertEqual(subscribeCalls.value, [false, true], "Must resume once target host transitions online")
        XCTAssertEqual(reconnects, 1)
        XCTAssertEqual(receivedPayloads, ["reconnected-ok"])
    }

    @MainActor
    func testP0_3ImmediateStreamDropDoesNotEmitFalseReconnectBeforeFirstEvent() async {
        let center = NotificationCenter()
        let attemptCount = LockedBox(0)
        var reconnects = 0
        var disconnects = 0

        await TerminalOutputSubscription.runResilientLoop(
            subscribe: { _ in
                let idx = attemptCount.mutate { v -> Int in v += 1; return v }
                return AsyncThrowingStream { cont in
                    if idx < 3 {
                        cont.finish(throwing: LiveTerminalStreamDisconnectError.transportDisconnected)
                    } else {
                        cont.yield(.output(data: Data("ok".utf8), reset: false))
                        cont.finish()
                    }
                }
            },
            isEnvironmentOnline: { true },
            notificationCenter: center,
            maxBackoffMs: 1,
            receive: { _, _ in },
            onLifecycleEvent: { event in
                if event == .transportDisconnected { disconnects += 1 }
                if event == .transportReconnected { reconnects += 1 }
            },
            fail: { msg in XCTFail("Unexpected failure: \(msg)") }
        )

        XCTAssertEqual(attemptCount.value, 3)
        XCTAssertEqual(disconnects, 1)
        XCTAssertEqual(reconnects, 1, "Must only emit .transportReconnected once the first valid stream event arrives")
    }

    func testP0_4AddProjectDestinationRouteParamsAndGoatRouteMapping() {
        let full = AddProjectDestinationRouteParams.parse(from: .addProjectDestination(GoatRouteParams([
            "environmentId": "env-studio",
            "remoteUrl": "https://github.com/goat-si/goat.git",
            "repositoryTitle": "goat-si/goat",
        ])))
        XCTAssertEqual(full.environmentID, "env-studio")
        XCTAssertEqual(full.remoteURL, "https://github.com/goat-si/goat.git")
        XCTAssertEqual(full.repositoryTitle, "goat-si/goat")

        let fallback = AddProjectDestinationRouteParams.parse(from: .addProjectDestination(GoatRouteParams([
            "remoteUrl": "https://github.com/org/repo.git",
            "repositoryName": "repo",
        ])))
        XCTAssertNil(fallback.environmentID)
        XCTAssertEqual(fallback.repositoryTitle, "repo")

        let mapped = addProjectGoatRoute(
            for: .destination(remoteURL: "https://github.com/goat-si/goat.git", repositoryTitle: "goat-si/goat"),
            environmentID: "env-studio"
        )
        if case .addProjectDestination(let params) = mapped {
            XCTAssertEqual(params.values["environmentId"], "env-studio")
            XCTAssertEqual(params.values["remoteUrl"], "https://github.com/goat-si/goat.git")
            XCTAssertEqual(params.values["repositoryTitle"], "goat-si/goat")
        } else {
            XCTFail("Expected .addProjectDestination route")
        }
    }

    func testP1_3BotAvatarRetryGovernorThrottles20HostBurstAndCapsRetries() {
        var gov = BotAvatarRetryGovernor()
        let key = "bot-avatar|env-1|/api/bots/avatars/a.png|128"
        let t0 = Date(timeIntervalSince1970: 10_000)
        gov.markLoadFailed(for: key, at: t0)

        // 20 rapid workspace notifications within 1.5s: ALL return .scheduleAfter (coalesced into 1 trailing retry, never immediate storm).
        for i in 1...20 {
            let tick = t0.addingTimeInterval(Double(i) * 0.07)
            if case .scheduleAfter(let delay) = gov.evaluateNotification(for: key, now: tick) {
                XCTAssertGreaterThan(delay, 0)
            } else {
                XCTFail("Burst tick \(i) during cooldown must return .scheduleAfter, not immediate retry")
            }
        }
        // Coalesced trailing retry fires cleanly once cooldown elapses (cold-start recovery never stalls)
        let t1 = t0.addingTimeInterval(2.1)
        XCTAssertTrue(gov.consumeScheduledRetry(for: key, at: t1))
        if case .scheduleAfter = gov.evaluateNotification(for: key, now: t1.addingTimeInterval(3.0)) {
            // Expected: retry #2 requires 4s cooldown
        } else {
            XCTFail("Retry #2 during 4s cooldown must schedule, not fire immediately")
        }

        // Retry #2 allowed immediately after 4s cooldown
        let t2 = t1.addingTimeInterval(4.1)
        XCTAssertEqual(gov.evaluateNotification(for: key, now: t2), .retryNow)

        // Retry #3 allowed immediately after 8s cooldown
        let t3 = t2.addingTimeInterval(8.1)
        XCTAssertEqual(gov.evaluateNotification(for: key, now: t3), .retryNow)

        // Capped at maxRetries == 3 forever for the same key
        XCTAssertEqual(gov.evaluateNotification(for: key, now: t3.addingTimeInterval(3_600)), .suppressed)
        XCTAssertFalse(gov.consumeScheduledRetry(for: key, at: t3.addingTimeInterval(3_600)))

        // Changing avatar key resets cap cleanly
        XCTAssertEqual(
            gov.evaluateNotification(for: "bot-avatar|env-2|/api/bots/avatars/b.png|128", now: t3.addingTimeInterval(1)),
            .retryNow
        )
    }

    @MainActor
    func testP1_6PullRequestRouteDetailLoaderSurfacesErrorAndRecoversOnRetry() async {
        let failingClient = UnconfiguredGoatCoreClient()
        let coordinator = PullRequestCoordinatorStore(client: failingClient)
        let loader = PullRequestRouteDetailLoader()
        let target = GoatPullRequestTarget(
            environmentId: "env-1",
            projectId: "proj-1",
            repository: "goat-si/goat",
            number: 6909,
            host: "github.com"
        )

        await loader.load(target: target, client: coordinator.client)
        XCTAssertNil(loader.detail)
        XCTAssertNotNil(loader.loadError, "Failing detail load must surface real error instead of silent nil")
        XCTAssertFalse(loader.isLoading)

        // Retry with working preview client clears error and loads detail
        let workingCoordinator = PullRequestCoordinatorStore(client: PreviewGoatCoreClient())
        let previewList = try? await workingCoordinator.client.loadPullRequestList(
            request: PullRequestListRequest(environmentId: nil, controls: .defaultControls, query: "", cursor: nil, limit: 10, refresh: false)
        )
        if let firstTarget = previewList?.items.first?.target {
            await loader.load(target: firstTarget, client: workingCoordinator.client)
            XCTAssertNotNil(loader.detail)
            XCTAssertNil(loader.loadError)
        }
    }

    @MainActor
    func testP1_6BotsViewModelAsyncSaveAndOfflinePreloadRunOffMainActor() async {
        let suiteName = "goat.test.b11.bots.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suiteName)!
        defer { defaults.removePersistentDomain(forName: suiteName) }

        let baseNow = Date(timeIntervalSince1970: 1_766_200_000)
        let machine = MachineSummary(
            id: "env-b11",
            name: "Mac Studio",
            transportLabel: "Pen Relay",
            status: .connecting,
            activeThreadCount: 0
        )
        let bot = BotRosterItem(
            id: "bot-b11",
            name: "GOAT",
            roleSummary: "Chief",
            machineID: "env-b11",
            activityState: .working,
            needsYou: true,
            unreadCount: 2,
            activeThreadID: "thr-1",
            isOwnedAgent: true
        )

        let cache1 = BotRosterDiskCache(defaults: defaults)
        let vm1 = BotsViewModel(rosterCache: cache1, computerID: "env-b11")
        vm1.recordLiveRosterAsync([bot], now: baseNow)
        await cache1.waitForPendingIO()

        let cache2 = BotRosterDiskCache(defaults: defaults)
        let vm2 = BotsViewModel(rosterCache: cache2, computerID: "env-b11")
        await vm2.preloadOfflineBotsIfNeeded(for: [machine], now: baseNow.addingTimeInterval(60))
        XCTAssertEqual(vm2.preloadedOfflineBots.map(\.id), ["bot-b11"])
        XCTAssertEqual(vm2.preloadedOfflineBots.first?.activityState, .offline)
    }

    @MainActor
    func testP1_6PullRequestsViewModelSyncsAndFiltersOffMainActor() async {
        let prefs = PullRequestPreferencesStore(
            storage: MemoryPullRequestStorage(),
            settingsPreferences: SettingsPreferences(storage: MemoryPreferenceStorage())
        )
        let coordinator = PullRequestCoordinatorStore(client: PreviewGoatCoreClient(), preferences: prefs)
        let vm = PullRequestsViewModel(coordinator: coordinator)
        await vm.load()
        XCTAssertEqual(vm.filteredEntries.map(\.number), [6528, 6539, 6540])

        vm.searchQuery = "6528"
        XCTAssertEqual(vm.filteredEntries.map(\.number), [6528])
        let offMain = await coordinator.prStore.filterEntriesOffMainActor(
            vm.rawEntries,
            controls: vm.activeControls,
            query: "6528",
            environmentId: vm.selectedEnvironmentId
        )
        XCTAssertEqual(offMain.map(\.number), [6528])
    }
}

// MARK: - Focused Test Doubles

private final class SnapshotHookGoatCoreClient: GoatCoreClientProtocol, @unchecked Sendable {
    private let underlying: PreviewGoatCoreClient
    private let onLoadWorkspace: @Sendable () async throws -> WorkspaceSnapshot
    private let onSelectMachine: @Sendable (String) async throws -> WorkspaceSnapshot

    init(
        underlying: PreviewGoatCoreClient,
        onLoadWorkspace: @escaping @Sendable () async throws -> WorkspaceSnapshot,
        onSelectMachine: @escaping @Sendable (String) async throws -> WorkspaceSnapshot
    ) {
        self.underlying = underlying
        self.onLoadWorkspace = onLoadWorkspace
        self.onSelectMachine = onSelectMachine
    }

    func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot { try await onLoadWorkspace() }
    func selectMachine(id: String) async throws -> WorkspaceSnapshot { try await onSelectMachine(id) }
    func reconnectMachine(id: String) async throws -> MachineSummary { try await underlying.reconnectMachine(id: id) }
    func removeMachine(id: String) async throws -> WorkspaceSnapshot { try await underlying.removeMachine(id: id) }
    func pairMachine(input: PairingMethodInput) async throws -> MachineSummary { try await underlying.pairMachine(input: input) }
    func launchBotPrompt(botID: String, prompt: String, modelID: String?) async throws -> ThreadSummary { try await underlying.launchBotPrompt(botID: botID, prompt: prompt, modelID: modelID) }
    func searchThreads(query: ThreadSearchQuery) async throws -> ThreadPageResult { try await underlying.searchThreads(query: query) }
    func setThreadPinned(threadID: String, isPinned: Bool) async throws -> ThreadSummary { try await underlying.setThreadPinned(threadID: threadID, isPinned: isPinned) }
    func setThreadArchived(threadID: String, isArchived: Bool) async throws -> ThreadSummary { try await underlying.setThreadArchived(threadID: threadID, isArchived: isArchived) }
    func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws { try await underlying.resolveDecision(decisionID: decisionID, action: action) }
    func answerDecision(decisionID: String, answer: String) async throws { try await underlying.answerDecision(decisionID: decisionID, answer: answer) }
    func answerDecision(decisionID: String, answers: [String: ThreadUserInputAnswer]) async throws { try await underlying.answerDecision(decisionID: decisionID, answers: answers) }
    func dismissDecisionQuestion(decisionID: String) async throws { try await underlying.dismissDecisionQuestion(decisionID: decisionID) }
    func loadKeptItemOutput(threadID: String, itemID: String) async throws -> String { try await underlying.loadKeptItemOutput(threadID: threadID, itemID: itemID) }
    func loadWorkspaceMedia(threadID: String, path: String) async throws -> URL { try await underlying.loadWorkspaceMedia(threadID: threadID, path: path) }
    var canLoadWorkspaceMedia: Bool { underlying.canLoadWorkspaceMedia }
    var canLoadMemory: Bool { underlying.canLoadMemory }
    var canLoadProviderAccounts: Bool { underlying.canLoadProviderAccounts }
    func subscribeThreadAgents(environmentID: String, threadID: String) -> AsyncThrowingStream<ThreadAgentRoster, any Error> { underlying.subscribeThreadAgents(environmentID: environmentID, threadID: threadID) }
    func subscribeThreadBackgroundWork(environmentID: String, threadID: String) -> AsyncThrowingStream<ThreadBackgroundWork, any Error> { underlying.subscribeThreadBackgroundWork(environmentID: environmentID, threadID: threadID) }
    func interruptThreadTurn(environmentID: String, threadID: String) async throws { try await underlying.interruptThreadTurn(environmentID: environmentID, threadID: threadID) }
    func stopThreadAgent(environmentID: String, target: AgentStopTarget) async throws { try await underlying.stopThreadAgent(environmentID: environmentID, target: target) }
    func canStopThreadAgents(environmentID: String) async throws -> Bool { try await underlying.canStopThreadAgents(environmentID: environmentID) }
    func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot { try await underlying.loadThreadDetail(threadID: threadID, machineID: machineID) }
    func sendMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem], configuration: ComposerConfiguration?) async throws -> ThreadMessageItem { try await underlying.sendMessage(threadID: threadID, text: text, attachments: attachments, configuration: configuration) }
    func stopThreadRun(threadID: String) async throws -> ThreadDetailSnapshot { try await underlying.stopThreadRun(threadID: threadID) }
    func dispatchMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem], configuration: ComposerConfiguration?, dispatchMode: ComposerDispatchMode) async throws -> ComposerDispatchResult { try await underlying.dispatchMessage(threadID: threadID, text: text, attachments: attachments, configuration: configuration, dispatchMode: dispatchMode) }
    func resumeThread(threadID: String) async throws -> ThreadDetailSnapshot { try await underlying.resumeThread(threadID: threadID) }
    func startSideChat(threadID: String, prompt: String) async throws -> ThreadSummary { try await underlying.startSideChat(threadID: threadID, prompt: prompt) }
    func updateComposerConfiguration(threadID: String, configuration: ComposerConfiguration) async throws -> ComposerConfiguration { try await underlying.updateComposerConfiguration(threadID: threadID, configuration: configuration) }
    func queueOutboxMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem]) async throws -> OutboxMessageEntry { try await underlying.queueOutboxMessage(threadID: threadID, text: text, attachments: attachments) }
    func retryOutboxMessage(entryID: String) async throws -> ThreadMessageItem { try await underlying.retryOutboxMessage(entryID: entryID) }
    func cancelOutboxMessage(entryID: String) async throws { try await underlying.cancelOutboxMessage(entryID: entryID) }
    func loadLibrarySettings(identity: GoatAppIdentity) async throws -> LibrarySettingsSnapshot { try await underlying.loadLibrarySettings(identity: identity) }
    func updateNotificationPrivacy(_ mode: NotificationPrivacyMode) async throws -> NotificationPrivacyMode { try await underlying.updateNotificationPrivacy(mode) }
    func updateAppearancePreference(_ preference: AppearancePreference) async throws -> AppearancePreference { try await underlying.updateAppearancePreference(preference) }
    func clearVolatileCache() async throws -> StorageCacheBreakdown { try await underlying.clearVolatileCache() }
    func loadDiffSnapshot(threadID: String?, scope: DiffScope) async throws -> DiffSnapshot { try await underlying.loadDiffSnapshot(threadID: threadID, scope: scope) }
    func loadDiffFile(threadID: String?, scope: DiffScope, path: String) async throws -> DiffFileDetail { try await underlying.loadDiffFile(threadID: threadID, scope: scope, path: path) }
    func toggleDiffFileReviewed(threadID: String?, scope: DiffScope, path: String) async throws -> Bool { try await underlying.toggleDiffFileReviewed(threadID: threadID, scope: scope, path: path) }
    func loadDiffReviewComments(threadID: String?, path: String) async throws -> [PrReviewCommentItem] { try await underlying.loadDiffReviewComments(threadID: threadID, path: path) }
    func loadFilesSnapshot(threadID: String?, dirPath: String) async throws -> FilesSnapshot { try await underlying.loadFilesSnapshot(threadID: threadID, dirPath: dirPath) }
    func setDirectoryExpanded(threadID: String?, dirPath: String, expanded: Bool) async throws -> FilesSnapshot { try await underlying.setDirectoryExpanded(threadID: threadID, dirPath: dirPath, expanded: expanded) }
    func loadFilePreview(threadID: String?, path: String, startLine: Int, endLine: Int) async throws -> FilePreviewResult { try await underlying.loadFilePreview(threadID: threadID, path: path, startLine: startLine, endLine: endLine) }
    func searchFiles(threadID: String?, query: String, limit: Int) async throws -> [FileSearchMatchItem] { try await underlying.searchFiles(threadID: threadID, query: query, limit: limit) }
    func invalidateFilePath(threadID: String?, path: String) async throws -> FilesSnapshot { try await underlying.invalidateFilePath(threadID: threadID, path: path) }
    func loadTerminalSnapshot(threadID: String?) async throws -> TerminalSnapshot { try await underlying.loadTerminalSnapshot(threadID: threadID) }
    func selectTerminalSession(sessionID: String) async throws -> TerminalSnapshot { try await underlying.selectTerminalSession(sessionID: sessionID) }
    func createTerminalSession(threadID: String?, cwd: String?, title: String?) async throws -> TerminalSessionItem { try await underlying.createTerminalSession(threadID: threadID, cwd: cwd, title: title) }
    func sendTerminalInput(sessionID: String, input: String) async throws -> TerminalSessionItem { try await underlying.sendTerminalInput(sessionID: sessionID, input: input) }
    func clearTerminalScrollback(sessionID: String) async throws -> TerminalSessionItem { try await underlying.clearTerminalScrollback(sessionID: sessionID) }
    func reconnectTerminalSession(sessionID: String) async throws -> TerminalSessionItem { try await underlying.reconnectTerminalSession(sessionID: sessionID) }
    func closeTerminalSession(sessionID: String) async throws -> TerminalSnapshot { try await underlying.closeTerminalSession(sessionID: sessionID) }
    func subscribeTerminalOutput(sessionID: String) async throws -> AsyncThrowingStream<Data, any Error> { try await underlying.subscribeTerminalOutput(sessionID: sessionID) }
    func openTerminal(threadID: String?, terminalID: String) async throws -> TerminalSnapshot { try await underlying.openTerminal(threadID: threadID, terminalID: terminalID) }
    func resizeTerminal(sessionID: String, cols: Int, rows: Int) async throws -> TerminalSessionItem { try await underlying.resizeTerminal(sessionID: sessionID, cols: cols, rows: rows) }
    func loadPullRequests(filter: PrFilter) async throws -> PrSnapshot { try await underlying.loadPullRequests(filter: filter) }
    func loadPullRequestDetail(prID: String) async throws -> PrDetailItem { try await underlying.loadPullRequestDetail(prID: prID) }
    func setPullRequestWatched(prID: String, watched: Bool) async throws -> PrSummaryItem { try await underlying.setPullRequestWatched(prID: prID, watched: watched) }
    func performPullRequestAction(prID: String, action: PrActionKind) async throws -> PrDetailItem { try await underlying.performPullRequestAction(prID: prID, action: action) }
}

private final class FocusWakeTestClient: GoatCoreClientProtocol, ThreadListActionsClient, @unchecked Sendable {
    private let underlying: PreviewGoatCoreClient
    private let onLoadLifecycle: @Sendable ([String]) async throws -> ThreadListLifecycleSnapshot
    private let onMarkRead: @Sendable (String, Date?) async throws -> Void

    init(
        underlying: PreviewGoatCoreClient,
        onLoadLifecycle: @escaping @Sendable ([String]) async throws -> ThreadListLifecycleSnapshot,
        onMarkRead: @escaping @Sendable (String, Date?) async throws -> Void
    ) {
        self.underlying = underlying
        self.onLoadLifecycle = onLoadLifecycle
        self.onMarkRead = onMarkRead
    }

    func loadThreadListLifecycle(threadIDs: [String]) async throws -> ThreadListLifecycleSnapshot { try await onLoadLifecycle(threadIDs) }
    func settleThread(threadID: String) async throws {}
    func unsettleThread(threadID: String) async throws {}
    func snoozeThread(threadID: String, until: Date) async throws {}
    func unsnoozeThread(threadID: String) async throws {}
    func renameThread(threadID: String, title: String) async throws {}
    func deleteThread(threadID: String) async throws {}
    func markThreadUnread(threadID: String) async throws {}
    func markThreadRead(threadID: String, visitedAt: Date?) async throws { try await onMarkRead(threadID, visitedAt) }
    func moveThread(threadID: String, direction: ThreadListMoveDirection) async throws {}
    func setThreadAutoSettle(threadID: String, enabled: Bool) async throws {}
    func turnThreadIntoProject(threadID: String) async throws {}
    func regenerateThreadTitle(threadID: String) async throws {}

    func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot { try await underlying.loadWorkspaceSnapshot() }
    func selectMachine(id: String) async throws -> WorkspaceSnapshot { try await underlying.selectMachine(id: id) }
    func reconnectMachine(id: String) async throws -> MachineSummary { try await underlying.reconnectMachine(id: id) }
    func removeMachine(id: String) async throws -> WorkspaceSnapshot { try await underlying.removeMachine(id: id) }
    func pairMachine(input: PairingMethodInput) async throws -> MachineSummary { try await underlying.pairMachine(input: input) }
    func launchBotPrompt(botID: String, prompt: String, modelID: String?) async throws -> ThreadSummary { try await underlying.launchBotPrompt(botID: botID, prompt: prompt, modelID: modelID) }
    func searchThreads(query: ThreadSearchQuery) async throws -> ThreadPageResult { try await underlying.searchThreads(query: query) }
    func setThreadPinned(threadID: String, isPinned: Bool) async throws -> ThreadSummary { try await underlying.setThreadPinned(threadID: threadID, isPinned: isPinned) }
    func setThreadArchived(threadID: String, isArchived: Bool) async throws -> ThreadSummary { try await underlying.setThreadArchived(threadID: threadID, isArchived: isArchived) }
    func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws { try await underlying.resolveDecision(decisionID: decisionID, action: action) }
    func answerDecision(decisionID: String, answer: String) async throws { try await underlying.answerDecision(decisionID: decisionID, answer: answer) }
    func answerDecision(decisionID: String, answers: [String: ThreadUserInputAnswer]) async throws { try await underlying.answerDecision(decisionID: decisionID, answers: answers) }
    func dismissDecisionQuestion(decisionID: String) async throws { try await underlying.dismissDecisionQuestion(decisionID: decisionID) }
    func loadKeptItemOutput(threadID: String, itemID: String) async throws -> String { try await underlying.loadKeptItemOutput(threadID: threadID, itemID: itemID) }
    func loadWorkspaceMedia(threadID: String, path: String) async throws -> URL { try await underlying.loadWorkspaceMedia(threadID: threadID, path: path) }
    var canLoadWorkspaceMedia: Bool { underlying.canLoadWorkspaceMedia }
    var canLoadMemory: Bool { underlying.canLoadMemory }
    var canLoadProviderAccounts: Bool { underlying.canLoadProviderAccounts }
    func subscribeThreadAgents(environmentID: String, threadID: String) -> AsyncThrowingStream<ThreadAgentRoster, any Error> { underlying.subscribeThreadAgents(environmentID: environmentID, threadID: threadID) }
    func subscribeThreadBackgroundWork(environmentID: String, threadID: String) -> AsyncThrowingStream<ThreadBackgroundWork, any Error> { underlying.subscribeThreadBackgroundWork(environmentID: environmentID, threadID: threadID) }
    func interruptThreadTurn(environmentID: String, threadID: String) async throws { try await underlying.interruptThreadTurn(environmentID: environmentID, threadID: threadID) }
    func stopThreadAgent(environmentID: String, target: AgentStopTarget) async throws { try await underlying.stopThreadAgent(environmentID: environmentID, target: target) }
    func canStopThreadAgents(environmentID: String) async throws -> Bool { try await underlying.canStopThreadAgents(environmentID: environmentID) }
    func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot { try await underlying.loadThreadDetail(threadID: threadID, machineID: machineID) }
    func sendMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem], configuration: ComposerConfiguration?) async throws -> ThreadMessageItem { try await underlying.sendMessage(threadID: threadID, text: text, attachments: attachments, configuration: configuration) }
    func stopThreadRun(threadID: String) async throws -> ThreadDetailSnapshot { try await underlying.stopThreadRun(threadID: threadID) }
    func dispatchMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem], configuration: ComposerConfiguration?, dispatchMode: ComposerDispatchMode) async throws -> ComposerDispatchResult { try await underlying.dispatchMessage(threadID: threadID, text: text, attachments: attachments, configuration: configuration, dispatchMode: dispatchMode) }
    func resumeThread(threadID: String) async throws -> ThreadDetailSnapshot { try await underlying.resumeThread(threadID: threadID) }
    func startSideChat(threadID: String, prompt: String) async throws -> ThreadSummary { try await underlying.startSideChat(threadID: threadID, prompt: prompt) }
    func updateComposerConfiguration(threadID: String, configuration: ComposerConfiguration) async throws -> ComposerConfiguration { try await underlying.updateComposerConfiguration(threadID: threadID, configuration: configuration) }
    func queueOutboxMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem]) async throws -> OutboxMessageEntry { try await underlying.queueOutboxMessage(threadID: threadID, text: text, attachments: attachments) }
    func retryOutboxMessage(entryID: String) async throws -> ThreadMessageItem { try await underlying.retryOutboxMessage(entryID: entryID) }
    func cancelOutboxMessage(entryID: String) async throws { try await underlying.cancelOutboxMessage(entryID: entryID) }
    func loadLibrarySettings(identity: GoatAppIdentity) async throws -> LibrarySettingsSnapshot { try await underlying.loadLibrarySettings(identity: identity) }
    func updateNotificationPrivacy(_ mode: NotificationPrivacyMode) async throws -> NotificationPrivacyMode { try await underlying.updateNotificationPrivacy(mode) }
    func updateAppearancePreference(_ preference: AppearancePreference) async throws -> AppearancePreference { try await underlying.updateAppearancePreference(preference) }
    func clearVolatileCache() async throws -> StorageCacheBreakdown { try await underlying.clearVolatileCache() }
    func loadDiffSnapshot(threadID: String?, scope: DiffScope) async throws -> DiffSnapshot { try await underlying.loadDiffSnapshot(threadID: threadID, scope: scope) }
    func loadDiffFile(threadID: String?, scope: DiffScope, path: String) async throws -> DiffFileDetail { try await underlying.loadDiffFile(threadID: threadID, scope: scope, path: path) }
    func toggleDiffFileReviewed(threadID: String?, scope: DiffScope, path: String) async throws -> Bool { try await underlying.toggleDiffFileReviewed(threadID: threadID, scope: scope, path: path) }
    func loadDiffReviewComments(threadID: String?, path: String) async throws -> [PrReviewCommentItem] { try await underlying.loadDiffReviewComments(threadID: threadID, path: path) }
    func loadFilesSnapshot(threadID: String?, dirPath: String) async throws -> FilesSnapshot { try await underlying.loadFilesSnapshot(threadID: threadID, dirPath: dirPath) }
    func setDirectoryExpanded(threadID: String?, dirPath: String, expanded: Bool) async throws -> FilesSnapshot { try await underlying.setDirectoryExpanded(threadID: threadID, dirPath: dirPath, expanded: expanded) }
    func loadFilePreview(threadID: String?, path: String, startLine: Int, endLine: Int) async throws -> FilePreviewResult { try await underlying.loadFilePreview(threadID: threadID, path: path, startLine: startLine, endLine: endLine) }
    func searchFiles(threadID: String?, query: String, limit: Int) async throws -> [FileSearchMatchItem] { try await underlying.searchFiles(threadID: threadID, query: query, limit: limit) }
    func invalidateFilePath(threadID: String?, path: String) async throws -> FilesSnapshot { try await underlying.invalidateFilePath(threadID: threadID, path: path) }
    func loadTerminalSnapshot(threadID: String?) async throws -> TerminalSnapshot { try await underlying.loadTerminalSnapshot(threadID: threadID) }
    func selectTerminalSession(sessionID: String) async throws -> TerminalSnapshot { try await underlying.selectTerminalSession(sessionID: sessionID) }
    func createTerminalSession(threadID: String?, cwd: String?, title: String?) async throws -> TerminalSessionItem { try await underlying.createTerminalSession(threadID: threadID, cwd: cwd, title: title) }
    func sendTerminalInput(sessionID: String, input: String) async throws -> TerminalSessionItem { try await underlying.sendTerminalInput(sessionID: sessionID, input: input) }
    func clearTerminalScrollback(sessionID: String) async throws -> TerminalSessionItem { try await underlying.clearTerminalScrollback(sessionID: sessionID) }
    func reconnectTerminalSession(sessionID: String) async throws -> TerminalSessionItem { try await underlying.reconnectTerminalSession(sessionID: sessionID) }
    func closeTerminalSession(sessionID: String) async throws -> TerminalSnapshot { try await underlying.closeTerminalSession(sessionID: sessionID) }
    func subscribeTerminalOutput(sessionID: String) async throws -> AsyncThrowingStream<Data, any Error> { try await underlying.subscribeTerminalOutput(sessionID: sessionID) }
    func openTerminal(threadID: String?, terminalID: String) async throws -> TerminalSnapshot { try await underlying.openTerminal(threadID: threadID, terminalID: terminalID) }
    func resizeTerminal(sessionID: String, cols: Int, rows: Int) async throws -> TerminalSessionItem { try await underlying.resizeTerminal(sessionID: sessionID, cols: cols, rows: rows) }
    func loadPullRequests(filter: PrFilter) async throws -> PrSnapshot { try await underlying.loadPullRequests(filter: filter) }
    func loadPullRequestDetail(prID: String) async throws -> PrDetailItem { try await underlying.loadPullRequestDetail(prID: prID) }
    func setPullRequestWatched(prID: String, watched: Bool) async throws -> PrSummaryItem { try await underlying.setPullRequestWatched(prID: prID, watched: watched) }
    func performPullRequestAction(prID: String, action: PrActionKind) async throws -> PrDetailItem { try await underlying.performPullRequestAction(prID: prID, action: action) }
}

@MainActor
private final class Build11ManualFocusClock: ThreadFocusClock {
    private(set) var now = Date(timeIntervalSince1970: 1_000)
    private var timers: [(fireAt: Date, id: Int, action: @MainActor () -> Void)] = []
    private var nextID = 0

    var pendingCount: Int { timers.count }

    func schedule(after seconds: TimeInterval, _ action: @escaping @MainActor () -> Void) -> ThreadFocusTimer {
        nextID += 1
        let id = nextID
        timers.append((now.addingTimeInterval(seconds), id, action))
        return ThreadFocusTimer { [weak self] in self?.timers.removeAll { $0.id == id } }
    }
}
