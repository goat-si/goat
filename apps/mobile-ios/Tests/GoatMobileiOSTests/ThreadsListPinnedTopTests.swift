import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Beta feedback 2026-12-26: Pinned threads sit at the very top of the Threads list, above Priority, matching the web
/// sidebar (apps/web/src/sidebar/ThreadSidebarProjectsView.tsx): every non-snoozed pinned root shows once in Pinned with
/// its status intact, snoozed pinned threads stay in Snoozed, and Pinned keeps the host's pinOrderKey order.
final class ThreadsListPinnedTopTests: XCTestCase {
    private typealias F = ThreadListFixtures
    private static let envID = "env-pinned-top"

    private func layout(
        _ threads: [ThreadSummary],
        _ lifecycle: ThreadListLifecycleSnapshot = ThreadListFixtures.snapshot([:]),
        configure: (inout ThreadListPartitionInput) -> Void = { _ in }
    ) -> ThreadListLayout {
        var input = ThreadListPartitionInput(threads: threads)
        input.lifecycle = lifecycle
        input.now = F.now
        configure(&input)
        return ThreadListPartition.build(input)
    }

    private func ids(_ layout: ThreadListLayout) -> [String] { layout.items.map(\.id) }

    private func row(_ layout: ThreadListLayout, _ id: String) -> ThreadListRowModel? {
        layout.rows.first { $0.id == id }
    }

    // MARK: Placement

    func testPinnedSectionRendersAbovePriority() {
        let threads = [
            F.thread("approval", runState: .needsApproval), F.thread("active"), F.thread("pinned", pinned: true),
            F.thread("running", runState: .running),
        ]
        XCTAssertEqual(ids(layout(threads)), [
            "pinned-header", "row:pinned",
            "priority-header", "row:approval", "row:running",
            "threads-divider", "row:active",
        ])
    }

    func testPinnedPriorityThreadsAppearOnceInPinnedWithTheirStatus() {
        let threads = [
            F.thread("pinApproval", runState: .needsApproval, pinned: true),
            F.thread("pinRunning", runState: .running, pinned: true),
            F.thread("pinUnread", unread: 3, pinned: true),
            F.thread("approval", runState: .needsApproval),
        ]
        let result = layout(threads)
        XCTAssertEqual(ids(result), [
            "pinned-header", "row:pinApproval", "row:pinRunning", "row:pinUnread",
            "priority-header", "row:approval",
        ])
        XCTAssertEqual(result.priorityThreadIDs, ["approval"], "a pinned thread is never listed in Priority as well")
        XCTAssertEqual(ids(result).filter { $0 == "row:pinApproval" }.count, 1)
        XCTAssertEqual(row(result, "pinApproval")?.thread.status, .approval, "the approval badge comes from the thread status")
        XCTAssertEqual(row(result, "pinApproval")?.pinned, true)
        XCTAssertEqual(row(result, "pinApproval")?.variant, .card)
        XCTAssertEqual(row(result, "pinRunning")?.thread.status, .working)
        XCTAssertEqual(row(result, "pinUnread")?.thread.unreadCount, 3, "the unread badge stays on the pinned row")
    }

    func testPinnedRowsKeepLifecycleBadges() {
        let threads = [F.thread("pinInput", pinned: true), F.thread("pinWoke", pinned: true)]
        let result = layout(threads, F.snapshot([
            "pinInput": ThreadListLifecycle(needsInput: true),
            "pinWoke": ThreadListLifecycle(isMarkedUnread: true),
        ]))
        XCTAssertEqual(ids(result), ["pinned-header", "row:pinInput", "row:pinWoke"])
        XCTAssertEqual(row(result, "pinInput")?.lifecycle.needsInput, true)
        XCTAssertEqual(row(result, "pinWoke")?.lifecycle.isMarkedUnread, true)
    }

