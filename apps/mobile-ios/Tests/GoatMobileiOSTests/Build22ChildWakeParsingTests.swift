import Foundation
import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 22: a delegated child's completion wake (`[child thread <id> "<title>" finished: <status>]`) must reach
/// the feed as a child card. On device Rust already classified the header as `crossThread`, and the cache, the agent
/// fallback and the plain-system fallback each skipped it, so Build 21 showed the raw line as markdown.
@MainActor
final class Build22ChildWakeParsingTests: XCTestCase {
    private static let childID = "thr_86ba993c39901371b6181d8892e1ba2e"
    private static let title = "A-Gate Review: iOS 27.3 Fast Screenshot & Persistent CoreDevice Design"
    private static let report = "Verdict: REQUEST_CHANGES\n1. P1 — CMIO frame reads are cancelled..."
    private static let payload = "[child thread \(childID) \"\(title)\" finished: completed]\n\(report)"
    private static let english = Locale(identifier: "en")

    private struct MissingCard: Error {}

    private func message(
        _ body: String,
        role: ThreadMessageRole = .system,
        attribution: ThreadInputAttribution? = .agent,
        id: String = "input-1"
    ) -> ThreadMessageItem {
        ThreadMessageItem(
            id: id, role: role, authorLabel: "System", body: body, timestampLabel: "", isStreaming: false,
            inputAttribution: attribution
        )
    }

    private func cached(_ message: ThreadMessageItem) -> ThreadMessageClassificationResult {
        ThreadMessageClassificationCache(capacity: 32).classify(message: message, locale: Self.english)
    }

    private func delivery(
        _ message: ThreadMessageItem, file: StaticString = #filePath, line: UInt = #line
    ) throws -> ThreadInternalDeliveryPresentation {
        guard case .internalDelivery(let delivery) = cached(message) else {
            XCTFail("Expected a delivery card, got \(cached(message))", file: file, line: line)
            throw MissingCard()
        }
        return delivery
    }

    // MARK: - Page and feed projection

    func testHeaderGrammar() throws {
        let note = "[GOAT runtime note: The host restarted.]"
        let cases: [(text: String, title: String?, status: String, body: String)] = [
            ("[child thread c1 \"\" finished: completed]\ndone", nil, "completed", "done"),
            ("[child thread c1 \"Fix: \"quoted\" [P1] path\" finished: failed]\ndone", "Fix: \"quoted\" [P1] path", "failed", "done"),
            ("[child thread c1 \"Audit\" finished: interrupted_by_restart]\r\nline 1\r\nline 2", "Audit", "interrupted_by_restart", "line 1\r\nline 2"),
            ("\(note)\n\n[child thread c1 \"Audit\" finished: cancelled]\ndone", "Audit", "cancelled", "done"),
            ("  \n[Child Thread c1 \"Audit\" Finished: needs_input]\nWhich one?", "Audit", "needs_input", "Which one?"),
            ("[child thread c1 \"Audit\" finished: completed]", "Audit", "completed", ""),
            ("[child thread c1 \"Audit\" workspace preparation failed]\nNo disk space", "Audit", "failed", "No disk space"),
            ("[child thread c1 \"Audit\" finished: completed]\nQuote:\n[child thread c2 \"Other\" finished: failed]", "Audit", "completed",
             "Quote:\n[child thread c2 \"Other\" finished: failed]"),
            ("[child thread c1 \"Audit\" finished: completed]\n<gate-script-output-abc>\nPull request #1 [board wake] x\n</gate-script-output-abc>", "Audit", "completed",
             "<gate-script-output-abc>\nPull request #1 [board wake] x\n</gate-script-output-abc>"),
        ]
        for (text, title, status, body) in cases {
            for attribution in [ThreadInputAttribution.agent, nil] {
                let card = try delivery(message(text, attribution: attribution))
                XCTAssertEqual(card.kind, .childWake, text)
                XCTAssertEqual(card.senderThreadID, "c1", text)
                XCTAssertEqual(card.senderLabel, title, text)
                XCTAssertEqual(card.childStatus, status, text)
                XCTAssertEqual(card.body, body, text)
            }
        }
    }

    func testTextThatIsNotAHeaderIsNotAChildWake() {
        for text in [
            "See [child thread c1 \"Audit\" finished: completed]",
            "[child thread c1 finished: completed]\ndone",
            "[child thread c1 \"Audit\" finished: ]\ndone",
            "[child thread c1 \"Audit\" finished: completed] trailing text",
            "[child thread c1 \"Audit\nsplit\" finished: completed]\ndone",
        ] {
            XCTAssertNil(ThreadChildWakeParser.parse(text), text)
        }
    }

    private func page(_ lines: [[String: Any]]) throws -> String {
        let data = try JSONSerialization.data(withJSONObject: ["type": "page", "threadId": "parent", "lines": lines])
        return try XCTUnwrap(String(data: data, encoding: .utf8))
    }

    private func accepted(_ text: String, from: [String: Any], extra: [String: Any] = [:]) -> [String: Any] {
        ["type": "input.accepted", "seq": 1, "atMs": 1_000, "inputId": "input-1", "text": text, "from": from]
            .merging(extra) { _, new in new }
    }

    private func echoed(_ text: String) -> [String: Any] {
        ["type": "item.completed", "seq": 2, "atMs": 1_100, "runId": "run-1",
         "item": ["type": "user_message", "id": "item-1", "messageId": "input-1", "text": text]]
    }

    // MARK: - Text a person or the model wrote stays untouched

    func testHumanPasteStaysAUserBubble() throws {
        let sources: [[String: Any]] = [
            accepted(Self.payload, from: ["kind": "user"], extra: ["createdBy": "user"]),
            accepted(Self.payload, from: ["kind": "user"]),
        ]
        for line in sources {
            for lines in [[line], [line, echoed(Self.payload)]] {
                let json = try page(lines)
                let item = try XCTUnwrap(
                    LiveGoatCoreClientProjections.projectThreadPage(json: json, activeMarkdownOverride: nil).messages.first
                )
                XCTAssertEqual(item.role, .user)
                XCTAssertEqual(item.inputAttribution, .human)
                XCTAssertEqual(cached(item), .standard(sanitizedBody: Self.payload))
                XCTAssertNil(ThreadAutomationMessageClassifier.foldedRowKey(for: item))
            }
        }
        XCTAssertEqual(cached(message(Self.payload, role: .user, attribution: nil)), .standard(sanitizedBody: Self.payload))
    }

    func testAssistantTextQuotingTheHeaderStaysAssistantText() {
        let quoted = message(Self.payload, role: .assistant, attribution: nil)
        XCTAssertEqual(cached(quoted), .standard(sanitizedBody: Self.payload))
        XCTAssertNil(ThreadInternalDeliveryClassifier.classify(message: quoted, locale: Self.english))
    }
}
