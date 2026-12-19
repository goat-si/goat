import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// GenUI part 2 (R16-02 to R16-04, R16-07, P18G-02): which fences become cards, the per-message budget, the streaming
/// preview, the intent host and the numbers the node views draw.
@MainActor
final class GenUiCardSurfaceTests: XCTestCase {
    private func card(_ id: String, text: String = "x") -> String {
        #"{"version":1,"cardId":"\#(id)","root":{"type":"text","id":"t","text":"\#(text)"}}"#
    }

    private func fence(_ body: String, info: String = "genui") -> String { "\u{60}\u{60}\u{60}\(info)\n\(body)\n\u{60}\u{60}\u{60}\n" }

    private func plan(_ markdown: String, lastBlockOpen: Bool = false) -> (GenUiBlockPlan, [MarkdownBlock]) {
        let blocks = MarkdownBlockParser.parse(markdown)
        return (GenUiBlockPlan(blocks: blocks, lastBlockOpen: lastBlockOpen), blocks)
    }

    // MARK: which fences, and the budget (RN assistantMarkdownGenUi.test.ts)

    func testGenUiAndInteractiveCardFencesBecomeCardsWithTheirTitle() {
        let markdown = fence(card("a"), info: "genui title=\"Plan\"") + "\n" + fence(card("b"), info: "INTERACTIVE-CARD")
            + "\n" + fence(card("c"), info: "json") + "\n" + fence(card("d"), info: "genuine")
        let (plan, blocks) = plan(markdown)
        let cardBlocks = blocks.filter { plan.cards[$0.id] != nil }
        XCTAssertEqual(cardBlocks.count, 2)
        XCTAssertEqual(plan.cards.values.map(\.language).sorted(), ["genui", "interactive-card"])
        XCTAssertEqual(plan.cards.values.compactMap(\.title), ["Plan"])
    }

    func testEightCardsBeforeAFoldLeaveTheFoldNone() {
        let eight = (0..<8).map { fence(card("c\($0)")) }.joined(separator: "\n")
        let more = (8..<16).map { fence(card("c\($0)")) }.joined(separator: "\n")
        let markdown = eight + "\n<details>\n<summary>More</summary>\n\n" + more + "\n</details>\n"
        let (plan, blocks) = plan(markdown)
        XCTAssertEqual(plan.cards.count, 8)
        XCTAssertEqual(plan.remaining.cards, 0)
        let firstEight = blocks.compactMap { block -> Int? in
            if case .codeBlock(let id, _, _) = block { return id }
            return nil
        }.prefix(8)
        XCTAssertEqual(Set(plan.cards.keys), Set(firstEight))
    }

    func testAFoldNestedPastEightStopsTheCount() {
        let depth = 3_200
        let nested = String(repeating: "<details>\n<summary>x</summary>\n\n", count: depth) + "deep\n"
            + String(repeating: "</details>\n", count: depth) + "\n" + fence(card("after"))
        let (plan, _) = plan(nested)
        XCTAssertEqual(plan.cards.count, 0, "what follows the too-deep fold gets no cards")
        XCTAssertEqual(plan.remaining, .none)
    }

    func testFoldsWithinTheDepthBoundDoNotStopTheCount() {
        let nested = String(repeating: "<details>\n<summary>x</summary>\n\n", count: 8) + fence(card("in"))
            + String(repeating: "\n</details>\n", count: 8) + "\n" + fence(card("after"))
        XCTAssertEqual(plan(nested).0.cards.count, 2)
    }

    func testACardOverTheByteBudgetStaysCode() {
        let big = card("big", text: String(repeating: "a", count: 200_000))
        let markdown = fence(big) + "\n" + fence(card("next"))
        let (plan, _) = plan(markdown)
        XCTAssertEqual(plan.cards.count, 2, "200 KB fits the 256 KiB budget")
        let (twoBig, _) = self.plan(fence(big) + "\n" + fence(big))
        XCTAssertEqual(twoBig.cards.count, 1, "the second 200 KB card would pass 256 KiB")
    }

