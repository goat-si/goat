import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Board attention and times, linked pull request stacks and the lazy pull request diff.
extension Build23ReviewBoardPrTests {
    private static func post(
        _ seq: Int, _ kind: ThreadBoardPostKind = .question, by author: String = "m1", root: Int? = nil, emergency: Bool = false
    ) -> ThreadBoardPost {
        ThreadBoardPost(
            id: "ev\(seq)", seq: seq, authorID: author, authorName: author, kind: kind, body: "text \(seq)",
            rootEventID: root.map { "ev\($0)" }, isEmergency: emergency
        )
    }

    private static func member(_ id: String, active: Bool = true, status: ThreadBoardMemberStatus = .waiting) -> ThreadBoardMember {
        ThreadBoardMember(id: id, alias: id, status: active ? status : .departed, isActive: active)
    }

    private static func stale(_ posts: [ThreadBoardPost], _ members: [ThreadBoardMember]) -> [Int] {
        ThreadBoardAttention.linked(posts, members: members).filter(\.isStaleAttention).map(\.seq)
    }

    // MARK: - I17 Clear all

    func testOnlyItemsOfAuthorsWhoFinishedOrLeftAreStale() {
        XCTAssertEqual(Self.stale([Self.post(1), Self.post(2, .done), Self.post(3)], [Self.member("m1", status: .done)]), [1],
                       "a question after done still waits")
        XCTAssertEqual(Self.stale([Self.post(1, by: "gone"), Self.post(2)], [Self.member("gone", active: false), Self.member("m1")]), [1])
        XCTAssertEqual(Self.stale([Self.post(1, by: "back")], [Self.member("back", active: false), Self.member("back")]), [],
                       "any active row means the author is here")
        XCTAssertEqual(Self.stale([Self.post(1, .urgent, by: "gone"), Self.post(2, .urgent, by: "gone", emergency: true)],
                                  [Self.member("gone", active: false)]), [1], "blocked can go, an emergency never")
        XCTAssertEqual(Self.stale([Self.post(1, by: "gone"), Self.post(2, by: "m1", root: 1)],
                                  [Self.member("gone", active: false), Self.member("m1")]), [], "the conversation is still open")
    }

    private actor BoardService: ThreadBoardServiceProtocol {
        let board: ThreadBoardSnapshot
        let refusing: Set<String>
        private(set) var asked: [String] = []

        init(_ board: ThreadBoardSnapshot, refusing: Set<String> = []) {
            self.board = board
            self.refusing = refusing
        }

        func fetchBoard(threadID: String) async throws -> ThreadBoardSnapshot { board }
        func postMessage(boardID: String, draft: ThreadBoardPostDraft, clientRequestID: String) async throws -> ThreadBoardPost {
            throw ThreadBoardError.readOnly
        }
        func resolvePost(boardID: String, postID: String) async throws -> ThreadBoardPost {
            asked.append(postID)
            if refusing.contains(postID) { throw ThreadBoardError.forbidden }
            // What the live service answers when it does not hold the post.
            return ThreadBoardPost(id: postID, seq: 0, authorID: "owner", authorName: "Resolved", kind: .update, body: "", isResolved: true)
        }
    }

    private static var mixedBoard: ThreadBoardSnapshot {
        ThreadBoardSnapshot(
            boardID: "brd", threadID: "thr", title: "Board",
            members: [member("gone", active: false), member("m1"), member("finished")],
            posts: [post(1, by: "gone"), post(2), post(3, .urgent, by: "gone", emergency: true), post(4, .urgent, by: "gone"),
                    post(5, by: "finished"), post(6, .done, by: "finished")]
        )
    }

