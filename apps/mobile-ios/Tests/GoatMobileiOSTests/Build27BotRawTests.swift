import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 27: no internal text in a bot chat (AUDIT_BLANK_FLASH_AND_PARITY Part 6).
@MainActor
final class Build27BotRawTests: XCTestCase {
    private var seq = 0

    private func line(_ type: String, _ fields: [String: Any]) -> [String: Any] {
        seq += 1
        return ["seq": seq, "at": String(format: "2026-12-23T05:%02d:00Z", seq), "type": type].merging(fields) { $1 }
    }

    private func report(_ thread: String, _ summary: String, status: String = "completed", run: String = "cr") -> [String: Any] {
        line("child.reported", ["childThreadId": thread, "childRunId": run, "status": status, "summary": summary])
    }

    private func notified(_ text: String, kind: String = "result", source: String? = "fallback", _ extra: [String: Any] = [:]) -> [String: Any] {
        var fields: [String: Any] = ["kind": kind, "text": text, "runId": NSNull()]
        fields["source"] = source
        return line("user.notified", fields.merging(extra) { $1 })
    }

    private func project(_ lines: [[String: Any]], earlier: [[String: Any]] = []) -> GoatBotChatSnapshot {
        GoatBotPageProjection.project(
            pageJSON: LiveGoatCoreClientProjections.encodeJSON(["lines": earlier + lines]), activeMarkdownOverride: nil,
            botID: "studio::goat", chatID: "chat", canOperate: true
        )
    }

    private func results(_ lines: [[String: Any]]) -> [GoatBotWorkResult?] { project(lines).rows.map(\.workResult) }

    // MARK: Results of an older host

    func testAWorkerResultIsOneFoldedRow() throws {
        let rows = project([
            report("thr-w", "The **settings** page was fixed.\n\n- one\n- two"),
            notified("Fix the settings page finished: The **settings** page was fixed.\n\n- one\n- two"),
        ]).rows
        XCTAssertEqual(rows.count, 1)
        XCTAssertEqual(rows.first?.workResult, GoatBotWorkResult(
            source: .worker, title: "Fix the settings page", outcome: .completed, report: "The **settings** page was fixed.\n\n- one\n- two",
            threadID: "thr-w", machineID: "studio"
        ))
        XCTAssertFalse(try XCTUnwrap(rows.first).text.contains("finished:"))
    }

    func testAShortenedSummaryOpensToTheWholeReport() {
        let summary = String(repeating: "가나다 🐐 ", count: 80)
        let cut = String(String.UnicodeScalarView(summary.unicodeScalars.prefix(239))) + "…"
        XCTAssertEqual(
            results([report("thr-w", summary), notified("조사 finished: " + cut)]).first??.report,
            summary.trimmingCharacters(in: .whitespacesAndNewlines)
        )
    }

    func testFailedAndStoppedWorkSaySo() {
        let found = results([
            report("a", "No disk space.", status: "failed"), notified("Build failed: No disk space."),
            report("b", "Half done", status: "interrupted"), notified("Deploy stopped: Half done"),
        ])
        XCTAssertEqual(found.map { $0?.outcome }, [.failed, .stopped])
        XCTAssertEqual(found.map { $0?.title }, ["Build", "Deploy"])
    }

    func testTwoWorkersWithOneTitleKeepTheirOwnThreads() {
        XCTAssertEqual(results([
            report("one", "First done"), report("two", "Second done"),
            notified("Check finished: Second done"), notified("Check finished: First done"),
        ]).map { $0?.threadID }, ["two", "one"])
        XCTAssertEqual(results([
            report("one", "Done"), report("two", "Done"), notified("Check finished: Done"), notified("Check finished: Done"),
        ]).map { $0?.threadID }, [nil, nil], "equal words do not say whose line it is")
        XCTAssertEqual(results([
            report("one", "Done"), report("two", "Done"), notified("Build finished: Done"), notified("Deploy finished: Done"),
            notified("Test finished: Done"),
        ]).map { $0?.title }, ["Build", "Deploy", nil], "one report explains one line")
    }

