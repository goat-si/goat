import Foundation
import SwiftUI
import XCTest
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif
@testable import GoatMobileiOSCore

/// Build 22 integration: the reading settings of I13 on the surfaces other slices own, and the views the slices left for
/// the app root and the thread screen to mount.
@MainActor
final class Build22DynamicTypeIntegrationTests: XCTestCase {
    private var savedDocument: Any?
    private var preferences: SettingsPreferences!

    override func setUp() async throws {
        try await super.setUp()
        GoatReadingPreferences.shared.setSystemTextSize(.large)
        savedDocument = UserDefaults.standard.object(forKey: UserDefaultsPreferenceStorage.key)
        UserDefaults.standard.removeObject(forKey: UserDefaultsPreferenceStorage.key)
        preferences = SettingsPreferences(storage: UserDefaultsPreferenceStorage())
    }

    override func tearDown() async throws {
        GoatReadingPreferences.shared.setSystemTextSize(.large)
        if let savedDocument {
            UserDefaults.standard.set(savedDocument, forKey: UserDefaultsPreferenceStorage.key)
        } else {
            UserDefaults.standard.removeObject(forKey: UserDefaultsPreferenceStorage.key)
        }
        try await super.tearDown()
    }

    // MARK: - Markdown blocks

    func testTablesFoldsAndFormulasGrowWithTheInAppTextSize() {
        let blocks: [(String, MarkdownBlock)] = [
            ("table", .table(id: 1, headers: ["메뉴", "구성"], rows: [["솥밥", "숭늉<br>반찬"]])),
            ("details", .details(id: 1, summary: "Summary", body: "Body", initiallyOpen: false)),
            ("math", .mathBlock(id: 1, latex: "x^2")),
        ]
        let before = blocks.map { Self.height($0.1) }
        SettingsAppearancePageModel(preferences: preferences).setBaseFontSize(22)
        for (index, (name, block)) in blocks.enumerated() {
            XCTAssertGreaterThan(Self.height(block), before[index] + 3, name)
        }
    }

    func testTablesFoldsAndFormulasGrowWithTheSystemTextSize() {
        for (name, block) in [
            ("table", MarkdownBlock.table(id: 1, headers: ["메뉴"], rows: [["솥밥"]])),
            ("details", .details(id: 1, summary: "Summary", body: "Body", initiallyOpen: false)),
            ("math", .mathBlock(id: 1, latex: "x^2")),
        ] {
            XCTAssertGreaterThan(Self.height(block, size: .accessibility3), Self.height(block) + 6, name)
        }
    }

    func testAFormulaBlockShowsItsSourceWhenRenderMathIsOff() {
        let block = MarkdownBlock.mathBlock(id: 1, latex: "x^2")
        let rendered = Self.height(block)
        SettingsAppearancePageModel(preferences: preferences).setMathRenderingEnabled(false)
        XCTAssertGreaterThan(Self.height(block), rendered + 10, "the three source lines are taller than the formula card")
    }

    func testColumnWidthsScaleWithTheirCellText() {
        let headers = ["메뉴", "구성"], rows = [["솥밥", String(repeating: "누룽지 숭늉과 반찬 ", count: 8)]]
        let design = MarkdownTableColumnLayout.displayedColumnWidths(headers: headers, rows: rows)
        XCTAssertEqual(design, [MarkdownTableColumnLayout.minColumnWidth, MarkdownTableColumnLayout.maxColumnWidth])
        XCTAssertEqual(
            MarkdownTableColumnLayout.displayedColumnWidths(headers: headers, rows: rows, cellSize: 26), design.map { $0 * 2 }
        )
    }

    /// A header cell and a body cell with the same words, or one cell at two text sizes, must not share cached text.
    func testCachedCellTextKeepsItsOwnSizeAndWeight() {
        let fonts: [Font] = [.system(size: 13), .system(size: 13, weight: .semibold), .system(size: 26)]
        for _ in 0..<2 {
            for font in fonts {
                let text = ThreadInlineMarkdownRenderer.attributedString(for: "솥밥", palette: .light, baseFont: font)
                XCTAssertEqual(text.runs.first?.font, font)
            }
        }
    }

    // MARK: - Zen

    func testASearchedReplyJoinsTheFeedBeforeTheFeedScrollsToIt() async {
        SettingsThreadBehaviorPageModel(preferences: preferences).selectToolCall("zen")
        let state = ThreadFeedState()
        let feed = Self.zenFeed()
        var scrolls = 0
        XCTAssertFalse(state.rows(for: feed).contains { $0.id == "interim" })
        let pending = ThreadFeedSearchReveal.show("interim", in: state, rows: state.rows(for: feed)) { scrolls += 1 }
        XCTAssertEqual(scrolls, 0, "the row is not in the feed yet")
        XCTAssertTrue(state.rows(for: feed).contains { $0.id == "interim" })
        await pending?.value
        XCTAssertEqual(scrolls, 1)
        XCTAssertNil(ThreadFeedSearchReveal.show("interim", in: state, rows: state.rows(for: feed)) { scrolls += 1 })
        XCTAssertEqual(scrolls, 2, "a row already in the feed is scrolled to at once")
    }

