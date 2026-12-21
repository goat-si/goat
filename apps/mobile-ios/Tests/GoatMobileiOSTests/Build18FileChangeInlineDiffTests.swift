import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class Build18FileChangeInlineDiffTests: XCTestCase {
    private static let hubEnvID = "11111111-2222-3333-4444-555555555555"
    private static let hubNodeID = "hubnode26charbase32ident01"
    private static let peerNodeID = "peernode26charbase32ident2"
    private static let peerName = "Remote Mac Studio"
    private static let remoteThreadID = "thr-relayed-filechange-42"

    // MARK: - 1. Projection & Expandability (`patchOmitted`, `patch`, `diffStr`, `changes[].diff`, checkpoint)

    func testPatchOmittedFileChangeProjectsAsExpandable() throws {
        let json = """
        {
          "lines": [
            {"type": "run.started", "runId": "run-1", "createdAt": "2026-12-22T00:10:00.000Z"},
            {"type": "user_message", "id": "u-1", "runId": "run-1", "text": "Fix diff", "createdAt": "2026-12-22T00:10:00.000Z"},
            {
              "type": "item.completed",
              "runId": "run-1",
              "createdAt": "2026-12-22T00:10:01.000Z",
              "item": {
                "id": "fc-omitted-1",
                "type": "file_change",
                "fileName": "apps/mobile-android/app/src/main/java/App.kt",
                "additions": 18,
                "deletions": 18,
                "patchOmitted": true,
                "diffStr": "truncated stub ignored when patchOmitted is true",
                "changes": [
                  {"path": "apps/mobile-android/app/src/main/java/App.kt", "operation": "modify"}
                ],
                "status": "completed"
              }
            },
            {"type": "run.finished", "runId": "run-1", "outcome": "completed", "createdAt": "2026-12-22T00:10:02.000Z"}
          ]
        }
        """

        let source = try XCTUnwrap(
            LiveGoatCoreClientFeedProjection.projectFeedSource(
                json: json,
                messages: [],
                isStreamingActive: false
            )
        )
        let activities = source.entries.compactMap { entry -> ThreadFeedActivity? in
            if case .activity(let act) = entry { return act }
            return nil
        }
        let fileChange = try XCTUnwrap(activities.first(where: { $0.id == "fc-omitted-1" }))
        XCTAssertEqual(fileChange.kind, .fileChange)
        XCTAssertTrue(fileChange.patchOmitted)
        XCTAssertNil(
            fileChange.inlineDiff,
            "When patchOmitted is true and patch is absent, diffStr stub must not suppress lazy get_turn_item fetch"
        )
        XCTAssertTrue(
            fileChange.canExpand,
            "file_change with patchOmitted: true must project as expandable even when inlineDiff is nil"
        )
    }

    func testChangesArrayDiffProjectsInlineDiffWhenTopLevelFieldsMissing() throws {
        let json = """
        {
          "lines": [
            {"type": "run.started", "runId": "run-1", "createdAt": "2026-12-22T00:10:00.000Z"},
            {
              "type": "item.completed",
              "runId": "run-1",
              "createdAt": "2026-12-22T00:10:01.000Z",
              "item": {
                "id": "fc-nested-1",
                "type": "file_change",
                "fileName": "Sources/Foo.swift",
                "additions": 1,
                "deletions": 1,
                "changes": [
                  {
                    "path": "Sources/Foo.swift",
                    "operation": "modify",
                    "diff": "diff --git a/Sources/Foo.swift b/Sources/Foo.swift\\n@@ -1,1 +1,1 @@\\n-let a = 1\\n+let a = 2"
                  }
                ],
                "status": "completed"
              }
            }
          ]
        }
        """

        let source = try XCTUnwrap(
            LiveGoatCoreClientFeedProjection.projectFeedSource(
                json: json,
                messages: [],
                isStreamingActive: false
            )
        )
        let activities = source.entries.compactMap { entry -> ThreadFeedActivity? in
            if case .activity(let act) = entry { return act }
            return nil
        }
        let fileChange = try XCTUnwrap(activities.first(where: { $0.id == "fc-nested-1" }))
        XCTAssertFalse(fileChange.patchOmitted)
        XCTAssertNotNil(fileChange.inlineDiff, "changes[].diff must project onto inlineDiff")
        XCTAssertTrue(fileChange.inlineDiff?.contains("+let a = 2") == true)
        XCTAssertTrue(fileChange.canExpand)
    }

    func testFailedFileChangeKeepsErrorInDetailNotInlineDiff() throws {
        let json = """
        {
          "lines": [
            {"type": "run.started", "runId": "run-1", "createdAt": "2026-12-22T00:10:00.000Z"},
            {
              "type": "item.completed",
              "runId": "run-1",
              "createdAt": "2026-12-22T00:10:01.000Z",
              "item": {
                "id": "fc-failed-1",
                "type": "file_change",
                "fileName": "Sources/Foo.swift",
                "patchOmitted": true,
                "diffStr": "Permission denied writing Sources/Foo.swift",
                "status": "failed"
              }
            }
          ]
        }
        """

        let source = try XCTUnwrap(
            LiveGoatCoreClientFeedProjection.projectFeedSource(
                json: json,
                messages: [],
                isStreamingActive: false
            )
        )
        let activities = source.entries.compactMap { entry -> ThreadFeedActivity? in
            if case .activity(let act) = entry { return act }
            return nil
        }
        let failed = try XCTUnwrap(activities.first(where: { $0.id == "fc-failed-1" }))
        XCTAssertEqual(failed.lifecycle, .failed)
        XCTAssertFalse(failed.patchOmitted)
        XCTAssertNil(failed.inlineDiff)
        XCTAssertEqual(failed.detail, "Permission denied writing Sources/Foo.swift")
        XCTAssertTrue(failed.canExpand)
    }

    func testPresenterMarksFileChangeRowExpandableWhenTurnCheckpointExists() throws {
        let t0 = Date(timeIntervalSince1970: 1_766_000_000)
        let checkpoint = ThreadFeedCheckpoint(runID: "run-cp", fileCount: 1, additions: 4, deletions: 2, turnCount: 1)
        let activity = ThreadFeedActivity(
            id: "fc-cp-1",
            createdAt: t0.addingTimeInterval(1),
            runID: "run-cp",
            kind: .fileChange,
            lifecycle: .completed,
            action: .edit,
            changedFiles: ["Sources/App.swift"],
            lineCounts: ThreadFeedLineCounts(additions: 4, deletions: 2),
            inlineDiff: nil,
            patchOmitted: false
        )
        let assistant = ThreadMessageItem(
            id: "msg-cp-1",
            role: .assistant,
            authorLabel: "GOAT",
            body: "Updated App.swift",
            timestampLabel: "",
            isStreaming: false,
            createdAt: t0.addingTimeInterval(2),
            updatedAt: t0.addingTimeInterval(2)
        )
        let source = ThreadFeedSource(
            entries: [
                .activity(activity),
                .message(ThreadFeedMessage(
                    item: assistant,
                    runID: "run-cp",
                    createdAt: t0.addingTimeInterval(2),
                    updatedAt: t0.addingTimeInterval(2),
                    checkpoint: checkpoint
                )),
            ],
            latestRun: ThreadFeedRun(
                runID: "run-cp",
                status: .completed,
                startedAt: t0,
                completedAt: t0.addingTimeInterval(3),
                turnEnded: true
            )
        )

        let disclosure = ThreadFeedDisclosure(expandedRunIDs: ["run-cp"])
        let rows = ThreadFeedPresenter.presentedRows(for: source, disclosure: disclosure)
        let workRow = rows.compactMap { row -> ThreadWorkActivityRow? in
            if case .workLog(let model) = row {
                return model.rows.first(where: { $0.id == "fc-cp-1" })
            }
            return nil
        }.first
        let unwrapped = try XCTUnwrap(workRow)
        XCTAssertEqual(unwrapped.turnCheckpoint, checkpoint)
        XCTAssertTrue(unwrapped.canExpand)
    }

    // MARK: - 2. Lazy Fetch (`get_turn_item`), Remote `machine` Routing, Extraction & Caching

    func testExpandTriggersLazyRemoteGetTurnItemWithMachineAndCachesResult() async throws {
        let (client, bridge) = makeHubWithRelayedFleetPeer()
        let scopedPeerThread = HostScopedThreadID.format(environmentID: Self.peerNodeID, threadID: Self.remoteThreadID)
        let samplePatch = """
        diff --git a/apps/mobile-android/app/src/main/java/App.kt b/apps/mobile-android/app/src/main/java/App.kt
        index 1111111..2222222 100644
        --- a/apps/mobile-android/app/src/main/java/App.kt
        +++ b/apps/mobile-android/app/src/main/java/App.kt
        @@ -10,2 +10,2 @@
        -val oldFlag = false
        +val oldFlag = true
        """

        bridge.inner.rpcResponder = { method, _ in
            if method == "get_turn_item" {
                let payload = LiveGoatCoreClientProjections.encodeJSON([
                    "turnItem": [
                        "id": "fc-remote-1",
                        "type": "file_change",
                        "fileName": "apps/mobile-android/app/src/main/java/App.kt",
                        "patch": samplePatch,
                        "patchOmitted": false,
                    ],
                ])
                return (true, payload, nil)
            }
            return (true, "{}", nil)
        }

        let vm = ThreadDetailViewModel(
            threadID: scopedPeerThread,
            machineID: Self.peerNodeID,
            client: client
        )
        let activity = ThreadFeedActivity(
            id: "fc-remote-1",
            createdAt: Date(),
            runID: "run-remote-1",
            kind: .fileChange,
            lifecycle: .completed,
            action: .edit,
            changedFiles: ["apps/mobile-android/app/src/main/java/App.kt"],
            lineCounts: ThreadFeedLineCounts(additions: 1, deletions: 1),
            inlineDiff: nil,
            patchOmitted: true
        )
        let row = ThreadWorkActivityRow(
            activity: activity,
            isLive: false,
            standInGroupID: nil,
            standInLabel: nil
        )

        await vm.ensureInlineFileDiffLoaded(for: row)

        let state = vm.feedState.inlineFileDiffState(for: "fc-remote-1")
        guard case .loaded(let patch, let displayPath, let lineCount, let exceedsLimit) = state else {
            return XCTFail("Expected .loaded inline diff state, got \(String(describing: state))")
        }
        XCTAssertTrue(patch.contains("+val oldFlag = true"))
        XCTAssertEqual(displayPath, "apps/mobile-android/app/src/main/java/App.kt")
        XCTAssertEqual(lineCount, 2)
        XCTAssertFalse(exceedsLimit)

        let turnItemRPCs = bridge.recordedRPCs.filter { $0.method == "get_turn_item" }
        XCTAssertEqual(turnItemRPCs.count, 1)
        let rpc = try XCTUnwrap(turnItemRPCs.first)
        XCTAssertEqual(rpc.environmentID, Self.hubEnvID)
        XCTAssertEqual(rpc.params["threadId"] as? String, Self.remoteThreadID)
        XCTAssertEqual(rpc.params["itemId"] as? String, "fc-remote-1")
        XCTAssertEqual((rpc.params["machine"] as? [String: Any])?["nodeId"] as? String, Self.peerNodeID)

        // Re-expanding the same item must serve instantly from memory cache with zero additional RPCs.
        await vm.ensureInlineFileDiffLoaded(for: row)
        XCTAssertEqual(bridge.recordedRPCs.filter { $0.method == "get_turn_item" }.count, 1)
    }

    func testExtractorHandlesPatchDiffStrAndChangesArrayDiffAndPathMatching() throws {
        // 1. diffStr JSON response
        let diffStrJSON = LiveGoatCoreClientProjections.encodeJSON([
            "item": [
                "type": "file_change",
                "fileName": "Sources/Alpha.swift",
                "diffStr": "@@ -1,1 +1,1 @@\n-old\n+new",
            ],
        ])
        let fromDiffStr = ThreadInlineFileDiffExtractor.extractFetchedPatch(
            from: diffStrJSON,
            targetPaths: ["Sources/Alpha.swift"],
            workspaceRoot: nil
        )
        XCTAssertEqual(fromDiffStr, "@@ -1,1 +1,1 @@\n-old\n+new")

        // 2. changes[].diff JSON response
        let changesJSON = LiveGoatCoreClientProjections.encodeJSON([
            "turnItem": [
                "body": [
                    "type": "file_change",
                    "changes": [
                        [
                            "path": "Sources/Beta.swift",
                            "diff": "diff --git a/Sources/Beta.swift b/Sources/Beta.swift\n@@ -2,1 +2,1 @@\n-beta1\n+beta2",
                        ],
                    ],
                ],
            ],
        ])
        let fromChanges = ThreadInlineFileDiffExtractor.extractFetchedPatch(
            from: changesJSON,
            targetPaths: ["/Users/dev/repo/Sources/Beta.swift"],
            workspaceRoot: "/Users/dev/repo"
        )
        XCTAssertTrue(fromChanges?.contains("+beta2") == true)

        // 3. Multi-file patch picks only the matching target file
        let multiFile = """
        diff --git a/Sources/First.swift b/Sources/First.swift
        --- a/Sources/First.swift
        +++ b/Sources/First.swift
        @@ -1,1 +1,1 @@
        -firstOld
        +firstNew
        diff --git a/Sources/Second.swift b/Sources/Second.swift
        --- a/Sources/Second.swift
        +++ b/Sources/Second.swift
        @@ -1,1 +1,1 @@
        -secondOld
        +secondNew
        """
        let extractedSecond = ThreadInlineFileDiffExtractor.extractMatchingFilePatch(
            from: multiFile,
            targetPaths: ["/Users/dev/repo/Sources/Second.swift"],
            workspaceRoot: "/Users/dev/repo"
        )
        XCTAssertNotNil(extractedSecond)
        XCTAssertTrue(extractedSecond?.contains("+secondNew") == true)
        XCTAssertFalse(extractedSecond?.contains("firstNew") == true)
    }

    // MARK: - 3. Checkpoint Fallback, Error Recovery & Retry

    func testGetTurnItemErrorFallsBackToTurnCheckpointDiff() async throws {
        let (client, bridge) = makeHubWithRelayedFleetPeer()
        let scopedPeerThread = HostScopedThreadID.format(environmentID: Self.peerNodeID, threadID: Self.remoteThreadID)
        let checkpointPatch = """
        diff --git a/Sources/Target.swift b/Sources/Target.swift
        --- a/Sources/Target.swift
        +++ b/Sources/Target.swift
        @@ -5,1 +5,2 @@
        -let mode = "old"
        +let mode = "new"
        +let ready = true
        """
        bridge.inner.rpcResponder = { method, _ in
            switch method {
            case "get_turn_item":
                return (false, nil, "blob expired")
            case "vcs_diff":
                let diffPayload = LiveGoatCoreClientProjections.encodeJSON([
                    "diff": [
                        "from": "HEAD~1",
                        "to": "HEAD",
                        "patch": checkpointPatch,
                        "files": [
                            ["path": "Sources/Target.swift", "additions": 2, "deletions": 1],
                        ],
                    ],
                ])
                return (true, diffPayload, nil)
            default:
                return (true, "{}", nil)
            }
        }

        let vm = ThreadDetailViewModel(threadID: scopedPeerThread, machineID: Self.peerNodeID, client: client)
        let row = ThreadWorkActivityRow(
            activity: ThreadFeedActivity(
                id: "fc-fallback-1",
                createdAt: Date(),
                runID: "run-1",
                kind: .fileChange,
                lifecycle: .completed,
                action: .edit,
                changedFiles: ["Sources/Target.swift"],
                patchOmitted: true
            ),
            isLive: false,
            standInGroupID: nil,
            standInLabel: nil,
            turnCheckpoint: ThreadFeedCheckpoint(runID: "run-1", fileCount: 1, additions: 2, deletions: 1, turnCount: 1)
        )

        await vm.ensureInlineFileDiffLoaded(for: row)

        guard case .loaded(let patch, _, let lineCount, let exceedsLimit) = vm.feedState.inlineFileDiffState(for: "fc-fallback-1") else {
            return XCTFail("Expected fallback checkpoint diff to load, got \(String(describing: vm.feedState.inlineFileDiffState(for: "fc-fallback-1")))")
        }
        XCTAssertTrue(patch.contains("+let ready = true"))
        XCTAssertEqual(lineCount, 3)
        XCTAssertFalse(exceedsLimit)
    }

    func testErrorFallbackProducesVisibleFailureAndRetryRecovers() async throws {
        let (client, bridge) = makeHubWithRelayedFleetPeer()
        let scopedPeerThread = HostScopedThreadID.format(environmentID: Self.peerNodeID, threadID: Self.remoteThreadID)
        bridge.inner.rpcResponder = { method, _ in
            switch method {
            case "get_turn_item":
                return (false, nil, "temporary offline")
            case "vcs_diff":
                return (false, nil, "review unavailable")
            default:
                return (true, "{}", nil)
            }
        }
        let vm = ThreadDetailViewModel(threadID: scopedPeerThread, machineID: Self.peerNodeID, client: client)
        let row = ThreadWorkActivityRow(
            activity: ThreadFeedActivity(
                id: "fc-retry-1",
                createdAt: Date(),
                runID: "run-1",
                kind: .fileChange,
                lifecycle: .completed,
                action: .edit,
                changedFiles: ["Sources/Retry.swift"],
                patchOmitted: true
            ),
            isLive: false,
            standInGroupID: nil,
            standInLabel: nil
        )

        await vm.ensureInlineFileDiffLoaded(for: row)
        guard case .failed(let message) = vm.feedState.inlineFileDiffState(for: "fc-retry-1") else {
            return XCTFail("Expected .failed fallback state, never silent no-op")
        }
        XCTAssertTrue(message.contains("Couldn't load diff"))

        // Now backend recovers and Retry succeeds.
        bridge.inner.rpcResponder = { method, _ in
            if method == "get_turn_item" {
                let payload = LiveGoatCoreClientProjections.encodeJSON([
                    "turnItem": ["type": "file_change", "patch": "@@ -1,1 +1,1 @@\n-before\n+after"],
                ])
                return (true, payload, nil)
            }
            return (true, "{}", nil)
        }
        await vm.ensureInlineFileDiffLoaded(for: row, forceRetry: true)
        guard case .loaded(let patch, _, _, _) = vm.feedState.inlineFileDiffState(for: "fc-retry-1") else {
            return XCTFail("Expected Retry to transition to .loaded")
        }
        XCTAssertTrue(patch.contains("+after"))
    }

    // MARK: - 4. Oversized Diff Bound (`INLINE_DIFF_MAX_LINES = 400`) & Light/Dark Rendering

    func testOversizedDiffRespectsInlineDiffMaxLinesCapWithoutFreezing() async throws {
        let (client, bridge) = makeHubWithRelayedFleetPeer()
        let scopedPeerThread = HostScopedThreadID.format(environmentID: Self.peerNodeID, threadID: Self.remoteThreadID)
        let bodyLines = (1...450).map { "+let line\($0) = \($0)" }.joined(separator: "\n")
        let hugePatch = """
        diff --git a/Sources/Generated.swift b/Sources/Generated.swift
        --- a/Sources/Generated.swift
        +++ b/Sources/Generated.swift
        @@ -0,0 +1,450 @@
        \(bodyLines)
        """
        XCTAssertEqual(ThreadInlineFileDiffExtractor.inlineDiffMaxLines, 400)
        XCTAssertEqual(ThreadInlineFileDiffExtractor.inlineDiffLineCount(for: hugePatch), 450)

        bridge.inner.rpcResponder = { method, _ in
            if method == "get_turn_item" {
                let payload = LiveGoatCoreClientProjections.encodeJSON([
                    "turnItem": ["type": "file_change", "fileName": "Sources/Generated.swift", "patch": hugePatch],
                ])
                return (true, payload, nil)
            }
            return (true, "{}", nil)
        }
        let vm = ThreadDetailViewModel(threadID: scopedPeerThread, machineID: Self.peerNodeID, client: client)
        let row = ThreadWorkActivityRow(
            activity: ThreadFeedActivity(
                id: "fc-huge-1",
                createdAt: Date(),
                runID: "run-1",
                kind: .fileChange,
                lifecycle: .completed,
                action: .edit,
                changedFiles: ["Sources/Generated.swift"],
                lineCounts: ThreadFeedLineCounts(additions: 450, deletions: 0),
                patchOmitted: true
            ),
            isLive: false,
            standInGroupID: nil,
            standInLabel: nil,
            turnCheckpoint: ThreadFeedCheckpoint(runID: "run-1", fileCount: 1, additions: 450, deletions: 0, turnCount: 1)
        )

        await vm.ensureInlineFileDiffLoaded(for: row)
        guard case .loaded(_, _, let lineCount, let exceedsLimit) = vm.feedState.inlineFileDiffState(for: "fc-huge-1") else {
            return XCTFail("Expected oversized patch to be cached as .loaded with exceedsInlineLimit = true")
        }
        XCTAssertEqual(lineCount, 450)
        XCTAssertTrue(exceedsLimit)

        // Render small, oversized, and expanded row inline diffs cleanly in Light & Dark palettes via ImageRenderer.
        for palette in [GoatColorPalette.light, GoatColorPalette.dark] {
            let smallView = ThreadInlineDiffView(
                unifiedDiff: "@@ -1,1 +1,1 @@\n-old\n+new",
                displayPath: "Sources/Small.swift",
                onOpenFullDiff: {}
            )
            .environment(\.goatPalette, palette)
            .environment(\.threadFeedStaticRendering, true)
            .frame(width: 360)

            let hugeView = ThreadInlineDiffView(
                unifiedDiff: hugePatch,
                displayPath: "Sources/Generated.swift",
                precomputedLineCount: 450,
                onOpenFullDiff: {}
            )
            .environment(\.goatPalette, palette)
            .environment(\.threadFeedStaticRendering, true)
            .frame(width: 360)

            let rowView = ThreadWorkActivityRowView(
                row: row,
                isExpanded: true,
                isCopied: false,
                onToggle: {},
                onCopied: {},
                onOpenThread: nil,
                inlineDiffState: vm.feedState.inlineFileDiffState(for: "fc-huge-1"),
                onLoadInlineDiff: { _ in },
                onOpenTurnDiff: { _ in }
            )
            .environment(\.goatPalette, palette)
            .environment(\.threadFeedStaticRendering, true)
            .frame(width: 360)

            let smallRenderer = ImageRenderer(content: smallView)
            let hugeRenderer = ImageRenderer(content: hugeView)
            let rowRenderer = ImageRenderer(content: rowView)
            XCTAssertNotNil(smallRenderer.cgImage)
            XCTAssertNotNil(hugeRenderer.cgImage)
            XCTAssertNotNil(rowRenderer.cgImage)
            // Oversized card stays compact instead of inflating to 450 rendered lines.
            XCTAssertLessThan(hugeRenderer.cgImage?.height ?? 9999, 200)
        }
    }

    // MARK: - 5. C-Gate R1 P1/P2 Regression Coverage

    func testCheckpointFallbackUnwrapsGoat2RemoteThreadIDForLoadThreadReview() async throws {
        let (client, bridge) = makeHubWithRelayedFleetPeer()
        let hubRelayedThreadID = "\(Self.hubEnvID)::goat2-remote:\(Self.peerNodeID):\(Self.remoteThreadID)"
        let remotePatch = """
        diff --git a/Sources/Relayed.swift b/Sources/Relayed.swift
        --- a/Sources/Relayed.swift
        +++ b/Sources/Relayed.swift
        @@ -1,1 +1,1 @@
        -let relayed = false
        +let relayed = true
        """
        bridge.inner.rpcResponder = { method, _ in
            switch method {
            case "get_turn_item":
                return (false, nil, "not cached")
            case "vcs_diff":
                let payload = LiveGoatCoreClientProjections.encodeJSON([
                    "diff": [
                        "from": "HEAD~1",
                        "to": "HEAD",
                        "patch": remotePatch,
                        "files": [["path": "Sources/Relayed.swift", "additions": 1, "deletions": 1]],
                    ],
                ])
                return (true, payload, nil)
            default:
                return (true, "{}", nil)
            }
        }

        let vm = ThreadDetailViewModel(threadID: hubRelayedThreadID, machineID: Self.hubEnvID, client: client)
        let row = ThreadWorkActivityRow(
            activity: ThreadFeedActivity(
                id: "fc-relayed-cp-1",
                createdAt: Date(),
                runID: "run-1",
                kind: .fileChange,
                lifecycle: .completed,
                action: .edit,
                changedFiles: ["Sources/Relayed.swift"],
                patchOmitted: true
            ),
            isLive: false,
            standInGroupID: nil,
            standInLabel: nil,
            turnCheckpoint: ThreadFeedCheckpoint(runID: "run-1", fileCount: 1, additions: 1, deletions: 1, turnCount: 1)
        )

        await vm.ensureInlineFileDiffLoaded(for: row)

        guard case .loaded(let patch, _, _, _) = vm.feedState.inlineFileDiffState(for: "fc-relayed-cp-1") else {
            return XCTFail("Expected relayed checkpoint fallback diff to load")
        }
        XCTAssertTrue(patch.contains("+let relayed = true"))

        let vcsDiffRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "vcs_diff" }))
        XCTAssertEqual(vcsDiffRPC.environmentID, Self.hubEnvID)
        XCTAssertEqual(vcsDiffRPC.params["threadId"] as? String, Self.remoteThreadID)
        XCTAssertEqual((vcsDiffRPC.params["machine"] as? [String: Any])?["nodeId"] as? String, Self.peerNodeID)
    }

    func testOpenFullDiffActionRemainsAvailableWithoutTurnCheckpoint() throws {
        var openedCheckpoint: ThreadFeedCheckpoint?
        let row = ThreadWorkActivityRow(
            activity: ThreadFeedActivity(
                id: "fc-no-cp-1",
                createdAt: Date(),
                runID: "run-active",
                kind: .fileChange,
                lifecycle: .completed,
                action: .edit,
                changedFiles: ["Sources/Huge.swift"],
                lineCounts: ThreadFeedLineCounts(additions: 500, deletions: 0),
                patchOmitted: true
            ),
            isLive: false,
            standInGroupID: nil,
            standInLabel: nil,
            turnCheckpoint: nil
        )
        let view = ThreadWorkActivityRowView(
            row: row,
            isExpanded: true,
            isCopied: false,
            onToggle: {},
            onCopied: {},
            onOpenThread: nil,
            inlineDiffState: .loaded(patch: "huge", displayPath: "Sources/Huge.swift", lineCount: 500, exceedsInlineLimit: true),
            onLoadInlineDiff: { _ in },
            onOpenTurnDiff: { checkpoint in openedCheckpoint = checkpoint }
        )
        let action = try XCTUnwrap(
            view.openFullDiffAction,
            "Open full diff action must remain available when onOpenTurnDiff is provided even if turnCheckpoint is nil"
        )
        action()
        let cp = try XCTUnwrap(openedCheckpoint)
        XCTAssertEqual(cp.runID, "run-active")
        XCTAssertNil(cp.turnCount)
        XCTAssertEqual(cp.additions, 500)
    }

    func testEmptyMidTurnStateRefreshesOnceTurnCheckpointArrives() async throws {
        let (client, bridge) = makeHubWithRelayedFleetPeer()
        let scopedPeerThread = HostScopedThreadID.format(environmentID: Self.peerNodeID, threadID: Self.remoteThreadID)
        bridge.inner.rpcResponder = { method, _ in
            switch method {
            case "get_turn_item":
                return (true, #"{"turnItem":{"type":"file_change","fileName":"Sources/Pending.swift"}}"#, nil)
            case "vcs_diff":
                return (true, #"{"diff":{"files":[]}}"#, nil)
            default:
                return (true, "{}", nil)
            }
        }
        let vm = ThreadDetailViewModel(threadID: scopedPeerThread, machineID: Self.peerNodeID, client: client)
        let activity = ThreadFeedActivity(
            id: "fc-midturn-1",
            createdAt: Date(),
            runID: "run-1",
            kind: .fileChange,
            lifecycle: .completed,
            action: .edit,
            changedFiles: ["Sources/Pending.swift"],
            patchOmitted: true
        )
        let midTurnRow = ThreadWorkActivityRow(
            activity: activity,
            isLive: false,
            standInGroupID: nil,
            standInLabel: nil,
            turnCheckpoint: nil
        )

        // First expand mid-turn before checkpoint settles -> .empty(awaitingTurnSettlement: true).
        await vm.ensureInlineFileDiffLoaded(for: midTurnRow)
        guard case .empty(_, let awaitingTurnSettlement) = vm.feedState.inlineFileDiffState(for: "fc-midturn-1") else {
            return XCTFail("Expected .empty state before turn finishes")
        }
        XCTAssertTrue(awaitingTurnSettlement)

        // Turn finishes and checkpoint arrives -> re-fetching succeeds without requiring forceRetry.
        let settledPatch = """
        diff --git a/Sources/Pending.swift b/Sources/Pending.swift
        --- a/Sources/Pending.swift
        +++ b/Sources/Pending.swift
        @@ -1,1 +1,1 @@
        -let done = false
        +let done = true
        """
        bridge.inner.rpcResponder = { method, _ in
            switch method {
            case "get_turn_item":
                return (true, #"{"turnItem":{"type":"file_change","fileName":"Sources/Pending.swift"}}"#, nil)
            case "vcs_diff":
                let payload = LiveGoatCoreClientProjections.encodeJSON([
                    "diff": [
                        "from": "HEAD~1",
                        "to": "HEAD",
                        "patch": settledPatch,
                        "files": [["path": "Sources/Pending.swift", "additions": 1, "deletions": 1]],
                    ],
                ])
                return (true, payload, nil)
            default:
                return (true, "{}", nil)
            }
        }
        let settledRow = ThreadWorkActivityRow(
            activity: activity,
            isLive: false,
            standInGroupID: nil,
            standInLabel: nil,
            turnCheckpoint: ThreadFeedCheckpoint(runID: "run-1", fileCount: 1, additions: 1, deletions: 1, turnCount: 1)
        )
        await vm.ensureInlineFileDiffLoaded(for: settledRow)
        guard case .loaded(let patch, _, _, _) = vm.feedState.inlineFileDiffState(for: "fc-midturn-1") else {
            return XCTFail("Expected .empty(awaitingTurnSettlement: true) to refresh once checkpoint arrived")
        }
        XCTAssertTrue(patch.contains("+let done = true"))
    }

    func testExtractorGatesChangesDiffOnPatchOmittedAndRejectsPrimitiveJSONLiterals() {
        let omittedWithStubDiff: [String: Any] = [
            "type": "file_change",
            "patchOmitted": true,
            "changes": [
                ["path": "Sources/Stub.swift", "diff": "truncated stub"],
            ],
        ]
        XCTAssertNil(
            ThreadInlineFileDiffExtractor.extractInlinePatch(from: omittedWithStubDiff, patchOmitted: true),
            "changes[].diff stub must be ignored when patchOmitted is true"
        )

        XCTAssertNil(ThreadInlineFileDiffExtractor.extractFetchedPatch(from: "null"))
        XCTAssertNil(ThreadInlineFileDiffExtractor.extractFetchedPatch(from: "[]"))
        XCTAssertNil(ThreadInlineFileDiffExtractor.extractFetchedPatch(from: "true"))

        let wrappedValueJSON = LiveGoatCoreClientProjections.encodeJSON([
            "value": [
                "turnItem": [
                    "type": "file_change",
                    "patch": "@@ -1,1 +1,1 @@\n-v1\n+v2",
                ],
            ],
        ])
        XCTAssertEqual(
            ThreadInlineFileDiffExtractor.extractFetchedPatch(from: wrappedValueJSON),
            "@@ -1,1 +1,1 @@\n-v1\n+v2"
        )
    }

    // MARK: - Test Doubles

    private final class RecordingRemoteClientBridge: NativeClientBridgeProtocol, @unchecked Sendable {
        struct RecordedRPC {
            let environmentID: String
            let method: String
            let params: [String: Any]
            let clientRequestID: String?
        }

        let inner = FakeNativeClientBridge()
        private let lock = NSLock()
        private var rpcs: [RecordedRPC] = []
        var recordedRPCs: [RecordedRPC] { lock.withLock { rpcs } }

        func subscribeWake(_ onWake: @escaping @Sendable () -> Void) throws -> UInt64 { try inner.subscribeWake(onWake) }
        func unsubscribeWake(token: UInt64) { inner.unsubscribeWake(token: token) }
        func drainChanges(maxItems: UInt32) -> NativeChangeBatch { inner.drainChanges(maxItems: maxItems) }
        func setActiveSurface(_ surface: NativeClientSurface) { inner.setActiveSurface(surface) }
        func metricsSnapshot() -> FfiBoundaryMetricsSnapshot { inner.metricsSnapshot() }
        func canonicalMethodName(_ method: String) -> String { inner.canonicalMethodName(method) }
        func openManagedSocket(environmentID: String, request: PenOpenSocketRequest) throws { try inner.openManagedSocket(environmentID: environmentID, request: request) }
        func closeManagedSocket(socketID: String, reason: String) { inner.closeManagedSocket(socketID: socketID, reason: reason) }
        func sendRawText(socketID: String, text: String) throws { try inner.sendRawText(socketID: socketID, text: text) }
        func sendRpcRequest(socketID: String, environmentID: String, method: String, paramsJSON: String, clientRequestID: String?, timeoutMs: UInt64?) throws -> String {
            let parsed = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
            lock.withLock {
                rpcs.append(RecordedRPC(environmentID: environmentID, method: method, params: parsed, clientRequestID: clientRequestID))
            }
            return try inner.sendRpcRequest(socketID: socketID, environmentID: environmentID, method: method, paramsJSON: paramsJSON, clientRequestID: clientRequestID, timeoutMs: timeoutMs)
        }
        func subscribeTopic(socketID: String, environmentID: String, topic: String, paramsJSON: String?, cursor: String?) throws {
            try inner.subscribeTopic(socketID: socketID, environmentID: environmentID, topic: topic, paramsJSON: paramsJSON, cursor: cursor)
        }
        func newPhoneIdentity() throws -> PenPhoneIdentityRecord { try inner.newPhoneIdentity() }
        func phoneIdentity(fromNoiseKeyB64 noiseKeyB64: String) throws -> PenPhoneIdentityRecord { try inner.phoneIdentity(fromNoiseKeyB64: noiseKeyB64) }
        func pairOpen(request: PenPairingDialRequest) throws -> PenPairingOpenedRecord { try inner.pairOpen(request: request) }
        func pairHttp(handleID: String, method: String, path: String, bodyText: String?, timeoutMs: UInt32) throws -> PenPairingHttpResponse {
            try inner.pairHttp(handleID: handleID, method: method, path: path, bodyText: bodyText, timeoutMs: timeoutMs)
        }
        func pairClose(handleID: String) { inner.pairClose(handleID: handleID) }
        func queryShellCards(environmentID: String?, limit: UInt32) throws -> [NativeShellCardRecord] {
            try inner.queryShellCards(environmentID: environmentID, limit: limit)
        }
        func listActivityItems(environmentID: String?) throws -> [NativeActivityItemRecord] {
            try inner.listActivityItems(environmentID: environmentID)
        }
        func activeMarkdownSnapshot(environmentID: String, threadID: String) -> String? {
            inner.activeMarkdownSnapshot(environmentID: environmentID, threadID: threadID)
        }
        func enqueueOutbox(entryID: String, clientRequestID: String, environmentID: String, scopeID: String, kind: NativeOutboxKind, payloadJSON: String, attachmentPaths: [String]) throws -> NativeOutboxEntryRecord {
            try inner.enqueueOutbox(entryID: entryID, clientRequestID: clientRequestID, environmentID: environmentID, scopeID: scopeID, kind: kind, payloadJSON: payloadJSON, attachmentPaths: attachmentPaths)
        }
        func listOutbox(environmentID: String, scopeID: String) throws -> [NativeOutboxEntryRecord] { try inner.listOutbox(environmentID: environmentID, scopeID: scopeID) }
        func ackOutboxDelivered(clientRequestID: String) throws { try inner.ackOutboxDelivered(clientRequestID: clientRequestID) }
        func cancelOutbox(entryID: String) throws -> Bool { try inner.cancelOutbox(entryID: entryID) }
        func retryOutbox(entryID: String) throws -> Bool { try inner.retryOutbox(entryID: entryID) }
        func pauseWrites() -> NativeLifecycleReport { inner.pauseWrites() }
        func quiesceAndClose(generation: UInt64, deadlineMs: UInt32) throws -> NativeQuiesceReport { try inner.quiesceAndClose(generation: generation, deadlineMs: deadlineMs) }
        func willEnterForeground() -> NativeLifecycleReport { inner.willEnterForeground() }
        func didBecomeActive() -> NativeLifecycleReport { inner.didBecomeActive() }
        func trimMemory() -> NativeTrimReport { inner.trimMemory() }
        func setInboundFrameHandler(_ handler: (@Sendable (String, String, String) -> Void)?) { inner.setInboundFrameHandler(handler) }
        func penHttpRequest(request: PenHttpRequest) async throws -> PenHttpUploadResponse { try await inner.penHttpRequest(request: request) }
    }

    private func makeHubWithRelayedFleetPeer() -> (client: LiveGoatCoreClient, bridge: RecordingRemoteClientBridge) {
        let bridge = RecordingRemoteClientBridge()
        let store = NativePairedMachineStore(
            backend: InMemoryKeychainBackend(),
            accessGroup: "test.b18.filechange.\(UUID().uuidString)"
        )
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: Self.hubEnvID,
                nodeID: Self.hubNodeID,
                displayName: "Hub Mac",
                remoteNoisePubB64: "bm9pc2VwdWI=",
                relays: ["https://relay.example"],
                direct: [],
                hostAddress: "hub.local",
                routeKindRaw: "penRelay"
            ),
        ])
        let client = LiveGoatCoreClient(
            bridge: bridge,
            machineStore: store,
            botSettingsHostStatusWaitTimeoutNanoseconds: 200_000_000,
            enableNetworkMonitor: false
        )
        client.lock.withLock {
            client.socketIDByEnv[Self.hubEnvID] = "sock-hub"
            client.connectionStatusByEnv[Self.hubEnvID] = .online
        }

        let emit: ([String: Any]) -> Void = { obj in
            bridge.inner.emitInboundFrame(
                environmentID: Self.hubEnvID,
                socketID: "sock-hub",
                rawJSON: LiveGoatCoreClientProjections.encodeJSON(obj)
            )
        }
        emit([
            "type": "phone_hello",
            "environmentId": Self.hubEnvID,
            "nodeId": Self.hubNodeID,
            "label": "Hub Mac",
            "trustLevel": "owner",
            "scopes": ["orchestration:read", "orchestration:operate", "filesystem:read"],
        ])
        emit([
            "type": "fleet",
            "machines": [
                [
                    "penNodeId": Self.peerNodeID,
                    "status": [
                        "machine": ["nodeId": Self.peerNodeID, "name": Self.peerName],
                        "state": "online",
                        "enabled": true,
                        "hidden": false,
                        "link": ["direct": false],
                    ],
                ],
            ],
        ])
        return (client, bridge)
    }
}
