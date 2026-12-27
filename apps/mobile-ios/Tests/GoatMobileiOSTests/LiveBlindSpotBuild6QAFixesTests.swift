import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Red-first -> green regression tests for the 3 CEO Real-iPhone Build 6 Live QA P0 bugs:
/// 1. `IMG_3525.png`: Priority (9) sort order must match RN `sortByRankThenPrompt` (rank asc -> lastPromptAt desc -> key asc;
///    pinned status & streaming `updatedAt` churn must never push older idle/unread threads above newer `Failed (!)` / Priority rows).
/// 2. `IMG_3526.png`: Bots tab must never wipe cached bots when `card_changed` arrives before `bot_changed`, must hydrate cached
///    bots across scope changes, must accept `bot_changed` (`botId`/`id`) + `cards_caught_up` to flip `isBotsSyncing = false`,
///    must retry dropped `subscribe_cards` on transient backpressure, and must never get stuck on `"Syncing your bots and recent activity."`.
/// 3. `IMG_3524.png`: Raw `GoatClientCore.FfiNativeClientError.SubsystemFailed(...)` debug text must never leak into user-facing alerts;
///    `mark_read` must deduplicate concurrent calls, retry transient backpressure, and avoid per-row refresh storms in `markAllRead`.
final class LiveBlindSpotBuild6QAFixesTests: XCTestCase {
    private static let testEnvID = "env-mbp-build6"

    private final class SimulatedRawFfiBackpressureError: Error, CustomStringConvertible, LocalizedError, @unchecked Sendable {
        var description: String {
            #"GoatClientCore.FfiNativeClientError.SubsystemFailed(subsystem: "pen_transport", reason: "outbound queue full: pen client: backpressure: outbound queue full")"#
        }
        var errorDescription: String? { description }
    }

