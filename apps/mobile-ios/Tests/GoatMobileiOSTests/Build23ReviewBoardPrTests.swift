import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 23 lane L3: branch, latest turn and past turn diffs, files past the first 50, saved and offline review
/// comments, lazy pull request diffs, board times and replies, Clear all, linked pull request details, fast-forward.
final class Build23ReviewBoardPrTests: XCTestCase {
    typealias Support = Build22GitWorktreesFilesTests
    typealias Responder = @Sendable (String, String) -> (ok: Bool, resultJSON: String?, errorCode: String?, error: String?)

    static func json(_ value: [String: Any]) -> String { LiveGoatCoreClientProjections.encodeJSON(value) }

    static func patch(_ path: String, _ line: String) -> String {
        "diff --git a/\(path) b/\(path)\n--- a/\(path)\n+++ b/\(path)\n@@ -1,2 +1,2 @@\n keep\n-old\n+\(line)\n"
    }

    static var turns: [[String: Any]] { [
        ["turn": 0, "runId": NSNull(), "status": "ready", "capturedAt": "2026-12-20T00:00:00Z"],
        ["turn": 1, "runId": "run-1", "status": "ready", "capturedAt": "2026-12-20T00:01:00Z",
         "files": ["count": 1, "additions": 1, "deletions": 1]],
        ["turn": 2, "runId": "run-2", "status": "ready", "capturedAt": "2026-12-20T00:02:00Z",
         "files": ["count": 2, "additions": 3, "deletions": 1]],
        ["turn": 3, "runId": "run-3", "status": "running", "capturedAt": "2026-12-20T00:03:00Z"],
    ] }