    func testTheLiveRowFollowsTheStreamOnlyInZen() {
        typealias Preference = ThreadToolVisibilityPreference
        var reads = 0
        func stream(_ text: String) -> String { reads += 1; return text }
        XCTAssertEqual(Preference.liveLabel("Thinking", streaming: stream("Reading the log. Then the tests.")), "Thinking")
        XCTAssertEqual(reads, 0, "other settings must not observe the stream")
        SettingsThreadBehaviorPageModel(preferences: preferences).selectToolCall("zen")
        XCTAssertEqual(Preference.liveLabel("Thinking", streaming: stream("Reading the log. Then the tests.")), "Reading the log.")
        XCTAssertEqual(Preference.liveLabel("Checking the build.", streaming: stream(" \n")), "Checking the build.")
        XCTAssertEqual(Preference.liveLabel("Waiting on 2 subagents", streaming: stream("Reading.")), "Waiting on 2 subagents")
        XCTAssertEqual(Preference.liveLabel("Waiting on a subagent", streaming: stream("Reading.")), "Waiting on a subagent")
    }

    // MARK: - How work ended

    func testStoppedAndFailedWorkIsNotRecordedAsCompleted() throws {
        let cases: [(type: String, status: String, expected: ThreadFeedLifecycle)] = [
            ("command_execution", "declined", .declined), ("command_execution", "interrupted", .stopped),
            ("command_execution", "cancelled", .stopped), ("command_execution", "failed", .failed),
            ("command_execution", "completed", .completed),
            ("file_change", "declined", .declined), ("file_change", "interrupted", .stopped),
            ("file_change", "failed", .failed), ("file_change", "completed", .completed),
            ("file_search", "failed", .failed), ("file_search", "cancelled", .stopped), ("file_search", "completed", .completed),
            ("web_search", "failed", .failed), ("web_search", "interrupted", .stopped), ("web_search", "completed", .completed),
        ]
        for (type, status, expected) in cases {
            let name = "\(type) \(status)"
            let activity = try XCTUnwrap(Self.project(["type": type, "status": status]), name)
            XCTAssertEqual(activity.lifecycle, expected, name)
            XCTAssertEqual(activity.indicatesFailure, expected == .failed, name)
            XCTAssertEqual(
                ThreadToolVisibilityPreference.hides(activity, visibility: .hideSuccessful), expected == .completed,
                "Hide successful: \(name)"
            )
        }
    }

    func testAFailureTheItemReportsWinsOverItsStatus() throws {
        for item: [String: Any] in [
            ["type": "command_execution", "status": "completed", "exitCode": 2],
            ["type": "command_execution", "status": "completed", "outputIndicatesFailure": true],
            ["type": "file_change", "status": "completed", "isError": true],
            ["type": "web_search", "status": "completed", "isError": true],
        ] {
            let activity = try XCTUnwrap(Self.project(item))
            XCTAssertEqual(activity.lifecycle, .failed, "\(item)")
            XCTAssertTrue(activity.indicatesFailure, "\(item)")
        }
    }

    /// A line of the log is an item that ended, so a status the host left open must not leave a row working forever.
    func testAnEndedItemWithoutAnOutcomeIsCompleted() throws {
        for type in ["command_execution", "file_change", "file_search", "web_search"] {
            XCTAssertEqual(try XCTUnwrap(Self.project(["type": type])).lifecycle, .completed, type)
            XCTAssertEqual(try XCTUnwrap(Self.project(["type": type, "status": "running"])).lifecycle, .completed, type)
        }
    }

    // MARK: - Mount points

    func testTheRootKeepsNoteDraftsAndVoiceRunning() throws {
        let root = try Self.code("App/GoatAppRootView.swift")
        XCTAssertTrue(root.contains(".notesOutboxWorker(workspace: workspaceViewModel)"))
        let shell = try XCTUnwrap(root.range(of: "WorkspaceShellView(viewModel: workspaceViewModel)"))
        let voice = try XCTUnwrap(root.range(of: ".liveVoiceOverlayMount(store: .shared, navigator: workspaceViewModel.navigator)"))
        let palette = try XCTUnwrap(root.range(of: ".environment(\\.goatPalette, palette)", range: shell.upperBound..<root.endIndex))
        XCTAssertLessThan(shell.lowerBound, voice.lowerBound)
        XCTAssertLessThan(voice.lowerBound, palette.lowerBound, "the overlay reads the app's palette")
    }

