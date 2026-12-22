import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// Build 21 on JUN's iPhone (2026-12-22): the keyboard stayed open after a tap on a chat, a thread sometimes opened on
/// empty white space below its last message, and table cells showed `<br>` as text.
@MainActor
final class Build22LiveUXKeyboardScrollTableTests: XCTestCase {

    // MARK: - Keyboard

    func testAFeedTapClosesTheComposerKeyboardAndLeavesReadOnlySelectionAlone() {
        typealias Policy = ChatKeyboardDismissPolicy
        XCTAssertTrue(Policy.shouldResign(owner: .composer, scope: .composerOnly))
        XCTAssertTrue(Policy.shouldResign(owner: .composer, scope: .anyInput))
        XCTAssertTrue(Policy.shouldResign(owner: .otherInput, scope: .anyInput), "the bot composer and its find bar")
        XCTAssertFalse(Policy.shouldResign(owner: .otherInput, scope: .composerOnly), "Find and a card's answer in a thread")
        for scope in [ChatKeyboardDismissScope.composerOnly, .anyInput] {
            XCTAssertFalse(Policy.shouldResign(owner: .readOnlyText, scope: scope), "a long-press selection survives a tap")
            XCTAssertFalse(Policy.shouldResign(owner: .none, scope: scope))
        }
    }

    func testAControlThatTurnsToTheComposerKeepsTheKeyboard() {
        let gate = ChatKeyboardDismissGate()
        let tap = Date(timeIntervalSinceReferenceDate: 1_000)
        XCTAssertTrue(gate.closesKeyboard(tappedAt: tap), "a plain tap closes it")
        gate.composerChanged(now: tap.addingTimeInterval(0.02))
        XCTAssertFalse(gate.closesKeyboard(tappedAt: tap), "Edit ran just after the tap was seen")
        gate.composerChanged(now: tap.addingTimeInterval(-0.02))
        XCTAssertFalse(gate.closesKeyboard(tappedAt: tap), "Edit ran just before the tap was seen")
        XCTAssertTrue(gate.closesKeyboard(tappedAt: tap.addingTimeInterval(1)), "earlier typing does not block a later tap")
    }

    func testStreamingNeverScrollsUnderAFingerThatIsClosingTheKeyboard() {
        let tracker = ThreadFeedScrollTracker()
        _ = tracker.endFollow.begin(key: ThreadFeedEndFollow.landingKey(threadID: "t", hasRows: true))
        tracker.userScrolling = true
        tracker.handleGeometryChange(Self.state(offset: 5_000, content: 3_000, container: 800))
        XCTAssertFalse(tracker.isStranded(disclosing: false), "a finger or a bounce past the end keeps its offset")
        XCTAssertFalse(tracker.shouldExecuteBottomFollow(explicitJump: false, disclosing: false))
        tracker.userScrolling = false
        XCTAssertTrue(tracker.isStranded(disclosing: false), "at rest the feed comes back to its last row")
    }

    func testBothChatsShareTheKeyboardModifier() throws {
        let thread = try Self.code("Threads/Detail/ThreadFeedScrollView.swift")
        XCTAssertTrue(thread.contains("ChatKeyboardDismissModifier(scope: .composerOnly)"))
        XCTAssertFalse(thread.contains(".scrollDismissesKeyboard(.never)"))
        XCTAssertTrue(try Self.code("Bots/Chat/GoatBotChatView.swift").contains("GoatBotFeedInteractionModifier("))
        XCTAssertTrue(try Self.code("Bots/Chat/GoatBotChatView+Scrolling.swift").contains("ChatKeyboardDismissModifier(scope: .anyInput"))
        XCTAssertTrue(try Self.code("Threads/Detail/ChatKeyboardDismissSupport.swift").contains(".scrollDismissesKeyboard(.interactively)"))
    }

    // MARK: - End of feed

    func testAnOffsetPastTheContentIsNotTheBottom() {
        let stranded = ThreadFeedScrollMetrics.measure(
            offsetY: 2_900, containerHeight: 800, contentHeight: 3_000, insetTop: 0, insetBottom: 0
        )
        XCTAssertTrue(stranded.pastEnd)
        XCTAssertFalse(stranded.atBottom, "700 pt of empty space is not the bottom")
        let resting = ThreadFeedScrollMetrics.measure(
            offsetY: 2_260, containerHeight: 800, contentHeight: 3_000, insetTop: 0, insetBottom: 60
        )
        XCTAssertFalse(resting.pastEnd, "the floating band's inset is part of the resting end")
        XCTAssertTrue(resting.atBottom)
        let short = ThreadFeedScrollMetrics.measure(
            offsetY: -62, containerHeight: 800, contentHeight: 200, insetTop: 62, insetBottom: 0
        )
        XCTAssertFalse(short.pastEnd, "a short thread rests at its top")
        XCTAssertTrue(ThreadFeedScrollMetrics.measure(
            offsetY: 400, containerHeight: 800, contentHeight: 200, insetTop: 62, insetBottom: 0
        ).pastEnd, "a short thread scrolled out of sight is stranded")
    }

