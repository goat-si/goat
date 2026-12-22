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
    private static let korean = Locale(identifier: "ko")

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

    private func assertScreenshotCard(
        _ delivery: ThreadInternalDeliveryPresentation, file: StaticString = #filePath, line: UInt = #line
    ) {
        XCTAssertEqual(delivery.kind.rawValue, "child_wake", file: file, line: line)
        XCTAssertEqual(delivery.senderThreadID, Self.childID, file: file, line: line)
        XCTAssertEqual(delivery.senderLabel, Self.title, file: file, line: line)
        XCTAssertEqual(delivery.body, Self.report, file: file, line: line)
        XCTAssertEqual(delivery.childStatus, "completed", file: file, line: line)
        XCTAssertFalse(delivery.summary.contains("[child thread"), file: file, line: line)
    }

    // MARK: - Screenshot payload

    func testScreenshotPayloadBecomesChildCardInClassificationCache() throws {
        for attribution in [ThreadInputAttribution.agent, nil] {
            assertScreenshotCard(try delivery(message(Self.payload, attribution: attribution)))
        }
        assertScreenshotCard(try delivery(message(Self.payload, role: .user, attribution: .agent)))
    }

    func testScreenshotPayloadBecomesChildCardInInternalDeliveryClassifier() throws {
        assertScreenshotCard(try XCTUnwrap(
            ThreadInternalDeliveryClassifier.classify(message: message(Self.payload), locale: Self.english)
        ))
        for isSystemRole in [true, false] {
            assertScreenshotCard(try XCTUnwrap(
                ThreadInternalDeliveryClassifier.classify(rawText: Self.payload, isSystemRole: isSystemRole, locale: Self.english)
            ))
        }
        XCTAssertTrue(ThreadInternalDeliveryClassifier.hasHostEnvelopePrefix(Self.payload))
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

    func testChildInputLinesProjectToOneChildCardInMessagesAndFeed() throws {
        let child: [String: Any] = ["kind": "child", "threadId": Self.childID]
        let pages: [(name: String, lines: [[String: Any]])] = [
            ("accepted only", [accepted(Self.payload, from: child)]),
            ("accepted and echoed", [accepted(Self.payload, from: child), echoed(Self.payload)]),
            ("echo with its accepted line paged out", [echoed(Self.payload)]),
            ("system source", [accepted(Self.payload, from: ["kind": "system"])]),
        ]
        for (name, lines) in pages {
            let json = try page(lines)
            let messages = LiveGoatCoreClientProjections.projectThreadPage(json: json, activeMarkdownOverride: nil).messages
            XCTAssertEqual(messages.count, 1, name)
            let item = try XCTUnwrap(messages.first, name)
            XCTAssertEqual(item.role, .system, name)
            assertScreenshotCard(try delivery(item))
            XCTAssertEqual(ThreadAutomationMessageClassifier.foldedRowKey(for: item), "internal:\(item.id)", name)

            let source = try XCTUnwrap(
                LiveGoatCoreClientFeedProjection.projectFeedSource(json: json, messages: [], isStreamingActive: false), name
            )
            let feedItems = source.entries.compactMap { entry -> ThreadMessageItem? in
                guard case .message(let message) = entry else { return nil }
                return message.item
            }
            XCTAssertEqual(feedItems.count, 1, name)
            assertScreenshotCard(try delivery(try XCTUnwrap(feedItems.first, name)))
        }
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

    // MARK: - Card

    func testCardTitleAndStatusLabels() throws {
        let card = try delivery(message(Self.payload))
        func title(_ presentation: ThreadInternalDeliveryPresentation, resolved: String?) -> String {
            ThreadInternalDeliveryCardView.localizedTitle(for: presentation, resolvedTitle: resolved, locale: Self.korean)
        }
        XCTAssertEqual(title(card, resolved: nil), Self.title)
        XCTAssertEqual(title(card, resolved: "Renamed thread"), "Renamed thread")
        let untitled = try delivery(message("[child thread \(Self.childID) \"\" finished: completed]\ndone"))
        XCTAssertEqual(title(untitled, resolved: " "), ThreadRemoteReportsParser.shortThreadIDLabel(Self.childID))

        let labels: [(status: String, english: String, korean: String)] = [
            ("completed", "Completed", "완료"), ("failed", "Failed", "실패"), ("needs_input", "Needs input", "입력 필요"),
            ("cancelled", "Stopped", "중지됨"), ("interrupted", "Stopped", "중지됨"), ("not_started", "Stopped", "중지됨"),
        ]
        for (status, english, korean) in labels {
            XCTAssertEqual(ThreadChildWakeOutcome(status: status).label(locale: Self.english), english)
            XCTAssertEqual(ThreadChildWakeOutcome(status: status).label(locale: Self.korean), korean)
        }
    }

    func testCardRendersOneCompactRowAndExpandsToTheReport() throws {
        let card = try delivery(message(Self.payload))
        let failed = try delivery(message("[child thread c1 \"Short task\" workspace preparation failed]\nNo disk space"))
        let empty = try delivery(message("[child thread c1 \"No report\" finished: interrupted]"))
        for (name, palette, scheme) in [("light", GoatColorPalette.light, ColorScheme.light), ("dark", .dark, .dark)] {
            for locale in [Self.english, Self.korean] {
                let suffix = "\(name)-\(locale.identifier)"
                let collapsed = try render(card, expanded: false, palette: palette, scheme: scheme, locale: locale, name: "collapsed-\(suffix)")
                let expanded = try render(card, expanded: true, palette: palette, scheme: scheme, locale: locale, name: "expanded-\(suffix)")
                XCTAssertLessThanOrEqual(collapsed.height, 2 * 66, "Collapsed card must stay one row (\(suffix))")
                XCTAssertGreaterThan(expanded.height, collapsed.height + 60, suffix)
                for (label, short) in [("failed", failed), ("empty", empty)] {
                    let image = try render(short, expanded: false, palette: palette, scheme: scheme, locale: locale, name: "\(label)-\(suffix)")
                    XCTAssertEqual(image.height, collapsed.height, "\(label)-\(suffix)")
                }
            }
        }
    }

    func testAccessibilityTextSizesGiveTheStatusItsOwnLine() throws {
        let card = try delivery(message(Self.payload))
        func height(_ size: DynamicTypeSize) throws -> Int {
            try render(
                card, expanded: false, palette: .light, scheme: .light, locale: Self.english, name: "collapsed-\(size)", typeSize: size
            ).height
        }
        XCTAssertLessThan(try height(.xxxLarge), try height(.large) + 2 * 40)
        for size in [DynamicTypeSize.accessibility1, .accessibility3, .accessibility5] {
            XCTAssertGreaterThanOrEqual(try height(size), try height(.large) + 2 * 40, "\(size)")
        }
    }

    /// Set `GOAT_B22_RENDER_DIR` to keep the PNGs for a visual check.
    private func render(
        _ presentation: ThreadInternalDeliveryPresentation, expanded: Bool,
        palette: GoatColorPalette, scheme: ColorScheme, locale: Locale, name: String,
        typeSize: DynamicTypeSize = .large
    ) throws -> CGImage {
        let view = ThreadInternalDeliveryCardView(
            presentation: presentation, timestampLabel: "11:42 AM", attachments: [], inlineAttachmentIDs: [],
            threadRef: nil, expanded: .constant(expanded)
        )
        .frame(width: 358)
        .padding(8)
        .background(palette.screen.color)
        .environment(\.goatPalette, palette)
        .environment(\.colorScheme, scheme)
        .environment(\.locale, locale)
        .environment(\.dynamicTypeSize, typeSize)
        .environment(\.goatOpenThreadReference, { @Sendable _ in })
        .environment(\.threadFeedStaticRendering, true)
        let renderer = ImageRenderer(content: view)
        renderer.scale = 2
        let image = try XCTUnwrap(renderer.cgImage)
        if let directory = ProcessInfo.processInfo.environment["GOAT_B22_RENDER_DIR"] {
            let url = URL(fileURLWithPath: directory).appendingPathComponent("\(name).png")
            let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil))
            CGImageDestinationAddImage(destination, image, nil)
            XCTAssertTrue(CGImageDestinationFinalize(destination))
        }
        return image
    }
}