    func testSnoozedPinnedThreadsStayInSnoozed() {
        let threads = [
            F.thread("pinned", pinned: true),
            F.thread("snoozedPin", pinned: true),
            F.thread("snoozedPinApproval", runState: .needsApproval, pinned: true),
            F.thread("active"),
        ]
        let result = layout(threads, F.snapshot([
            "snoozedPin": ThreadListLifecycle(snoozedUntil: F.now.addingTimeInterval(600)),
            "snoozedPinApproval": ThreadListLifecycle(snoozedUntil: F.now.addingTimeInterval(1200)),
        ])) { $0.preferences = ThreadListShelfPreferences(snoozedShelfExpanded: true) }
        XCTAssertEqual(ids(result), [
            "pinned-header", "row:pinned",
            "threads-divider", "row:active",
            "shelf:Snoozed", "row:snoozedPin", "row:snoozedPinApproval",
        ])
        XCTAssertEqual(row(result, "snoozedPin")?.snoozed, true)
        XCTAssertEqual(row(result, "snoozedPin")?.pinned, false)
    }

    func testSettledPinnedThreadStaysInPinnedLikeTheWebSidebar() {
        let threads = [F.thread("settledPin", pinned: true), F.thread("settled")]
        let result = layout(threads, F.snapshot([
            "settledPin": ThreadListLifecycle(settled: true),
            "settled": ThreadListLifecycle(settled: true),
        ])) { $0.preferences = ThreadListShelfPreferences(settledShelfExpanded: true) }
        XCTAssertEqual(ids(result), ["pinned-header", "row:settledPin", "shelf:Settled", "row:settled"])
        XCTAssertEqual(row(result, "settledPin")?.variant, .card)
    }

    // MARK: Edge cases

    func testOnlyPinnedOnlyPriorityAndEmpty() {
        XCTAssertEqual(ids(layout([F.thread("p1", pinned: true), F.thread("p2", pinned: true)])),
                       ["pinned-header", "row:p1", "row:p2"])
        XCTAssertEqual(ids(layout([F.thread("hot", runState: .running)])), ["priority-header", "row:hot"])
        XCTAssertEqual(ids(layout([F.thread("a"), F.thread("b")])), ["row:a", "row:b"], "no headers without Pinned or Priority")
        XCTAssertEqual(ids(layout([])), [])
    }

    func testPinnedHeaderCountsItsRows() {
        let result = layout([F.thread("p1", pinned: true), F.thread("p2", runState: .running, pinned: true)])
        XCTAssertEqual(result.items.first?.id, "pinned-header")
        guard case .pinnedHeader(let count)? = result.items.first else { return XCTFail("Pinned header first") }
        XCTAssertEqual(count, 2)
    }

    func testSearchStaysFlatWithoutSectionHeaders() {
        let threads = [F.thread("pinned match", pinned: true), F.thread("approval match", runState: .needsApproval)]
        let result = layout(threads) { $0.searchQuery = "match" }
        XCTAssertFalse(ids(result).contains("pinned-header"))
        XCTAssertFalse(ids(result).contains("priority-header"))
        XCTAssertEqual(Set(result.rows.map(\.id)), ["pinned match", "approval match"])
    }

    func testProjectScopeKeepsPinnedOnTopAndIdleOtherProjectsOut() {
        let threads = [
            F.thread("pinHere", project: "goat", pinned: true),
            F.thread("pinThere", project: "other", pinned: true),
            F.thread("pinThereApproval", project: "other", runState: .needsApproval, pinned: true),
            F.thread("hot", project: "goat", runState: .running),
        ]
        let key = threads[0].projectKey
        let result = layout(threads) { $0.projectName = key }
        XCTAssertEqual(ids(result), [
            "pinned-header", "row:pinHere", "row:pinThereApproval",
            "priority-header", "row:hot",
        ], "an idle pinned thread of another project stays out; active work of any project stays listed")
    }

    // MARK: Order