    /// Answers like the host: every list names its scope and the thread's turns.
    static func host(files: [String] = ["a.txt"], branch: Bool = true) -> Responder {
        { method, raw in
            let params = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
            switch method {
            case "git_status":
                return (true, #"{"gitStatus":{"isRepo":true,"refName":"feat/x"}}"#, nil, nil)
            case "vcs_diff":
                let scope = params["scope"] as? String ?? ""
                var diff: [String: Any] = ["scope": scope, "state": "ready", "turns": turns, "files": [], "from": "f", "to": "t"]
                switch scope {
                case "uncommitted":
                    diff["from"] = "HEAD"
                    diff["to"] = "WORKTREE"
                    diff["files"] = files.map { ["path": $0, "previousPath": NSNull(), "additions": 1, "deletions": 1] as [String: Any] }
                case "branch" where branch:
                    diff["from"] = "BASE"
                    diff["to"] = "TIP"
                    diff["baseRef"] = "origin/main"
                    diff["headRef"] = "feat/x"
                    diff["files"] = [["path": "branch.txt", "additions": 1, "deletions": 1]]
                case "turn":
                    let run = params["runId"] as? String ?? "run-2"
                    // An unknown run answers with the newest turn (lists.rs turn_list).
                    let turn = run == "run-1" ? 1 : 2
                    diff["runId"] = "run-\(turn)"
                    diff["turn"] = turn
                    diff["from"] = "T\(turn)-from"
                    diff["to"] = "T\(turn)-to"
                    diff["files"] = [["path": "turn\(turn).txt", "additions": 1, "deletions": 1]]
                default: break
                }
                return (true, json(["diff": diff]), nil, nil)
            case "vcs_patch":
                let paths = params["paths"] as? [String] ?? []
                let text = paths.map { patch($0, "new \($0)") }.joined()
                return (true, json(["patch": ["patch": text, "truncated": false]]), nil, nil)
            default:
                return (true, "{}", nil, nil)
            }
        }
    }

    // MARK: - I01 Sections

    func testReviewListsReadyTurnsNewestFirst() async throws {
        let (client, bridge, _) = try await Support.makeClient()
        bridge.rpcStructuredResponder = Self.host()
        let review = try await client.loadThreadReview(thread: Support.thread)
        XCTAssertEqual(review.sections.filter { $0.kind == .turn }.map(\.id), ["turn:2", "turn:1"], "no turn 0, no running turn")
    }

    @MainActor
    func testTappingAPastTurnOpensThatTurnsDiff() async throws {
        let (client, bridge, _) = try await Support.makeClient()
        bridge.rpcStructuredResponder = Self.host()
        let model = Support.makeReviewModel(client: await Support.gated(client))
        model.reviewSelection.select(sectionID: "turn:1", for: Support.thread)
        await model.load()
        XCTAssertEqual(model.selectedSection?.id, "turn:1")
        XCTAssertEqual(model.visibleFiles.map(\.path), ["turn1.txt"])
        let asked = bridge.recordedRPCs.filter { $0.method == "vcs_diff" && $0.paramsJSON.contains("\"turn\"") }
        XCTAssertEqual(asked.count, 1)
        XCTAssertEqual(asked.first?.paramsJSON.contains("run-1"), true)
    }

    @MainActor
    func testChangesShowsTheBranchDiff() async throws {
        let (client, bridge, _) = try await Support.makeClient()
        bridge.rpcStructuredResponder = Self.host()
        let model = Support.makeReviewModel(client: await Support.gated(client))
        await model.load()
        XCTAssertEqual(model.sectionMenu.branchChanges?.id, "git:branch-range")
        XCTAssertEqual(model.selectedSection?.kind, .branchRange)
        XCTAssertEqual(model.visibleFiles.map(\.path), ["branch.txt"])
    }

    // MARK: - I10 More than 50 files

    /// The host's checkpoint item has a run and no turn number, so a live card can only name the run.
    @MainActor
    func testTappingALiveCardOpensItsTurnByRun() async throws {
        let (client, bridge, _) = try await Support.makeClient()
        bridge.rpcStructuredResponder = Self.host()
        let model = Support.makeReviewModel(client: await Support.gated(client))
        model.reviewSelection.select(sectionID: "run:run-1", for: Support.thread)
        await model.load()
        XCTAssertEqual(model.selectedSection?.id, "turn:1")
        XCTAssertEqual(model.visibleFiles.map(\.path), ["turn1.txt"])
    }

    @MainActor
    func testEveryFilePastTheFirstFiftyIsListed() async throws {
        let (client, bridge, _) = try await Support.makeClient()
        bridge.rpcStructuredResponder = Self.host(files: (1...120).map { "f\($0).txt" }, branch: false)
        let model = Support.makeReviewModel(client: await Support.gated(client))
        await model.load()
        XCTAssertEqual(model.visibleFiles.map(\.path), (1...120).map { "f\($0).txt" })
    }

    // MARK: - I16 Offline draft (P0-03)

    func testReviewCommentIsSavedToTheDraftWhileDisconnectedAndNeverSent() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: "env-1", nodeID: "node-1", displayName: "Studio",
                remoteNoisePubB64: Data(repeating: 0x42, count: 32).base64EncodedString(),
                relays: [], direct: [], hostAddress: "", routeKindRaw: "tailscale_direct"
            ),
        ])
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        let thread = GoatThreadRef(environmentId: "env-1", threadId: "thr-b23-offline")
        let key = ComposerDraftStore.key(environmentID: "env-1", threadID: "env-1::thr-b23-offline")
        defer { ComposerDraftStore.live.setDraft("", attachments: [], for: key) }
        ComposerDraftStore.live.setDraft("Existing words", attachments: [], for: key)

        try await client.appendReviewCommentDraft(thread: thread, formattedComment: "Rename this")

        XCTAssertEqual(ComposerDraftStore.live.draft(for: key)?.text, "Existing words\n\nRename this")
        XCTAssertTrue(bridge.recordedRPCs.isEmpty, "P0-03: a review comment never reaches the host by itself")
        XCTAssertTrue(bridge.rawFramesSent.isEmpty)
    }

    // MARK: - I09 Board times and replies

    static func event(_ id: String, seq: Int, kind: String, author: String = "m1", replyTo: String? = nil, urgent: Bool = false) -> [String: Any] {
        var event: [String: Any] = [
            "boardId": "brd_1", "epoch": "e1", "seq": seq, "eventId": id, "kind": kind, "text": "text \(id)",
            "author": ["kind": "member", "memberId": author], "to": [], "rootEventId": replyTo ?? id, "hop": 0,
            "membershipGeneration": 1, "urgent": urgent, "attachmentIds": [], "provenance": ["kind": "local"],
            "createdAt": "2026-12-20T03:0\(seq % 10):00Z",
        ]
        if let replyTo { event["replyTo"] = replyTo }
        return event
    }

    func testBoardPostsKeepTheirReplyLinkAndDropJustNow() throws {
        let raw = Self.json([
            "boardId": "brd_1", "epoch": "e1", "highWater": 2,
            "events": [Self.event("ev1", seq: 1, kind: "ask"), Self.event("ev2", seq: 2, kind: "answer", replyTo: "ev1")],
            "members": [["memberId": "m1", "alias": "worker", "active": true, "status": "working"]],
        ])
        let board = try XCTUnwrap(MobileWireBoardProjector.projectBoardReadResult(rawJSON: raw, threadID: "thr-1")).snapshot
        XCTAssertEqual(board.posts.map(\.replyToSeq), [nil, 1])
        XCTAssertFalse(board.posts.contains { $0.timestampLabel == "Just now" })
    }

    // MARK: - I13 Linked pull requests, I18 fast-forward

    static func pullRequest(_ number: Int, head: String, base: String) -> [String: Any] {
        [
            "host": "github.com", "repository": "goat-si/goat", "number": number,
            "url": "https://github.com/goat-si/goat/pull/\(number)", "state": "open", "title": "PR \(number)",
            "headBranch": head, "baseBranch": base, "isDraft": false, "updatedAt": "2026-12-20T06:00:00Z",
            "syncedAt": "2026-12-20T06:01:00Z", "author": ["login": "jun"], "reviewDecision": "approved",
            "checksState": "failing", "mergeability": "conflicting", "watching": true,
        ]
    }

    func testLinkedPullRequestsKeepChecksReviewAuthorStackAndUpdatedTime() throws {
        let links = LiveGoatCoreClient.parseThreadLinkedPullRequests(
            ["threadPullRequest": ["pullRequests": [
                Self.pullRequest(11, head: "b", base: "a"), Self.pullRequest(10, head: "a", base: "main"),
            ]]],
            environmentID: "env-1", projectID: "p"
        )
        let top = try XCTUnwrap(links.first { $0.number == 11 })
        XCTAssertEqual(top.checksState, .failing)
        XCTAssertEqual(top.reviewDecision, .approved)
        XCTAssertEqual(top.author?.login, "jun")
        XCTAssertEqual(top.mergeability, .conflicting)
        XCTAssertGreaterThan(top.updatedAtMs ?? 0, 0)
        XCTAssertEqual(top.stack, PullRequestStackPosition(position: 2, total: 2))
        XCTAssertEqual(top.depth, 1)
        XCTAssertFalse(top.canLink || top.canEdit, "phones may not link or unlink")
    }

    func testLinkAndUnlinkAreNotOffered() throws {
        let sheet = try Support.source("Features/PRs/ThreadPullRequestsSheetView.swift")
        let overview = try Support.source("Features/Git/GitOverviewSheetView.swift")
        let section = try Support.source("Features/Git/GitOverviewLinkedPullRequestsSection.swift")
        for text in ["linkThreadPullRequest", "unlinkThreadPullRequest", "Unlink from thread", "Link pull request"] {
            XCTAssertFalse(sheet.contains(text), text)
        }
        XCTAssertFalse(overview.contains("linkPullRequest(") || overview.contains("unlinkPullRequest("))
        XCTAssertFalse(section.contains("onUnlink"))
    }

    func testFastForwardMergeIsKept() {
        let parsed = LiveGoatCoreClient.parsePullRequestCapabilities(
            ["capabilities": ["mergeMethods": ["squash", "fast-forward"], "actions": ["merge"]]],
            fallbackEntryCanWrite: true, scopeCanWrite: true
        )
        XCTAssertEqual(parsed.capabilities.allowedMergeMethods.map(LiveGoatCoreClient.wireMergeMethod), ["squash", "fast-forward"])
    }
}