    func testEqualShortWordsNeverShowTheReportOfAnotherWorker() {
        let start = String(repeating: "a", count: 239), line = "Build finished: " + start + "…"
        let found = results([report("one", start + " first ending"), report("two", start + " second ending"), notified(line)])
        XCTAssertEqual(found.first??.report, start + "…")
        XCTAssertNil(found.first??.threadID)
        XCTAssertEqual(results([report("one", start + "\nNEEDS INPUT: go?"), report("two", start + " second"), notified(line)]), [nil])
    }

    func testAnOpenReportStaysOpenWhenTheNextResultJoinsIt() async throws {
        let model = GoatBotFullViewModel(service: PreviewGoatBotFullService())
        await model.start()
        await GoatBotFullTestHarness.settle(model)
        let rows = project([
            report("a", "One"), notified("Build finished: One"), report("b", "Two"), notified("Deploy finished: Two"),
        ]).rows
        model.toggleActivityLine(GoatBotWorkResultsView.disclosureKey(rows[0].id))
        XCTAssertTrue(model.isWorkGroupOpen(rows))
        model.toggleWorkGroup(rows)
        XCTAssertFalse(model.isWorkGroupOpen(rows))
        XCTAssertFalse(model.isActivityLineOpen(GoatBotWorkResultsView.disclosureKey(rows[0].id)))
        model.toggleWorkGroup(rows)
        XCTAssertTrue(model.isWorkGroupOpen(rows))
    }

    /// Work that needs an answer stays open on the page, as the host's footer rule says.
    func testAResultThatAsksThePersonIsNotFoldedAway() {
        for footer in ["NEEDS INPUT: which branch should I deploy?", "- **입력 필요:** 배포해도 될까요?"] {
            let said = "Ready.\n" + footer
            let rows = project([report("w", said), notified("Deploy finished: " + said)]).rows
            XCTAssertEqual(rows.map(\.kind), [.bot], footer)
        }
    }

    /// The line of a current host is only a title and a state, so the question has to come from the report. The result stands
    /// alone and open until the person closes it.
    func testAShortLineShowsTheQuestionOfItsReport() async throws {
        let work: [String: Any] = ["kind": "child", "threadId": "w", "title": "Deploy", "state": "completed"]
        for footer in ["NEEDS INPUT: which branch should I deploy?", "- **입력 필요:** 배포해도 될까요?"] {
            let said = "Ready.\n" + footer
            let rows = project([
                report("a", "One"), notified("Build finished: One"), report("w", said), notified("Deploy 완료.", ["work": work]),
                report("b", "Two"), notified("Test finished: Two"),
            ]).rows
            let result = try XCTUnwrap(rows.count == 3 ? rows[1].workResult : nil, footer)
            XCTAssertEqual(result.report, said)
            XCTAssertEqual(result.threadID, "w")
            XCTAssertTrue(result.needsAnswer)
            let shown = goatBotChatListItems(rows, calendar: Calendar(identifier: .gregorian)).compactMap { item -> [String]? in
                if case .workResults(let rows, _) = item { return rows.compactMap(\.workResult?.title) }
                return nil
            }
            XCTAssertEqual(shown, [["Build"], ["Deploy"], ["Test"]])

            let model = GoatBotFullViewModel(service: PreviewGoatBotFullService())
            await model.start()
            await GoatBotFullTestHarness.settle(model)
            XCTAssertTrue(model.isWorkOpen([rows[1]]))
            XCTAssertFalse(model.isWorkOpen([rows[0]]))
            model.toggleWork([rows[1]])
            XCTAssertFalse(model.isWorkOpen([rows[1]]))
            model.toggleWork([rows[1]])
            XCTAssertTrue(model.isWorkOpen([rows[1]]))
        }
    }

