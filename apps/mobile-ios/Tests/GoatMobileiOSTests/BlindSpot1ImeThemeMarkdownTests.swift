import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class BlindSpot1ImeThemeMarkdownTests: XCTestCase {
    private static var sourcesRootURL: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // GoatMobileiOSTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // apps/mobile-ios
            .appendingPathComponent("Sources")
    }

    private func readSource(_ relativePath: String) throws -> String {
        let url = Self.sourcesRootURL.appendingPathComponent(relativePath)
        return try String(contentsOf: url, encoding: .utf8)
    }

    // MARK: - 1. P0-01 Korean Hangul IME Send Syllable Drop & Placeholder Overlap

    func testP001KoreanHangulImeSyncNeverDropsSyllableOrOverlapsPlaceholder() throws {
        // Active Hangul composition ("네" and "확인" with marked final syllable) must immediately
        // hide the placeholder and sync text so Send enables and never truncates "확인" -> "확".
        let singleSyllable = ComposerIMESyncEngine.handleTextChange(viewText: "네", hasMarkedText: true)
        XCTAssertEqual(singleSyllable.syncedText, "네")
        XCTAssertTrue(singleSyllable.hidePlaceholder)

        let twoSyllable = ComposerIMESyncEngine.handleTextChange(viewText: "확인", hasMarkedText: true)
        XCTAssertEqual(twoSyllable.syncedText, "확인")
        XCTAssertTrue(twoSyllable.hidePlaceholder)

        // SwiftUI re-render with unchanged lastSyncedText must NOT overwrite active IME composition.
        let rerenderAction = ComposerIMESyncEngine.resolveExternalTextUpdate(
            bindingText: "확인",
            viewText: "확인",
            lastSyncedText: "확인",
            hasMarkedText: true
        )
        XCTAssertEqual(rerenderAction, .noop)

        // When Send clears draftText to "" while markedTextRange != nil, the editor must unmark and clear.
        let clearAfterSend = ComposerIMESyncEngine.resolveExternalTextUpdate(
            bindingText: "",
            viewText: "확인",
            lastSyncedText: "확인",
            hasMarkedText: true
        )
        XCTAssertEqual(clearAfterSend, .unmarkAndSetText(""))

        // Pressing hardware Return in `.send` mode with active Hangul composition commits "확인"
        // instead of dropping the final syllable.
        let commitSend = ComposerIMESyncEngine.commitOnSend(viewText: "확인", hasMarkedText: true)
        XCTAssertEqual(commitSend.committedText, "확인")
        XCTAssertTrue(commitSend.shouldUnmark)

        // Placeholder must stay hidden whenever viewText is non-empty or IME text is marked.
        XCTAssertTrue(ComposerIMESyncEngine.shouldHidePlaceholder(viewText: "네", bindingText: "", hasMarkedText: true))
        XCTAssertFalse(ComposerIMESyncEngine.shouldHidePlaceholder(viewText: "", bindingText: "", hasMarkedText: false))

        // Verify ComposerTextEditor.swift no longer early-returns before syncing text/placeholder.
        let source = try readSource("Features/Threads/Detail/ComposerTextEditor.swift")
        XCTAssertTrue(source.contains("ComposerIMESyncEngine"))
        XCTAssertFalse(
            source.contains("func textViewDidChange(_ textView: UITextView) {\n            guard textView.markedTextRange == nil else { return }"),
            "textViewDidChange must not return early while markedTextRange != nil"
        )
    }

    // MARK: - 7. C-Gate Round 1 Regression Proofs (Streaming Unclosed Blocks, Prefilled Drafts, Bridge & Table Cache)

    func testCGateUnclosedDetailsAndDisplayMathNeverHangAndSplitPrefixStaysBalanced() {
        // Every unclosed/malformed starter must terminate cleanly as plain paragraph(s) without infinite looping.
        let unclosedCases = [
            "<details>\n<summary>Streaming...</summary>\npartial body",
            "<details open\nunclosed tag",
            "$$\nE = mc^2",
            "\\[\n\\sum i",
            "$$$$",
            "\\[\\]",
            "$$100 budget",
            "Intro line\n<details>\nunclosed",
        ]
        for sample in unclosedCases {
            let blocks = MarkdownBlockParser.parse(sample)
            XCTAssertFalse(blocks.isEmpty, "Unclosed sample must parse cleanly into fallback block(s): \(sample)")
        }

        // splitStablePrefixAndTail must NOT split on blank lines inside open <details> or $$ blocks.
        let multiParagraphDetails = """
        Intro

        <details>
        <summary>Logs</summary>
        First paragraph

        Second paragraph
        </details>
        """
        let split = MarkdownBlockParser.splitStablePrefixAndTail(multiParagraphDetails)
        XCTAssertFalse(
            split.stablePrefix.contains("<details>") && !split.stablePrefix.contains("</details>"),
            "splitStablePrefixAndTail must never split inside an open <details> block: prefix=\(split.stablePrefix)"
        )

        let multiLineMath = "Intro\n\n$$\na = 1\n\nb = 2\n$$"
        let mathSplit = MarkdownBlockParser.splitStablePrefixAndTail(multiLineMath)
        XCTAssertFalse(
            mathSplit.stablePrefix.contains("$$") && mathSplit.stablePrefix.components(separatedBy: "$$").count == 2,
            "splitStablePrefixAndTail must never split inside an open $$ math block"
        )
    }

    func testCGateLiveHtmlSendPromptParsingAndCrossWorldDelegation() throws {
        let parsed = LiveHtmlSecurityPolicy.parseMcpAppMessage([
            "jsonrpc": "2.0",
            "method": "goat/send-prompt",
            "params": ["prompt": "  Explain this chart  "],
        ])
        XCTAssertEqual(parsed, .sendPrompt("Explain this chart"))

        let emptyPrompt = LiveHtmlSecurityPolicy.parseMcpAppMessage([
            "jsonrpc": "2.0",
            "method": "goat/send-prompt",
            "params": ["prompt": "   "],
        ])
        XCTAssertNil(emptyPrompt)

        let bridgeScript = try XCTUnwrap(RustRichContentBridge.liveHtmlDocument("", mode: .liveHtml, palette: .dark, colorScheme: .dark).text)
        XCTAssertTrue(bridgeScript.contains("getAttribute(\"data-theme\")"), "window.goat.theme must read DOM attribute across worlds")
        XCTAssertTrue(bridgeScript.contains("document.addEventListener(\"click\""), "Tab switching must be document-delegated across worlds")
    }
}