    func testPinnedKeepsTheListedPinOrderWhateverTheirStatus() {
        let threads = [
            F.thread("p1", pinned: true),
            F.thread("p2", runState: .needsApproval, pinned: true),
            F.thread("p3", unread: 1, pinned: true),
            F.thread("p4", runState: .running, pinned: true),
        ]
        let result = layout(threads)
        XCTAssertEqual(ids(result), ["pinned-header", "row:p1", "row:p2", "row:p3", "row:p4"])
        XCTAssertEqual(result.rows.map(\.canMoveUp), [false, true, true, true])
        XCTAssertEqual(result.rows.map(\.canMoveDown), [true, true, true, false])
    }

    private func cardFrames(_ cards: [[String: Any]]) -> LiveGoatCoreClientFrames {
        let frames = LiveGoatCoreClientFrames()
        feed(cards, into: frames)
        return frames
    }

    private func feed(_ cards: [[String: Any]], into frames: LiveGoatCoreClientFrames) {
        for card in cards {
            frames.handleInboundFrame(
                environmentID: Self.envID,
                socketID: "sock-1",
                rawJSON: LiveGoatCoreClientProjections.encodeJSON(["type": "card_changed", "card": card]),
                machineNameLookup: { _ in "Mac" }
            )
        }
    }

    /// Pinned threads keyed "b" (asking for approval) and "a" (idle), one without a key and the newest activity, and
    /// ordinary threads around them.
    private static let pinOrderCards: [[String: Any]] = [
        [
            "id": "thr-unkeyed", "title": "Unkeyed pin", "status": "idle", "unread": true,
            "pinnedAt": "2026-12-03T00:00:00Z",
            "createdAt": "2026-12-03T00:00:00Z", "latestUserMessageAt": "2026-12-25T12:00:00Z",
            "updatedAt": "2026-12-25T12:00:00Z",
        ],
        [
            "id": "thr-b", "title": "Pin b", "status": "needs_you", "needsYou": ["kind": "approval"], "openAsks": 1,
            "pinnedAt": "2026-12-02T00:00:00Z", "pinOrderKey": "b",
            "createdAt": "2026-12-02T00:00:00Z", "latestUserMessageAt": "2026-12-25T11:00:00Z",
            "updatedAt": "2026-12-25T11:00:00Z",
        ],
        [
            "id": "thr-running", "title": "Running", "status": "running", "activeRunId": "run-1",
            "createdAt": "2026-12-20T00:00:00Z", "latestUserMessageAt": "2026-12-25T10:00:00Z",
            "updatedAt": "2026-12-25T10:00:00Z",
        ],
        [
            "id": "thr-a", "title": "Pin a", "status": "idle",
            "pinnedAt": "2026-12-01T00:00:00Z", "pinOrderKey": "a",
            "createdAt": "2026-12-01T00:00:00Z", "latestUserMessageAt": "2026-12-01T00:00:00Z",
            "updatedAt": "2026-12-01T00:00:00Z",
        ],
        [
            "id": "thr-idle", "title": "Idle", "status": "idle",
            "createdAt": "2026-12-10T00:00:00Z", "latestUserMessageAt": "2026-12-10T00:00:00Z",
            "updatedAt": "2026-12-10T00:00:00Z",
        ],
    ]

    func testPinnedFollowsHostPinOrderKeyWithUnkeyedLast() {
        let frames = cardFrames(Self.pinOrderCards)
        let live = frames.liveThreads()
        var lifecycles: [String: ThreadListLifecycle] = [:]
        let now = Date()
        for thread in live {
            lifecycles[thread.id] = frames.threadList.buildThreadListLifecycle(
                forScopedID: thread.id, hasLocalOutboxSend: false, isConnected: true, now: now
            )
        }
        var input = ThreadListPartitionInput(threads: live)
        input.lifecycle = ThreadListLifecycleSnapshot(
            lifecycles: lifecycles, capabilities: [Self.envID: [.settlement, .snooze, .pinning, .pinReorder]], calls: [.markRead]
        )
        input.now = now
        let result = ThreadListPartition.build(input)
        let raw = result.items.map { item -> String in
            if case .row(let row) = item { return HostScopedThreadID.rawThreadID(from: row.id) }
            return item.id
        }
        XCTAssertEqual(raw, [
            "pinned-header", "thr-a", "thr-b", "thr-unkeyed",
            "priority-header", "thr-running",
            "threads-divider", "thr-idle",
        ])
    }