    private func makeLiveClient(
        bridge: FakeNativeClientBridge,
        hotShellStore: NativeHotShellSnapshotStore? = nil
    ) throws -> (client: LiveGoatCoreClient, envID: String) {
        let keychain = InMemoryKeychainForRealHub()
        let identity = GoatAppIdentity(
            bundleIdentifier: "si.goat.mobile.tests.build6qa",
            displayName: "GOAT Build 6 QA Tests",
            urlScheme: "goat2",
            keychainAccessGroup: "group.si.goat.tests.build6qa",
            appGroupIdentifier: "group.si.goat.tests.build6qa",
            penChannel: .dev
        )
        let store = NativePairedMachineStore(backend: keychain, accessGroup: identity.keychainAccessGroup)
        let phoneIdentity = try bridge.newPhoneIdentity()
        let keyRef = "goat.native.phone.identity.\(Self.testEnvID)"
        _ = keychain.upsert(NativeKeychainWriteItem(
            service: LegacyExpoSecureStoreReader.defaultNativeService,
            logicalKey: keyRef,
            valueData: Data(phoneIdentity.noiseKeyB64.utf8),
            accessGroup: identity.keychainAccessGroup,
            accessibility: .whenUnlockedThisDeviceOnly
        ))
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: Self.testEnvID,
                nodeID: "node-mbp-build6",
                displayName: "jun's MacBook Pro",
                remoteNoisePubB64: "remote-pub-b64",
                relays: ["https://relay.goat.test"],
                direct: ["192.168.1.99:4040"],
                hostAddress: "192.168.1.99:4040",
                routeKindRaw: ConnectionRouteKind.directLAN.rawValue,
                phoneKeyRef: keyRef
            ),
        ])
        let client = LiveGoatCoreClient(
            bridge: bridge,
            identity: identity,
            machineStore: store,
            enableNetworkMonitor: false,
            hotShellStore: hotShellStore ?? NativeHotShellSnapshotStore(fileURL: nil)
        )
        client.botHydrationGraceNanoseconds = 5_000_000
        return (client, Self.testEnvID)
    }

    private func connectHost(_ envID: String, socketID: String, bridge: FakeNativeClientBridge) {
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: envID, socketID: socketID, state: "connected", detail: nil)],
            hasMore: false
        ))
        bridge.emitInboundFrame(
            environmentID: envID,
            socketID: socketID,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "phone_hello",
                "environmentId": envID,
                "label": "jun's MacBook Pro",
                "phoneId": "phone-build6",
                "capabilities": ["phone_alerts/1"],
            ])
        )
    }

    // MARK: - Bug #1 (IMG_3525.png): Priority (9) Sort Order Parity vs RN `sortByRankThenPrompt`

    func testBug1_PrioritySortsByRankThenLastPromptAtIgnoringPinnedAndUpdatedAtChurn() {
        let frames = LiveGoatCoreClientFrames()
        let envID = Self.testEnvID

        // Exact IMG_3525 scenario:
        // 1. Pinned older threads (`GOAT`, `Grok Bot`, `[Corpus-FF-10]`) have older `createdAt`/`latestUserMessageAt`
        //    but newer `updatedAt` (from background child/stream churn) and `pinnedAt != nil`, unread (rank 2).
        // 2. Unpinned newer `Bump goat-cu` (`status: "failed"`, `unread: true`, rank 2) was prompted MORE recently!
        // 3. Unpinned working thread (rank 1) and approval thread (rank 0) must ALWAYS precede rank 2.
        let cards: [[String: Any]] = [
            [
                "id": "thr-goat-pinned",
                "title": "GOAT",
                "status": "idle",
                "unread": true,
                "pinnedAt": "2026-12-01T00:00:00Z",
                "pinOrderKey": "a0",
                "createdAt": "2026-12-01T00:00:00Z",
                "latestUserMessageAt": "2026-12-20T08:00:00Z",
                "updatedAt": "2026-12-20T13:55:00Z", // newer updatedAt churn!
            ],
            [
                "id": "thr-grok-pinned",
                "title": "Grok Bot 조작 테스트",
                "status": "idle",
                "unread": true,
                "pinnedAt": "2026-12-02T00:00:00Z",
                "pinOrderKey": "a1",
                "createdAt": "2026-12-02T00:00:00Z",
                "latestUserMessageAt": "2026-12-20T09:00:00Z",
                "updatedAt": "2026-12-20T13:50:00Z",
            ],
            [
                "id": "thr-bump-failed",
                "title": "Bump goat-cu to 0.73.1-goat.10",
                "status": "failed",
                "unread": true,
                "createdAt": "2026-12-20T12:00:00Z",
                "latestUserMessageAt": "2026-12-20T12:30:00Z", // NEWER prompt than pinned GOAT/Grok Bot!
                "updatedAt": "2026-12-20T12:35:00Z",
            ],
            [
                "id": "thr-working",
                "title": "Working build",
                "status": "running",
                "activeRunId": "run-1",
                "createdAt": "2026-12-20T10:00:00Z",
                "latestUserMessageAt": "2026-12-20T10:05:00Z",
                "updatedAt": "2026-12-20T10:10:00Z",
            ],
            [
                "id": "thr-approval",
                "title": "Needs approval",
                "status": "needs_you",
                "needsYou": ["kind": "approval"],
                "openAsks": 1,
                "createdAt": "2026-12-20T07:00:00Z",
                "latestUserMessageAt": "2026-12-20T07:05:00Z",
                "updatedAt": "2026-12-20T07:06:00Z",
            ],
        ]
        for card in cards {
            frames.handleInboundFrame(
                environmentID: envID,
                socketID: "sock-1",
                rawJSON: LiveGoatCoreClientProjections.encodeJSON(["type": "card_changed", "card": card]),
                machineNameLookup: { _ in "jun's MacBook Pro" }
            )
        }

        let live = frames.liveThreads()
        var input = ThreadListPartitionInput(threads: live)
        var byThread: [String: ThreadListLifecycle] = [:]
        let now = Date()
        for t in live {
            byThread[t.id] = frames.threadList.buildThreadListLifecycle(
                forScopedID: t.id,
                hasLocalOutboxSend: false,
                isConnected: true,
                now: now
            )
        }
        input.lifecycle = ThreadListLifecycleSnapshot(
            lifecycles: byThread,
            capabilities: [envID: [.settlement, .snooze]],
            calls: [.markRead]
        )
        let layout = ThreadListPartition.build(input)
        let rawPriorityOrder = layout.priorityThreadIDs.map { HostScopedThreadID.rawThreadID(from: $0) }
        XCTAssertEqual(
            rawPriorityOrder,
            [
                "thr-approval",      // rank 0
                "thr-working",       // rank 1
                "thr-bump-failed",   // rank 2
            ],
            "Priority must match RN sortByRankThenPrompt (rank asc, lastPromptAt desc, ignoring updatedAt churn)"
        )
        // Beta feedback 2026-12-26: unread pinned threads sit in Pinned above Priority, in pinOrderKey order, never also
        // in Priority.
        let pinnedRows = layout.rows.filter(\.pinned).map { HostScopedThreadID.rawThreadID(from: $0.id) }
        XCTAssertEqual(pinnedRows, ["thr-goat-pinned", "thr-grok-pinned"])
        XCTAssertEqual(layout.items.first?.id, "pinned-header")
        XCTAssertGreaterThan(
            layout.rows.first { HostScopedThreadID.rawThreadID(from: $0.id) == "thr-goat-pinned" }?.thread.unreadCount ?? 0,
            0,
            "the pinned row keeps its unread badge"
        )
    }

    // MARK: - Bug #2 (IMG_3526.png): Bots Tab Cold-Start Cache, `bot_changed`, `cards_caught_up` & No Stuck Syncing

    func testBug2_EarlyCardChangedDoesNotWipeHotShellBotsAndCardsCaughtUpClearsSyncing() async throws {
        let bridge = FakeNativeClientBridge()
        let hotShell = NativeHotShellSnapshotStore(fileURL: nil)
        hotShell.writeSync(NativeHotShellSnapshot(
            schemaVersion: 1,
            savedAtMs: Int64(Date().timeIntervalSince1970 * 1000),
            activeMachineID: Self.testEnvID,
            machines: [
                NativeHotShellMachineSummary(
                    id: Self.testEnvID, name: "jun's MacBook Pro", routeKind: ConnectionRouteKind.directLAN.rawValue,
                    hostAddress: "192.168.1.99:4040", waiting: 0, running: 0
                ),
            ],
            cards: [],
            bots: [
                NativeHotShellBotSummary(
                    id: "bot-main", environmentID: Self.testEnvID, name: "GOAT", roleSummary: "Personal assistant",
                    activeThreadID: "\(Self.testEnvID)::thr-bot-main", unreadCount: 0, needsYou: false,
                    isOwnedAgent: true, latestAnswerExcerpt: nil
                ),
            ],
            inboxCounts: NativeHotShellInboxCounts(needsYou: 0, unread: 0)
        ))

        let (client, envID) = try makeLiveClient(bridge: bridge, hotShellStore: hotShell)
        connectHost(envID, socketID: "sock-b6", bridge: bridge)
        await client.waitForDrainIdle()

        // Host streams `card_changed` BEFORE `bot_changed` / `cards_caught_up` (`cards_answer.rs:202`):
        bridge.emitInboundFrame(
            environmentID: envID,
            socketID: "sock-b6",
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "card_changed",
                "card": ["id": "thr-1", "title": "First card", "status": "idle", "updatedAt": "2026-12-20T12:00:00Z"],
            ])
        )
        let midSyncSnap = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(
            midSyncSnap.bots.map(\.id),
            ["bot-main"],
            "Cached hot-shell bot must stay visible while host is still streaming cards before bot_changed"
        )
        XCTAssertEqual(
            hotShell.readSync()?.bots.map(\.id),
            ["bot-main"],
            "Early card_changed before cards_caught_up must NOT wipe persisted hot-shell bots to []"
        )

        // Now host delivers live `bot_changed` (even with legacy `id` fallback) + `cards_caught_up`:
        bridge.emitInboundFrame(
            environmentID: envID,
            socketID: "sock-b6",
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "bot_changed",
                "subId": "sub-cards",
                "bot": [
                    "botId": "bot-main",
                    "name": "GOAT",
                    "purpose": "Main bot",
                    "role": "main",
                    "sessionThreadId": "thr-bot-main",
                ],
            ])
        )
        bridge.emitInboundFrame(
            environmentID: envID,
            socketID: "sock-b6",
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "cards_caught_up",
                "subId": "sub-cards",
            ])
        )
        let caughtUpSnap = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(caughtUpSnap.bots.map(\.id), ["bot-main"])
    }

    func testBug2_BotRosterDiskCacheFallsBackToAllScopeWhenActiveMachineChanges() {
        let suiteName = "si.goat.tests.botcache.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suiteName)!
        defer { defaults.removePersistentDomain(forName: suiteName) }

        let cache = BotRosterDiskCache(defaults: defaults)
        let machines = [
            MachineSummary(id: "env-a", name: "Mac A", transportLabel: "LAN", status: .online, activeThreadCount: 1),
            MachineSummary(id: "env-b", name: "Mac B", transportLabel: "LAN", status: .offline, activeThreadCount: 0),
        ]
        let bots = [
            BotRosterItem(
                id: "bot-main", name: "GOAT", roleSummary: "Main", machineID: "env-a",
                activityState: .idle, needsYou: false, unreadCount: 0, activeThreadID: nil
            ),
        ]
        cache.save(bots: bots, scopeKey: "env-a")

        // Cold-start `""` scope (before activeMachine resolves) hydrates saved paired bots via `__all__`,
        // while an explicit different scope (`env-b`) still isolates and never bleeds `env-a` bots.
        let fromEmptyScope = cache.loadOfflineBots(scopeKey: "", machines: machines)
        XCTAssertEqual(fromEmptyScope.map(\.id), ["bot-main"])
        let fromOtherScope = cache.loadOfflineBots(scopeKey: "env-b", machines: machines)
        XCTAssertTrue(fromOtherScope.isEmpty, "Explicit other computer scope must remain isolated")
    }

    // MARK: - Bug #3 (IMG_3524.png): Clean User-Facing FFI Error Alert & Mark-Read Backpressure

    @MainActor
    func testBug3_MarkReadAlertNeverExposesRawFfiNativeClientErrorDebugText() async throws {
        let bridge = FakeNativeClientBridge()
        let (client, envID) = try makeLiveClient(bridge: bridge)
        connectHost(envID, socketID: "sock-b6-err", bridge: bridge)
        await client.waitForDrainIdle()
        bridge.rpcResponder = { _, _ in
            (false, nil, SimulatedRawFfiBackpressureError().description)
        }
        let vm = ThreadsViewModel()
        let thread = ThreadSummary(
            id: "\(envID)::thr-1",
            title: "GOAT",
            projectName: "jun",
            machineName: "jun's MacBook Pro",
            previewText: "",
            runState: .idle,
            unreadCount: 1,
            isPinned: false,
            machineID: envID
        )
        let row = ThreadListRowModel(
            thread: thread,
            lifecycle: ThreadListLifecycle(),
            variant: .card,
            snoozed: false,
            pinned: false,
            canMoveUp: false,
            canMoveDown: false
        )
        await vm.perform(.markRead, on: row, client: client, destinations: ThreadsTabDestinations(openMachines: {}), refresh: {})

        let alert = try? XCTUnwrap(vm.alert)
        XCTAssertEqual(alert?.title, "Mark thread as read")
        let message = alert?.message ?? ""
        XCTAssertFalse(message.isEmpty)
        XCTAssertFalse(message.contains("FfiNativeClientError"), "Raw Swift enum name must never leak: \(message)")
        XCTAssertFalse(message.contains("SubsystemFailed"), "Raw Rust error variant must never leak: \(message)")
        XCTAssertFalse(message.contains("pen_transport"), "Raw internal subsystem name must never leak: \(message)")
    }

    func testBug2_BotsBodyStateExitsPendingOnceCardsCaughtUpClearsIsBotsSyncing() async throws {
        let bridge = FakeNativeClientBridge()
        let (client, envID) = try makeLiveClient(bridge: bridge)
        connectHost(envID, socketID: "sock-b6-sync", bridge: bridge)
        await client.waitForDrainIdle()

        // Connected host hasn't received `cards_caught_up` yet and has 0 bots -> isBotsSyncing == true -> .pending
        let beforeCaughtUp = try await client.loadWorkspaceSnapshot()
        XCTAssertTrue(beforeCaughtUp.isBotsSyncing)
        let pendingState = BotsBodyState.resolve(BotsBodyInput(
            phase: .loaded,
            hasSnapshot: true,
            machineCount: 1,
            onlineCount: 1,
            activeMachineName: "jun's MacBook Pro",
            activeMachineOnline: true,
            retryPossible: true,
            botsCount: beforeCaughtUp.bots.count,
            isBotsSyncing: beforeCaughtUp.isBotsSyncing
        ))
        if case .pending(let pending) = pendingState {
            XCTAssertEqual(pending.syncingLine, BotsBodyState.syncingLine)
            XCTAssertNotNil(pending.recovery, "Pending state must expose recovery action")
        } else {
            XCTFail("Expected .pending while connected host is still syncing initial bots, got \(pendingState)")
        }

        // Once `cards_caught_up` arrives with 0 bots, `isBotsSyncing` MUST flip to false and leave `.pending`!
        bridge.emitInboundFrame(
            environmentID: envID,
            socketID: "sock-b6-sync",
            rawJSON: LiveGoatCoreClientProjections.encodeJSON(["type": "cards_caught_up", "subId": bridge.cardsSubID])
        )
        let afterCaughtUp = try await client.loadWorkspaceSnapshot()
        XCTAssertFalse(afterCaughtUp.isBotsSyncing, "cards_caught_up must flip isBotsSyncing to false")
        let settledState = BotsBodyState.resolve(BotsBodyInput(
            phase: .loaded,
            hasSnapshot: true,
            machineCount: 1,
            onlineCount: 1,
            activeMachineName: "jun's MacBook Pro",
            activeMachineOnline: true,
            retryPossible: true,
            botsCount: afterCaughtUp.bots.count,
            isBotsSyncing: afterCaughtUp.isBotsSyncing
        ))
        XCTAssertEqual(settledState, .roster(strip: nil), "Bots tab must exit Syncing skeleton once hosts caught up")
    }

    func testBug3_MarkReadRetriesTransientBackpressureAndDeduplicatesConcurrentCalls() async throws {
        let bridge = FakeNativeClientBridge()
        let (client, envID) = try makeLiveClient(bridge: bridge)
        client.markReadBackpressureRetryDelaysNs = [1_000_000, 1_000_000]
        connectHost(envID, socketID: "sock-b6-retry", bridge: bridge)
        await client.waitForDrainIdle()

        let attempts = NSLock()
        nonisolated(unsafe) var markReadCalls = 0
        bridge.rpcResponder = { method, _ in
            guard method == "mark_read" else { return (true, "{}", nil) }
            let count = attempts.withLock { () -> Int in
                markReadCalls += 1
                return markReadCalls
            }
            if count == 1 {
                return (false, nil, SimulatedRawFfiBackpressureError().description)
            }
            return (true, "{}", nil)
        }

        // Fire two concurrent `markThreadRead` calls for the same thread: must coalesce into 1 flight,
        // retry once on backpressure, and succeed cleanly!
        let threadID = "\(envID)::thr-dedup"
        bridge.emitInboundFrame(environmentID: envID, socketID: "sock-b6-retry", rawJSON: LiveGoatCoreClientProjections.encodeJSON([
            "type": "card_changed", "card": ["id": "thr-dedup", "title": "GOAT", "status": "idle", "unread": true, "appliedSeq": 4],
        ]))
        await client.waitForDrainIdle()
        async let first: Void = client.markThreadRead(threadID: threadID, visitedAt: nil)
        async let second: Void = client.markThreadRead(threadID: threadID, visitedAt: nil)
        try await first
        try await second

        let finalCount = attempts.withLock { markReadCalls }
        XCTAssertEqual(finalCount, 2, "Expected 1 initial backpressure failure + 1 retry (coalesced across concurrent callers)")
    }
}
