import Foundation
import SwiftUI
import XCTest
#if canImport(UIKit)
import UIKit
#endif
@testable import GoatMobileiOSCore

/// Build 22 I13: P1-51 (text size scales the feed and the Inbox) and P1-34 (Render math and Tool calls apply).
/// Preferences are written the way Settings writes them, to the app's own document in `UserDefaults`.
@MainActor
final class Build22DynamicTypeAndPrefsTests: XCTestCase {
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

    // MARK: P1-51 feed text

    func testInAppTextSizeScalesFeedTypography() {
        XCTAssertEqual(ThreadRNFeedStyle.bodyFontSize, 16)
        SettingsAppearancePageModel(preferences: preferences).setBaseFontSize(22)
        XCTAssertEqual(ThreadRNFeedStyle.bodyFontSize, 22)
        XCTAssertEqual(ThreadRNFeedStyle.codeFontSize, 18, "13 * 22 / 16 = 17.875, to the nearest half point")
        XCTAssertEqual(ThreadInlineMarkdownRenderer.headingFontSize(for: 1), 29, accuracy: 0.5)
        XCTAssertGreaterThan(ThreadRNFeedStyle.messageFooterTimestampSize, 12)
        XCTAssertGreaterThan(ThreadRNFeedStyle.messageFooterHeight, 30, "The footer grows with its text instead of clipping it")
    }

    func testSmallestTextSizeKeepsTheTwelvePointFloor() {
        SettingsAppearancePageModel(preferences: preferences).setBaseFontSize(11)
        XCTAssertLessThan(ThreadRNFeedStyle.bodyFontSize, 16)
        let sizes = ThreadRNFeedStyle.headingFontSizes
            + [ThreadRNFeedStyle.bodyFontSize, ThreadRNFeedStyle.codeFontSize, ThreadRNFeedStyle.messageFooterTimestampSize]
        for size in sizes { XCTAssertGreaterThanOrEqual(size, 12) }
    }

    func testSelectableProseFontsFollowTheTextSize() throws {
        func bodyPointSize() throws -> CGFloat {
            let built = ThreadMarkdownProseGroupBuilder.buildProseResult(
                entries: [.block(.paragraph(id: 1, text: "Hello"))], rustDoc: nil, palette: .light,
                isMutedProse: false, insideBorderedSurface: false
            )
            let font = built.attributedString.attribute(.font, at: 0, effectiveRange: nil) as? ThreadMarkdownPlatformFont
            return try XCTUnwrap(font).pointSize
        }
        XCTAssertEqual(try bodyPointSize(), 16)
        SettingsAppearancePageModel(preferences: preferences).setBaseFontSize(20)
        XCTAssertEqual(try bodyPointSize(), 20)
        XCTAssertEqual(ThreadInlineMarkdownRenderer.selectableFontSpec(for: ThreadRNFeedStyle.bodyFont)?.size, 20)
    }

    func testProseHeightGrowsWithDynamicType() throws {
        let view = ThreadMarkdownProseSegmentView(
            entries: [.block(.paragraph(id: 1, text: Self.longText))], rustDoc: nil, isMutedProse: false,
            insideBorderedSurface: false, onOpenThreadReference: nil
        ).environment(\.threadFeedStaticRendering, true)
        XCTAssertGreaterThan(try height(view, .accessibility2), try height(view, .large) * 1.5)
    }

    func testCodeBlockHeightGrowsWithTextSize() throws {
        let view = ThreadCodeBlockView(language: "swift", code: "let a = 1\nlet b = 2\nlet c = 3")
            .environment(\.threadFeedStaticRendering, true)
        let normal = try height(view, .large)
        SettingsAppearancePageModel(preferences: preferences).setBaseFontSize(22)
        XCTAssertGreaterThan(try height(view, .large), normal)
    }

