import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Red-first regression & performance suite for iOS Build 15 Idle CPU & RAM Leak Killer:
/// 1. Quantized `defaultSnoozePresets(now:)` + O(remoteNodes) remote-cap lookup + layout cache immunity to preset drift
/// 2. Memoized `@MainActor` `listedThreads()`, cached live lookup index, and `knownBotSessionThreadIDs`
/// 3. Hidden `WorkspaceRetainedSlots` gating for `SettingsHubView` observer, `ThreadRowView` `TimelineView`, and `ThreadsTabView`
/// 4. Single-query `shellSummary()` (no 1+M `cardsCounts` loop) & releasing `ffiLifecycleLock` around `ingestRawFrame`
/// 5. `trimMemoryForSystemWarning()` invoking `trimVolatileCaches()` + proactive `phys_footprint` trim guard
/// 6. `ThreadHistoryPageStore` tight caps + `foldedTurns` eviction & 24 MB true-LRU `uploadedAttachmentPreviewsByKey` cap
final class Build15IdleCpuRamLeakKillerTests: XCTestCase {
    private static var repoMobileIOSRoot: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // GoatMobileiOSTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // apps/mobile-ios
    }

    private func readSource(_ relativePath: String) throws -> String {
        let url = Self.repoMobileIOSRoot
            .appendingPathComponent("Sources")
            .appendingPathComponent(relativePath)
        return try String(contentsOf: url, encoding: .utf8)
    }

    private func makeLiveClient(
        envID: String = "env-b15",
        bridge: FakeNativeClientBridge = FakeNativeClientBridge()
    ) -> (LiveGoatCoreClient, FakeNativeClientBridge) {
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: envID,
                nodeID: "node-\(envID)",
                displayName: "Studio Mac",
                remoteNoisePubB64: Data(repeating: 0x33, count: 32).base64EncodedString(),
                relays: ["https://relay.example"],
                direct: [],
                hostAddress: "100.64.0.15",
                routeKindRaw: "pen_relay"
            ),
        ])
        let client = LiveGoatCoreClient(
            bridge: bridge,
            identity: .preview,
            machineStore: store,
            enableNetworkMonitor: false,
            hotShellStore: NativeHotShellSnapshotStore.inMemory()
        )
        client.lock.withLock {
            client.socketIDByEnv[envID] = "sock-b15"
            client.connectionStatusByEnv[envID] = .online
        }
        return (client, bridge)
    }

    private func makeThread(
        id: String,
        title: String = "Thread",
        machineID: String = "env-b15",
        status: ThreadListStatus = .ready,
        botSession: Bool? = nil,
        parentThreadID: String? = nil
    ) -> ThreadSummary {
        ThreadSummary(
            id: id,
            title: title,
            projectName: "goat",
            machineName: "Studio Mac",
            previewText: "Preview",
            runState: status == .working ? .running : .idle,
            unreadCount: 0,
            isPinned: false,
            isArchived: false,
            isOwnedAgent: false,
            machineID: machineID,
            status: status,
            projectID: "proj-1",
            projectTitle: "goat",
            updatedAt: Date(timeIntervalSince1970: 1_766_000_000),
            botSession: botSession,
            parentThreadID: parentThreadID
        )
    }

    // MARK: - Fix 1: Quantized `defaultSnoozePresets` & Zero Idle Lifecycle/Layout Thrash

    @MainActor
    func testFix1_DefaultSnoozePresetsQuantizesSubSecondDriftAndPreventsIdleLifecycleAndLayoutThrash() async throws {
        // Sub-second and multi-second ticks inside the same minute MUST produce identical presets.
        let minuteStart = Date(timeIntervalSince1970: 1_766_300_040.0) // exact minute boundary (29438334 * 60)
        let tick1 = minuteStart.addingTimeInterval(0.25)
        let tick2 = minuteStart.addingTimeInterval(1.75)
        let tick3 = minuteStart.addingTimeInterval(45.9)
        let nextMinute = minuteStart.addingTimeInterval(61.2)

        let p1 = LiveThreadListCatalogStore.defaultSnoozePresets(now: tick1)
        let p2 = LiveThreadListCatalogStore.defaultSnoozePresets(now: tick2)
        let p3 = LiveThreadListCatalogStore.defaultSnoozePresets(now: tick3)
        let pNext = LiveThreadListCatalogStore.defaultSnoozePresets(now: nextMinute)

        XCTAssertEqual(p1, p2, "1.5s sub-second drift must NOT produce unequal defaultSnoozePresets")
        XCTAssertEqual(p1, p3, "Timestamps within the same minute must produce identical defaultSnoozePresets")
        let in3Hours1 = try XCTUnwrap(p1.first(where: { $0.id == "in-3-hours" }))
        XCTAssertGreaterThan(in3Hours1.until, tick3, "Quantized in-3-hours preset must stay strictly in the future")
        XCTAssertNotEqual(p1, pNext, "Presets must still advance cleanly across a minute boundary")

        // Live client loadLifecycle across repeated calls within the same minute must NOT mutate vm.lifecycle.
        let (client, _) = makeLiveClient(envID: "env-b15")
        let thread = makeThread(id: "env-b15::thr-1")
        let vm = ThreadsViewModel(
            preferences: ThreadListPreferencesStore(defaults: UserDefaults(suiteName: "b15.fix1.\(UUID().uuidString)")!),
            now: { tick1 }
        )

        await vm.loadLifecycle(threads: [thread], client: client)
        _ = vm.layout(threads: [thread], selectedThreadID: nil)
        XCTAssertEqual(vm.perfLifecycleMutationCount, 1)
        XCTAssertEqual(vm.perfLayoutComputeCount, 1)

        // Second idle tick (same minute): lifecycle snapshot equals existing -> 0 mutations, 0 layout recomputes.
        await vm.loadLifecycle(threads: [thread], client: client)
        _ = vm.layout(threads: [thread], selectedThreadID: nil)
        XCTAssertEqual(vm.perfLifecycleMutationCount, 1, "Unchanged idle lifecycle must not mutate @Observable lifecycle")
        XCTAssertEqual(vm.perfLayoutComputeCount, 1, "Unchanged idle lifecycle must not bust cachedLayouts")

        // Even when snoozePresets change across a minute rollover, LayoutCacheKey must NOT bust cachedLayouts!
        final class PresetBox: @unchecked Sendable {
            private let lock = NSLock()
            private var value: [ThreadListSnoozePreset]
            init(_ v: [ThreadListSnoozePreset]) { self.value = v }
            var presets: [ThreadListSnoozePreset] {
                get { lock.withLock { value } }
                set { lock.withLock { value = newValue } }
            }
        }
        let presetBox = PresetBox(p1)
        let rolloverClient = MinuteRolloverLifecycleClient(underlying: PreviewGoatCoreClient()) { _ in
            ThreadListLifecycleSnapshot(
                lifecycles: ["env-b15::thr-1": ThreadListLifecycle(canOperate: true)],
                capabilities: ["env-b15": [.settlement, .snooze]],
                snoozePresets: ["env-b15": presetBox.presets],
                calls: [.settle, .snooze]
            )
        }
        await vm.loadLifecycle(threads: [thread], client: rolloverClient)
        _ = vm.layout(threads: [thread], selectedThreadID: nil)
        let layoutsBeforeRollover = vm.perfLayoutComputeCount

        presetBox.presets = pNext
        await vm.loadLifecycle(threads: [thread], client: rolloverClient)
        _ = vm.layout(threads: [thread], selectedThreadID: nil)
        XCTAssertEqual(
            vm.perfLayoutComputeCount,
            layoutsBeforeRollover,
            "Minute rollover in snoozePresets alone must NEVER bust cachedLayouts"
        )

        // Verify remoteNodeTransportCounts O(remoteNodes) index stays accurate through add/remove/clear.
        let catalog = LiveThreadListCatalogStore()
        catalog.updateHostStatus(from: ["remoteThreadCommands": true], environmentID: "env-hub")
        let rec = LiveThreadCardLifecycleRecord(
            transportEnvironmentID: "env-hub",
            rawThreadID: "thr-rem",
            appliedSeq: 1,
            settled: false,
            snoozedUntil: nil,
            snoozedAtMs: nil,
            wokeAt: nil,
            wokeAtMs: nil,
            unread: false,
            openAsks: 0,
            isWorking: false,
            isWaiting: false,
            needsInput: false,
            hasOpenApprovalOrOtherRequest: false,
            hasChildAttention: false,
            isQueuedOnHost: false,
            needsYouAtMs: nil,
            latestFailedAtMs: nil,
            latestUserMessageAtMs: nil,
            latestRunCompletedAtMs: nil,
            updatedAtMs: 1_000,
            branch: nil,
            remoteMachineNodeID: "node-peer",
            remoteMachineName: "Peer",
            autoSettleDisabled: false,
            providerInstanceID: nil
        )
        catalog.recordLifecycle(rec, forScopedID: "node-peer::thr-rem")
        let snapWithRemote = catalog.buildLifecycleSnapshotBatch(
            threadIDs: [],
            envIDs: ["env-hub"],
            connectedEnvs: ["env-hub"],
            fallbackActiveEnv: "env-hub",
            queuedScopedKeys: [],
            now: tick1
        )
        XCTAssertEqual(snapWithRemote.remoteHostStatusByNodeID["node-peer"]?.remoteThreadCommands, true)

        catalog.removeLifecycle(forScopedID: "node-peer::thr-rem")
        let snapAfterRemove = catalog.buildLifecycleSnapshotBatch(
            threadIDs: [],
            envIDs: ["env-hub"],
            connectedEnvs: ["env-hub"],
            fallbackActiveEnv: "env-hub",
            queuedScopedKeys: [],
            now: tick1
        )
        XCTAssertNil(snapAfterRemove.remoteHostStatusByNodeID["node-peer"])
    }

    // MARK: - Fix 2: Memoize `@MainActor` `listedThreads()` & `ThreadLookupIndex`

    @MainActor
    func testFix2_ListedThreadsAndLiveLookupIndexMemoizeAcrossRepeatedBodyEvaluations() async {
        let vm = ThreadsViewModel(
            preferences: ThreadListPreferencesStore(defaults: UserDefaults(suiteName: "b15.fix2.\(UUID().uuidString)")!)
        )
        var liveThreads: [ThreadSummary] = []
        liveThreads.reserveCapacity(502)
        let rootThread = makeThread(id: "env-b15::root-0", title: "Root 0")
        liveThreads.append(rootThread)
        liveThreads.append(makeThread(id: "env-b15::child-0", title: "Child 0", parentThreadID: "root-0"))
        for idx in 1...500 {
            liveThreads.append(makeThread(
                id: "env-b15::thr-\(idx)",
                title: "Thread \(idx)",
                status: idx == 10 ? .working : .ready,
                botSession: idx == 20 ? true : nil
            ))
        }

        await vm.loadPage { _ in
            ThreadPageResult(items: [rootThread], nextCursor: nil, hasMore: true, totalCount: 502)
        }

        // 1. 5 identical body reads must compute listedThreads & lookup index ONLY ONCE.
        var lastListed: [ThreadSummary] = []
        for _ in 0..<5 {
            lastListed = vm.listedThreads(workspaceThreads: liveThreads, selectedThreadID: nil)
        }
        XCTAssertEqual(vm.perfListedThreadsComputeCount, 1, "Repeated listedThreads() calls with unchanged inputs must hit O(1) memo")
        XCTAssertEqual(vm.perfLiveLookupIndexBuildCount, 1, "Live lookup index must build once for unchanged workspaceThreads")
        XCTAssertTrue(lastListed.contains(where: { $0.id == "env-b15::child-0" }), "Foldable child of listed root must still attach")
        XCTAssertTrue(lastListed.contains(where: { $0.id == "env-b15::thr-10" }), "Active working thread must still overlay")

        // 2. Changing selectedThreadID recomputes listedThreads (2) while REUSING cached live lookup index (still 1!).
        let withSelection = vm.listedThreads(workspaceThreads: liveThreads, selectedThreadID: "env-b15::thr-42")
        XCTAssertEqual(vm.perfListedThreadsComputeCount, 2)
        XCTAssertEqual(vm.perfLiveLookupIndexBuildCount, 1, "Changing selectedThreadID must reuse cached live lookup index")
        XCTAssertTrue(withSelection.contains(where: { $0.id == "env-b15::thr-42" }))

        // 3. In-place mutation of liveThreads (CoW test) invalidates cache cleanly and surfaces updated title.
        liveThreads[0] = makeThread(id: "env-b15::root-0", title: "Root 0 Updated")
        let afterMutation = vm.listedThreads(workspaceThreads: liveThreads, selectedThreadID: "env-b15::thr-42")
        XCTAssertEqual(vm.perfListedThreadsComputeCount, 3)
        XCTAssertEqual(vm.perfLiveLookupIndexBuildCount, 2)
        XCTAssertEqual(afterMutation.first(where: { $0.id == "env-b15::root-0" })?.title, "Root 0 Updated")

        // 4. Memoized `knownBotSessionThreadIDs(bots:threads:)` avoids repeated full-array scans.
        let botIDs1 = vm.knownBotSessionThreadIDs(bots: [], threads: liveThreads)
        let botIDs2 = vm.knownBotSessionThreadIDs(bots: [], threads: liveThreads)
        XCTAssertEqual(botIDs1, ["env-b15::thr-20"])
        XCTAssertEqual(botIDs2, botIDs1)
        XCTAssertEqual(vm.perfBotSessionIDsComputeCount, 1, "knownBotSessionThreadIDs must memoize for unchanged bots+threads")

        // 5. Hiding the Threads tab releases pinned full-list CoW caches so stale workspaceThreads are not retained.
        vm.setTabActive(false)
        XCTAssertNil(vm.cachedLiveLookupIndex)
        XCTAssertNil(vm.cachedListedThreads)
        XCTAssertNil(vm.cachedBotSessionIDs)
    }

    // MARK: - Fix 3: Gate Hidden `WorkspaceRetainedSlots` Tabs & Fix Leaked `SettingsHubView` Observer

    @MainActor
    func testFix3_HiddenTabGatingStopsSettingsHubObserverAndPausesThreadRowAndTabWork() throws {
        // Pure gating predicates for SettingsHubView, ThreadRowView, and ThreadsTabView.
        // SettingsHubView and ThreadsTabView pause when hidden in WorkspaceRetainedSlots or backgrounded,
        // while staying alive across transient `.inactive` overlays (Control Center, permission prompts, Frame 0).
        XCTAssertTrue(SettingsHubView.shouldObserveHostChanges(isTabActive: true, scenePhase: .active))
        XCTAssertTrue(SettingsHubView.shouldObserveHostChanges(isTabActive: true, scenePhase: .inactive))
        XCTAssertFalse(SettingsHubView.shouldObserveHostChanges(isTabActive: false, scenePhase: .active))
        XCTAssertFalse(SettingsHubView.shouldObserveHostChanges(isTabActive: true, scenePhase: .background))

        XCTAssertTrue(ThreadRowView.shouldAnimateRelativeTime(isTabActive: true, scenePhase: .active))
        XCTAssertFalse(ThreadRowView.shouldAnimateRelativeTime(isTabActive: true, scenePhase: .inactive))
        XCTAssertFalse(ThreadRowView.shouldAnimateRelativeTime(isTabActive: false, scenePhase: .active))
        XCTAssertFalse(ThreadRowView.shouldAnimateRelativeTime(isTabActive: true, scenePhase: .background))

        XCTAssertTrue(ThreadsTabView.isEffectivelyActive(isTabActive: true, scenePhase: .active))
        XCTAssertTrue(ThreadsTabView.isEffectivelyActive(isTabActive: true, scenePhase: .inactive))
        XCTAssertFalse(ThreadsTabView.isEffectivelyActive(isTabActive: false, scenePhase: .active))
        XCTAssertFalse(ThreadsTabView.isEffectivelyActive(isTabActive: true, scenePhase: .background))

        // Verify source wiring in SettingsHubView, ThreadRowView, and ThreadsTabView.
        let settingsSource = try readSource("Features/Settings/SettingsHubView.swift")
        XCTAssertTrue(settingsSource.contains("@Environment(\\.workspaceTabActive)"), "SettingsHubView must observe workspaceTabActive")
        XCTAssertTrue(settingsSource.contains("@Environment(\\.scenePhase)"), "SettingsHubView must observe scenePhase")
        XCTAssertTrue(settingsSource.contains("shouldObserveHostChanges("), "SettingsHubView must gate host observer on tab+scene visibility")
        XCTAssertFalse(settingsSource.contains(".onAppear { model.observeHostChanges() }"), "SettingsHubView must not unconditionally leak observer on .onAppear")

        let rowSource = try readSource("Features/Threads/List/ThreadRowView.swift")
        XCTAssertTrue(rowSource.contains("@Environment(\\.workspaceTabActive)"), "ThreadRowView must read workspaceTabActive")
        XCTAssertTrue(rowSource.contains("@Environment(\\.scenePhase)"), "ThreadRowView must read scenePhase")
        XCTAssertTrue(rowSource.contains("shouldAnimateRelativeTime("), "ThreadRowView must gate TimelineView when hidden")

        let tabSource = try readSource("Features/Threads/List/ThreadsTabView.swift")
        XCTAssertTrue(tabSource.contains("@Environment(\\.scenePhase)"), "ThreadsTabView must read scenePhase")
        XCTAssertTrue(tabSource.contains("isEffectivelyActive("), "ThreadsTabView must gate hidden/background tab work")
        XCTAssertFalse(
            tabSource.contains("bots: workspace.bots"),
            "Hidden ThreadsTabView must pass frozen resolvedBots to ThreadListBotsFoldView instead of observing workspace.bots"
        )
    }

    // MARK: - Fix 4: Single-Query `shellSummary()` & Releasing `ffiLifecycleLock` Around `ingestRawFrame`

    func testFix4_ShellSummaryUsesSingleQueryAndIngestRawFrameDropsGlobalLifecycleLock() throws {
        // 1. Single-query helper handles both 1-machine (preserving status counts) and 100-machine fleets in O(M).
        let single = UniFFINativeClientBridge.buildShellSummaryFromSingleQuery(
            total: 12,
            byStatus: [
                .init(key: "running", count: 3),
                .init(key: "needs_you", count: 2),
                .init(key: "archived", count: 1),
            ],
            byEnvironment: [.init(key: "env-solo", count: 12)]
        )
        XCTAssertEqual(single.totalCards, 12)
        XCTAssertEqual(single.totalRunning, 3)
        XCTAssertEqual(single.totalNeedsYou, 2)
        XCTAssertEqual(single.machines.count, 1)
        XCTAssertEqual(single.machines[0].runningCards, 3)
        XCTAssertEqual(single.machines[0].needsYouCards, 2)

        let hundredEnvs = (1...100).map { UniFFINativeClientBridge.ShellCardStatusBucket(key: "env-\($0)", count: 96) }
        // Multi-machine fleet with non-zero global status counts: keeps exact global totals while leaving
        // `machines` empty so offline machines preserve hot-shell `waiting`/`running` fallback instead of 0.
        let multi = UniFFINativeClientBridge.buildShellSummaryFromSingleQuery(
            total: 9_600,
            byStatus: [
                .init(key: "running", count: 14),
                .init(key: "needs_you", count: 5),
                .init(key: "archived", count: 200),
            ],
            byEnvironment: hundredEnvs
        )
        XCTAssertEqual(multi.totalCards, 9_600)
        XCTAssertEqual(multi.totalRunning, 14)
        XCTAssertEqual(multi.totalNeedsYou, 5)
        XCTAssertEqual(multi.archivedCards, 200)
        XCTAssertTrue(
            multi.machines.isEmpty,
            "Multi-env single query with non-zero status counts must not fabricate per-machine zeros"
        )

        // Multi-machine fleet when all global status counts are zero: exact zeros per machine are populated.
        let multiAllIdle = UniFFINativeClientBridge.buildShellSummaryFromSingleQuery(
            total: 9_600,
            byStatus: [.init(key: "idle", count: 9_600)],
            byEnvironment: hundredEnvs
        )
        XCTAssertEqual(multiAllIdle.machines.count, 100)
        XCTAssertEqual(multiAllIdle.machines.first?.totalCards, 96)
        XCTAssertEqual(multiAllIdle.machines.first?.runningCards, 0)
        XCTAssertEqual(multiAllIdle.machines.first?.needsYouCards, 0)

        // 2. Source guards: NO `shell.cardsCounts(` loop in `UniFFINativeClientBridge.swift`!
        let bridgeSource = try readSource("Core/FFI/UniFFINativeClientBridge.swift")
        XCTAssertTrue(bridgeSource.contains("handle.shellCardsSummary()"))
        XCTAssertFalse(
            bridgeSource.contains("shell.cardsCounts("),
            "shellSummary() must NEVER run a 1+M per-environment SQLite cardsCounts loop"
        )

        // 3. Source guards: R-18A `ManagedSocketBridgeListener` delegates ingestion to Rust
        // `InternalPenSocketBridge` (ZERO Swift `handle.ingestRawFrame(` ping-pong), and
        // `onPassthroughFrame` must NEVER hold `ffiLifecycleLock.withLock` while retaining
        // pre/post `isStaleSocket(` checks around frame delivery!
        let socketsSource = try readSource("Core/FFI/UniFFINativeClientBridge+SocketsAndPairing.swift")
        XCTAssertTrue(
            socketsSource.contains("ManagedSocketBridgeListener") && socketsSource.contains("func onPassthroughFrame("),
            "R-18A ManagedSocketBridgeListener must handle passthrough frames"
        )
        XCTAssertFalse(
            socketsSource.contains("handle.ingestRawFrame("),
            "R-18A ManagedSocketBridgeListener must not run duplicate Swift handle.ingestRawFrame calls"
        )
        let passthroughParts = socketsSource.components(separatedBy: "func onPassthroughFrame(")
        XCTAssertEqual(passthroughParts.count, 2, "Expected exactly 1 onPassthroughFrame implementation")
        let passthroughBody = passthroughParts[1].components(separatedBy: "public func openManagedSocket(").first ?? ""
        XCTAssertFalse(
            passthroughBody.contains("ffiLifecycleLock.withLock"),
            "onPassthroughFrame must NOT hold global ffiLifecycleLock"
        )
        let notifyParts = passthroughBody.components(separatedBy: "bridge.notifyInboundFrame(")
        XCTAssertEqual(notifyParts.count, 3, "Expected exactly 2 notifyInboundFrame call sites (bulk + urgent)")
        for idx in 0..<(notifyParts.count - 1) {
            let preLines = notifyParts[idx].split(separator: "\n", omittingEmptySubsequences: false).suffix(12).joined(separator: "\n")
            XCTAssertTrue(
                preLines.contains("isStaleSocket("),
                "notifyInboundFrame must retain stale-socket check immediately before delivery"
            )
        }
    }

    // MARK: - Fix 5: `trimMemoryForSystemWarning()` Calls `trimVolatileCaches()` + Proactive `phys_footprint` Trim

    func testFix5_TrimMemoryForSystemWarningCallsTrimVolatileCachesAndProactiveFootprintGuardTrims() async throws {
        let (client, _) = makeLiveClient(envID: "env-b15")
        let scoped = "env-b15::thr-mem"
        let pageJSON = #"{"type":"page","threadId":"thr-mem","hasMore":false,"lines":[{"v":1,"seq":1,"at":"2026-12-21T00:00:00Z","type":"user_message","id":"u1","text":"hi"}]}"#
        _ = client.historyPages.mergeLatestPageParsed(scopedThreadID: scoped, pageJSON: pageJSON)
        client.historyPages.recordFoldedTurns(scopedThreadID: scoped, foldedTurns: [["runId": "r1", "fromSeq": 1, "toSeq": 1]])
        client.cacheUploadedAttachmentPreview(environmentID: "env-b15", attachmentID: "att-1", data: Data(repeating: 0xAA, count: 1024))

        XCTAssertNotNil(client.historyPages.cachedParsedPage(scopedThreadID: scoped))
        XCTAssertNotNil(client.historyPages.deferredTurnRange(scopedThreadID: scoped, runID: "r1"))
        XCTAssertNotNil(client.cachedUploadedAttachmentPreview(environmentID: "env-b15", attachmentID: "att-1"))

        let report = client.trimMemoryForSystemWarning()

        XCTAssertNil(client.historyPages.cachedParsedPage(scopedThreadID: scoped), "trimMemoryForSystemWarning must clear ThreadHistoryPageStore via trimVolatileCaches()")
        XCTAssertNil(client.historyPages.deferredTurnRange(scopedThreadID: scoped, runID: "r1"), "trimMemoryForSystemWarning must clear foldedTurns")
        XCTAssertNil(client.cachedUploadedAttachmentPreview(environmentID: "env-b15", attachmentID: "att-1"))
        XCTAssertEqual(report.freedBytes, 512, "trimMemoryForSystemWarning must still invoke bridge.trimMemory()")

        // Proactive phys_footprint reader must report positive bytes on macOS/iOS.
        let currentFootprint = GoatMemoryPressureHandler.currentPhysicalFootprintBytes()
        XCTAssertNotNil(currentFootprint)
        XCTAssertGreaterThan(currentFootprint ?? 0, 0)

        // Proactive guard skips below threshold, trims above threshold, and enforces cooldown.
        final class AtomicInt: @unchecked Sendable {
            private let lock = NSLock()
            private var _v: UInt64
            init(_ v: UInt64) { self._v = v }
            var value: UInt64 {
                get { lock.withLock { _v } }
                set { lock.withLock { _v = newValue } }
            }
        }
        let simulatedFootprint = AtomicInt(200 * 1024 * 1024)
        let trimCount = AtomicInt(0)
        let testQueue = DispatchQueue(label: "Build15.FootprintGuardQueue")
        let trimDone = expectation(description: "proactive trim executed off-MainActor")
        let handler = GoatMemoryPressureHandler(
            imageCache: GoatImageCache(countLimit: 4, totalCostLimit: 1024 * 1024, diskCache: nil),
            botAvatarCache: BotAvatarImageCache(maxEntries: 4),
            sentAttachmentCache: SentAttachmentByteCache(maxMemoryBytes: 64 * 1024, maxMemoryCount: 4, diskDirectory: nil),
            urlCache: URLCache(memoryCapacity: 1024, diskCapacity: 0, directory: nil),
            clearParserCaches: {},
            trimScrollbackCaches: {},
            liveClientTrim: {
                trimCount.value += 1
                return NativeTrimReport(freedBytes: 4_096)
            },
            notificationCenter: nil,
            memoryWarningNotificationName: nil,
            processingQueue: testQueue,
            proactiveFootprintThresholdBytes: 256 * 1024 * 1024,
            proactiveTrimCooldown: .seconds(30),
            footprintProvider: { simulatedFootprint.value },
            onHandled: { _ in trimDone.fulfill() }
        )

        XCTAssertFalse(handler.trimIfFootprintExceedsThreshold(), "Below 256 MB threshold must not trim")
        simulatedFootprint.value = 320 * 1024 * 1024
        XCTAssertTrue(handler.trimIfFootprintExceedsThreshold(), "Above 256 MB threshold must trigger proactive trim")
        await fulfillment(of: [trimDone], timeout: 5.0)
        XCTAssertEqual(trimCount.value, 1)

        // Second immediate check inside 30s cooldown must NOT trigger another trim.
        XCTAssertFalse(handler.trimIfFootprintExceedsThreshold(), "Cooldown must prevent proactive trim storms")
        withExtendedLifetime(handler) {}
    }

    // MARK: - Fix 6: `ThreadHistoryPageStore` Caps & `foldedTurns` Eviction + 24 MB LRU Attachment Preview Cap

    func testFix6_ThreadHistoryPageStoreEvictsFoldedTurnsAndEnforcesTightCaps() {
        let defaultStore = ThreadHistoryPageStore()
        XCTAssertLessThanOrEqual(defaultStore.maxThreadsForTesting, 8, "Default maxThreads must be tightly bounded")
        XCTAssertLessThanOrEqual(defaultStore.maxLinesPerThreadForTesting, 400, "Default maxLinesPerThread must be tightly bounded")

        // Evicting a thread from entries MUST also evict its foldedTurns entry!
        let smallStore = ThreadHistoryPageStore(maxThreads: 2, maxLinesPerThread: 50)
        for i in 1...3 {
            let scoped = "env-1::thr-\(i)"
            let json = #"{"type":"page","threadId":"thr-\#(i)","hasMore":false,"lines":[{"v":1,"seq":1,"at":"2026-12-21T00:00:00Z","type":"user_message","id":"u-\#(i)","text":"m"}]}"#
            smallStore.recordFoldedTurns(scopedThreadID: scoped, foldedTurns: [["runId": "run-\(i)", "fromSeq": 1, "toSeq": 1]])
            _ = smallStore.mergeLatestPageParsed(scopedThreadID: scoped, pageJSON: json)
        }
        XCTAssertNil(smallStore.cachedParsedPage(scopedThreadID: "env-1::thr-1"), "Oldest thread page must be evicted")
        XCTAssertNil(
            smallStore.deferredTurnRange(scopedThreadID: "env-1::thr-1", runID: "run-1"),
            "Evicting a thread from ThreadHistoryPageStore must also evict its foldedTurns"
        )
        XCTAssertNotNil(smallStore.deferredTurnRange(scopedThreadID: "env-1::thr-3", runID: "run-3"))

        // Standalone recordFoldedTurns (without mergeLatestPage) MUST stay bounded via LRU cap!
        let orphanStore = ThreadHistoryPageStore(maxThreads: 4, maxLinesPerThread: 50)
        for i in 1...50 {
            orphanStore.recordFoldedTurns(
                scopedThreadID: "env-1::orphan-\(i)",
                foldedTurns: [["runId": "run-\(i)", "fromSeq": 1, "toSeq": 2]]
            )
        }
        XCTAssertLessThanOrEqual(
            orphanStore.foldedTurnsThreadCountForTesting,
            12,
            "foldedTurnsByScopedThread must never grow unboundedly across 50 threads"
        )
        XCTAssertNil(orphanStore.deferredTurnRange(scopedThreadID: "env-1::orphan-1", runID: "run-1"))
        XCTAssertNotNil(orphanStore.deferredTurnRange(scopedThreadID: "env-1::orphan-50", runID: "run-50"))
    }

    func testFix6_SentAttachmentPreviewCacheEnforces24MBGlobalCapWithTrueLRUEviction() {
        let (client, _) = makeLiveClient(envID: "env-b15")
        XCTAssertEqual(LiveGoatCoreClient.maxCachedAttachmentPreviewTotalBytes, 24 * 1024 * 1024)

        let chunk10MB = Data(repeating: 0x11, count: 10 * 1024 * 1024)
        client.cacheUploadedAttachmentPreview(environmentID: "env-b15", attachmentID: "att-1", data: chunk10MB)
        client.cacheUploadedAttachmentPreview(environmentID: "env-b15", attachmentID: "att-2", data: chunk10MB)
        XCTAssertEqual(client.cachedUploadedAttachmentPreviewTotalBytesForTesting, 20 * 1024 * 1024)

        // Read att-1 to promote it to MRU -> att-2 is now LRU!
        XCTAssertNotNil(client.cachedUploadedAttachmentPreview(environmentID: "env-b15", attachmentID: "att-1"))

        // Insert att-3 (10 MB) -> 30 MB > 24 MB cap -> MUST evict LRU att-2 and retain MRU att-1 + att-3!
        client.cacheUploadedAttachmentPreview(environmentID: "env-b15", attachmentID: "att-3", data: chunk10MB)
        XCTAssertLessThanOrEqual(client.cachedUploadedAttachmentPreviewTotalBytesForTesting, 24 * 1024 * 1024)
        XCTAssertNotNil(client.cachedUploadedAttachmentPreview(environmentID: "env-b15", attachmentID: "att-1"), "MRU att-1 must survive LRU eviction")
        XCTAssertNil(client.cachedUploadedAttachmentPreview(environmentID: "env-b15", attachmentID: "att-2"), "LRU att-2 must be evicted first")
        XCTAssertNotNil(client.cachedUploadedAttachmentPreview(environmentID: "env-b15", attachmentID: "att-3"))

        // Single payload > 24 MB must be rejected without blowing the cap or clearing valid entries.
        let oversized25MB = Data(repeating: 0xFF, count: 25 * 1024 * 1024)
        client.cacheUploadedAttachmentPreview(environmentID: "env-b15", attachmentID: "att-huge", data: oversized25MB)
        XCTAssertNil(client.cachedUploadedAttachmentPreview(environmentID: "env-b15", attachmentID: "att-huge"))
        XCTAssertLessThanOrEqual(client.cachedUploadedAttachmentPreviewTotalBytesForTesting, 24 * 1024 * 1024)
    }
}

private final class MinuteRolloverLifecycleClient: GoatCoreClientProtocol, ThreadListActionsClient, @unchecked Sendable {
    private let underlying: PreviewGoatCoreClient
    private let onLoadLifecycle: @Sendable ([String]) async throws -> ThreadListLifecycleSnapshot

    init(
        underlying: PreviewGoatCoreClient,
        onLoadLifecycle: @escaping @Sendable ([String]) async throws -> ThreadListLifecycleSnapshot
    ) {
        self.underlying = underlying
        self.onLoadLifecycle = onLoadLifecycle
    }

    func loadThreadListLifecycle(threadIDs: [String]) async throws -> ThreadListLifecycleSnapshot { try await onLoadLifecycle(threadIDs) }
    func settleThread(threadID: String) async throws {}
    func unsettleThread(threadID: String) async throws {}
    func snoozeThread(threadID: String, until: Date) async throws {}
    func unsnoozeThread(threadID: String) async throws {}
    func renameThread(threadID: String, title: String) async throws {}
    func deleteThread(threadID: String) async throws {}
    func markThreadUnread(threadID: String) async throws {}
    func markThreadRead(threadID: String, visitedAt: Date?) async throws {}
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