    /// Empty, filled, tall rows settling shorter, keyboard up and down, a taller bottom inset: whatever order the sizes
    /// change in, neither chat may come to rest below its last row.
    func testNoSizeChangeLeavesEitherChatBelowItsLastRow() {
        struct Size { let content: CGFloat; let container: CGFloat; let inset: CGFloat; let label: String }
        let steps = [
            Size(content: 33, container: 852, inset: 12, label: "empty"),
            Size(content: 29_408, container: 852, inset: 12, label: "filled, heights estimated"),
            Size(content: 9_100, container: 852, inset: 12, label: "tall markdown measured shorter"),
            Size(content: 9_100, container: 500, inset: 0, label: "keyboard up"),
            Size(content: 9_100, container: 852, inset: 12, label: "keyboard down"),
            Size(content: 9_100, container: 852, inset: 90, label: "floating band"),
            Size(content: 9_100, container: 852, inset: 12, label: "band gone"),
            Size(content: 300, container: 852, inset: 12, label: "history replaced by a short page"),
        ]
        func end(_ s: Size) -> CGFloat {
            ChatFeedEnd.restingOffset(contentHeight: s.content, containerHeight: s.container, insetTop: 0, insetBottom: s.inset)
        }

        let tracker = ThreadFeedScrollTracker()
        _ = tracker.endFollow.begin(key: ThreadFeedEndFollow.landingKey(threadID: "t", hasRows: true))
        var threadOffset: CGFloat = 0
        var anchor = GoatBotFeedAnchorState()
        var botOffset: CGFloat = 0
        var botOld: GoatBotFeedScrollGeometry?
        for step in steps {
            let state = Self.state(offset: threadOffset, content: step.content, container: step.container, inset: step.inset)
            tracker.handleGeometryChange(state)
            let tail = ChatFeedTailPlacement.resolve(
                laidOut: true, gap: threadOffset + step.container - step.inset - step.content,
                contentFits: state.contentFits, pastEnd: state.pastEnd
            )
            if tail.isStranded(following: tracker.endFollow.isFollowing, pastEnd: state.pastEnd)
                || tracker.endFollow.shouldFollowContentGrowth(atBottom: state.atBottom, contentFits: state.contentFits, disclosing: false)
            {
                threadOffset = end(step)
            }
            XCTAssertEqual(threadOffset, end(step), accuracy: ChatFeedTailPlacement.slack, "thread: \(step.label)")

            let bot = GoatBotFeedScrollGeometry.measure(
                offsetY: botOffset, containerHeight: step.container, contentHeight: step.content, insetBottom: step.inset
            )
            if anchor.handleGeometryChange(old: botOld, new: bot) { botOffset = end(step) }
            botOld = bot
            XCTAssertLessThanOrEqual(botOffset, end(step) + ChatFeedEnd.tolerance, "bot chat: \(step.label)")
        }
    }

    func testAReaderWhoScrolledUpStaysPutWhileRowsSettle() {
        let tracker = ThreadFeedScrollTracker()
        _ = tracker.endFollow.begin(key: ThreadFeedEndFollow.landingKey(threadID: "t", hasRows: true))
        tracker.userScrolling = true
        tracker.handleGeometryChange(Self.state(offset: 1_000, content: 9_000, container: 800))
        tracker.userScrolling = false
        let grown = Self.state(offset: 1_000, content: 9_600, container: 800)
        tracker.handleGeometryChange(grown)
        XCTAssertFalse(tracker.isStranded(disclosing: false))
        XCTAssertFalse(tracker.endFollow.shouldFollowContentGrowth(atBottom: grown.atBottom, contentFits: false, disclosing: false))
        XCTAssertFalse(tracker.shouldExecuteBottomFollow(explicitJump: false, disclosing: false))
    }