    @MainActor
    func testClearAllResolvesStaleItemsOnly() async {
        let service = BoardService(Self.mixedBoard)
        let model = ThreadBoardViewModel(threadID: "thr", service: service)
        await model.load()
        XCTAssertEqual(model.staleAttention.map(\.seq), [1, 4, 5])
        XCTAssertEqual(model.urgentEscalations.map(\.seq), [3])
        XCTAssertEqual(model.actionableAttentionCount, 2)

        let cleared = await model.clearStaleAttention()
        let asked = await service.asked
        XCTAssertEqual(cleared, 3)
        XCTAssertEqual(asked, ["ev1", "ev4", "ev5"])
        XCTAssertTrue(model.staleAttention.isEmpty)
        XCTAssertEqual(model.snapshot?.posts.map(\.body), (1...6).map { "text \($0)" }, "a bare receipt never blanks a post")
        XCTAssertEqual(model.actionableAttentionCount, 2)
    }

    @MainActor
    func testClearAllStopsAtARefusal() async {
        let service = BoardService(Self.mixedBoard, refusing: ["ev4"])
        let model = ThreadBoardViewModel(threadID: "thr", service: service)
        await model.load()
        let cleared = await model.clearStaleAttention()
        let asked = await service.asked
        XCTAssertEqual(cleared, 1)
        XCTAssertEqual(asked, ["ev1", "ev4"])
        XCTAssertEqual(model.staleAttention.map(\.seq), [4, 5])
        XCTAssertNotNil(model.actionErrorMessage)
        XCTAssertFalse(model.isClearingStaleAttention)
    }

    @MainActor
    func testALiveDonePostMakesEarlierQuestionsStale() async {
        let board = ThreadBoardSnapshot(boardID: "brd", threadID: "thr", title: "Board", members: [Self.member("m1")], posts: [Self.post(1)])
        let model = ThreadBoardViewModel(threadID: "thr", service: BoardService(board))
        await model.load()
        XCTAssertEqual(model.actionableAttentionCount, 1)
        model.applyLiveUpdate(.postUpserted(Self.post(2, .done)))
        XCTAssertEqual(model.staleAttention.map(\.seq), [1])
        XCTAssertEqual(model.actionableAttentionCount, 0)
        XCTAssertEqual(model.count(for: .unresolved), 0)
    }

    // MARK: - I09 Live reads, replies and times