    func testAFooterThatAsksNothingIsLeftOut() {
        for footer in ["NEEDS INPUT: none", "> `Needs input`: (none)", "입력 필요: 없음", "NEEDS INPUT"] {
            let found = results([report("w", "Shipped.\n\n" + footer), notified("Deploy finished: Shipped.")])
            XCTAssertEqual(found.first??.report, "Shipped.", footer)
        }
        XCTAssertEqual(GoatBotResultFooter.of("needs inputs from two teams"), .absent)
        XCTAssertEqual(GoatBotResultFooter.of("NEEDS INPUT: none\nAll done"), .absent)
    }

    /// Only the last word would match, and a bot writes that too.
    func testAReportWithoutWordsExplainsNoLine() {
        let reply = "The builds ran.\n\nBoth of them are finished."
        XCTAssertEqual(project([report("w", ""), notified(reply)]).rows.map(\.text), [reply])
        XCTAssertEqual(results([report("w", "ok"), notified("First.\nSecond finished: ok")]), [nil])
    }

    /// The host writes the line minutes after the report, so a page can start between the two.
    func testAResultStaysFoldedWhenThePageMovesPastItsReport() async throws {
        let reported = report("w", "Shipped."), line = notified("Deploy finished: Shipped.")
        XCTAssertEqual(project([line], earlier: [reported]).rows.first?.workResult?.threadID, "w")
        XCTAssertEqual(project([line], earlier: [report("later", "Shipped.")]).rows.map(\.kind), [.bot], "a later report")

        let folded = project([reported, line]).rows, raw = project([line]).rows
        XCTAssertEqual(raw.map(\.kind), [.bot])
        let kept = GoatBotFullViewModel.reconcileSnapshotRows(
            existing: folded, incoming: raw, hasMoreHistory: true, turnRunning: false, hasLoadedOlderPages: false, baselineCounts: [:]
        )
        XCTAssertEqual(kept.map(\.workResult), folded.map(\.workResult))
        let recognized = GoatBotFullViewModel.reconcileSnapshotRows(
            existing: raw, incoming: folded, hasMoreHistory: true, turnRunning: false, hasLoadedOlderPages: false, baselineCounts: [:]
        )
        XCTAssertEqual(recognized.map(\.workResult), folded.map(\.workResult))
    }

    func testAnOlderPageExplainsALineOnScreen() {
        let older = project([report("w", "Shipped."), report("ask", "Go?\nNEEDS INPUT: go?")])
        XCTAssertEqual(older.workReports.map(\.threadID), ["w", "ask"])
        let held = project([
            notified("Deploy finished: Shipped."), notified("Check finished: Go?\nNEEDS INPUT: go?"),
            notified("Deploy finished: Shipped.", source: "session"),
        ]).rows
        let rows = GoatBotWorkResultFold.folding(held, with: older.workReports, botMachineID: "studio")
        XCTAssertEqual(rows.map { $0.workResult?.threadID }, ["w", nil, nil])
        XCTAssertEqual(rows.map(\.id), held.map(\.id))
    }

    func testAQueuedPhotoWithoutWordsStays() {
        let rows = project([["seq": 900, "at": "2026-12-23T05:00:00Z", "type": "checkpoint", "fold": ["queuedInputs": [[
            "inputId": "in-9", "text": "", "source": ["kind": "user"],
            "attachments": [["id": "att", "name": "IMG_1.png", "mimeType": "image/png", "kind": "image", "sizeBytes": 10]],
        ]]]]]).rows
        XCTAssertEqual(rows.map(\.id), ["in-9"])
        XCTAssertEqual(rows.first?.attachments.map(\.id), ["att"])
        XCTAssertEqual(rows.first?.text, "")
    }

    /// Any doubt leaves the message, because it may be the only answer the person gets.
    func testProseWithFinishedColonStaysAnAnswer() {
        for lines in [
            [notified("The migration finished: all rows moved", source: "session")],
            [notified("The migration finished: all rows moved")],
            [report("w", "Something else"), notified("The migration finished: all rows moved")],
            [report("w", "all rows moved"), notified("The migration finished: all rows moved", source: "session")],
            [report("w", "all rows moved"), notified("The migration finished: all rows moved", kind: "notice")],
            [notified("The migration finished: all rows moved"), report("w", "all rows moved")],
        ] {
            let rows = project(lines).rows
            XCTAssertEqual(rows.map(\.kind), [.bot])
            XCTAssertEqual(rows.first?.text, "The migration finished: all rows moved")
        }
    }

