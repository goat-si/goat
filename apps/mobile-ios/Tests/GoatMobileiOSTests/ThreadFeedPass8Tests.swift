import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Parity pass 8 on the feed: live-data rows (L8-01, L8-04, L8-05, L8-07, L8-08) and screen rows (P8A2-01..03).
@MainActor
final class ThreadFeedPass8Tests: XCTestCase {
    private var calendar: Calendar {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "Asia/Seoul")!
        return calendar
    }

    private let locale = Locale(identifier: "en_US")

    private func date(_ year: Int, _ month: Int, _ day: Int, _ hour: Int, _ minute: Int) -> Date {
        calendar.date(from: DateComponents(year: year, month: month, day: day, hour: hour, minute: minute))!
    }

    // MARK: L8-01: the footer formats the time; it never prints a host string

    /// RN messageTimestamp.ts:63-75: today shows the time, an earlier day this year leads with month and day, an older one
    /// with the year too.
    func testTheFooterTimeFollowsRNsRule() {
        let now = date(2026, 12, 19, 20, 0)
        XCTAssertEqual(ThreadMessageTimestamp.format(date(2026, 12, 19, 0, 5), now: now, calendar: calendar, locale: locale), "12:05\u{202F}AM")
        XCTAssertEqual(ThreadMessageTimestamp.format(date(2026, 12, 18, 23, 55), now: now, calendar: calendar, locale: locale), "12/18 11:55\u{202F}PM")
        XCTAssertEqual(ThreadMessageTimestamp.format(date(2025, 11, 5, 19, 17), now: now, calendar: calendar, locale: locale), "11/5/2025 7:17\u{202F}PM")
    }

    /// RN renderMessageEntry.tsx:80: a user message shows when it was created, a reply when it was last updated. A host
    /// string in timestampLabel never reaches the screen; the phone's own states do.
    func testTheFooterUsesTheMessagesDates() {
        let now = date(2026, 12, 19, 20, 0)
        func label(_ role: ThreadMessageRole, created: Date?, updated: Date?, local: ThreadMessageLocalTime? = nil) -> String {
            let message = ThreadMessageItem(
                id: "m", role: role, authorLabel: "", body: "hi", timestampLabel: "2026-12-19T02:49:47.111156Z", isStreaming: false,
                createdAt: created, updatedAt: updated, localTime: local
            )
            return ThreadMessageTimestamp.label(for: message, now: now, calendar: calendar, locale: locale)
        }
        XCTAssertEqual(label(.user, created: date(2026, 12, 19, 9, 1), updated: date(2026, 12, 19, 9, 30)), "9:01\u{202F}AM")
        XCTAssertEqual(label(.assistant, created: date(2026, 12, 19, 9, 1), updated: date(2026, 12, 19, 9, 30)), "9:30\u{202F}AM")
        XCTAssertEqual(label(.assistant, created: date(2026, 12, 19, 9, 1), updated: nil), "9:01\u{202F}AM")
        XCTAssertEqual(label(.assistant, created: nil, updated: nil), "", "no time is better than the host's raw string")
        XCTAssertEqual(label(.user, created: nil, updated: nil, local: .sending), "Sending…")
        XCTAssertEqual(label(.assistant, created: nil, updated: nil, local: .now), "Now")
    }

    /// Rebuilding a message (streaming ends, an approval resolves) keeps its times.
    func testRebuiltMessagesKeepTheirTimes() {
        let created = date(2026, 12, 19, 9, 1)
        let message = ThreadMessageItem(id: "m", role: .assistant, authorLabel: "", body: "a", timestampLabel: "", isStreaming: true,
                                        createdAt: created, updatedAt: created)
        let done = message.replacing(body: "ab", isStreaming: false)
        XCTAssertEqual(done.createdAt, created)
        XCTAssertEqual(done.updatedAt, created)
        XCTAssertEqual(done.body, "ab")
        XCTAssertFalse(done.isStreaming)
    }

    // MARK: L8-04: one approval, one card

    /// RN keeps one pending approval per request (client-runtime threadDetail.ts:764-796); a live host can send the same
    /// decision twice (the turn item and the runtime request).
    func testADecisionSentTwiceDrawsOneCard() {
        func approval(_ id: String, title: String, resolved: String? = nil) -> ThreadMessageItem {
            ThreadMessageItem(id: "m-\(title)", role: .assistant, authorLabel: "", body: "", timestampLabel: "", isStreaming: false,
                              inlineApproval: ThreadInlineApprovalCard(decisionID: id, title: title, summary: "", requiresBiometricApproval: false, resolutionLabel: resolved))
        }
        let cards = ThreadPendingRequests.approvals(in: [approval("req-1", title: "Run command"), approval("req-1", title: "swift test"), approval("req-2", title: "Edit")])
        XCTAssertEqual(cards.map(\.decisionID), ["req-1", "req-2"])
        XCTAssertEqual(cards.first?.title, "Run command", "the first copy stays")
        let resolvedTwice = ThreadPendingRequests.approvals(in: [approval("req-1", title: "Run command"), approval("req-1", title: "x", resolved: "Approved")])
        XCTAssertEqual(resolvedTwice, [], "a copy resolved anywhere settles the decision")
        func ask(_ id: String) -> ThreadMessageItem {
            ThreadMessageItem(id: "q-\(UUID())", role: .assistant, authorLabel: "", body: "", timestampLabel: "", isStreaming: false,
                              askRequest: ThreadAskRequestCard(decisionID: id, question: "Which?", options: ["A"], allowCustomAnswer: false))
        }
        XCTAssertEqual(ThreadPendingRequests.questions(in: [ask("q-1"), ask("q-1")]).count, 1)
    }

    // MARK: L8-05: a live thread without feed items still folds its work

    private func kinds(_ rows: [ThreadFeedRow]) -> [String] {
        rows.map { row in
            switch row {
            case .message(let m): return "message:\(m.id)"
            case .runFold(let f): return "fold:\(f.label)\(f.isExpanded ? ":open" : "")"
            case .workToggle(let t): return "toggle:\(t.summary)"
            case .workLog(let w): return "rows:" + w.rows.map(\.id).joined(separator: ",")
            case .subagents(let s): return "subagents:\(s.subagents.count)"
            case .thinking(_, let label): return "thinking:\(label)"
            case .item(let item): return "item:\(item.id)"
            }
        }
    }

    /// What the live client sends today: messages only, a tool entry as a `.tool` message, each with its host time. RN turns
    /// non-message items into work rows (lib/threadActivity.ts:1881-1995) and folds a settled turn under "Worked for …"
    /// (:878-1021). The fold needs real times, so it only shows a duration when every entry has one.
    func testToolMessagesBecomeWorkAndTheTurnFoldsWithItsDuration() {
        let t0 = date(2026, 12, 19, 9, 0)
        func message(_ id: String, _ role: ThreadMessageRole, _ body: String, at seconds: Double) -> ThreadMessageItem {
            let at = t0.addingTimeInterval(seconds)
            return ThreadMessageItem(id: id, role: role, authorLabel: "", body: body, timestampLabel: "", isStreaming: false, createdAt: at, updatedAt: at)
        }
        let messages = [
            message("u1", .user, "Run the tests", at: 0),
            message("t1", .tool, "swift test --filter Suspension", at: 5),
            message("t2", .tool, "git status --short", at: 12),
            message("a1", .assistant, "All 8 tests pass.", at: 42),
        ]
        let resolved = ThreadFeedSourceResolver.resolve(feed: nil, messages: messages, isStreamingActive: false)
        XCTAssertTrue(resolved.timingKnown)
        XCTAssertEqual(resolved.source.entries.compactMap { if case .message(let m) = $0 { return m.id } else { return nil } }, ["u1", "a1"],
                       "a tool entry is work, not a message")
        let rows = ThreadFeedPresenter.rows(for: resolved.source, disclosure: ThreadFeedDisclosure(), timingKnown: resolved.timingKnown)
        XCTAssertEqual(kinds(rows), ["message:u1", "fold:Worked for 42s", "message:a1"])

        let untimed = messages.map { ThreadMessageItem(id: $0.id, role: $0.role, authorLabel: "", body: $0.body, timestampLabel: "", isStreaming: false) }
        XCTAssertFalse(ThreadFeedSourceResolver.resolve(feed: nil, messages: untimed, isStreamingActive: false).timingKnown,
                       "without host times the fold reads Worked, never a made-up duration")
    }

    // MARK: L8-07: the subagent's status word comes from its status

    /// RN threadAgentsPresentation.ts:54-73.
    func testSubagentStatusWords() {
        let words: [(ThreadFeedSubagentStatus, String)] = [
            (.pending, "Working"), (.running, "Working"), (.waiting, "Waiting"), (.idle, "Idle"), (.completed, "Completed"),
            (.failed, "Failed"), (.cancelled, "Cancelled"), (.interrupted, "Interrupted"),
        ]
        for (status, word) in words {
            XCTAssertEqual(ThreadFeedSubagent(id: "s", title: "Reviewer", status: status).statusLabel, word)
        }
        XCTAssertEqual(ThreadSubagentGroupView.statusSummary([.running, .cancelled, .interrupted, .completed]), "1 working · 1 done · 2 stopped")
    }

    // MARK: L8-08: rows word structured fields

    private func activity(_ kind: ThreadFeedItemKind, _ lifecycle: ThreadFeedLifecycle = .completed, action: ThreadFeedToolAction = .other,
                          title: String = "", command: String? = nil, files: [String] = [],
                          query: String? = nil, glob: String? = nil, target: String? = nil) -> ThreadFeedActivity {
        ThreadFeedActivity(id: "a", createdAt: Date(), runID: "r", kind: kind, lifecycle: lifecycle, action: action, label: title,
                           callText: command, changedFiles: files, searchQuery: query, searchGlob: glob, searchTarget: target)
    }

    /// RN lib/threadActivity.ts:380-450, goat2-client work-log/presentation.ts:44-91, shared/toolActivity.ts:683-715.
    func testRowsWordTheirStructuredFields() {
        XCTAssertEqual(activity(.commandExecution, command: "swift test").displayLabel, "Ran swift test")
        XCTAssertEqual(activity(.commandExecution, .inProgress, command: "swift test").displayLabel, "Running swift test")
        XCTAssertEqual(activity(.commandExecution, .failed, command: "swift test").displayLabel, "Failed swift test")
        XCTAssertEqual(activity(.commandExecution).displayLabel, "Ran command")
        XCTAssertEqual(activity(.commandExecution, title: "Command").displayLabel, "Ran command", "a generic title is not a command")
        XCTAssertEqual(activity(.fileChange, files: ["Sources/A.swift"]).displayLabel, "Changed A.swift")
        XCTAssertEqual(activity(.fileChange, files: ["A.swift", "B.swift"]).displayLabel, "Changed 2 files")
        XCTAssertEqual(activity(.dynamicTool, action: .read, files: ["Sources/A.swift", "B.swift"]).displayLabel, "Read Sources/A.swift +1 more")
        XCTAssertEqual(activity(.dynamicTool, action: .read).displayLabel, "Read file")
        XCTAssertEqual(activity(.fileSearch, query: "grace", target: "Sources").displayLabel, "Searched grace in Sources")
        XCTAssertEqual(activity(.fileSearch, glob: "*.swift").displayLabel, "Searched files *.swift")
        XCTAssertEqual(activity(.fileSearch).displayLabel, "Searched files")
        XCTAssertEqual(activity(.webSearch).displayLabel, "Searched the web")
        XCTAssertEqual(activity(.approvalRequest).displayLabel, "Approval requested")
        XCTAssertEqual(activity(.dynamicTool, title: "open pull request").displayLabel, "Open pull request", "a title wins, capitalized")
    }

    // MARK: P8A2-01: web PDF, audio and document links stay in the app

    /// RN previews these in the app (lib/markdownMedia.ts:26-36,71-120). Unplayable video has no native viewer and draws as
    /// plain text that never leaves the app; images (SVG too), video, PDF, audio and documents open the viewer (P9O2-04);
    /// other pages stay links.
    func testWebMediaWithoutAViewerIsPlainText() {
        func linked(_ href: String) -> Bool {
            let spans = InlineMarkdownParser.parse("see [it](\(href))")
            return ThreadInlineMarkdownRenderer.attributedString(from: spans, palette: .light, canOpenFeedFile: true, canOpenFeedMedia: true)
                .runs.contains { $0.link != nil }
        }
        for href in ["https://x.dev/clip.mkv", "http://localhost:8080/shot.png"] {
            XCTAssertFalse(linked(href), href)
        }
        for href in ["https://x.dev/sheet.xlsx", "https://x.dev/notes.docx", "https://x.dev/logo.svg"] {
            XCTAssertTrue(linked(href), href)
        }
        XCTAssertTrue(linked("https://x.dev/shot.png"))
        XCTAssertTrue(linked("https://x.dev/docs/page"))
        XCTAssertTrue(linked("https://x.dev/archive.zip"), "not a media kind in RN either")
        XCTAssertEqual(ThreadFeedLinkTarget.web(URL(string: "https://x.dev/report.pdf")!), .media(.pdf))
        XCTAssertTrue(linked("https://x.dev/report.pdf"))
        XCTAssertEqual(ThreadFeedLinkTarget.web(URL(string: "https://x.dev/shot.png")!), .media(.image))
        XCTAssertEqual(ThreadFeedLinkTarget.web(URL(string: "https://x.dev/docs/page")!), .link)
    }

    // MARK: P8A2-02, P8A2-03: the link menu opens what a tap opens

    /// RN routes the menu's open action through the tap handler (useThreadFeedMarkdown.tsx:328-329, 389-390): workspace media
    /// opens the media viewer (PDF too, #6651), and only plain files open the file screen.
    func testTheLinkMenuOpensWhatATapOpens() throws {
        func menu(_ href: String) throws -> ThreadFeedLinkMenu {
            try XCTUnwrap(ThreadFeedLinkMenu.menu(href: href, label: "x", workspaceRoot: "/repo", canOpenFile: true, canLoadMedia: true))
        }
        XCTAssertEqual(try menu("docs/notes.md:3").actions.last, .open(href: "docs/notes.md:3"))
        XCTAssertEqual(try menu("docs/notes.md:3").actions.last?.title, "Open in file viewer")
        XCTAssertEqual(try menu("docs/shot.png").actions.last, .open(href: "docs/shot.png"))
        XCTAssertEqual(try menu("docs/shot.png").actions.last?.title, "Open in file viewer", "RN keeps its title; the tap handler decides")
        XCTAssertEqual(try menu("docs/report.pdf").actions.last, .open(href: "docs/report.pdf"))
        XCTAssertEqual(try menu("docs/budget.xlsx").actions.last, .open(href: "docs/budget.xlsx"), "a workspace document is a file in RN (markdownMedia.ts:79-86): the file screen opens it")
        XCTAssertFalse(try XCTUnwrap(ThreadFeedLinkMenu.menu(href: "docs/shot.png", label: "x", workspaceRoot: "/repo", canOpenFile: true, canLoadMedia: false))
            .actions.contains { if case .open = $0 { return true } else { return false } }, "no loader, no open")
    }

    /// RN resolveFileLinkPath (features/files/filePath.ts:50-79) refuses a relative path that climbs above its start, with or
    /// without a root, and copies the normalized path.
    func testARootlessEscapingPathHasNoMenu() {
        XCTAssertNil(ThreadFeedLinkMenu.menu(href: "../secret.md", label: "x", workspaceRoot: nil, canOpenFile: true, canLoadMedia: true))
        XCTAssertNil(ThreadFeedLinkMenu.menu(href: "docs/../../secret.md", label: "x", workspaceRoot: nil, canOpenFile: true, canLoadMedia: true))
        XCTAssertNil(ThreadFeedLinkMenu.menu(href: "../secret.md", label: "x", workspaceRoot: "/repo/app", canOpenFile: true, canLoadMedia: true))
        XCTAssertEqual(ThreadFeedLinkMenu.menu(href: "docs/../notes.md", label: "x", workspaceRoot: nil, canOpenFile: true, canLoadMedia: true)?.actions.first,
                       .copyRelativePath("notes.md"))
    }

    /// The text view finds a link's menu by the URL it reports, which percent-encodes non-ASCII paths; the key matches it.
    func testALinkMenuIsFoundByItsURL() throws {
        let href = "docs/한글.swift"
        let url = try XCTUnwrap(URL(string: href))
        XCTAssertEqual(ThreadFeedLinkMenu.lookupKey(href), url.absoluteString)
        XCTAssertEqual(ThreadFeedLinkMenu.lookupKey("goat-thread://v1/thr_1"), "goat-thread://v1/thr_1")
    }

    // MARK: #6617 review P2s

    /// Copy image and Save or share need the image itself (RN disables them until the media can be read,
    /// state/mediaActions.ts:217-232); a web image's URL exists before it has loaded.
    func testWebActionsWaitForTheImage() {
        let loader = ThreadMediaLoader(loadWorkspace: nil)
        let item = ThreadMediaItem(id: 0, title: "a", source: .web(URL(string: "https://x.dev/a.png")!), kind: .image)
        XCTAssertNotNil(loader.url(for: item), "the viewer can start loading")
        XCTAssertNil(loader.actionURL(for: item), "but the actions wait for the image")
        loader.markLoaded(item)
        XCTAssertEqual(loader.actionURL(for: item), URL(string: "https://x.dev/a.png"))
        let export = ThreadMediaItem(id: 1, title: "d", source: .localExport(URL(fileURLWithPath: "/tmp/d.png")), kind: .image)
        XCTAssertNotNil(loader.actionURL(for: export), "an exported file is already on the phone")
        let video = ThreadMediaItem(id: 2, title: "v", source: .web(URL(string: "https://x.dev/clip.mp4")!), kind: .video)
        XCTAssertEqual(loader.actionURL(for: video), URL(string: "https://x.dev/clip.mp4"),
                       "a video never reports an image load; Save or share downloads it when tapped")
    }

    /// "Retrying image…" lasts until the retried image draws or fails, as RN's retrying state does (MarkdownImage.tsx:152-193).
    func testRetryingLastsUntilTheImageAnswers() async {
        let loader = ThreadMediaLoader(loadWorkspace: nil)
        let item = ThreadMediaItem(id: 0, title: "a", source: .web(URL(string: "https://x.dev/a.png")!), kind: .image)
        loader.markFailed(item)
        await loader.retry(item)
        XCTAssertTrue(loader.isRetrying(item))
        XCTAssertFalse(loader.hasFailed(item))
        loader.markLoaded(item)
        XCTAssertFalse(loader.isRetrying(item))
        loader.markFailed(item)
        await loader.retry(item)
        loader.markFailed(item)
        XCTAssertFalse(loader.isRetrying(item))
        XCTAssertTrue(loader.hasFailed(item))
    }
}