    func testTheThreadScreenShowsTaskProgressAfterPendingRequests() throws {
        let screen = try Self.code("Features/Threads/Detail/ThreadDetailView.swift")
        let pending = try XCTUnwrap(screen.range(of: "ThreadPendingRequestsView(viewModel: viewModel)"))
        let banner = try XCTUnwrap(screen.range(of: "ThreadTasksProgressBannerView(snapshot: tasks)"))
        let composer = try XCTUnwrap(screen.range(of: "} composer: {"))
        XCTAssertLessThan(pending.lowerBound, banner.lowerBound)
        XCTAssertLessThan(banner.lowerBound, composer.lowerBound)
    }

    func testTheFeedUsesTheZenAndTextSizeHelpers() throws {
        let scroll = try Self.code("Features/Threads/Detail/ThreadFeedScrollView.swift")
        XCTAssertTrue(scroll.contains("ThreadFeedSearchReveal.show(target, in: feedState, rows: currentRows)"))
        XCTAssertTrue(scroll.contains("ThreadFeedSearchReveal.show(targetID, in: feedState, rows: currentRows)"))
        XCTAssertTrue(try Self.code("Features/Threads/Detail/ThreadFeedRowView.swift")
            .contains("ThreadToolVisibilityPreference.liveLabel(label, streaming: viewModel.streamingTail.text)"))
        XCTAssertTrue(try Self.code("Features/Threads/Detail/ThreadMarkdownRenderer.swift")
            .contains("let widths = columnWidths(cellSize: cellSize)"))
        XCTAssertTrue(try Self.code("Features/Threads/Detail/ThreadMarkdownRenderer.swift").contains("            cellSize: cellSize\n"))
    }

    func testIssueScreensPrintNumbersWithoutSeparators() throws {
        let pattern = try NSRegularExpression(pattern: #"(Text|navigationTitle)\("[^"]*#\\\("#)
        for file in ["ForgeIssueDetailView", "ForgeIssuesListView"] {
            let source = try Self.code("Features/Issues/\(file).swift")
            XCTAssertNil(pattern.firstMatch(in: source, range: NSRange(source.startIndex..., in: source)), file)
        }
    }

    // MARK: - Helpers

    private static func height(_ block: MarkdownBlock, size: DynamicTypeSize = .large) -> CGFloat {
        let view = ThreadMarkdownRendererView(blocks: [block])
            .environment(\.goatPalette, .light).environment(\.dynamicTypeSize, size).frame(width: 361)
        #if canImport(UIKit)
        return UIHostingController(rootView: view).sizeThatFits(in: CGSize(width: 361, height: 4_000)).height
        #else
        return NSHostingController(rootView: view).sizeThatFits(in: CGSize(width: 361, height: 4_000)).height
        #endif
    }

    private static func project(_ fields: [String: Any]) -> ThreadFeedActivity? {
        let base: [String: Any] = ["id": "work", "input": "ls", "query": "goat", "fileName": "a.swift"]
        let feed = LiveGoatCoreClientFeedProjection.projectFeedSource(
            lines: [
                ["seq": 1, "type": "run.started", "runId": "r1"],
                ["seq": 2, "type": "item.completed", "runId": "r1", "item": base.merging(fields) { $1 }],
                ["seq": 3, "type": "run.finished", "runId": "r1", "outcome": "completed"],
            ],
            foldedTurns: nil, messages: [], isStreamingActive: false, threadID: "t"
        )
        for case .activity(let activity) in feed?.entries ?? [] where activity.id == "work" { return activity }
        return nil
    }

    private static func zenFeed() -> ThreadFeedSourceResolver.Resolved {
        func at(_ second: Double) -> Date { Date(timeIntervalSince1970: 1_000 + second) }
        func message(_ id: String, _ role: ThreadMessageRole, _ second: Double, _ phase: ThreadFeedAnswerPhase?) -> ThreadFeedSourceEntry {
            .message(ThreadFeedMessage(
                item: ThreadMessageItem(id: id, role: role, authorLabel: "", body: id, timestampLabel: "", isStreaming: false),
                runID: "r1", phase: phase, createdAt: at(second)
            ))
        }
        return ThreadFeedSourceResolver.Resolved(
            source: ThreadFeedSource(
                entries: [message("ask", .user, 0, nil), message("interim", .assistant, 1, .commentary), message("final", .assistant, 2, .finalAnswer)],
                latestRun: ThreadFeedRun(runID: "r1", status: .failed, startedAt: at(0), completedAt: at(6))
            ),
            timingKnown: true
        )
    }

    /// The source without its comments.
    private static func code(_ path: String) throws -> String {
        let root = URL(fileURLWithPath: #filePath).resolvingSymlinksInPath()
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        return try String(contentsOf: root.appendingPathComponent("Sources/\(path)"), encoding: .utf8)
            .split(separator: "\n", omittingEmptySubsequences: false)
            .filter { !$0.trimmingCharacters(in: .whitespaces).hasPrefix("//") }
            .joined(separator: "\n")
    }
}