    #if canImport(UIKit)
    /// The mounted text view, after the settings change that a reader would make with the thread open.
    func testMountedSelectableProseViewFollowsBothSizes() throws {
        let host = UIHostingController(rootView: ThreadMarkdownProseSegmentView(
            entries: [.block(.paragraph(id: 1, text: Self.longText))], rustDoc: nil, isMutedProse: false,
            insideBorderedSurface: false, onOpenThreadReference: nil
        ).frame(width: 340))
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 1_600))
        window.rootViewController = host
        window.isHidden = false
        defer { window.isHidden = true }
        func mounted() throws -> (points: CGFloat, height: CGFloat) {
            RunLoop.main.run(until: Date().addingTimeInterval(0.3))
            window.layoutIfNeeded()
            let view = try XCTUnwrap(Self.firstTextView(in: host.view))
            let font = try XCTUnwrap(view.attributedText.attribute(.font, at: 0, effectiveRange: nil) as? UIFont)
            return (font.pointSize, view.bounds.height)
        }
        host.traitOverrides.preferredContentSizeCategory = .large
        let normal = try mounted()
        XCTAssertEqual(normal.points, 16)
        host.traitOverrides.preferredContentSizeCategory = .accessibilityLarge
        let system = try mounted()
        XCTAssertEqual(system.points, 31, accuracy: 0.5)
        XCTAssertGreaterThan(system.height, normal.height * 1.5)
        host.traitOverrides.preferredContentSizeCategory = .large
        SettingsAppearancePageModel(preferences: preferences).setBaseFontSize(22)
        let inApp = try mounted()
        XCTAssertEqual(inApp.points, 22)
        XCTAssertGreaterThan(inApp.height, normal.height)
    }

    func testSelectableParagraphFontsFollowTheTextSize() throws {
        func sizes() -> [CGFloat] {
            let text = ThreadInlineMarkdownRenderer.uiAttributedString(
                from: [.text("a"), .inlineCode("b")],
                font: ThreadSelectableFontSpec(size: ThreadRNFeedStyle.bodyFontSize, bold: false), menuLinks: [], palette: .light,
                baseColor: .black, inlineCodeBackground: .gray, chipBackground: .gray, lineSpacing: 4,
                canOpenFeedFile: false, canOpenFeedMedia: false
            )
            return (0..<2).compactMap { (text.attribute(.font, at: $0, effectiveRange: nil) as? UIFont)?.pointSize }
        }
        XCTAssertEqual(sizes(), [16, 14.5])
        SettingsAppearancePageModel(preferences: preferences).setBaseFontSize(22)
        XCTAssertEqual(sizes(), [22, 20])
        SettingsAppearancePageModel(preferences: preferences).setBaseFontSize(11)
        XCTAssertEqual(sizes(), [12, 12], "Never below the 12 pt floor")
    }

    private static func firstTextView(in view: UIView) -> UITextView? {
        view as? UITextView ?? view.subviews.lazy.compactMap(firstTextView).first
    }
    #endif

    // MARK: P1-51 system size and in-app size together

    func testSystemSizeAndInAppSizeMultiply() {
        let shared = GoatReadingPreferences.shared
        shared.setSystemTextSize(.accessibility1)
        XCTAssertEqual(ThreadRNFeedStyle.bodyFontSize, 26.5, "16 * 1.65")
        SettingsAppearancePageModel(preferences: preferences).setBaseFontSize(20)
        XCTAssertEqual(ThreadRNFeedStyle.bodyFontSize, 33, "16 * 1.65 * 20 / 16")
        // The app root replaces the environment's size with the in-app one, so a view must not lose the system's.
        XCTAssertEqual(shared.metrics(for: .xLarge), shared.metrics)
        XCTAssertEqual(ThreadRNFeedStyle.bodyLineSpacing, 4 * 33 / 16, accuracy: 0.01)
    }

    func testScaleStopsAtTheLargestSystemSize() {
        let both = GoatDynamicTypeMetrics(dynamicTypeSize: .accessibility5, inAppBaseSize: 22)
        XCTAssertEqual(both.pointSize(16), GoatDynamicTypeMetrics(dynamicTypeSize: .accessibility5).pointSize(16))
    }

    func testStyledInlineTextIsRebuiltAtTheNewSize() {
        let before = ThreadInlineMarkdownRenderer.attributedString(for: "plain", palette: .light)
        SettingsAppearancePageModel(preferences: preferences).setBaseFontSize(22)
        XCTAssertNotEqual(ThreadInlineMarkdownRenderer.attributedString(for: "plain", palette: .light), before)
    }

    func testOnlyReadersOfTheChangedSettingAreTold() {
        final class Flag: @unchecked Sendable { var fired = false }
        let text = Flag(), math = Flag()
        withObservationTracking { _ = ThreadRNFeedStyle.bodyFont } onChange: { text.fired = true }
        withObservationTracking { _ = GoatReadingPreferences.shared.rendersMath } onChange: { math.fired = true }
        SettingsAppearancePageModel(preferences: preferences).setBaseFontSize(19)
        XCTAssertTrue(text.fired)
        XCTAssertFalse(math.fired)
    }

    // MARK: P1-51 Inbox

    func testInboxBodyHeightGrowsWithDynamicType() throws {
        let view = inboxBody()
        XCTAssertGreaterThan(try height(view, .accessibility2), try height(view, .large) * 1.3)
    }

    func testInboxBodyHeightGrowsWithTheInAppTextSize() throws {
        let normal = try height(inboxBody(), .large)
        SettingsAppearancePageModel(preferences: preferences).setBaseFontSize(22)
        XCTAssertGreaterThan(try height(inboxBody(), .large), normal)
    }

    func testApprovalBodyKeepsItsFullHeightWhenSpaceIsTight() throws {
        let body = InboxExpandedBody(
            viewModel: InboxViewModel(),
            item: InboxDecisionItem(
                id: "a1", threadID: "t", kind: .approval, title: "Run command", summary: "", requiresBiometricApproval: false,
                machineID: "m", approval: InboxApprovalRequest(detail: "git push origin a_branch_name_that_needs_a_second_line")
            ),
            queue: [], routes: Self.routes, client: PreviewGoatCoreClient(), onRefresh: {}, onOpenThread: {}
        )
        let free = try height(ProposedHeight(height: nil) { body }, .accessibility2)
        XCTAssertEqual(try height(ProposedHeight(height: 60) { body }, .accessibility2), free)
    }

    // MARK: P1-34 math

    func testRenderMathOffKeepsFormulasAsText() {
        let markdown = "Mass $E=mc^2$ here\n\n$$\nx_1 + x_2\n$$"
        func mathBlocks() -> Int {
            RustRichMarkdownBridge.parseDocumentCached(markdown).blocks.filter {
                if case .mathBlock = $0 { true } else { false }
            }.count
        }
        func inlineMath() -> Int {
            RustRichMarkdownBridge.parseInlineSpansCached("Mass $E=mc^2$ here").filter {
                if case .inlineMath = $0 { true } else { false }
            }.count
        }
        let model = SettingsAppearancePageModel(preferences: preferences)
        XCTAssertEqual(mathBlocks(), 1)
        XCTAssertEqual(inlineMath(), 1)
        model.setMathRenderingEnabled(false)
        XCTAssertEqual(mathBlocks(), 0, "Turning Render math off reaches a document that was already cached")
        XCTAssertEqual(inlineMath(), 0)
        XCTAssertEqual(RustRichMarkdownBridge.parseInlineSpansCached("Mass $E=mc^2$ here"), [.text("Mass $E=mc^2$ here")])
        model.setMathRenderingEnabled(true)
        XCTAssertEqual(mathBlocks(), 1)
        XCTAssertEqual(inlineMath(), 1)
    }

    func testProjectedRustDocumentHonoursRenderMathOff() {
        let document = RustRichMarkdownDocumentDTO(blocks: [
            RustRichMarkdownBlockDTO(id: 1, nodes: [RustRichMarkdownBlockNodeDTO(parent: nil, depth: 0, kind: .mathBlock(tex: "x_1"))]),
        ])
        SettingsAppearancePageModel(preferences: preferences).setMathRenderingEnabled(false)
        let projected = RustRichMarkdownBridge.project(document: document, preserveSoftBreaks: true)
        XCTAssertEqual(projected.blocks, [.paragraph(id: 1, text: "$$\nx_1\n$$")])
        XCTAssertEqual(projected.inlineSpansByBlockID[1], [.text("$$\nx_1\n$$")])
    }

    // MARK: P1-34 tool calls

    func testToolCallVisibilityFiltersFeedRowsAndSurvivesReload() {
        let state = ThreadFeedState()
        let settings = SettingsThreadBehaviorPageModel(preferences: preferences)
        func shown() -> Set<String> { Self.activityIDs(state.rows(for: Self.feed())) }

        XCTAssertTrue(shown().isSuperset(of: ["ok", "bad", "notice"]))
        settings.selectToolCall("hideSuccessful")
        XCTAssertFalse(shown().contains("ok"))
        XCTAssertTrue(shown().isSuperset(of: ["bad", "notice"]))
        settings.selectToolCall("hideAll")
        XCTAssertTrue(shown().isDisjoint(with: ["ok", "bad"]))
        XCTAssertTrue(shown().contains("notice"), "Only tool calls hide")
        XCTAssertEqual(
            SettingsPreferences(storage: UserDefaultsPreferenceStorage()).document.resolvedToolCallVisibility, .hideAll
        )
        settings.selectToolCall("showAll")
        XCTAssertTrue(shown().isSuperset(of: ["ok", "bad", "notice"]))
    }

    func testZenShowsOnlyTheFinalAnswer() {
        let state = ThreadFeedState()
        SettingsThreadBehaviorPageModel(preferences: preferences).selectToolCall("zen")
        let messages = state.rows(for: Self.feed()).compactMap { row -> String? in
            if case .message(let message) = row { message.id } else { nil }
        }
        XCTAssertEqual(messages, ["user", "final"])
    }

    func testZenHidesTheReplyBeingWrittenAndKeepsASteerAnswer() {
        func message(_ id: String, _ role: ThreadMessageRole, _ intent: ThreadFeedInputIntent = .normal) -> ThreadFeedSourceEntry {
            .message(ThreadFeedMessage(
                item: ThreadMessageItem(id: id, role: role, authorLabel: "", body: id, timestampLabel: "", isStreaming: false),
                runID: "r1", intent: intent, phase: role == .assistant ? .commentary : nil, createdAt: Date(timeIntervalSince1970: 1)
            ))
        }
        let entries = [
            message("ask", .user), message("early", .assistant), message("steer", .user, .steer),
            message("steer-answer", .assistant), message("writing", .assistant),
        ]
        let started = Date(timeIntervalSince1970: 1)
        let open = ThreadFeedSource(
            entries: entries, latestRun: ThreadFeedRun(runID: "r1", status: .running, startedAt: started), activeWorkStartedAt: started
        )
        XCTAssertEqual(ThreadToolVisibilityPreference.zenAnswerIDs(open), ["steer-answer"])
        let settled = ThreadFeedSource(
            entries: entries, latestRun: ThreadFeedRun(runID: "r1", status: .completed, startedAt: started, completedAt: started)
        )
        XCTAssertEqual(ThreadToolVisibilityPreference.zenAnswerIDs(settled), ["steer-answer", "writing"])
    }

    func testOmittedHistoryCanStillBeLoadedInEveryMode() {
        let state = ThreadFeedState()
        let settings = SettingsThreadBehaviorPageModel(preferences: preferences)
        let marker = Self.activity("deferred-work:r1:0", .dynamicTool, 1, deferred: true)
        let feed = Self.resolved(
            [Self.message("user", .user, 0), marker, Self.message("final", .assistant, 5, phase: .finalAnswer)], status: .completed
        )
        for mode in SettingsToolCallVisibility.allCases {
            settings.selectToolCall(mode.rawValue)
            let loads = state.rows(for: feed).contains { row in
                if case .runFold(let fold) = row { fold.loadsDeferredWork } else { false }
            }
            XCTAssertTrue(loads, "\(mode)")
        }
    }

    func testZenDoesNotFoldWhatItKeeps() {
        let state = ThreadFeedState()
        SettingsThreadBehaviorPageModel(preferences: preferences).selectToolCall("zen")
        let entries = [
            Self.message("ask", .user, 0), Self.message("early", .assistant, 1, phase: .commentary),
            Self.activity("warning", .error, 2, lifecycle: .idle), Self.message("steer", .user, 3, intent: .steer),
            Self.message("steer-answer", .assistant, 4, phase: .commentary), Self.message("final", .assistant, 5, phase: .finalAnswer),
        ]
        let settled = state.rows(for: Self.resolved(entries, status: .completed))
        XCTAssertEqual(Self.messageIDs(settled), ["ask", "steer", "steer-answer", "final"])
        XCTAssertTrue(Self.activityIDs(settled).contains("warning"))
        let working = state.rows(for: Self.resolved(entries, status: .running))
        XCTAssertFalse((settled + working).contains { if case .runFold = $0 { true } else { false } }, "RN zen has no folds")
    }

    func testAQueuedFollowUpDoesNotChangeWhatZenShows() {
        let turn = [
            Self.message("ask", .user, 0),
            Self.message("writing", .assistant, 1, phase: .commentary, body: "Reading the log."),
        ]
        let queued = OutboxMessageEntry(id: "next", threadID: "t", text: "Then deploy", status: .queued)
        let withQueue = turn + [.message(ThreadFeedMessage(
            item: ThreadMessageItem(
                id: "next", role: .user, authorLabel: "", body: "Then deploy", timestampLabel: "", isStreaming: false,
                localTime: .queued(queued)
            ),
            runID: nil, createdAt: Date(timeIntervalSince1970: 2_000)
        ))]
        let before = Self.resolved(turn, status: .running).source
        let after = Self.resolved(withQueue, status: .running).source
        XCTAssertEqual(ThreadToolVisibilityPreference.zenAnswerIDs(before), [])
        XCTAssertEqual(ThreadToolVisibilityPreference.zenAnswerIDs(after), [])
        XCTAssertEqual(ThreadToolVisibilityPreference.liveAnswerPreview(after), "Reading the log.")
        // Work the host has not given a run yet: only its position says the reply is still being written.
        let runless = ThreadFeedSource(
            entries: withQueue, activeWorkStartedAt: Date(timeIntervalSince1970: 1_000), runlessWorkActive: true
        )
        XCTAssertEqual(ThreadToolVisibilityPreference.zenAnswerIDs(runless), [])
    }

    func testZenShowsAReplyOpenedFromSearch() {
        let state = ThreadFeedState()
        SettingsThreadBehaviorPageModel(preferences: preferences).selectToolCall("zen")
        XCTAssertFalse(Self.messageIDs(state.rows(for: Self.feed())).contains("interim"))
        state.revealedMessageID = "interim"
        XCTAssertEqual(Self.messageIDs(state.rows(for: Self.feed())), ["user", "interim", "final"])
    }

    func testRowsAreNotRebuiltWhenNothingChanged() {
        let state = ThreadFeedState()
        SettingsThreadBehaviorPageModel(preferences: preferences).selectToolCall("zen")
        let first = state.rows(for: Self.feed())
        XCTAssertEqual(state.rows(for: Self.feed()), first)
        XCTAssertEqual(state.perfRowsComputeCount, 1)
    }

    func testZenNamesWhatTheAgentIsWritingNow() {
        let state = ThreadFeedState()
        SettingsThreadBehaviorPageModel(preferences: preferences).selectToolCall("zen")
        let rows = state.rows(for: Self.resolved([
            Self.message("ask", .user, 0),
            Self.message("now", .assistant, 1, phase: .commentary, body: "Checking the build. Then the tests."),
            Self.activity("run", .commandExecution, 2),
        ], status: .running))
        guard case .thinking(_, let label)? = rows.last else { return XCTFail("The live row is last") }
        XCTAssertEqual(label, "Checking the build.")
    }

    func testHiddenToolsKeepTheirArtifactsUnderTheAnswer() throws {
        let state = ThreadFeedState()
        SettingsThreadBehaviorPageModel(preferences: preferences).selectToolCall("hideAll")
        let answer = try XCTUnwrap(state.rows(for: Self.feed()).compactMap { row -> ThreadFeedMessageRow? in
            if case .message(let message) = row, message.id == "final" { message } else { nil }
        }.first)
        XCTAssertEqual(answer.artifacts.map(\.title), ["Report"])
    }

    // MARK: Fixtures

    private static let longText = String(repeating: "Text that wraps over several lines. ", count: 8)

    private static let routes = InboxRoutes(
        openDecisionInbox: nil, openMachines: nil, openAddEnvironment: nil, openThread: { _, _ in }, machineFilterID: { nil },
        answerUserInput: nil, answerSecretRequest: nil, respondHandoff: nil
    )

    /// Reports the size its content takes when offered `height`.
    private struct ProposedHeight: Layout {
        let height: CGFloat?

        func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
            subviews[0].sizeThatFits(ProposedViewSize(width: proposal.width, height: height))
        }

        func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
            subviews[0].place(at: bounds.origin, proposal: ProposedViewSize(bounds.size))
        }
    }

    private func height(_ view: some View, _ size: DynamicTypeSize) throws -> CGFloat {
        let renderer = ImageRenderer(content: view.environment(\.dynamicTypeSize, size).frame(width: 340))
        return CGFloat(try XCTUnwrap(renderer.cgImage).height)
    }

    private func inboxBody() -> some View {
        InboxExpandedBody(
            viewModel: InboxViewModel(),
            item: InboxDecisionItem(
                id: "h1", threadID: "t", kind: .handoff, title: "Finish the sign-in step for this account", summary: "",
                requiresBiometricApproval: false, machineID: "m", routedToParent: true, parentTitle: "Release thread",
                canOperate: false
            ),
            queue: [], routes: Self.routes,
            client: PreviewGoatCoreClient(), onRefresh: {}, onOpenThread: {}
        )
    }

    private static func activityIDs(_ rows: [ThreadFeedRow]) -> Set<String> {
        Set(rows.flatMap { row -> [String] in
            if case .workLog(let model) = row { model.rows.map(\.activity.id) } else { [] }
        })
    }

    private static func messageIDs(_ rows: [ThreadFeedRow]) -> [String] {
        rows.compactMap { if case .message(let message) = $0 { message.id } else { nil } }
    }

    private static func message(
        _ id: String, _ role: ThreadMessageRole, _ second: Double, phase: ThreadFeedAnswerPhase? = nil,
        intent: ThreadFeedInputIntent = .normal, body: String? = nil
    ) -> ThreadFeedSourceEntry {
        .message(ThreadFeedMessage(
            item: ThreadMessageItem(id: id, role: role, authorLabel: "", body: body ?? id, timestampLabel: "", isStreaming: false),
            runID: "r1", intent: intent, phase: phase, createdAt: Date(timeIntervalSince1970: 1_000 + second)
        ))
    }

    private static func activity(
        _ id: String, _ kind: ThreadFeedItemKind, _ second: Double, lifecycle: ThreadFeedLifecycle = .completed, deferred: Bool = false
    ) -> ThreadFeedSourceEntry {
        .activity(ThreadFeedActivity(
            id: id, createdAt: Date(timeIntervalSince1970: 1_000 + second), runID: "r1", kind: kind, lifecycle: lifecycle,
            label: id, deferredWork: deferred
        ))
    }

    private static func resolved(_ entries: [ThreadFeedSourceEntry], status: ThreadFeedRunStatus) -> ThreadFeedSourceResolver.Resolved {
        let start = Date(timeIntervalSince1970: 1_000)
        let running = status == .running
        return ThreadFeedSourceResolver.Resolved(
            source: ThreadFeedSource(
                entries: entries,
                latestRun: ThreadFeedRun(
                    runID: "r1", status: status, startedAt: start, completedAt: running ? nil : start.addingTimeInterval(9)
                ),
                activeWorkStartedAt: running ? start : nil
            ),
            timingKnown: true
        )
    }

    /// A stopped run, so the presenter prints each activity instead of folding them.
    private static func feed() -> ThreadFeedSourceResolver.Resolved {
        func at(_ second: Double) -> Date { Date(timeIntervalSince1970: 1_000 + second) }
        func message(_ id: String, _ role: ThreadMessageRole, _ second: Double, _ phase: ThreadFeedAnswerPhase?) -> ThreadFeedSourceEntry {
            .message(ThreadFeedMessage(
                item: ThreadMessageItem(id: id, role: role, authorLabel: "", body: "Body of \(id)", timestampLabel: "", isStreaming: false),
                runID: "r1", phase: phase, createdAt: at(second)
            ))
        }
        func activity(_ id: String, _ kind: ThreadFeedItemKind, _ second: Double, fails: Bool = false, artifact: ThreadFeedArtifactRef? = nil) -> ThreadFeedSourceEntry {
            .activity(ThreadFeedActivity(
                id: id, createdAt: at(second), runID: "r1", kind: kind, lifecycle: fails ? .failed : .completed, label: id,
                indicatesFailure: fails, savedArtifact: artifact
            ))
        }
        return ThreadFeedSourceResolver.Resolved(
            source: ThreadFeedSource(
                entries: [
                    message("user", .user, 0, nil),
                    message("interim", .assistant, 1, .commentary),
                    activity("ok", .commandExecution, 2, artifact: ThreadFeedArtifactRef(id: "a1", artifactID: "a1", title: "Report", version: 1)),
                    activity("bad", .commandExecution, 3, fails: true),
                    activity("notice", .notification, 4),
                    message("final", .assistant, 5, .finalAnswer),
                ],
                latestRun: ThreadFeedRun(runID: "r1", status: .failed, startedAt: at(0), completedAt: at(6))
            ),
            timingKnown: true
        )
    }
}
