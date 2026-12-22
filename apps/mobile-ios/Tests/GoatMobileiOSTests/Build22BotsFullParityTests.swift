import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 22 lane I7: the bot surfaces the RN app has and the native app lacked. Pool primary card and failover banner
/// (P1-13), member editor (P1-14), proactive draft replies (P1-15), `html.render` pages (P1-16), sent attachments
/// (P1-17), delegated approvals (P1-18), Home status lines (P2-29) and the paused queue (P2-30).
@MainActor
final class Build22BotsFullParityTests: XCTestCase {
    nonisolated static let hub = Build22BotsAndRichWiringTests.hubEnvID
    nonisolated static let chat = Build22BotsAndRichWiringTests.botThreadID

    nonisolated static func json(_ object: [String: Any]) -> String { LiveGoatCoreClientProjections.encodeJSON(object) }

    nonisolated static func source(_ path: String) throws -> String {
        try String(contentsOf: NativeDesignGateTests.sourcesDirectory.appendingPathComponent(path), encoding: .utf8)
    }

    nonisolated static func project(_ lines: [[String: Any]]) -> GoatBotChatSnapshot {
        GoatBotPageProjection.project(
            pageJSON: json(["lines": lines, "hasMore": false]), activeMarkdownOverride: nil,
            botID: "\(hub)::goat", chatID: chat, canOperate: true
        )
    }

    nonisolated static func htmlRenderLine(_ render: [String: Any]?, status: String = "completed", seq: Int = 2) -> [String: Any] {
        var item: [String: Any] = [
            "type": "dynamic_tool", "id": "tool-\(seq)", "name": "html.render", "status": status, "completedAt": "2026-12-22T00:01:00Z",
        ]
        if let render { item["outputMeta"] = ["htmlRender": render] }
        return ["v": 1, "seq": seq, "at": "2026-12-22T00:01:00Z", "type": "item.completed", "runId": "run-1", "item": item]
    }

    nonisolated static var photo: [String: Any] {[
        "type": "image", "id": "att-photo", "name": "desk.png", "mimeType": "image/png", "sizeBytes": 2_048,
    ]}

    nonisolated static func sentLine(_ text: String, attachments: [[String: Any]]) -> [String: Any] {
        ["v": 1, "seq": 1, "at": "2026-12-22T00:00:00Z", "type": "input.accepted", "inputId": "in-1", "text": text,
         "source": ["kind": "user"], "startsRun": true, "attachments": attachments]
    }

    // MARK: - Missing before this lane (red on ab37545781)

    func testAnHtmlRenderPageGetsItsOwnChatRow() {
        let rows = Self.project([Self.htmlRenderLine(["attachmentId": "att-page", "title": "Release report", "height": 420])]).rows
        XCTAssertEqual(rows.map(\.text), ["Release report"])
    }

    func testASentPhotoStaysOnItsMessage() throws {
        let row = try XCTUnwrap(Self.project([Self.sentLine("Look", attachments: [Self.photo])]).rows.first)
        let kept = Mirror(reflecting: row).children.first { $0.label == "attachments" }?.value as? [ThreadMessageAttachment]
        XCTAssertEqual(kept?.map(\.id), ["att-photo"])
    }

    func testEveryBotSurfaceIsMounted() throws {
        let chatView = try Self.source("Features/Bots/Chat/GoatBotChatView.swift")
        let home = try Self.source("Features/Bots/Chat/GoatBotRoutinesAndApprovalsView.swift")
        let hero = try Self.source("Features/Bots/Chat/GoatBotHomeOverviewViews.swift")
        let briefing = try Self.source("Features/Bots/Chat/GoatBotBriefingCardView.swift")
        let feed = try Self.source("Features/Bots/Chat/GoatBotChatFeedViews.swift")
        XCTAssertTrue(home.contains("GoatBotPoolPrimaryCardView("), "P1-13 card")
        XCTAssertTrue(chatView.contains("GoatBotPoolFailoverBanner("), "P1-13 banner")
        XCTAssertTrue(hero.contains("GoatBotMemberEditorSheet("), "P1-14 editor")
        XCTAssertTrue(briefing.contains("GoatBotDraftReplySheet("), "P1-15 draft reply")
        XCTAssertTrue(feed.contains("GoatBotHtmlRenderRowView("), "P1-16 page")
        XCTAssertTrue(feed.contains("GoatBotSentAttachmentsView("), "P1-17 attachments")
        XCTAssertTrue(chatView.contains("GoatBotChildApprovalsStack("), "P1-18 approvals")
        XCTAssertTrue(hero.contains("GoatBotHomeStatusLinesView("), "P2-29 status lines")
        XCTAssertTrue(chatView.contains("GoatBotPausedQueueStrip("), "P2-30 queue")
    }
}
