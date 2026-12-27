import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class WaveArchIOSThreadsSlimTests: XCTestCase {

    // MARK: - 1. FleetProjectorHandle Bridge (`fleet_ffi.rs`)

    func testFleetProjectorBridgeSuppressesRedundantDeltasAndFiltersDirtyMachines() {
        let projector = RustFleetProjectorBridge()

        let summary = """
        {"type":"fleet_summary","subId":"sub-1","alertCount":0,"machines":[
          {"machine":{"nodeId":"mac-a","name":"Mac A"},"state":"online","running":1,"waiting":0,"threads":5,"agents":1,"lastSeenAt":1000},
          {"machine":{"nodeId":"mac-b","name":"Mac B"},"state":"online","running":0,"waiting":0,"threads":2,"agents":0,"lastSeenAt":1000}
        ]}
        """
        let summaryOutcome = projector.applyFrameJSON(summary)
        XCTAssertTrue(summaryOutcome.handled)
        XCTAssertFalse(summaryOutcome.suppressed)
        XCTAssertEqual(summaryOutcome.totalMachines, 2)

        // Identical machine state with only `lastSeenAt` heartbeat bump MUST be suppressed.
        let heartbeatOnlyDelta = """
        {"type":"fleet_delta","subId":"sub-1","alertCount":0,"updated":[
          {"machine":{"nodeId":"mac-a","name":"Mac A"},"state":"online","running":1,"waiting":0,"threads":5,"agents":1,"lastSeenAt":2000}
        ],"removed":[]}
        """
        let suppressedOutcome = projector.applyFrameJSON(heartbeatOnlyDelta)
        XCTAssertTrue(suppressedOutcome.handled)
        XCTAssertTrue(suppressedOutcome.suppressed)
        XCTAssertEqual(suppressedOutcome.changedCount, 0)

        // Alert-count-only delta MUST NOT be suppressed (`P2-3`).
        let alertOnlyDelta = """
        {"type":"fleet_delta","subId":"sub-1","alertCount":2,"updated":[],"removed":[]}
        """
        let alertOutcome = projector.applyFrameJSON(alertOnlyDelta)
        XCTAssertTrue(alertOutcome.handled)
        XCTAssertFalse(alertOutcome.suppressed)

        // Mixed delta: mac-a unchanged, mac-b changed -> filtered JSON keeps only mac-b.
        let mixedDelta = """
        {"type":"fleet_delta","subId":"sub-1","alertCount":2,"updated":[
          {"machine":{"nodeId":"mac-a","name":"Mac A"},"state":"online","running":1,"waiting":0,"threads":5,"agents":1,"lastSeenAt":3000},
          {"machine":{"nodeId":"mac-b","name":"Mac B"},"state":"online","running":2,"waiting":0,"threads":3,"agents":1,"lastSeenAt":3000}
        ],"removed":[]}
        """
        let mixedOutcome = projector.applyFrameJSON(mixedDelta)
        XCTAssertTrue(mixedOutcome.handled)
        XCTAssertFalse(mixedOutcome.suppressed)
        XCTAssertEqual(mixedOutcome.changedCount, 1)
        if let filteredJSON = mixedOutcome.filteredJSON,
           let root = LiveGoatCoreClientProjections.parseJSONObject(filteredJSON),
           let updated = root["updated"] as? [[String: Any]] {
            XCTAssertEqual(updated.count, 1)
            XCTAssertEqual((updated.first?["machine"] as? [String: Any])?["nodeId"] as? String, "mac-b")
        } else {
            XCTFail("Expected filteredJSON containing only changed machine mac-b")
        }

        // Changing `subId` resets summary tracking so identical machine is not suppressed (`P2-3`).
        let newSubDelta = """
        {"type":"fleet_delta","subId":"sub-2","alertCount":2,"updated":[
          {"machine":{"nodeId":"mac-a","name":"Mac A"},"state":"online","running":1,"waiting":0,"threads":5,"agents":1,"lastSeenAt":4000}
        ],"removed":[]}
        """
        let newSubOutcome = projector.applyFrameJSON(newSubDelta)
        XCTAssertTrue(newSubOutcome.handled)
        XCTAssertFalse(newSubOutcome.suppressed)

        let stats = projector.stats()
        XCTAssertEqual(stats.framesIn, 5)
        XCTAssertEqual(stats.framesSuppressed, 1)

        // Malformed JSON fails closed by resetting tracked state (`fleet_ffi.rs:214-218`).
        let invalidOutcome = projector.applyFrameJSON("{bad json")
        XCTAssertFalse(invalidOutcome.handled)
        XCTAssertEqual(projector.stats().machinesTracked, 0)
    }

    func testFleetProjectorBridgePassesThroughNonFleetFramesUnhandled() {
        let projector = RustFleetProjectorBridge()
        let outcome = projector.applyFrameJSON(#"{"type":"thread_event","threadId":"thr-1"}"#)
        XCTAssertFalse(outcome.handled)
        XCTAssertFalse(outcome.suppressed)
        XCTAssertNil(outcome.filteredJSON)
    }

    // MARK: - 2. BoardProjectorHandle Bridge (`board_ffi.rs`)

    func testBoardProjectorBridgeResetApplyUpdateMarkReadAndRemoveScope() throws {
        let bridge = RustThreadBoardProjectorBridge()
        let scope = ThreadBoardProjectorScope(
            accountGeneration: 1,
            environmentID: "env-1",
            machineID: "env-1",
            boardID: "brd_thr_1",
            epoch: "ep-1"
        )

        // Wire-exact `BoardSnapshotJson` matching `goat2_contracts::board` (`P1-2`, `P1-5`).
        let snapshotJSON = """
        {
          "read": {
            "boardId": "brd_thr_1",
            "epoch": "ep-1",
            "highWater": 2,
            "retainedFromSeq": 1,
            "nextAfterSeq": 2,
            "more": false,
            "events": [
              {
                "boardId": "brd_thr_1",
                "epoch": "ep-1",
                "seq": 1,
                "eventId": "ev_1",
                "author": {"kind": "member", "memberId": "bmb_1"},
                "kind": "progress",
                "text": "Started build",
                "to": [],
                "broadcast": true,
                "rootEventId": "ev_1",
                "hop": 0,
                "membershipGeneration": 1,
                "urgent": false,
                "provenance": {"kind": "trusted"},
                "createdAt": "2026-12-20T00:00:00Z"
              },
              {
                "boardId": "brd_thr_1",
                "epoch": "ep-1",
                "seq": 2,
                "eventId": "ev_2",
                "author": {"kind": "member", "memberId": "bmb_1"},
                "kind": "ask",
                "text": "Need approval",
                "to": [],
                "broadcast": true,
                "rootEventId": "ev_2",
                "hop": 0,
                "membershipGeneration": 1,
                "urgent": true,
                "provenance": {"kind": "trusted"},
                "createdAt": "2026-12-20T00:01:00Z"
              }
            ]
          },
          "receipts": [
            {
              "eventId": "ev_1",
              "memberId": "bmb_1",
              "state": "resolved",
              "updatedAt": "2026-12-20T00:01:30Z"
            }
          ],
          "members": {
            "boardId": "brd_thr_1",
            "members": [
              {
                "memberId": "bmb_1",
                "alias": "ios-lane",
                "threadKey": "thr_1",
                "origin": "explicit_join",
                "membershipGeneration": 1,
                "joinedAtSeq": 1,
                "active": true,
                "lastReadSeq": 2,
                "trustPartition": "personal",
                "status": "working",
                "muted": false
              }
            ],
            "channels": [{"name": "main", "archived": false, "subscribers": [], "createdAt": "2026-12-20T00:00:00Z"}]
          },
          "plan": {
            "boardId": "brd_thr_1",
            "plan": {
              "boardId": "brd_thr_1",
              "revision": 1,
              "goal": {"title": "Ship Slim Threads", "line": "Zero files >= 800L"},
              "outcomes": [{"id": "out_1", "text": "Wire BoardProjectorHandle", "channel": "main"}]
            }
          }
        }
        """

        let projected = try bridge.resetSnapshot(
            scope: scope,
            snapshotJSON: snapshotJSON,
            threadID: "env-1::thr_1",
            fallbackTitle: "Slim Board"
        )
        XCTAssertEqual(projected.snapshot.boardID, "brd_thr_1")
        XCTAssertEqual(projected.snapshot.posts.count, 2)
        XCTAssertEqual(projected.snapshot.posts.first(where: { $0.id == "ev_1" })?.isResolved, true)
        XCTAssertEqual(projected.snapshot.members.first?.alias, "ios-lane")
        XCTAssertEqual(projected.snapshot.goal?.title, "Ship Slim Threads")
        XCTAssertEqual(projected.snapshot.outcomes.count, 1)
        XCTAssertEqual(projected.snapshot.highWaterSeq, 2)
        XCTAssertEqual(try bridge.scopeCount(), 1)

        // Apply live event update & verify incremental drain preserves prior posts + members (`P1-1`).
        let updateJSON = """
        {
          "type": "event",
          "event": {
            "boardId": "brd_thr_1",
            "epoch": "ep-1",
            "seq": 3,
            "eventId": "ev_3",
            "author": {"kind": "person"},
            "kind": "answer",
            "text": "Approved",
            "to": [],
            "broadcast": true,
            "rootEventId": "ev_2",
            "hop": 1,
            "membershipGeneration": 1,
            "urgent": false,
            "provenance": {"kind": "trusted"},
            "createdAt": "2026-12-20T00:02:00Z"
          }
        }
        """
        let applyResult = try bridge.applyUpdate(scope: scope, updateJSON: updateJSON)
        XCTAssertTrue(applyResult.applied)
        let drained = try bridge.drainSnapshot(
            scope: scope,
            fromRevision: projected.revision,
            threadID: "env-1::thr_1",
            fallbackTitle: "Slim Board"
        )
        XCTAssertNotNil(drained)
        XCTAssertEqual(drained?.snapshot.posts.count, 3)
        XCTAssertEqual(drained?.snapshot.members.count, 1)
        XCTAssertEqual(drained?.snapshot.highWaterSeq, 3)

        // Mark read moves read watermark forward; repeating same seq is idempotent.
        XCTAssertTrue(try bridge.markRead(scope: scope, seq: 3))
        XCTAssertFalse(try bridge.markRead(scope: scope, seq: 2))

        // Removing scope drops count back to 0.
        XCTAssertTrue(try bridge.removeScope(scope: scope))
        XCTAssertEqual(try bridge.scopeCount(), 0)
    }

    // MARK: - 3. ThreadSessionHandle Bridge (`thread_session_ffi`)

    func testThreadSessionBridgeCoalescesDeltasRefCountsAndTracksInboxActivity() throws {
        let session = RustThreadSessionBridge()
        XCTAssertTrue(try session.openThreadSession(environmentID: "env-1", threadID: "thr-1", nowMs: 1_000))
        // Overlapping open for same thread increments ref-count without reopening (`P2-1`).
        XCTAssertFalse(try session.openThreadSession(environmentID: "env-1", threadID: "thr-1", nowMs: 1_005))
        // First close decrements ref-count while keeping the live session open.
        XCTAssertFalse(try session.closeThreadSession(environmentID: "env-1", threadID: "thr-1"))

        XCTAssertTrue(try session.openThreadSession(environmentID: "env-1", threadID: "thr-2", nowMs: 1_000))
        try session.setActiveSurface(.thread(environmentID: "env-1", threadID: "thr-1"))

        // Enqueue deltas on active thread (still open after overlapping close) and flush once due.
        let decision1 = try session.enqueueSessionDelta(
            environmentID: "env-1", threadID: "thr-1", delta: "Hello ", nowMs: 1_000
        )
        let decision2 = try session.enqueueSessionDelta(
            environmentID: "env-1", threadID: "thr-1", delta: "world", nowMs: 1_010
        )
        let flushAt = max(decision1.nextFlushAtMs ?? 1_100, decision2.nextFlushAtMs ?? 1_100) + 50
        var packets = try session.flushDueSessionDeltas(nowMs: flushAt)
        if let immediate = decision1.flushed { packets.insert(immediate, at: 0) }
        if let immediate = decision2.flushed { packets.append(immediate) }
        XCTAssertEqual(packets.flatMap(\.deltas).joined(), "Hello world")

        // Memory warning keeping active surface evicts background thr-2 while keeping active thr-1.
        let report = try session.evictSessionsOnMemoryWarning(keepActiveSurface: true)
        XCTAssertTrue(report.evictedThreadIDs.contains("thr-2"))
        XCTAssertEqual(report.retainedSessionCount, 1)

        // Priority Inbox activity tracking normalizes empty machineID cleanly (`P2-2`).
        let item = InboxDecisionItem(
            id: "dec-1",
            threadID: "env-1::thr-1",
            kind: .approval,
            title: "Run tests",
            summary: "Approve swift test",
            requiresBiometricApproval: false,
            machineID: "",
            createdAt: Date(timeIntervalSince1970: 1_700_000_000)
        )
        let summary = session.syncInboxItems([item], nowMs: 1_700_000_100_000)
        XCTAssertEqual(summary.needsYouCount, 1)
        XCTAssertFalse(session.canSnooze(environmentID: "", itemID: "dec-1"))

        let clearedSummary = session.syncInboxItems([], nowMs: 1_700_000_200_000)
        XCTAssertEqual(clearedSummary.needsYouCount, 0)
        XCTAssertTrue(try session.closeThreadSession(environmentID: "env-1", threadID: "thr-1"))
    }

    // MARK: - 4. History Pagination State & Build 7/8/9 P0 Invariants

    func testHistoryPaginationStateAndBuild8PrioritySortInvariants() {
        // Inherited history pagination state when own log is exhausted and status is nil (`P1-4`).
        let stateWithoutStatus = ThreadHistoryPageMerger.computePaginationState(
            oldestSeq: 1,
            inheritedNextCursor: ["threadId": "parent-thr", "before": 42],
            inheritedStatus: nil
        )
        XCTAssertTrue(stateWithoutStatus.hasMore)
        XCTAssertTrue(stateWithoutStatus.hasMoreInherited)
        XCTAssertEqual(stateWithoutStatus.nextAction, "read_inherited_cursor")

        // Build 6/7/8 P0: Priority ordering uses rank (0 -> 1 -> 2), then newest lastPromptAt desc (not pinned-first).
        let olderPinned = ThreadSummary(
            id: "env-1::thr-old",
            title: "Older pinned working",
            projectName: "goat",
            machineName: "Mac",
            previewText: "",
            runState: .running,
            unreadCount: 0,
            isPinned: true,
            isArchived: false,
            machineID: "env-1",
            projectID: "proj-1",
            updatedAt: Date(timeIntervalSince1970: 2_000),
            lastPromptAt: Date(timeIntervalSince1970: 1_000)
        )
        let newerUnpinned = ThreadSummary(
            id: "env-1::thr-new",
            title: "Newer working",
            projectName: "goat",
            machineName: "Mac",
            previewText: "",
            runState: .running,
            unreadCount: 0,
            isPinned: false,
            isArchived: false,
            machineID: "env-1",
            projectID: "proj-1",
            updatedAt: Date(timeIntervalSince1970: 1_500),
            lastPromptAt: Date(timeIntervalSince1970: 1_900)
        )
        var input = ThreadListPartitionInput(threads: [olderPinned, newerUnpinned])
        input.now = Date(timeIntervalSince1970: 2_500)
        let layout = ThreadListPartition.build(input)
        // Beta feedback 2026-12-26: the pinned working thread sits in Pinned above Priority, never also in Priority.
        XCTAssertEqual(layout.priorityThreadIDs, ["env-1::thr-new"])
        XCTAssertEqual(layout.rows.map(\.id), ["env-1::thr-old", "env-1::thr-new"])
        XCTAssertEqual(layout.rows.first?.pinned, true)
    }

    @MainActor
    func testInboxViewModelSyncsRustActivitySummary() {
        let bridge = RustThreadSessionBridge()
        let vm = InboxViewModel(threadSessionBridge: bridge)
        let approval = InboxDecisionItem(
            id: "req-1",
            threadID: "env-1::thr-1",
            kind: .approval,
            title: "Allow tool",
            summary: "Run command",
            requiresBiometricApproval: false,
            machineID: "env-1",
            createdAt: Date(timeIntervalSince1970: 1_700_000_000)
        )
        let summary = vm.syncActivityItems([approval], nowMs: 1_700_000_050_000)
        XCTAssertEqual(summary.needsYouCount, 1)
    }
}
