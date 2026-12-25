import XCTest
@testable import GoatMobileiOSCore

/// A bot chat shows what the bot says to the person: no notes to itself, no engine directives, no "Sent." after its answer.
@MainActor
final class BotCleanChatTests: XCTestCase {
    private let leak = #"::browser-complete{title="Checked browser availability only"}"#

    private func line(_ seq: Int, _ type: String, _ fields: [String: Any] = [:]) -> [String: Any] {
        ["seq": seq, "at": "2026-12-25T02:54:\(10 + seq)Z", "type": type].merging(fields) { $1 }
    }

    private func asked(_ seq: Int, _ id: String) -> [String: Any] {
        line(seq, "input.accepted", ["inputId": id, "from": ["kind": "user"], "text": "Question \(id)", "clientRequestId": "c-\(id)"])
    }

    private func started(_ seq: Int, _ ids: [String]) -> [String: Any] { line(seq, "run.started", ["runId": "r", "inputIds": ids]) }

    private func said(_ seq: Int, _ id: String, _ text: String, _ phase: String? = nil) -> [String: Any] {
        var item: [String: Any] = ["id": id, "messageId": id, "type": "assistant_message", "text": text, "streaming": false]
        if let phase { item["phase"] = phase }
        return line(seq, "item.completed", ["runId": "r", "item": item])
    }

    private func told(_ seq: Int, _ text: String, _ kind: String = "result") -> [String: Any] {
        line(seq, "user.notified", ["runId": "r", "kind": kind, "source": "session", "text": text])
    }

    private func said(_ seq: Int, _ id: String, _ text: String, files: [String], _ phase: String? = nil) -> [String: Any] {
        var line = said(seq, id, text, phase)
        var item = line["item"] as? [String: Any] ?? [:]
        item["attachments"] = files.map {
            ["type": "file", "id": "att-\($0)", "name": $0, "mimeType": "application/octet-stream", "sizeBytes": 112_640] as [String: Any]
        }
        line["item"] = item
        return line
    }

    private func shown(_ lines: [[String: Any]], streaming: String? = nil) -> [String] { rows(lines, streaming: streaming).map(\.text) }

    private func rows(_ lines: [[String: Any]], streaming: String? = nil) -> [GoatBotChatRow] {
        GoatBotPageProjection.project(
            pageJSON: nil, window: ThreadParsedPage(lines: lines, hasMore: false, oldestSeq: nil, newestSeq: nil, foldedTurns: nil),
            activeMarkdownOverride: streaming, botID: "env::goat", chatID: "c", canOperate: true
        ).rows.filter { $0.kind == .bot }
    }

    /// Owner report 2026-12-26: files such as docx and hwp did not show under the bot's message.
    func testFilesOfAReplyComeWithItAlsoWhenItsWordsAreHidden() throws {
        let hwp = "3. 팀 서약서_작성본.hwp"
        let reply = try XCTUnwrap(rows([asked(1, "a"), started(2, ["a"]), said(3, "e", "Here it is.", files: [hwp, "data.zzz"])]).first)
        XCTAssertEqual(reply.text, "Here it is.")
        XCTAssertTrue(reply.showsText)
        XCTAssertEqual(reply.attachments.map(\.name), [hwp, "data.zzz"])
        XCTAssertEqual(reply.attachments.first?.sizeBytes, 112_640)

        let told = rows([asked(1, "a"), started(2, ["a"]), told(3, "Here it is."), said(4, "e", "Sent.", files: [hwp])])
        XCTAssertEqual(told.map(\.showsText), [true, false])
        XCTAssertEqual(told.last?.attachments.map(\.name), [hwp])

        let silent = rows([started(1, []), said(2, "e", "NO_REPLY", files: [hwp], "final_answer")])
        XCTAssertEqual(silent.map(\.showsText), [false])
        XCTAssertEqual(silent.first?.attachments.map(\.name), [hwp])
    }

    func testOnlyAFileTheComputerLostSaysSo() {
        XCTAssertEqual(SentFileStatus(GoatCoreError.rpcFailure(message: "this attachment is no longer available")), .gone)
        XCTAssertEqual(SentFileStatus(GoatCoreError.rpcFailure(message: "Could not load attachment (HTTP 404).")), .gone)
        XCTAssertEqual(SentFileStatus(GoatCoreError.rpcFailure(message: "Could not load attachment (HTTP 503).")), .failed)
        XCTAssertEqual(SentFileStatus(GoatCoreError.environmentOffline(environmentID: "e")), .offline)
        XCTAssertEqual(SentFileStatus(URLError(.timedOut)), .failed)
    }