    func testAScheduledTaskIsAResultOfItsRoutine() {
        let found = results([
            notified("Scheduled task 'Morning news' completed."), notified("Scheduled task 'Backup' failed: disk is full"),
            notified("Here is the news of today."),
        ])
        XCTAssertEqual(found, [
            GoatBotWorkResult(source: .routine, title: "Morning news", outcome: .completed, report: ""),
            GoatBotWorkResult(source: .routine, title: "Backup", outcome: .failed, report: "disk is full"), nil,
        ])
    }

    // MARK: Results of a host that names the work

    func testTheTypedFieldNamesTheWork() {
        let work: [String: Any] = ["kind": "child", "threadId": "thr-w", "runId": "cr", "title": "설정 조사", "state": "completed"]
        XCTAssertEqual(
            results([report("thr-w", "모두 고쳤습니다."), notified("설정 조사 완료: 모두 고쳤…", ["work": work])]).first,
            GoatBotWorkResult(source: .worker, title: "설정 조사", outcome: .completed, report: "모두 고쳤습니다.", threadID: "thr-w", machineID: "studio")
        )
        XCTAssertEqual(results([notified("설정 조사 완료: 모두 고쳤습니다.", ["work": work])]).first??.report, "모두 고쳤습니다.")
        let routine: [String: Any] = ["kind": "schedule", "taskId": "t1", "title": "Morning news", "state": "failed"]
        XCTAssertEqual(results([notified("Offline", ["work": routine])]).first??.source, .routine)
    }

    func testWorkThatNeedsAnAnswerStaysOpen() {
        let work: [String: Any] = ["kind": "child", "threadId": "w", "title": "Deploy", "state": "needs_input"]
        XCTAssertEqual(project([notified("Deploy needs you: which server?", ["work": work])]).rows.map(\.kind), [.bot])
        let options: [String: Any] = ["options": ["Yes", "No"]]
        XCTAssertEqual(project([report("w", "Ship it?"), notified("Deploy finished: Ship it?", options)]).rows.map(\.kind), [.bot])
    }

    // MARK: The list

    func testResultsInARowAreOneItemAndStayUnread() {
        let lines = [
            notified("Hello", source: "session"), report("a", "A"), notified("One finished: A"), report("b", "B"), notified("Two finished: B"),
            notified("Bye", source: "session"),
        ]
        let rows = project(lines).rows
        let items = goatBotChatListItems(rows, calendar: .current)
        let groups = items.compactMap { if case .workResults(let rows, _) = $0 { rows.count } else { nil } }
        XCTAssertEqual(groups, [2])
        XCTAssertEqual(GoatBotWorkResultsView.groupTitle(rows.filter { $0.workResult != nil }, Locale(identifier: "ko")), "작업 2개 완료")
        let mark = goatBotUnreadMark(rows: rows, readUpTo: rows[0].createdAt, newestAtOpen: rows[3].createdAt)
        XCTAssertEqual(mark?.count, 3, "a result is still something the person has not read")

        let divided = goatBotChatListItems(rows, calendar: .current, unreadFirstRowID: rows[2].id, unreadCount: 1)
        XCTAssertEqual(divided.compactMap { if case .workResults(let rows, _) = $0 { rows.count } else { nil } }, [1, 1], "the New line stays in its place")
    }

    func testAResultCountsAsTheBotsNewestMessage() {
        let person = line("input.accepted", ["inputId": "in-1", "text": "Go", "source": ["kind": "user"], "startsRun": true])
        let rows = project([person, report("a", "A"), notified("One finished: A")]).rows
        XCTAssertEqual(rows.first?.delivery, .read(at: rows[1].createdAt))
        XCTAssertTrue(rows[1].isBotMessage)
    }

