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
        model.reviewSelection.select(sectionID: "working-tree", for: Support.thread)
        await model.load()
        XCTAssertEqual(model.visibleFiles.map(\.path), (1...120).map { "f\($0).txt" })
        XCTAssertNil(model.visibleParsedDiff.notice, "every file is listed, so nothing is missing")

        let waiting = try XCTUnwrap(model.visibleFiles.first { $0.path == "f73.txt" })
        let kept = try XCTUnwrap(model.visibleFiles.first { $0.path == "f3.txt" })
        XCTAssertTrue(waiting.isWaitingForPatch)
        model.longPressLine(file: kept, lineIndex: 1)
        async let first: Void = model.loadPatch(of: waiting)
        async let second: Void = model.loadPatch(of: waiting)
        _ = await (first, second)

        let pages = bridge.recordedRPCs.filter { $0.method == "vcs_patch" && $0.paramsJSON.contains("WORKTREE") }
            .compactMap { LiveGoatCoreClientProjections.parseJSONObject($0.paramsJSON)?["paths"] as? [String] }
        XCTAssertEqual(pages.count, 2, "a double tap asks once")
        XCTAssertEqual(pages.last, (51...100).map { "f\($0).txt" })
        XCTAssertEqual(model.visibleFiles.map(\.path), (1...120).map { "f\($0).txt" }, "the order stays the host's")
        let opened = try XCTUnwrap(model.visibleFiles.first { $0.path == "f73.txt" })
        XCTAssertEqual(opened.lineRows.last?.content, "new f73.txt")
        XCTAssertFalse(model.hunkRequests(for: opened).isEmpty || model.gitStatus?.capabilities.canWriteSourceControl != true)
        XCTAssertNotNil(model.pendingCommentRange, "loading files keeps a started range")
        XCTAssertEqual(model.visibleFiles.first { $0.path == "f3.txt" }?.id, kept.id)
    }

    @MainActor
    func testAnAnswerForAReplacedDiffIsDropped() async throws {
        let (client, bridge, _) = try await Support.makeClient()
        let old = Self.host(files: (1...60).map { "f\($0).txt" }, branch: false)
        bridge.rpcStructuredResponder = old
        let model = Support.makeReviewModel(client: await Support.gated(client))
        model.reviewSelection.select(sectionID: "working-tree", for: Support.thread)
        await model.load()
        bridge.rpcStructuredResponder = nil
        let before = bridge.recordedRPCs.count
        let late = Task { await model.loadPatch(of: try XCTUnwrap(model.visibleFiles.last)) }
        await waitUntilPolled("the page request") { bridge.recordedRPCs.count == before + 1 }
        let held = "req-\(bridge.recordedRPCs.count)"

        bridge.rpcStructuredResponder = Self.host(files: ["only.txt"], branch: false)
        await model.refresh()
        let reply = NativeClientChange.rpcResponseReceived(
            environmentID: "env-1", requestID: held, ok: true,
            resultJSON: Self.json(["patch": ["patch": Self.patch("f60.txt", "late"), "truncated": false]]), errorCode: nil, errorMessage: nil
        )
        bridge.triggerWake(with: NativeChangeBatch(changes: [reply], hasMore: false))
        try await late.value
        XCTAssertEqual(model.visibleFiles.map(\.path), ["only.txt"])
        XCTAssertEqual(model.selectedSection?.diff?.contains("late"), false)
    }

    func testACutPatchLosesItsMarkerAndItsIncompleteFile() {
        let asked = ["a.txt", "b.txt"].map { ThreadReviewFileStat(path: $0, additions: 1, deletions: 1) }
        let cut = ThreadReviewPatchPage(
            patch: Self.patch("a.txt", "one") + "diff --git a/b.txt b/b.txt\n--- a/b.txt\n+++ b/b.txt\n@@ -1,2 +1,2 @@\n ke\n\n[truncated]",
            truncated: true, asked: asked
        )
        XCTAssertEqual(cut.text, Self.patch("a.txt", "one"))
        XCTAssertEqual(cut.completePaths, ["a.txt"])
        let whole = ThreadReviewPatchPage(patch: Self.patch("a.txt", "one"), truncated: false, asked: asked)
        XCTAssertEqual(whole.completePaths, ["a.txt", "b.txt"])
        // The marker is a line of its own. Code that ends in the same word is code.
        for line in ["log [truncated]", "[truncated]"] {
            let code = ThreadReviewPatchPage(patch: Self.patch("a.txt", line), truncated: false, asked: asked)
            XCTAssertFalse(code.isCut, line)
            XCTAssertEqual(code.text, Self.patch("a.txt", line))
        }
    }

    /// Changes and turns first appear without a diff. That says nothing about their files, so their marks stay.
    @MainActor
    func testViewedMarksSurviveReopeningTheReview() async throws {
        let (client, bridge, _) = try await Support.makeClient()
        bridge.rpcStructuredResponder = Self.host()
        let gated = await Support.gated(client)
        let store = ThreadReviewSelectionStore()
        func open(_ section: String) async throws -> (ThreadReviewViewModel, ReviewRenderableFile) {
            let selection = ThreadReviewSelection()
            selection.select(sectionID: section, for: Support.thread)
            let model = ThreadReviewViewModel(
                thread: Support.thread, client: gated, preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
                reviewSelection: selection, selectionStore: store, commentStore: ThreadReviewCommentSelectionStore(),
                feedbackStore: ThreadGitActionFeedbackStore()
            )
            await model.load()
            return (model, try XCTUnwrap(model.visibleFiles.first))
        }
        for section in ["turn:1", "git:branch-range"] {
            let (first, file) = try await open(section)
            first.toggleFileViewed(file.id)
            let (again, same) = try await open(section)
            XCTAssertTrue(again.isFileViewed(same.id), section)
        }
    }

    /// The first file alone fills the answer, so no file of the page completes. The tapped one is then asked for alone.
    @MainActor
    func testAHugeFileDoesNotBlockTheFilesAfterIt() async throws {
        let (client, bridge, _) = try await Support.makeClient()
        let base = Self.host(files: ["huge.txt", "small.txt"], branch: false)
        bridge.rpcStructuredResponder = { method, raw in
            guard method == "vcs_patch", raw.contains("huge.txt") else { return base(method, raw) }
            return (true, Self.json(["patch": ["patch": "diff --git a/huge.txt b/huge.txt\n+x\n\n[truncated]", "truncated": true]]), nil, nil)
        }
        let model = Support.makeReviewModel(client: await Support.gated(client))
        model.reviewSelection.select(sectionID: "working-tree", for: Support.thread)
        await model.load()
        XCTAssertEqual(model.visibleFiles.map(\.isWaitingForPatch), [true, true])
        await model.loadPatch(of: model.visibleFiles[1])
        XCTAssertEqual(model.visibleFiles[1].lineRows.last?.content, "new small.txt")
        await model.loadPatch(of: model.visibleFiles[0])
        guard case .suppressed(let reason, _, _, let action) = model.visibleFiles[0].previewState else { return XCTFail("huge file") }
        XCTAssertEqual(reason, .tooLarge)
        XCTAssertNil(action, "asking again would get the same answer")
        XCTAssertNotNil(model.visibleParsedDiff.notice)
    }

    func testARenameAsksForBothNames() async throws {
        let (client, bridge, _) = try await Support.makeClient()
        bridge.rpcStructuredResponder = { method, _ in
            method == "vcs_diff"
                ? (true, #"{"diff":{"scope":"uncommitted","from":"a","to":"b","files":[{"path":"new.txt","previousPath":"old.txt","additions":0,"deletions":0}],"turns":[]}}"#, nil, nil)
                : (true, #"{"patch":{"patch":"","truncated":false}}"#, nil, nil)
        }
        _ = try await client.loadThreadReview(thread: Support.thread)
        XCTAssertEqual(try Support.params(bridge, method: "vcs_patch")["paths"] as? [String], ["old.txt", "new.txt"])
    }

    // MARK: - I01 Turns without a diff

    @MainActor
    private func openedReview(_ selection: String?, _ responder: @escaping Responder) async throws -> ThreadReviewViewModel {
        let (client, bridge, _) = try await Support.makeClient()
        bridge.rpcStructuredResponder = responder
        let model = Support.makeReviewModel(client: await Support.gated(client))
        model.reviewSelection.select(sectionID: selection, for: Support.thread)
        await model.load()
        return model
    }

    @MainActor
    func testATurnWithoutADiffStaysOpenAndSaysWhy() async throws {
        let running = try await openedReview("run:run-3", Self.host())
        XCTAssertEqual(running.selectedSection?.id, "turn:3")
        XCTAssertEqual(running.selectedSectionProblem, ThreadReviewSectionL10n.turnStillRunning())
        XCTAssertEqual(running.sectionMenu.latestTurn?.id, "turn:2", "the menu lists turns with a diff")

        let unknown = try await openedReview("run:gone", Self.host())
        XCTAssertEqual(unknown.selectedSection?.runID, "gone")
        XCTAssertEqual(unknown.selectedSectionProblem, ThreadReviewSectionL10n.noCheckpoint())
        XCTAssertTrue(unknown.visibleFiles.isEmpty)

        let empty = try await openedReview("run:", Self.host())
        XCTAssertEqual(empty.selectedSection?.kind, .branchRange, "a card without a run names no turn")
    }

    /// The host answers an unknown run with its newest turn. That diff must not show as the asked turn.
    @MainActor
    func testAnotherTurnsAnswerIsRefused() async throws {
        let base = Self.host()
        let model = try await openedReview("turn:1") { method, raw in
            base(method, raw.replacingOccurrences(of: "run-1", with: "run-9"))
        }
        XCTAssertEqual(model.selectedSection?.id, "turn:1")
        XCTAssertTrue(model.visibleFiles.isEmpty)
        XCTAssertEqual(model.selectedSectionProblem, ThreadReviewSectionL10n.noCheckpoint())
    }

    @MainActor
    func testACleanBranchOpensTheLatestTurn() async throws {
        let model = try await openedReview(nil, Self.host(files: [], branch: false))
        XCTAssertEqual(model.selectedSection?.id, "turn:2")
        XCTAssertEqual(model.visibleFiles.map(\.path), ["turn2.txt"])
    }

    // MARK: - I11 Saved comments

    @MainActor
    func testSavedCommentsShowOnTheirLinesUntilTheDiffMovesOn() async throws {
        let key = try XCTUnwrap(ThreadReviewSavedComments.draftKey(for: Support.thread))
        defer { ComposerDraftStore.live.setDraft("", attachments: [], for: key) }
        ComposerDraftStore.live.setDraft("", attachments: [], for: key)
        let model = try await openedReview("working-tree", Self.host())
        let file = try XCTUnwrap(model.visibleFiles.first)
        let target = ReviewCommentTarget(
            sectionId: "working-tree", sectionTitle: "Working tree", filePath: file.path, lines: file.lineRows, startIndex: 1, endIndex: 2
        )
        let block = ReviewCommentFormatter.formatCommentContext(target: target, comment: "Why this?")
        ComposerDraftStore.live.setDraft("Notes\n\n" + block, attachments: [], for: key)
        model.draftChanged(key: "another draft")
        XCTAssertTrue(model.savedComments(in: file).isEmpty)
        model.draftChanged(key: key)
        XCTAssertEqual(model.savedComments(in: file).byLineIndex[2]?.map(\.text), ["Why this?"])
        XCTAssertEqual(model.pendingReviewCommentCount, 1)

        let moved = ReviewRenderableFile(id: file.id, path: file.path, additions: 1, deletions: 0, rows: [
            .line(.init(id: "r0", change: .add, oldLineNumber: nil, newLineNumber: 1, content: "x")),
            .line(.init(id: "r1", change: .add, oldLineNumber: nil, newLineNumber: 2, content: "y")),
            .line(.init(id: "r2", change: .add, oldLineNumber: nil, newLineNumber: 3, content: "z")),
        ])
        let placement = model.savedComments(in: moved)
        XCTAssertTrue(placement.byLineIndex.isEmpty, "never on a line it was not written for")
        XCTAssertEqual(placement.fileLevel.count, 1)
    }

    /// P0-03 with a live connection: only the draft changes.
    func testReviewCommentIsNeverSentWhileConnected() async throws {
        let (client, bridge, _) = try await Support.makeClient()
        let thread = GoatThreadRef(environmentId: "env-1", threadId: "thr-b23-online")
        let key = try XCTUnwrap(ThreadReviewSavedComments.draftKey(for: thread))
        defer { ComposerDraftStore.live.setDraft("", attachments: [], for: key) }
        // The drain queue sends the first frame just after the connection opens.
        await client.waitForDrainIdle()
        let (calls, frames) = (bridge.recordedRPCs.count, bridge.rawFramesSent.count)
        try await Support.gated(client).appendReviewCommentDraft(thread: thread, formattedComment: "Only a draft")
        XCTAssertEqual(ComposerDraftStore.live.draft(for: key)?.text, "Only a draft")
        await client.waitForDrainIdle()
        XCTAssertEqual(bridge.recordedRPCs.count, calls)
        XCTAssertEqual(bridge.rawFramesSent.count, frames)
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