    func testTheLiveBoardAsksForMembersWhoLeftAndSendsReplies() async throws {
        let wire = try await Build22BoardAndTerminalParityTests().makeWire { name, params in
            let input = (params["action"] as? [String: Any])?["input"] as? [String: Any]
            switch name {
            case "members":
                // The host leaves out members who left unless it is asked for them.
                let gone = #"{"memberId":"bmb_gone","threadKey":"thr-gone","active":false,"status":"waiting"}"#
                let rows = input?["includeInactive"] as? Bool == true ? gone : ""
                return (true, #"{"boardAction":{"action":"members","result":{"boardId":"brd_thr-owner","members":[\#(rows)]}}}"#, nil, nil)
            case "read":
                return (true, Self.json(["boardAction": ["action": "read", "result": [
                    "boardId": "brd_thr-owner", "epoch": "bep_1", "highWater": 1,
                    "events": [Self.event("ev1", seq: 1, kind: "ask", author: "bmb_gone")],
                ]]]), nil, nil)
            default: return nil
            }
        }
        let board = try await wire.service.fetchBoard(threadID: "\(Build22BoardAndTerminalParityTests.env)::thr-owner")
        XCTAssertEqual(board.posts.map(\.isStaleAttention), [true])
        XCTAssertNotNil(board.posts.first?.createdAt)

        _ = try? await wire.service.postMessage(
            boardID: board.boardID, draft: ThreadBoardPostDraft(body: "Yes", kind: .answer, replyToSeq: 1), clientRequestID: "c1"
        )
        let sent = try XCTUnwrap(wire.sent().first { $0.name == "post" })
        XCTAssertEqual(((sent.params["action"] as? [String: Any])?["input"] as? [String: Any])?["replyTo"] as? String, "ev1")
    }

    func testBoardTimesAreRealAndNeverGoStale() throws {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = try XCTUnwrap(TimeZone(identifier: "UTC"))
        let now = try XCTUnwrap(LiveThreadRuntimeStore.parseRFC3339("2026-12-20T12:00:00Z"))
        let locale = Locale(identifier: "en_US")
        let today = try XCTUnwrap(LiveThreadRuntimeStore.parseRFC3339("2026-12-20T03:04:05.678Z"))
        let earlier = try XCTUnwrap(LiveThreadRuntimeStore.parseRFC3339("2026-12-18T03:04:00Z"))
        let label = ThreadBoardL10n.time(today, now: now, locale: locale, calendar: calendar)
        XCTAssertTrue(label.contains("3:04") && !label.contains("Dec"), label)
        let old = ThreadBoardL10n.time(earlier, now: now, locale: locale, calendar: calendar)
        XCTAssertTrue(old.contains("Dec 18") && old.contains("3:04"), old)
        XCTAssertEqual(ThreadBoardL10n.time(of: Self.post(1)), "", "no time is better than a wrong one")
        XCTAssertEqual(ThreadBoardL10n.clearAll(locale: Locale(identifier: "ko_KR")), "모두 지우기")
    }

    // MARK: - I13 Stacks and Git overview rows

    func testStacksComeFromBranchesAndLoopsAreNoStack() {
        typealias Layer = LinkedPullRequestStack.Layer
        let places = LinkedPullRequestStack.places([
            Layer(repository: "r", head: "c", base: "b"), Layer(repository: "r", head: "a", base: "main"),
            Layer(repository: "r", head: "b", base: "a"), Layer(repository: "other", head: "x", base: "a"),
        ])
        XCTAssertEqual(places.map(\.depth), [2, 0, 1, 0])
        XCTAssertEqual(places.map { $0.stack?.total }, [3, 3, 3, nil])
        let loop = LinkedPullRequestStack.places([Layer(repository: "r", head: "a", base: "b"), Layer(repository: "r", head: "b", base: "a")])
        XCTAssertEqual(loop, [.init(), .init()])
    }

    func testGitOverviewRowsGainTheHostsDetails() throws {
        let record = try XCTUnwrap(LiveGoatCoreClient.parseThreadLinkedPullRequests(
            ["pullRequests": [Self.pullRequest(10, head: "a", base: "main")]], environmentID: "env-1", projectID: "p"
        ).first)
        let known = ThreadGitLinkedPullRequest(repository: "goat-si/goat", number: 10, url: record.url, additions: 4, isWatching: true)
        let row = try XCTUnwrap(ThreadGitLinkedPullRequest.adding([record], to: [known]).first)
        XCTAssertEqual(row.checks, .failing)
        XCTAssertEqual(row.reviewDecision, .approved)
        XCTAssertEqual(row.author?.login, "jun")
        XCTAssertTrue(row.hasConflicts && row.isWatching && row.isOpen)
        XCTAssertEqual(row.additions, 4, "missing counts keep the known ones")
        XCTAssertNotNil(row.updatedAtMs)
    }

    // MARK: - I08 Lazy pull request diff

    private static func file(_ path: String, lines: Int) -> DiffFileDetail {
        DiffFileDetail(
            summary: DiffFileSummaryItem(path: path, status: .modified, additions: lines, deletions: 0),
            hunks: [DiffHunkItem(header: "@@ -0,0 +1,\(lines) @@", oldStart: 0, oldCount: 0, newStart: 1, newCount: lines, lines: (1...lines).map {
                DiffLineItem(id: "\(path)-\($0)", kind: .addition, oldLine: nil, newLine: $0, content: "line \($0)")
            })]
        )
    }

    private struct DiffService: PRInlineReviewService {
        let files: [DiffFileDetail]
        func loadReviewContext(prID: String) async throws -> PRInlineReviewContext {
            PRInlineReviewContext(
                prID: prID, number: 1, repository: "goat-si/goat", title: "t", headSHA: "h", files: files, threads: [],
                permissions: PRReviewPermissions(verdicts: [], canInlineComment: true, canReply: false, canResolve: false)
            )
        }
        func submitReview(prID: String, submission: PRReviewSubmission) async throws { throw CancellationError() }
        func replyToThread(prID: String, threadID: String, body: String) async throws -> ReviewThreadComment { throw CancellationError() }
        func setThreadResolved(prID: String, threadID: String, resolved: Bool) async throws -> ReviewThread { throw CancellationError() }
    }

    @MainActor
    func testDiffRowsAreFlatAnchoredAndBuiltOnce() {
        func input(collapsed: Set<String> = []) -> PRInlineReviewDiffInput {
            PRInlineReviewDiffInput(
                files: [Self.file("a.swift", lines: 3), Self.file("a.swift", lines: 1), Self.file("b.swift", lines: 2)],
                threads: [], drafts: [], headSHA: "h", collapsedPaths: collapsed
            )
        }
        let cache = PRInlineReviewDiffRowCache()
        let rows = cache.rows(for: input())
        XCTAssertEqual(rows.count, 3 * 2 + 6)
        XCTAssertEqual(Set(rows.map(\.id)).count, rows.count, "ids are unique even for a path listed twice")
        XCTAssertTrue(rows.contains { $0.id == PRInlineReviewDiffContent.lineAnchorID(path: "b.swift", lineIndex: 1) })
        XCTAssertEqual(rows.first?.id, PRInlineReviewDiffContent.fileAnchorID(for: "a.swift"))
        _ = cache.rows(for: input())
        XCTAssertEqual(cache.builds, 1)
        XCTAssertEqual(cache.rows(for: input(collapsed: ["a.swift"])).count, 2 + 4)
        XCTAssertEqual(cache.builds, 2)
    }

    #if os(macOS)
    private struct Jumping: View {
        let model: PRInlineReviewViewModel
        let anchor: String?
        var body: some View {
            ScrollViewReader { proxy in
                ScrollView { VStack { PRInlineReviewDiffContent(viewModel: model) } }
                    .onChange(of: anchor) { _, next in if let next { proxy.scrollTo(next, anchor: .top) } }
            }
            .frame(width: 390, height: 800)
        }
    }

    @MainActor
    func testALongDiffBuildsOnlyRowsNearTheScreenAndJumpsToAnyLine() async throws {
        let model = PRInlineReviewViewModel(prID: "p", service: DiffService(files: [Self.file("big.swift", lines: 6_000)]))
        await model.load()
        let host = NSHostingView(rootView: Jumping(model: model, anchor: nil))
        let window = NSWindow(contentRect: .init(x: 0, y: 0, width: 390, height: 800), styleMask: [], backing: .buffered, defer: false)
        window.contentView = host
        defer { window.contentView = nil }
        func settle() async throws {
            for _ in 0..<10 {
                host.layoutSubtreeIfNeeded()
                host.displayIfNeeded()
                try await Task.sleep(nanoseconds: 30_000_000)
            }
        }
        func layers(_ layer: CALayer?) -> Int { 1 + (layer?.sublayers ?? []).reduce(0) { $0 + layers($1) } }
        func scroll(in view: NSView) -> NSScrollView? {
            (view as? NSScrollView) ?? view.subviews.lazy.compactMap { scroll(in: $0) }.first
        }
        try await settle()
        XCTAssertLessThan(layers(host.layer), 3_000, "6,000 lines must not all be built")
        let scrollView = try XCTUnwrap(scroll(in: host))
        host.rootView = Jumping(model: model, anchor: PRInlineReviewDiffContent.lineAnchorID(path: "big.swift", lineIndex: 4_500))
        try await settle()
        XCTAssertGreaterThan(scrollView.contentView.bounds.minY, 40_000, "the jump reaches a row that was not built")
    }
    #endif
}
