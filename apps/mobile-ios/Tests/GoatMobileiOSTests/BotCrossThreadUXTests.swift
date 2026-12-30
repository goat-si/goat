#if canImport(GoatClientCore)
import GoatClientCore
#endif
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Messages between threads and bots: who a turn reached, who wrote an input, and which bot a message goes to
/// (host fields from #7146, behavior from #7148).
@MainActor
final class BotCrossThreadUXTests: XCTestCase {
    private func pageJSON(_ lines: [[String: Any]]) -> String {
        LiveGoatCoreClientProjections.encodeJSON(["threadId": "thr_here", "lines": lines, "hasMore": false])
    }

    private func thread(_ lines: [[String: Any]]) -> (messages: [ThreadMessageItem], entries: [ThreadFeedSourceEntry]) {
        let json = pageJSON(lines)
        let messages = LiveGoatCoreClientProjections.projectThreadPage(json: json, activeMarkdownOverride: nil).messages
        let feed = LiveGoatCoreClientFeedProjection.projectFeedSource(json: json, messages: messages, isStreamingActive: false)
        return (messages, feed?.entries ?? [])
    }

    private func roster(_ id: String, _ name: String, thread: String, machine: String = "env", tabs: [String] = []) -> BotRosterItem {
        var item = BotRosterItem(
            id: id, name: name, roleSummary: "", machineID: machine, activityState: .idle, needsYou: false, unreadCount: 0,
            activeThreadID: "\(machine)::\(thread)"
        )
        item.chatThreadIDs = tabs
        return item
    }

    // MARK: - Which bot a message goes to

    private func bot(_ id: String, _ name: String, machine: String = "env") -> GoatBotFullBot {
        GoatBotFullBot(
            id: "\(machine)::\(id)", name: name, machineName: machine, machineID: machine, isConnected: true,
            chats: [GoatBotChat(id: "thr_\(id)", title: name)], isMain: id == "main"
        )
    }

    // MARK: - A bot named in a coding thread

    func testAMentionedBotStaysABotOnTheWire() throws {
        let registry = ComposerThreadMentionRegistry()
        let candidate = try XCTUnwrap(ComposerMentionSource.botCandidates(
            [roster("ops", "Ops", thread: "thr_ops"), roster("far", "Far", thread: "thr_far", machine: "env2")],
            environmentID: "env", registry: registry
        ).first)
        XCTAssertEqual(candidate.kind, .bot)
        XCTAssertEqual(candidate.bot?.name, "Ops")
        guard case .insert(let link) = candidate.action else { return XCTFail("no link") }
        try requireSharedCore()
        let payload = try ComposerContextWire.prepare("Ask \(link)에게", target: "env", threads: registry)
        XCTAssertEqual(payload.text, "Ask [Bot: Ops](thread:thr_ops)에게")
        let record = try XCTUnwrap(payload.contextRecords.first)
        XCTAssertEqual(record["kind"] as? String, "thread")
        XCTAssertEqual(record["threadId"] as? String, "thr_ops")
        XCTAssertEqual(record["botId"] as? String, "ops")
        XCTAssertEqual(record["botName"] as? String, "Ops")
        XCTAssertEqual(ThreadUserMessageText.plain(payload.text), "Ask @Ops에게")
        XCTAssertEqual(ThreadUserMessageText.display(payload.text), "Ask [Ops](goat-thread://v1/thr_ops)에게")
        XCTAssertEqual(ThreadUserMessageText.draft(payload.text), "Ask \(link)에게")

        let plain = try ComposerContextWire.prepare("See [Fix](goat-thread://v1/thr_x)", threads: registry)
        XCTAssertNil(plain.contextRecords.first?["botId"])

        // One message has one recipient. The person reads why it stays, in words that say nothing about the app's parts.
        let recipients = ["ops", "far"].map { botRecipientContextRecord(botId: $0, name: $0) }
        XCTAssertThrowsError(try ComposerContextWire.prepare("Hello", for: .goatBotSend, records: recipients)) { error in
            XCTAssertTrue(GoatCoreError.userFacingMessage(for: error).hasPrefix("The references in this message"), "\(error)")
        }
    }

    func testABotNamedInsideABotChatKeepsItsIdOnTheWire() throws {
        try requireSharedCore()
        ComposerThreadMentionRegistry.shared.register(bot: CrossThreadBot(botID: "ops", name: "Ops", isMain: false, machineID: "env"), rawThreadID: "thr_wire_ops")
        let payload = try LiveGoatCoreClient.buildGoatBotSendPayload(
            chatID: "thr_main", text: "Ask [Ops](goat-thread://v1/thr_wire_ops)", remoteMachine: nil, expectedPoolOwner: nil,
            uploadedAttachments: [], botTarget: nil
        )
        let record = try XCTUnwrap((payload["contextRecords"] as? [[String: Any]])?.first)
        XCTAssertEqual(record["kind"] as? String, "thread")
        XCTAssertEqual(record["botId"] as? String, "ops")
        XCTAssertEqual(record["botName"] as? String, "Ops")
    }
}
