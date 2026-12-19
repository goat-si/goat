import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Turn artifact projection cases moved unchanged from the retired Wave10FArtifactsTests.swift: they cover
/// TurnArtifactModels.swift, which the feed chip (TurnArtifactCardView.swift, lane S7) uses.
final class TurnArtifactProjectionTests: XCTestCase {
    func testTurnArtifactProjectorExtractsDeduplicatesResolvesPendingAndExcludesRemoteThreads() {
        let activities = [
            // 1. goat_call artifact.create returning v1 wrapped in status=ok envelope
            GoatTurnToolActivity(
                sourceItemId: "item_1",
                runId: "run_a",
                toolName: "mcp_goat_goat_call",
                inputJSON: #"{"path":"artifact.create","args":{"title":"Latency Spec","kind":"markdown"}}"#,
                outputJSON: #"{"status":"ok","value":{"artifact":{"artifactId":"art_abc123","title":"Latency Spec","kind":"markdown","latestVersion":1},"version":{"version":1}}}"#
            ),
            // 2. goat_call artifact.update in same run without output payload -> derives expectedVersion + 1 == 2 and deduplicates
            GoatTurnToolActivity(
                sourceItemId: "item_2",
                runId: "run_a",
                toolName: "goat_call",
                inputJSON: #"{"path":"artifact.update","args":{"artifactId":"art_abc123","expectedVersion":1}}"#,
                outputJSON: nil
            ),
            // 3. Direct tool name with content[0].text JSON envelope
            GoatTurnToolActivity(
                sourceItemId: "item_3",
                runId: "run_a",
                toolName: "mcp__goat_artifact_promote",
                inputJSON: #"{"title":"Burn Chart","kind":"chart_json"}"#,
                outputJSON: #"{"content":[{"text":"{\"artifact\":{\"artifactId\":\"art_chart99\",\"title\":\"Burn Chart\",\"kind\":\"chart_json\",\"latestVersion\":3}}"}]}"#
            ),
            // 4. Failed tool call (isError: true) -> must be ignored
            GoatTurnToolActivity(
                sourceItemId: "item_err",
                runId: "run_a",
                toolName: "goat_call",
                inputJSON: #"{"path":"artifact.create","args":{"title":"Failed"}}"#,
                outputJSON: #"{"isError":true,"artifact":{"artifactId":"art_bad1"}}"#
            ),
            // 5. Pending create item whose output has not yet been fetched (resolved later via resolvePendingItem)
            GoatTurnToolActivity(
                sourceItemId: "item_pending",
                runId: "run_b",
                toolName: "goat_call",
                inputJSON: #"{"path":"artifact.create","args":{"title":"Pending Diagram","kind":"mermaid"}}"#,
                outputJSON: nil
            ),
        ]

        let grouped = GoatTurnArtifactProjector.collectByRun(
            activities: activities,
            threadId: "thr_local_1",
            machineName: "mac-studio"
        )
        let runA = grouped["run_a"] ?? []
        XCTAssertEqual(runA.count, 2)
        XCTAssertEqual(runA[0].artifactId, "art_abc123")
        XCTAssertEqual(runA[0].title, "Latency Spec")
        XCTAssertEqual(runA[0].version, 2)
        XCTAssertEqual(runA[0].changeStatus, .updated)

        XCTAssertEqual(runA[1].artifactId, "art_chart99")
        XCTAssertEqual(runA[1].kind, .chartJson)
        XCTAssertEqual(runA[1].version, 3)
        XCTAssertEqual(runA[1].changeStatus, .saved)

        // Pending item recovers once detail output arrives
        let pending = try? XCTUnwrap(grouped["run_b"]?.first)
        XCTAssertEqual(pending?.isResolved, false)
        XCTAssertEqual(pending?.pendingSourceItemId, "item_pending")
        let recovered = pending.flatMap {
            GoatTurnArtifactProjector.resolvePendingItem(
                $0,
                from: #"{"structuredContent":{"artifact":{"artifactId":"art_mmd77","title":"Pending Diagram","kind":"mermaid","latestVersion":1}}}"#
            )
        }
        XCTAssertEqual(recovered?.artifactId, "art_mmd77")
        XCTAssertEqual(recovered?.version, 1)
        XCTAssertEqual(recovered?.isResolved, true)

        // Remote-machine thread IDs MUST be excluded (turnArtifactCards.tsx:12)
        XCTAssertTrue(GoatTurnArtifactProjector.isRemoteMachineThreadID("goat2-remote:node%2D1:thr_remote"))
        XCTAssertFalse(GoatTurnArtifactProjector.isRemoteMachineThreadID("thr_local_1"))
        let remoteGrouped = GoatTurnArtifactProjector.collectByRun(
            activities: activities,
            threadId: "goat2-remote:node-1:thr_remote"
        )
        XCTAssertTrue(remoteGrouped.isEmpty)
    }