    /// A VoiceOver page moves the feed with no finger on it.
    func testAReaderTakenAwayByAnAnimatedScrollIsNotPulledBack() throws {
        XCTAssertTrue(try Self.code("Threads/Detail/ThreadFeedScrollView.swift").contains("|| phase == .animating"))
        let tracker = ThreadFeedScrollTracker()
        _ = tracker.endFollow.begin(key: ThreadFeedEndFollow.landingKey(threadID: "t", hasRows: true))
        tracker.userScrolling = true
        tracker.handleGeometryChange(Self.state(offset: 0, content: 9_000, container: 800))
        tracker.userScrolling = false
        XCTAssertFalse(tracker.isStranded(disclosing: false), "the last row is far below, and that is where they left it")

        var anchor = GoatBotFeedAnchorState()
        let top = GoatBotFeedScrollGeometry.measure(offsetY: 0, containerHeight: 800, contentHeight: 9_000, insetBottom: 0)
        let measured = GoatBotFeedScrollGeometry.measure(offsetY: 0, containerHeight: 800, contentHeight: 9_600, insetBottom: 0)
        anchor.animatedScrollBegan()
        XCTAssertFalse(anchor.handleGeometryChange(old: nil, new: top))
        XCTAssertFalse(anchor.isFollowingBottom)
        anchor.animatedScrollEnded(atEnd: false)
        XCTAssertFalse(anchor.handleGeometryChange(old: top, new: measured), "rows measured on the way do not pull it back")

        anchor = GoatBotFeedAnchorState()
        _ = anchor.handleGeometryChange(old: nil, new: top)
        anchor.animatedScrollBegan()
        XCTAssertTrue(anchor.isAnimatedScroll, "the offset was reported before the animation")
        anchor.animatedScrollEnded(atEnd: false)
        XCTAssertFalse(anchor.handleGeometryChange(old: top, new: measured), "and no report came during it")
    }

    func testThePillsAnimatedJumpKeepsFollowingToTheNewestRow() {
        var anchor = GoatBotFeedAnchorState()
        anchor.releaseBottomFollowForJump()
        anchor.isFollowingBottom = true
        anchor.animatedScrollBegan()
        let onTheWay = GoatBotFeedScrollGeometry.measure(offsetY: 4_000, containerHeight: 800, contentHeight: 9_000, insetBottom: 0)
        XCTAssertTrue(anchor.handleGeometryChange(old: nil, new: onTheWay), "rows measured on the way down do not stop it short")
        XCTAssertTrue(anchor.isFollowingBottom)

        anchor.releaseBottomFollowForJump()
        anchor.animatedScrollBegan()
        XCTAssertFalse(anchor.handleGeometryChange(old: nil, new: onTheWay), "a jump up to the first unread row")
        XCTAssertFalse(anchor.isFollowingBottom)
    }

    func testAMatchHeldByFindIsNotLeftForTheEndFromPastTheEnd() {
        var anchor = GoatBotFeedAnchorState()
        let jump = anchor.beginProgrammaticJump()
        anchor.finishProgrammaticJump(generation: jump)
        let pastEnd = GoatBotFeedScrollGeometry.measure(offsetY: 5_000, containerHeight: 800, contentHeight: 3_000, insetBottom: 0)
        XCTAssertFalse(anchor.handleGeometryChange(old: nil, new: pastEnd))
        XCTAssertFalse(anchor.isFollowingBottom)
        let atEnd = GoatBotFeedScrollGeometry.measure(offsetY: 2_200, containerHeight: 800, contentHeight: 3_000, insetBottom: 0)
        _ = anchor.handleGeometryChange(old: pastEnd, new: atEnd)
        XCTAssertTrue(anchor.isFollowingBottom, "the real end resumes following")
    }

    func testAFoldInProgressIsNotPulledToTheEnd() {
        let tracker = ThreadFeedScrollTracker()
        tracker.handleGeometryChange(Self.state(offset: 5_000, content: 3_000, container: 800))
        XCTAssertFalse(tracker.isStranded(disclosing: true))
        XCTAssertTrue(tracker.isStranded(disclosing: false), "once the fold settles the feed recovers")
    }

    func testTheStabilizerRepeatsUntilTheLastRowIsOnScreenAndThenStops() {
        var stabilizer = ChatFeedTailStabilizer()
        XCTAssertEqual(stabilizer.step(.missing), .wait, "geometry may arrive a frame late")
        XCTAssertEqual(stabilizer.step(.missing), .scrollToRow(fromEnd: 8), "nothing is laid out: the end alone moves nothing")
        XCTAssertEqual(stabilizer.step(.missing), .scrollToEnd)
        XCTAssertEqual(stabilizer.step(.missing), .wait)
        XCTAssertEqual(stabilizer.step(.missing), .scrollToRow(fromEnd: 32), "from further back")
        XCTAssertEqual(stabilizer.step(.belowViewport), .scrollToEnd)
        XCTAssertEqual(stabilizer.step(.settled), .wait)
        XCTAssertEqual(stabilizer.step(.settled, grew: true), .scrollToEnd, "a streamed row arrived")
        XCTAssertEqual(stabilizer.step(.settled), .wait)
        XCTAssertEqual(stabilizer.step(.settled), .finished)
    }

