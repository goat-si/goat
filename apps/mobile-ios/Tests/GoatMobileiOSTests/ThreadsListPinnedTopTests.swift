import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Beta feedback 2026-12-26: Pinned threads sit at the very top of the Threads list, above Priority, matching the web
/// sidebar (apps/web/src/sidebar/ThreadSidebarProjectsView.tsx). The rule itself is tested in Rust (partition_list_rules_tests.rs).
final class ThreadsListPinnedTopTests: XCTestCase {
    private typealias F = ThreadListFixtures
    static let envID = "env-pinned-top"

    private func layout(
        _ threads: [ThreadSummary],
        _ lifecycle: ThreadListLifecycleSnapshot = ThreadListFixtures.snapshot(["active": F.kept])
    ) -> ThreadListLayout {
        var input = ThreadListPartitionInput(threads: threads)
        input.lifecycle = lifecycle
        input.now = F.now
        return ThreadListPartition.build(input)
    }

    // MARK: From the host's cards

    private func cardFrames(_ cards: [[String: Any]]) -> LiveGoatCoreClientFrames {
        let frames = LiveGoatCoreClientFrames()
        Self.feed(cards, into: frames)
        return frames
    }

    static func feed(_ cards: [[String: Any]], into frames: LiveGoatCoreClientFrames) {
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
    static var pinOrderCards: [[String: Any]] { [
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
            "settledOverride": "active", "id": "thr-idle", "title": "Idle", "status": "idle",
            "createdAt": "2026-12-10T00:00:00Z", "latestUserMessageAt": "2026-12-10T00:00:00Z",
            "updatedAt": "2026-12-10T00:00:00Z",
        ],
    ] }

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
            lifecycles: lifecycles, capabilities: [Self.envID: [.settlement, .snooze, .pinning, .pinReorder]], calls: [.markRead],
            pinOrderKeys: frames.allPinOrderKeysByScopedID()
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

    @MainActor
    func testPendingInsertionGoesUnderThePinnedSection() {
        let items = layout([F.thread("pin", pinned: true)]).items
        let placed = ThreadsTabView.pendingInsertion(in: items, hasPending: true)
        XCTAssertEqual(placed.index, items.count, "Unsent rows go after Pinned")
        XCTAssertTrue(placed.addsThreadsLabel)
    }
}