    func testBrowsePageListsPinnedFirstInPinOrderKeyOrder() async throws {
        let client = try makeLiveClient()
        feed(Self.pinOrderCards, into: client.frames)
        let page = try await client.searchThreads(query: ThreadSearchQuery(limit: 50, rootOnly: true))
        let raw = page.items.map { HostScopedThreadID.rawThreadID(from: $0.id) }
        XCTAssertEqual(Array(raw.prefix(3)), ["thr-a", "thr-b", "thr-unkeyed"],
                       "the host page keeps pinned threads together in pinOrderKey order (got \(raw))")
        XCTAssertEqual(Set(raw), ["thr-a", "thr-b", "thr-unkeyed", "thr-running", "thr-idle"])
    }

    // MARK: Rendered list

    func testDisplayItemsPutPinnedAbovePriorityAndUnsentUnderThreads() {
        let threads = [F.thread("pin", pinned: true), F.thread("hot", runState: .running), F.thread("active")]
        let draft = NewTaskPendingDraft(draftId: "d", environmentId: "mac-studio", projectId: "p1", title: "Draft",
                                        branch: nil, updatedAt: Date(timeIntervalSince1970: 1))
        let shown = ThreadsListDisplayItems.build(items: layout(threads).items, pending: [draft]).map(\.id)
        XCTAssertEqual(shown, [
            "pinned-header", "row:pin",
            "priority-header", "row:hot",
            "threads-divider", "unsent-header", "pending:\(draft.id)", "row:active",
        ])

        let noPriority = ThreadsListDisplayItems.build(
            items: layout([F.thread("pin", pinned: true), F.thread("active")]).items, pending: [draft]
        ).map(\.id)
        XCTAssertEqual(noPriority, [
            "pinned-header", "row:pin", "threads-divider", "unsent-header", "pending:\(draft.id)", "row:active",
        ])

        let pinnedOnly = ThreadsListDisplayItems.build(items: layout([F.thread("pin", pinned: true)]).items, pending: []).map(\.id)
        XCTAssertEqual(pinnedOnly, ["pinned-header", "row:pin"])
    }

    func testPendingInsertionGoesUnderThePinnedSection() {
        let items = layout([F.thread("pin", pinned: true)]).items
        let placed = ThreadsTabView.pendingInsertion(in: items, hasPending: true)
        XCTAssertEqual(placed.index, items.count, "Unsent rows go after Pinned")
        XCTAssertTrue(placed.addsThreadsLabel)
    }

    // MARK: Client

    private func makeLiveClient() throws -> LiveGoatCoreClient {
        let bridge = FakeNativeClientBridge()
        let keychain = InMemoryKeychainForRealHub()
        let identity = GoatAppIdentity(
            bundleIdentifier: "si.goat.mobile.tests.pinnedtop",
            displayName: "GOAT Pinned Top Tests",
            urlScheme: "goat2",
            keychainAccessGroup: "group.si.goat.tests.pinnedtop",
            appGroupIdentifier: "group.si.goat.tests.pinnedtop",
            penChannel: .dev
        )
        let store = NativePairedMachineStore(backend: keychain, accessGroup: identity.keychainAccessGroup)
        let client = LiveGoatCoreClient(
            bridge: bridge,
            identity: identity,
            machineStore: store,
            enableNetworkMonitor: false,
            hotShellStore: NativeHotShellSnapshotStore(fileURL: nil)
        )
        client.botHydrationGraceNanoseconds = 5_000_000
        return client
    }
}