    func testALaidOutLastRowIsReachedWithoutShowingEarlierRowsFirst() {
        var below = ChatFeedTailStabilizer()
        var above = ChatFeedTailStabilizer()
        for _ in 0..<2 {
            XCTAssertEqual(below.step(.belowViewport), .wait)
            XCTAssertEqual(below.step(.belowViewport), .scrollToEnd)
        }
        XCTAssertEqual(above.step(.aboveEmptySpace), .wait)
        XCTAssertEqual(above.step(.aboveEmptySpace), .scrollToEnd)
        XCTAssertEqual(above.step(.aboveEmptySpace), .wait)
        XCTAssertEqual(above.step(.aboveEmptySpace), .scrollToRow(fromEnd: 32), "the end alone did not move the feed")
    }

    func testTheStabilizerGivesUpInsteadOfScrollingForever() {
        for tail in [ChatFeedTailPlacement.missing, .aboveEmptySpace, .belowViewport] {
            var stabilizer = ChatFeedTailStabilizer()
            var steps = 0
            while stabilizer.step(tail, grew: true) != .finished, steps < 100 { steps += 1 }
            XCTAssertLessThan(steps, 20)
            XCTAssertEqual(stabilizer.corrections, ChatFeedTailStabilizer.maxCorrections)
        }
    }

    func testAFollowThatNeverSettlesStillEnds() {
        var stabilizer = ChatFeedTailStabilizer()
        var steps = 0
        while stabilizer.step(steps.isMultiple(of: 2) ? .settled : .belowViewport) != .finished, steps < 1_000 { steps += 1 }
        XCTAssertLessThanOrEqual(steps, ChatFeedTailStabilizer.maxSamples)
    }

    func testRowsThatArriveWhileAFollowGivesUpAreStillReached() async {
        var moves: [Int?] = []
        await ChatFeedTailStabilizer.follow(tail: { .belowViewport }, takeGrowth: { true }, mayMove: { true }, move: { moves.append($0) })
        XCTAssertEqual(moves, Array(repeating: nil, count: ChatFeedTailStabilizer.maxCorrections + 1), "one last scroll to the end")

        // Growth seen on a sample that only waits, right before the last one.
        moves = []
        var samples = 0
        await ChatFeedTailStabilizer.follow(
            tail: { .belowViewport }, takeGrowth: { samples += 1; return samples == 2 * ChatFeedTailStabilizer.maxCorrections + 1 },
            mayMove: { true }, move: { moves.append($0) }
        )
        XCTAssertEqual(moves.count, ChatFeedTailStabilizer.maxCorrections + 1)
    }

    func testTheSampleLimitNeverLeavesTheFeedOnAnEarlierRow() {
        var stabilizer = ChatFeedTailStabilizer()
        for _ in 0..<(ChatFeedTailStabilizer.maxSamples - 2) { _ = stabilizer.step(.settled, grew: true) }
        XCTAssertEqual(stabilizer.step(.missing), .wait)
        guard case .scrollToRow = stabilizer.step(.missing) else { return XCTFail("the last sample moves up") }
        XCTAssertEqual(stabilizer.step(.missing), .scrollToEnd)
        XCTAssertEqual(stabilizer.step(.missing), .finished)
    }

    func testWhatTheReaderSeesDecidesWhetherAFeedIsStranded() {
        typealias Tail = ChatFeedTailPlacement
        XCTAssertEqual(Tail.resolve(laidOut: true, gap: 0, contentFits: false, pastEnd: true), .settled)
        XCTAssertEqual(Tail.resolve(laidOut: true, gap: 716, contentFits: false, pastEnd: false), .aboveEmptySpace)
        XCTAssertEqual(Tail.resolve(laidOut: true, gap: -870, contentFits: false, pastEnd: false), .belowViewport)
        XCTAssertEqual(Tail.resolve(laidOut: true, gap: 600, contentFits: true, pastEnd: false), .settled, "a short thread")
        XCTAssertEqual(Tail.resolve(laidOut: true, gap: 600, contentFits: true, pastEnd: true), .aboveEmptySpace)
        XCTAssertEqual(Tail.resolve(laidOut: false, gap: 0, contentFits: false, pastEnd: false), .missing)
        XCTAssertTrue(Tail.missing.isStranded(following: true, pastEnd: false), "blank although the numbers look right")
        XCTAssertFalse(Tail.missing.isStranded(following: false, pastEnd: false), "the reader scrolled up")
        XCTAssertFalse(Tail.belowViewport.isStranded(following: false, pastEnd: false))
    }