    // MARK: Stalls, errors, photos

    func testAStalledWorkerShowsInTheDockOnly() {
        let stall: [String: Any] = ["stall": ["threadId": "w", "runId": "r", "lastActivityAt": "2026-12-23T05:00:00Z"]]
        XCTAssertEqual(project([notified("Build looks stuck.", kind: "notice", source: "watchdog", stall)]).rows, [])
        XCTAssertEqual(
            project([notified("Build looks stuck.", kind: "notice", source: "watchdog")]).rows.count, 1,
            "without the facts the dock has no card, so the line stays"
        )
    }

    func testAFailedRunShowsASentenceAndKeepsTheRawTextBehindDetails() throws {
        let raw = #"provider_error: {"type":"overloaded","status":529} at stream.rs:114"#
        for failed in [
            line("run.failed", ["message": raw]), line("turn.failed", ["error": ["message": raw]]),
            line("item.completed", ["item": ["id": "e1", "type": "error", "message": raw]]),
        ] {
            let row = try XCTUnwrap(project([failed]).rows.first)
            XCTAssertTrue(row.isFailure)
            XCTAssertFalse(row.text.contains("provider_error"), row.text)
            XCTAssertEqual(row.failureDetail, raw)
        }
        for locale in ["en", "de", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh"].map(Locale.init(identifier:)) {
            XCTAssertNotEqual(GoatBotRunFailure.sentence("429 usage limit", locale), GoatBotRunFailure.sentence(raw, locale))
        }
    }

    func testAPhotoAloneNeverShowsItsFileName() throws {
        let photo: [String: Any] = ["id": "a1", "type": "image", "name": "6F1D-UUID.png", "mimeType": "image/png", "sizeBytes": 9]
        let file: [String: Any] = ["id": "a2", "type": "file", "name": "report.pdf", "mimeType": "application/pdf", "sizeBytes": 9]
        func sent(_ attachments: [[String: Any]]) throws -> GoatBotChatRow {
            try XCTUnwrap(project([
                line("input.accepted", ["inputId": "in-\(seq)", "text": "", "source": ["kind": "user"], "startsRun": true, "attachments": attachments]),
            ]).rows.first)
        }
        let row = try sent([photo])
        XCTAssertEqual(row.attachments.count, 1)
        XCTAssertFalse(row.showsText)
        for text in [row.text, row.displayText, row.plainText, row.draftText] { XCTAssertFalse(text.contains("6F1D"), text) }
        XCTAssertTrue(try sent([photo, file]).plainText.contains("report.pdf"), "a document's name is what it is")
    }

    func testNoRowOfTheFixtureContainsInternalText() {
        let stall: [String: Any] = ["stall": ["threadId": "w", "runId": "r", "lastActivityAt": "2026-12-23T05:00:00Z"]]
        let rows = project([
            report("a", "A"), notified("One finished: A"), notified("Scheduled task 'Backup' completed."),
            notified("Build looks stuck.", kind: "notice", source: "watchdog", stall), line("run.failed", ["message": "Error: spawn ENOENT /usr/bin/x"]),
            notified("NO_REPLY", source: "session"),
            line("input.accepted", ["inputId": "wake", "text": "[child thread a \"One\" finished: completed]", "source": ["kind": "child"]]),
        ]).rows
        for row in rows {
            for internalText in ["finished:", "Scheduled task", "stuck", "ENOENT", "NO_REPLY", "[child thread"] {
                XCTAssertFalse(row.text.contains(internalText), row.text)
            }
        }
        XCTAssertEqual(rows.count, 3)
    }

    func testTheCleanViewCopyWithoutACallerIsGone() throws {
        let folder = NativeDesignGateTests.sourcesDirectory.appendingPathComponent("Features/Bots/Chat")
        let helpers = try String(contentsOf: folder.appendingPathComponent("GoatBotPageProjection+Helpers.swift"), encoding: .utf8)
        XCTAssertFalse(helpers.contains("evaluateCleanView"))
    }
}