    func testNotesAndDirectivesNeverShow() {
        let lines = [
            asked(1, "a"), started(2, ["a"]), said(3, "n1", leak, "commentary"), said(4, "n2", "Looking.", "commentary"),
            said(5, "n3", "It is", "partial_answer"), said(6, "n4", leak),
        ]
        XCTAssertEqual(shown(lines), [])
        XCTAssertEqual(shown(lines, streaming: "::browser-comp"), [])
    }

    func testAHeartbeatThatEndsSilentlyShowsNothing() {
        let note = "Reading the readable journal for the remaining window."
        XCTAssertEqual(shown([started(1, []), said(2, "n", note, "commentary"), said(3, "e", "NO_REPLY", "final_answer")]), [])
    }

    func testAnswersTemplatesAndFencedCodeStay() {
        let template = #"::artifact-template{skill_name="artifact-template-x"}"#, fenced = "```\n\(leak)\n```"
        let lines = [
            asked(1, "a"), started(2, ["a"]), said(3, "1", "Yes.", "final_answer"), said(4, "2", "It is free."), said(5, "3", template),
            said(6, "4", fenced), said(7, "5", "Done.\n\(leak)"),
        ]
        XCTAssertEqual(shown(lines), ["Yes.", "It is free.", template, fenced, "Done."])
    }

    func testTheAckMadeFromAHiddenNoteStays() {
        let lines = [asked(1, "a"), started(2, ["a"]), said(3, "n", "Let me look.", "commentary"), told(4, "Let me look.", "ack")]
        XCTAssertEqual(shown(lines), ["Let me look."])
    }

    /// A result that answered a steer does not speak for the earlier work, whose answer still shows.
    func testTheAnswerToEarlierWorkStaysAfterAResult() {
        let steer = line(4, "input.delivered", ["runId": "r", "inputId": "b", "as": "steer", "outcome": "accepted"])
        let lines = [asked(1, "a"), started(2, ["a"]), asked(3, "b"), steer, told(5, "By car."), said(6, "e", "The report is ready.")]
        XCTAssertEqual(shown(lines), ["By car.", "The report is ready."])
        XCTAssertEqual(shown(lines + [told(7, "Both done."), said(8, "f", "Sent.")]), ["By car.", "The report is ready.", "Both done."])
    }

    func testARosterLineLeavesDirectivesOut() {
        XCTAssertNil(BotStatusLine.sanitizedRosterExcerpt(leak))
        XCTAssertEqual(BotStatusLine.sanitizedRosterExcerpt("It is free.\n\(leak)"), "It is free.")
    }

    // MARK: - While it is written

    private func text(of events: [GoatBotStreamEvent], from row: String) -> String {
        events.reduce(row) { row, event in
            switch event {
            case .insertRow(let new): new.text
            case .replaceText(_, let text): text
            case .appendText(_, _, let text): row + text
            default: row
            }
        }
    }

    func testADirectiveNeverShowsWhileItIsWritten() {
        var reply = GoatBotLiveReply(), row = ""
        for character in "It is free.\n\(leak)\nBye." {
            row = text(of: reply.receive(GoatBotReplyPiece(itemID: "m", offset: nil, text: String(character), isFinal: false), now: Date()), from: row)
            XCTAssertFalse(row.contains(":"), row)
        }
        XCTAssertEqual(row, "It is free.\nBye.")
    }

    /// The page has the finished message without its directive, so its late pieces do not start a second row.
    func testLatePiecesOfAFinishedMessageWithADirectiveAddNothing() {
        var reply = GoatBotLiveReply()
        let row = GoatBotChatRow(id: "m", kind: .bot, text: "It is free.\nBye.", createdAt: Date(timeIntervalSince1970: 0))
        _ = reply.merge(GoatBotChatSnapshot(botID: "b", chatID: "c", rows: [row]))
        let start = "It is free.\n\(leak)\n"
        for piece in [GoatBotReplyPiece(itemID: "m", offset: 0, text: start, isFinal: false),
                      GoatBotReplyPiece(itemID: "m", offset: start.utf16.count, text: "Bye.", isFinal: false)] {
            XCTAssertEqual(reply.receive(piece, now: Date()), [])
        }
        XCTAssertFalse(reply.isShown)
    }

    func testADirectiveAloneShowsNoRow() {
        var reply = GoatBotLiveReply()
        let events = reply.receive(GoatBotReplyPiece(itemID: "m", offset: 0, text: "::browser-comp", isFinal: false), now: Date())
        XCTAssertFalse(events.contains { if case .insertRow = $0 { true } else { false } })
        XCTAssertFalse(reply.isShown)
    }
}