    // MARK: - Tables

    func testBreakTagsInATableCellBecomeLines() {
        for tag in ["<br>", "<br/>", "<br />", "<BR>", "<Br />"] {
            XCTAssertEqual(MarkdownTableCellLineBreaks.normalized("전복·와규 솥밥 + 누룽지 숭늉\(tag)계절 반찬"), "전복·와규 솥밥 + 누룽지 숭늉\n계절 반찬", tag)
        }
        XCTAssertEqual(MarkdownTableCellLineBreaks.normalized("a <br> b<br><br>c"), "a\nb\n\nc")
        for untouched in ["a < b", "<bright>", "<break>", "plain"] {
            XCTAssertEqual(MarkdownTableCellLineBreaks.normalized(untouched), untouched)
        }
    }

    func testBreakTagsInsideCodeStayText() {
        XCTAssertEqual(MarkdownTableCellLineBreaks.normalized("use `<br>` here<br>next"), "use `<br>` here\nnext")
        XCTAssertEqual(MarkdownTableCellLineBreaks.normalized("``a ` <br/>``<br/>b"), "``a ` <br/>``\nb")
        XCTAssertEqual(MarkdownTableCellLineBreaks.normalized("open ` tick<br>b"), "open ` tick\nb", "an unclosed backtick is text")
    }

    /// Cells parsed by the Rust core arrive as spans; code is its own span there.
    func testBreakTagsInParsedCellsBecomeLinesOutsideCode() {
        let parsed: [MarkdownInlineSpan] = [
            .text("숭늉<br>"), .bold("굵게<BR/>둘째"), .inlineCode("<br>"), .link(label: "a<br />b", urlString: "https://a.b/<br>"),
        ]
        XCTAssertEqual(MarkdownTableCellLineBreaks.spans(source: "숭늉<br>굵게<BR/>둘째<br>a<br />b", parsed: parsed), [
            .text("숭늉\n"), .bold("굵게\n둘째"), .inlineCode("<br>"), .link(label: "a\nb", urlString: "https://a.b/<br>"),
        ])
        XCTAssertNil(MarkdownTableCellLineBreaks.spans(source: "no tag", parsed: parsed), "an ordinary cell keeps its cached text")
        XCTAssertEqual(
            MarkdownTableCellLineBreaks.spans(source: "**x**<br>`<br>`", parsed: nil),
            [.bold("x"), .text("\n"), .inlineCode("<br>")]
        )
    }

    /// The Rust core's cell text has no backticks left, so its code is measured from the spans.
    func testACodeCellIsMeasuredAsItIsDrawn() {
        let code: [MarkdownInlineSpan] = [.inlineCode("<br> or <br/> tag")]
        XCTAssertEqual(MarkdownTableCellLineBreaks.displayText(source: "<br> or <br/> tag", parsed: code), "<br> or <br/> tag")
        XCTAssertEqual(MarkdownTableCellLineBreaks.displayText(source: "a<br>b", parsed: [.text("a<br>b")]), "a\nb")
        XCTAssertEqual(MarkdownTableCellLineBreaks.displayText(source: "a<br>`<br>`", parsed: nil), "a\n`<br>`")
    }