    @MainActor
    func testGoatCallAliasesNameArgumentsToolInputResourceVerbAndConflictRejection() {
        let activities = [
            // {name, arguments} alias
            GoatTurnToolActivity(
                sourceItemId: "alias_1",
                runId: "run_alias",
                toolName: "goat_call",
                inputJSON: #"{"name":"artifact.create","arguments":{"title":"From Name Alias","kind":"markdown"}}"#,
                outputJSON: #"{"artifact":{"artifactId":"art_alias1","title":"From Name Alias","kind":"markdown","latestVersion":1}}"#
            ),
            // {tool, input} alias
            GoatTurnToolActivity(
                sourceItemId: "alias_2",
                runId: "run_alias",
                toolName: "goat_call",
                inputJSON: #"{"tool":"artifact.update","input":{"artifactId":"art_alias2","title":"From Tool Alias","expectedVersion":2}}"#,
                outputJSON: nil
            ),
            // {resource, verb, args} alias
            GoatTurnToolActivity(
                sourceItemId: "alias_3",
                runId: "run_alias",
                toolName: "goat_call",
                inputJSON: #"{"resource":"artifact","verb":"promote","args":{"title":"From Resource Verb","kind":"svg"}}"#,
                outputJSON: #"{"artifact":{"artifactId":"art_alias3","title":"From Resource Verb","kind":"svg","latestVersion":1}}"#
            ),
            // Conflicting aliases -> must be rejected
            GoatTurnToolActivity(
                sourceItemId: "alias_conflict",
                runId: "run_alias",
                toolName: "goat_call",
                inputJSON: #"{"path":"artifact.create","name":"artifact.delete","args":{"title":"Conflict"}}"#,
                outputJSON: #"{"artifact":{"artifactId":"art_bad9","title":"Conflict","latestVersion":1}}"#
            ),
        ]

        let grouped = GoatTurnArtifactProjector.collectByRun(activities: activities, threadId: "thr_local")
        let items = grouped["run_alias"] ?? []
        XCTAssertEqual(items.map(\.artifactId), ["art_alias1", "art_alias2", "art_alias3"])
        XCTAssertEqual(items[1].version, 3)
        XCTAssertEqual(items[2].changeStatus, .saved)

        // Stack view forwards resolver cleanly
        let stack = TurnArtifactCardsStackView(
            runId: "run_alias",
            threadId: "thr_local",
            activities: activities,
            resolveOutput: { _ in nil },
            onOpen: { _ in }
        )
        XCTAssertEqual(stack.items.count, 3)
        XCTAssertNotNil(stack.resolveOutput)

        // Boolean true vs integer 1 in conflicting args aliases must be rejected
        let boolVsIntConflict = [
            GoatTurnToolActivity(
                sourceItemId: "alias_bool_int",
                runId: "run_bool_int",
                toolName: "goat_call",
                inputJSON: #"{"path":"artifact.create","args":{"title":"A","flag":true},"arguments":{"title":"A","flag":1}}"#,
                outputJSON: #"{"artifact":{"artifactId":"art_bool1","title":"A","kind":"markdown","latestVersion":1}}"#
            ),
        ]
        XCTAssertTrue(GoatTurnArtifactProjector.collectByRun(activities: boolVsIntConflict, threadId: "thr_local").isEmpty)
    }

    func testTurnArtifactItemSummaryShowsSupersededLatestVersionAndQuietStatus() {
        let item = GoatTurnArtifactItem(
            artifactId: "art_q4_latency",
            title: "Q4 Pen Relay Latency Report",
            kind: .markdown,
            version: 2,
            latestVersion: 3,
            machineName: "mac-studio",
            changeStatus: .updated
        )
        XCTAssertEqual(item.detailSummary, "Markdown · v2 · v3 latest · mac-studio")
        XCTAssertEqual(item.changeStatus.quietLabel, "Updated")
        XCTAssertEqual(GoatArtifactChangeStatus.created.quietLabel, "Created")
        XCTAssertEqual(GoatArtifactChangeStatus.saved.quietLabel, "Saved")
        XCTAssertEqual(GoatArtifactChangeStatus.offline.quietLabel, "Offline")
    }
}