    func testOnlyAnOpenLastFenceOfAStreamingReplyIsNotFinal() {
        let markdown = fence(card("a")) + "\n\u{60}\u{60}\u{60}genui\n{\"version\":1,"
        let (streaming, blocks) = plan(markdown, lastBlockOpen: true)
        XCTAssertEqual(streaming.cards[blocks[0].id]?.isFinal, true)
        XCTAssertEqual(streaming.cards[blocks[1].id]?.isFinal, false)
        XCTAssertEqual(plan(markdown, lastBlockOpen: false).0.cards[blocks[1].id]?.isFinal, true)
    }

    func testRepliesGetCardsAndUserBubblesKeepFences() {
        XCTAssertNotNil(ThreadMessageCardView.genUiHost(role: .assistant, openFile: nil))
        for role in [ThreadMessageRole.user, .system, .tool] {
            XCTAssertNil(ThreadMessageCardView.genUiHost(role: role, openFile: { _, _ in }), role.rawValue)
        }
    }

    // MARK: streaming preview (RN GenUiCardSurface.test.tsx:294-325)

    func testTheStreamingPreviewKeepsTheLastValidCardAndASettledInvalidOneClearsIt() {
        let cache = GenUiCardParseCache()
        XCTAssertNil(cache.activeSpec(code: "{\"version\":1,", isFinal: false), "nothing valid yet: the skeleton")
        let valid = card("a")
        XCTAssertEqual(cache.activeSpec(code: valid, isFinal: false)?.cardId, "a")
        XCTAssertEqual(cache.activeSpec(code: valid + ",", isFinal: false)?.cardId, "a", "the last valid card while streaming")
        XCTAssertNil(cache.activeSpec(code: valid + ",", isFinal: true), "settled invalid: the fallback")
        XCTAssertNil(cache.activeSpec(code: valid + ",,", isFinal: false), "never resurrected")
    }

    func testTheStreamingLabelNamesTheFenceTitle() {
        let copy = GenUiCardCopy()
        XCTAssertEqual(GenUiCardView<EmptyView>.streamingLabel(title: " Plan ", copy: copy), "Plan - \(copy.streamingLabel)")
        XCTAssertEqual(GenUiCardView<EmptyView>.streamingLabel(title: nil, copy: copy), copy.streamingLabel)
        XCTAssertEqual(GenUiCardView<EmptyView>.streamingLabel(title: "  ", copy: copy), copy.streamingLabel)
    }

    // MARK: intents (RN GenUiCardHost.tsx)

    func testHostIntentsAreEnabledOnlyWithTheirAction() {
        let send = GenUiIntent.sendPrompt(promptTemplate: "go"), open = GenUiIntent.openFile(relativePath: "a.md", line: nil)
        let command = GenUiIntent.runCommandProposal(commandTemplate: "ls", rationale: nil)
        for local in [GenUiIntent.resetState, .dismiss, .copyText(textTemplate: "x"), .setState(stateKey: "k", value: .bool(true))] {
            XCTAssertTrue(GenUiCardView<EmptyView>.canTrigger(local, host: nil))
        }
        XCTAssertFalse(GenUiCardView<EmptyView>.canTrigger(send, host: nil))
        let thread = GenUiHostActions(openFile: { _, _ in })
        XCTAssertTrue(GenUiCardView<EmptyView>.canTrigger(open, host: thread))
        XCTAssertFalse(GenUiCardView<EmptyView>.canTrigger(send, host: thread))
        XCTAssertFalse(GenUiCardView<EmptyView>.canTrigger(command, host: thread))
        XCTAssertFalse(GenUiCardView<EmptyView>.canTrigger(open, host: GenUiHostActions()))
        XCTAssertFalse(GenUiCardView<EmptyView>.canTrigger(open, host: GenUiHostActions(openFile: { _, _ in }, canOperateHost: false)))
    }