    #if canImport(UIKit)
    func testATapTakesFocusFromTheRightField() {
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 393, height: 852))
        window.rootViewController = UIViewController()
        window.makeKeyAndVisible()
        defer { window.isHidden = true }
        let composer = ComposerKeyTextView()
        let answer = UITextField()
        for field in [composer, answer] as [UIView] { window.rootViewController?.view.addSubview(field) }

        XCTAssertTrue(composer.becomeFirstResponder())
        ChatKeyboardDismisser.dismiss(composer, scope: .composerOnly)
        XCTAssertFalse(composer.isFirstResponder)
        XCTAssertTrue(answer.becomeFirstResponder())
        ChatKeyboardDismisser.dismiss(answer, scope: .composerOnly)
        XCTAssertTrue(answer.isFirstResponder, "a thread leaves Find and a card's answer alone")
        ChatKeyboardDismisser.dismiss(answer, scope: .anyInput)
        XCTAssertFalse(answer.isFirstResponder)
    }
    #endif

    // The tests below use only API that Build 21 already had, so they also run against it.

    // MARK: - Build 21 behaviour: tables

    func testAColumnIsAsWideAsItsLongestLine() {
        let broken = MarkdownTableColumnLayout.columnWidths(headers: ["구성"], rows: [["누룽지 숭늉과 반찬<br>계절 과일"]])
        let longestLine = MarkdownTableColumnLayout.columnWidths(headers: ["구성"], rows: [["누룽지 숭늉과 반찬"]])
        XCTAssertEqual(broken, longestLine)
    }

    func testACellWithBreakTagsIsAsTallAsItsLines() {
        func height(_ cell: String) -> CGFloat {
            let view = ThreadMarkdownRendererView(markdown: "| 메뉴 | 구성 |\n|---|---|\n| 솥밥 | \(cell) |")
                .environment(\.goatPalette, .light).frame(width: 361)
            #if canImport(UIKit)
            return UIHostingController(rootView: view).sizeThatFits(in: CGSize(width: 361, height: 4_000)).height
            #else
            return NSHostingController(rootView: view).sizeThatFits(in: CGSize(width: 361, height: 4_000)).height
            #endif
        }
        let oneLine = height("가")
        XCTAssertGreaterThan(height("가<br>나<BR/>다"), oneLine + 20, "three lines")
        XCTAssertEqual(height("`<br>`"), oneLine, accuracy: 6, "inline code stays on one line")
    }

    #if canImport(UIKit)
    // MARK: - Build 21 behaviour: the real feeds in a window

    func testAThreadStrandedBelowItsLastRowComesBack() throws {
        for seed in [1, 4] {
            let host = ThreadHost(seed: seed)
            defer { host.close() }
            host.fill()
            host.spin(0.8)
            let scroll = try XCTUnwrap(host.scrollView)
            scroll.setContentOffset(CGPoint(x: 0, y: scroll.contentOffset.y + 700), animated: false)
            host.spin(0.8)
            XCTAssertLessThanOrEqual(host.pastEnd, 4, "seed \(seed): the feed stays in empty space")
            XCTAssertTrue(host.showsRowsNearTheEnd, "seed \(seed): the viewport is blank")
        }
    }

    func testAThreadShowsItsLastRowWhateverSettlesAfterOpening() throws {
        for seed in [7, 9, 11] {
            let host = ThreadHost(seed: seed)
            defer { host.close() }
            host.spin(0.1)
            host.fill()
            host.spin(1)
            XCTAssertTrue(host.showsRowsNearTheEnd, "seed \(seed): blank after opening. \(host.summary)")
            host.shrinkLastRow()
            host.spin(1)
            XCTAssertTrue(host.showsRowsNearTheEnd, "seed \(seed): blank after the last row settled shorter. \(host.summary)")
            host.resize(height: 500)
            host.spin(1)
            XCTAssertTrue(host.showsRowsNearTheEnd, "seed \(seed): blank with the keyboard up. \(host.summary)")
            host.resize(height: 852)
            host.spin(1)
            XCTAssertTrue(host.showsRowsNearTheEnd, "seed \(seed): blank after the keyboard closed. \(host.summary)")
        }
    }

    func testABotChatStrandedBelowItsLastRowComesBack() async throws {
        let host = await BotHost.make()
        defer { host.close() }
        try await host.settle(0.8)
        let scroll = try XCTUnwrap(host.scrollView)
        scroll.setContentOffset(CGPoint(x: 0, y: scroll.contentOffset.y + 600), animated: false)
        try await host.settle(0.8)
        XCTAssertLessThanOrEqual(host.pastEnd, 4, "the chat stays in empty space. \(host.summary)")
        XCTAssertTrue(host.showsRowsNearTheEnd, "the viewport is blank")
    }

    func testAnAnimatedScrollToTheTopStaysThere() async throws {
        let thread = ThreadHost(seed: 9)
        thread.fill()
        try await thread.settle(1)
        try await assertTheTopHolds(thread, "thread")
        thread.close()
        let bot = await BotHost.make()
        defer { bot.close() }
        try await bot.settle(1)
        try await assertTheTopHolds(bot, "bot chat")
    }

    /// UIKit starts the animation here but has no screen to advance it, so the test moves the offset itself.
    private func assertTheTopHolds(_ host: FeedHost, _ name: String) async throws {
        let scroll = try XCTUnwrap(host.scrollView)
        let start = scroll.contentOffset.y
        XCTAssertGreaterThan(start, 150, "\(name) opens at its end. \(host.summary)")
        scroll.setContentOffset(.zero, animated: true)
        for step in 1...8 {
            scroll.contentOffset.y = start * (1 - CGFloat(step) / 8)
            try await host.settle(0.03)
        }
        scroll.delegate?.scrollViewDidEndScrollingAnimation?(scroll)
        try await host.settle(1)
        XCTAssertLessThan(scroll.contentOffset.y, start / 2, "\(name) went back to its end. \(host.summary)")
    }

    func testTheBotFeedWatchesTapsAndLeavesTheComposerAlone() async throws {
        let host = await BotHost.make()
        defer { host.close() }
        try await host.settle(0.5)
        let marker = try XCTUnwrap(host.first(ThreadFeedTapRecognizer.MarkerView.self), "nothing watches taps on the bot feed")
        let taps = try XCTUnwrap(marker.coordinator)
        let feed = try XCTUnwrap(host.scrollView)
        XCTAssertTrue(taps.acceptsTap(at: feed.convert(CGPoint(x: feed.bounds.midX, y: feed.bounds.midY), to: host.window), touchedView: feed))
        let field = try XCTUnwrap(host.composerField, "the bot composer's field")
        let composer = field.convert(CGPoint(x: field.bounds.midX, y: field.bounds.midY), to: host.window)
        XCTAssertFalse(taps.acceptsTap(at: composer, touchedView: field), "a tap in the composer is not a feed tap")
    }
    #endif

    // MARK: - Helpers

    private static func state(
        offset: CGFloat, content: CGFloat, container: CGFloat, inset: CGFloat = 0
    ) -> ThreadFeedCoarseScrollState {
        .from(.measure(offsetY: offset, containerHeight: container, contentHeight: content, insetTop: 0, insetBottom: inset))
    }

    private static func code(_ path: String) throws -> String {
        let root = URL(fileURLWithPath: #filePath).resolvingSymlinksInPath()
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        return try String(contentsOf: root.appendingPathComponent("Sources/Features/\(path)"), encoding: .utf8)
            .split(separator: "\n", omittingEmptySubsequences: false)
            .filter { !$0.trimmingCharacters(in: .whitespaces).hasPrefix("//") }
            .joined(separator: "\n")
    }
}

#if canImport(UIKit)
/// A real screen in a window: reads its feed's `UIScrollView` and the pixels it draws.
@MainActor
private class FeedHost {
    let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 393, height: 852))

    func show(_ root: some View) {
        window.rootViewController = UIHostingController(rootView: root)
        window.makeKeyAndVisible()
    }

    func close() {
        window.isHidden = true
        window.rootViewController = nil
    }

    func spin(_ seconds: TimeInterval) { RunLoop.main.run(until: Date(timeIntervalSinceNow: seconds)) }

    /// The same wait for an async test: its main-actor job has to suspend, or no other main-actor task can run.
    func settle(_ seconds: TimeInterval) async throws {
        // discipline-allow: test-fixed-sleep real UIKit layout and scrolling; no child process or deadline
        try await Task.sleep(for: .seconds(seconds))
    }

    func resize(height: CGFloat) { window.rootViewController?.view.frame.size.height = height }

    func first<T: UIView>(_ type: T.Type) -> T? { window.rootViewController.flatMap { Self.all(type, in: $0.view).first } }

    static func all<T: UIView>(_ type: T.Type, in view: UIView) -> [T] {
        ((view as? T).map { [$0] } ?? []) + view.subviews.flatMap { all(type, in: $0) }
    }

    /// The feed: the tallest full-width scroll view that is not text.
    var scrollView: UIScrollView? {
        guard let root = window.rootViewController?.view else { return nil }
        return Self.all(UIScrollView.self, in: root).filter { !($0 is UITextView) && $0.bounds.width > 300 && $0.bounds.height > 200 }
            .max { $0.contentSize.height < $1.contentSize.height }
    }

    var pastEnd: CGFloat {
        guard let scroll = scrollView else { return .infinity }
        let inset = scroll.adjustedContentInset
        return scroll.contentOffset.y - max(-inset.top, scroll.contentSize.height + inset.bottom - scroll.bounds.height)
    }

    var summary: String {
        guard let scroll = scrollView else { return "no scroll view" }
        return "offset \(Int(scroll.contentOffset.y)), content \(Int(scroll.contentSize.height)), past end \(Int(pastEnd)), lowest ink \(lowestInk.map { Int($0) } ?? -1) of \(Int(scroll.bounds.height))"
    }

    /// Something is drawn within 160 pt of the bottom of the feed.
    var showsRowsNearTheEnd: Bool {
        guard let scroll = scrollView, let lowestInk else { return false }
        return scroll.bounds.height - lowestInk < 160
    }

    /// The lowest point of the feed's viewport that differs from its empty background.
    private var lowestInk: CGFloat? {
        guard let scroll = scrollView else { return nil }
        let frame = scroll.convert(scroll.bounds, to: window)
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        let image = UIGraphicsImageRenderer(bounds: frame, format: format).image { context in
            // There is no host app here, so `drawHierarchy` has no screen to copy.
            window.layer.render(in: context.cgContext)
        }
        guard let cg = image.cgImage else { return nil }
        let width = cg.width, height = cg.height
        var pixels = [UInt8](repeating: 0, count: width * height * 4)
        guard let context = CGContext(
            data: &pixels, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width * 4,
            space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ) else { return nil }
        context.draw(cg, in: CGRect(x: 0, y: 0, width: width, height: height))
        for row in stride(from: height - 1, through: 0, by: -1) {
            let base = row * width * 4
            // The scroll indicator hugs the right edge.
            for x in 1..<(width - 12) where abs(Int(pixels[base + x * 4 + 1]) - Int(pixels[base + 1])) > 60 {
                return CGFloat(row)
            }
        }
        return nil
    }
}