    func testOpenFileIsCheckedAgainAndACommandOnlyFillsTheComposer() {
        final class Calls: @unchecked Sendable { var opened: [String] = []; var prefilled: [String] = []; var sent: [String] = [] }
        let calls = Calls()
        let host = GenUiHostActions(followUp: { calls.sent.append($0) }, composerPrefill: { calls.prefilled.append($0) },
                                    openFile: { path, line in calls.opened.append("\(path):\(line ?? 0)") })
        for refused in ["../secret", "/etc/hosts", "~/notes.md", "file:x", "a/%2e%2e/b", "C:\\x", "a//b"] {
            XCTAssertFalse(host.perform(.openFile(relativePath: refused, line: nil)), refused)
        }
        XCTAssertTrue(host.perform(.openFile(relativePath: "docs/deploy.md", line: 12)))
        XCTAssertTrue(host.perform(.runCommandProposal(command: "make test", rationale: nil)))
        XCTAssertFalse(host.perform(.sendPrompt(text: "  ")))
        XCTAssertTrue(host.perform(.submitForm(title: nil, payload: [:], summaryText: "- env: prod")))
        XCTAssertEqual(calls.opened, ["docs/deploy.md:12"])
        XCTAssertEqual(calls.prefilled, ["make test"])
        XCTAssertEqual(calls.sent, ["- env: prod"])
    }

    // MARK: numbers the views draw

    func testSliderMathStaysFiniteAndInRange() {
        let wide = GenUiSliderMath(min: -1e308, max: 1e308, step: 1)
        XCTAssertEqual(wide.fraction(of: 0), 0.5, accuracy: 1e-9)
        XCTAssertEqual(wide.fraction(of: 1e308), 1)
        XCTAssertEqual(wide.fraction(of: .nan), 0)
        XCTAssertTrue(wide.value(atFraction: 0.75).isFinite)
        XCTAssertEqual(wide.value(atFraction: .infinity), -1e308)
        XCTAssertNil(wide.committed(.infinity))
        XCTAssertNil(wide.committed(.nan))
        XCTAssertEqual(wide.committed(1e308), 1e308)
        let small = GenUiSliderMath(min: 1, max: 10, step: 2)
        XCTAssertEqual(small.committed(4.2), 5)
        XCTAssertEqual(small.committed(40), 10)
        XCTAssertEqual(small.committed(-3), 1)
        XCTAssertEqual(GenUiSliderMath(min: 0, max: 1, step: 0).committed(0.3), 0.3, "a zero step does not divide")
    }

    func testProgressAndGridStayInRange() {
        XCTAssertEqual(GenUiMeter.progressPercent(value: 1e308, max: 1e-300), 100)
        XCTAssertEqual(GenUiMeter.progressPercent(value: -5, max: nil), 0)
        XCTAssertEqual(GenUiMeter.progressPercent(value: 72, max: nil), 72)
        XCTAssertEqual(GenUiMeter.progressPercent(value: 3, max: 4), 75)
        XCTAssertEqual(GenUiStyle.gridColumns(requested: 4, windowWidth: 379), 2)
        XCTAssertEqual(GenUiStyle.gridColumns(requested: 4, windowWidth: 380), 4)
        XCTAssertEqual(GenUiStyle.gridColumns(requested: 0, windowWidth: 400), 1)
    }

    func testControlsReadTheirStateAsRnDoes() {
        let tabs = [GenUiTabItem(id: "a", label: "A", children: []), GenUiTabItem(id: "b", label: "B", children: [])]
        XCTAssertEqual(GenUiTabsView.activeTab(tabs: tabs, bound: .string("b"), local: "a"), "b")
        XCTAssertEqual(GenUiTabsView.activeTab(tabs: tabs, bound: .string("zz"), local: "b"), "b")
        XCTAssertEqual(GenUiTabsView.activeTab(tabs: tabs, bound: nil, local: nil), "a")
        let options = [GenUiSelectOption(value: "x", label: "X", description: nil), GenUiSelectOption(value: "y", label: "Y", description: nil)]
        XCTAssertEqual(GenUiSelectView.selected(.string("y"), options: options), "y")
        XCTAssertEqual(GenUiSelectView.selected(.number(1), options: options), "x")
        XCTAssertEqual(GenUiNodeView.inputText(.number(3)), "3")
        XCTAssertEqual(GenUiNodeView.inputText(.bool(true)), "")
    }
}