@MainActor
private final class ThreadHost: FeedHost {
    private let viewModel: ThreadDetailViewModel
    private var messages: [ThreadMessageItem]
    private let id: String

    private struct Screen: View {
        @Bindable var viewModel: ThreadDetailViewModel
        @State private var row: String?
        var body: some View {
            if let detail = viewModel.feedDetail {
                ThreadFeedScrollView(viewModel: viewModel, detail: detail, scrolledRowID: $row).environment(\.goatPalette, .light)
            }
        }
    }

    init(seed: Int) {
        id = "t\(seed)"
        messages = (0..<(8 + seed * 6)).map { index in
            Self.message("m\(seed)-\(index)", index % 2 == 0 ? .user : .assistant,
                         index % 2 == 0 ? "짧은 질문 \(index)" : Self.reply(index, lines: (index * 7 + seed * 5) % 23 + 1))
        }
        viewModel = ThreadDetailViewModel(threadID: id, machineID: "m1", client: PreviewGoatCoreClient())
        super.init()
        load(Array(messages.prefix(seed % 3 == 1 ? 0 : 3)))
        show(Screen(viewModel: viewModel))
    }

    func fill() { load(messages) }

    func shrinkLastRow() {
        messages[messages.count - 1] = Self.message(messages[messages.count - 1].id, .assistant, "끝.")
        load(messages)
    }

    private func load(_ messages: [ThreadMessageItem]) {
        viewModel.loadState = .loaded(ThreadDetailSnapshot(
            summary: ThreadSummary(
                id: id, title: "T", projectName: "goat", machineName: "M1", previewText: "", runState: .idle, unreadCount: 0,
                isPinned: false, isArchived: false, isOwnedAgent: true, machineID: "m1", status: nil,
                updatedAt: Date(timeIntervalSince1970: 1_798_191_660)
            ),
            messages: messages, activeModelLabel: "x"
        ))
    }

    private static func message(_ id: String, _ role: ThreadMessageRole, _ body: String) -> ThreadMessageItem {
        ThreadMessageItem(id: id, role: role, authorLabel: "x", body: body, timestampLabel: "", isStreaming: false)
    }

    private static func reply(_ index: Int, lines: Int) -> String {
        let list = (0..<lines).map { "- 항목 \($0): 모바일 채팅 피드백을 정리하고 **중요한 변경**을 확인합니다. Lorem ipsum dolor sit amet." }
        let table = (0..<max(1, lines / 2)).map { "| 전복 솥밥 \($0) | 누룽지 숭늉<br>계절 반찬 | 예약 필요 |" }
        return (["## 섹션 \(index)", ""] + list + ["", "| 메뉴 | 구성 | 비고 |", "|---|---|---|"] + table
            + ["", "```swift", "let value = \(index)", "```"]).joined(separator: "\n")
    }
}

@MainActor
private final class BotHost: FeedHost {
    static func make() async -> BotHost {
        let viewModel = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        // This fixture's cards take most of the screen from the chat.
        viewModel.briefing = nil
        viewModel.approvals = []
        viewModel.rows = (0..<40).map { index in
            GoatBotChatRow(
                id: "r\(index)", kind: index % 2 == 0 ? .user : .bot,
                text: index % 2 == 0 ? "질문 \(index)" : String(repeating: "답변 문장이 이어집니다. ", count: (index * 7) % 40 + 4),
                createdAt: GoatBotFullFixtures.referenceDate.addingTimeInterval(Double(index) * 60)
            )
        }
        viewModel.rebuildFeed()
        let host = BotHost()
        host.show(GoatBotChatView(viewModel: viewModel).environment(\.goatPalette, .light))
        return host
    }

    var composerField: UITextView? {
        window.rootViewController.flatMap { Self.all(UITextView.self, in: $0.view).first { $0.isEditable } }
    }
}
#endif
