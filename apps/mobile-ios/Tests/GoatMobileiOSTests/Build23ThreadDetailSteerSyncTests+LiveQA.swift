import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 23 lane L5: the two bugs live QA found on an iPhone (Build 22).
@MainActor
extension Build23ThreadDetailSteerSyncTests {
    // MARK: LiveQA #4, a steer stays where it was sent

    final class Log: @unchecked Sendable {
        private let lock = NSLock()
        private var stored: [[String: Any]]
        init(_ lines: [[String: Any]]) { stored = lines }
        var lines: [[String: Any]] { lock.withLock { stored } }
        func append(_ line: [String: Any]) { lock.withLock { stored.append(line) } }
    }

    private static func item(_ seq: Int, _ id: String, _ text: String, started: Int, run: String = "run_1") -> [String: Any] {
        line(seq, "item.completed", ["runId": run, "item": [
            "id": id, "type": "assistant_message", "text": text, "runId": run, "startedAt": String(format: "2026-12-22T01:00:%02dZ", started),
        ]])
    }

    /// The feed's rows as the screen draws them, by message id.
    private func shown(_ vm: ThreadDetailViewModel) -> [String] {
        guard let detail = vm.feedDetail else { return [] }
        return ThreadFeedState().resolved(for: detail, steerOrder: vm.turnControl.steerOrder).source.entries.map(\.id)
    }

    private func delta(_ vm: ThreadDetailViewModel, _ text: String, item: String, offset: UInt64, revision: UInt64) {
        vm.handleLiveThreadNotification([
            "environmentId": "env-1", "rawThreadId": "thr-1", "threadId": Self.threadID, "deltaText": text,
            "deltaIsFinal": false, "deltaItemId": item, "deltaOffsetUtf16": offset, "deltaRevision": revision,
        ])
    }

    func testASteerSentWhileAnAnswerStreamsStaysBelowThatAnswer() async throws {
        let log = Log(Self.running)
        let host = try await makeHost(lines: { log.lines })
        let vm = await openThread(host)
        delta(vm, "Item 1\nItem 2", item: "a2", offset: 0, revision: 1)
        XCTAssertEqual(shown(vm).last, "streaming-tail")

        // The steer arrives while the answer is still being written.
        let steer = [
            Self.line(6, "input.accepted", ["inputId": "in_2", "text": "Use Swift", "from": "user", "mode": "steer", "clientRequestId": "r-2"]),
            Self.line(7, "input.steering", ["inputId": "in_2", "runId": "run_1"]),
        ]
        for line in steer {
            log.append(line)
            host.bridge.emitInboundFrame(environmentID: "env-1", socketID: host.socket, rawJSON: Self.json([
                "type": "thread_event", "subId": "s", "threadId": "thr-1", "line": line,
            ]))
        }
        await vm.refreshSilently(afterSave: false)
        delta(vm, "\nItem 3", item: "a2", offset: 13, revision: 2)
        XCTAssertEqual(shown(vm), ["in_1", "a1", "streaming-tail", "in_2"], "The steer goes below the answer on screen")
        XCTAssertEqual(vm.messages.first { $0.id == "in_2" }?.steer, .waiting)

        // The answer finishes after the steer, so it is logged after it.
        log.append(Self.item(8, "a2", "Item 1\nItem 2\nItem 3", started: 5))
        log.append(Self.item(9, "a3", "Now in Swift", started: 8))
        await vm.refreshSilently(afterSave: false)
        XCTAssertEqual(shown(vm), ["in_1", "a1", "a2", "in_2", "a3"])
    }

    func testAReopenedThreadPlacesTheSteerFromTheLog() async throws {
        let lines = Self.steerLines(read: true) + [
            Self.item(10, "a2", "A long answer", started: 5), Self.item(11, "a3", "Steered answer", started: 10),
        ]
        nonisolated(unsafe) let served = lines
        let host = try await makeHost(lines: { served })
        let vm = await openThread(host)
        XCTAssertEqual(shown(vm), ["in_1", "a1", "a2", "in_2", "a3"])
        XCTAssertEqual(vm.messages.first { $0.id == "in_2" }?.steer?.label(locale: Self.en), "Steer")
    }

    func testASteerNeverMovesRowsOfAnotherRun() async throws {
        let lines = Self.steerLines(read: true) + [
            Self.line(10, "run.finished", ["runId": "run_1", "outcome": "completed"]),
            Self.line(11, "input.accepted", ["inputId": "in_3", "text": "Next", "from": "user", "mode": "followup"]),
            Self.line(12, "run.started", ["runId": "run_2", "inputIds": ["in_3"]]),
            // A host clock that jumped back must not pull this row into the earlier run.
            Self.item(13, "b1", "Second turn", started: 1, run: "run_2"),
        ]
        nonisolated(unsafe) let served = lines
        let host = try await makeHost(lines: { served })
        let vm = await openThread(host)
        XCTAssertEqual(shown(vm), ["in_1", "a1", "in_2", "in_3", "b1"])
    }

    /// The cases of RN "showedBefore" and "orderAroundSteers" (steerOrder.ts:173-228).
    func testShowedBeforeFollowsTheSharedRules() {
        typealias F = ThreadSteerOrderFacts
        func mark(_ seq: UInt64, _ tick: Int) -> F.Mark { F.Mark(afterSeq: seq, tick: tick) }
        let logged = F.Birth(seen: nil, line: mark(10, -1), at: Date(timeIntervalSince1970: 100))
        XCTAssertEqual(F.showedBefore(.init(seen: mark(9, 4), line: mark(12, -1), at: nil), logged), true, "On screen first")
        XCTAssertEqual(F.showedBefore(.init(seen: mark(10, 1), line: nil, at: nil), logged), false, "Showed after the steer line")
        XCTAssertEqual(F.showedBefore(.init(seen: nil, line: mark(8, -1), at: nil), logged), true, "Logged first")
        XCTAssertEqual(F.showedBefore(.init(seen: nil, line: mark(12, -1), at: Date(timeIntervalSince1970: 99)), logged), true)
        XCTAssertEqual(F.showedBefore(.init(seen: nil, line: mark(12, -1), at: Date(timeIntervalSince1970: 101)), logged), false)
        XCTAssertEqual(F.showedBefore(.init(seen: nil, line: mark(12, -1), at: nil), logged), false)
        XCTAssertNil(F.showedBefore(.init(seen: nil, line: nil, at: nil), logged), "Unknown rows stay put")
        // This phone's own steer counts from when it was sent, not from its log line.
        let sent = F.Birth(seen: mark(9, 2), line: mark(12, -1), at: nil)
        XCTAssertEqual(F.showedBefore(.init(seen: mark(9, 3), line: nil, at: nil), sent), false)
        XCTAssertEqual(F.showedBefore(.init(seen: mark(9, 1), line: nil, at: nil), sent), true)
    }

    // MARK: LiveQA #2, a cold start from a link

    func testHeaderControlsTurnOnOnceTheWorkspaceArrives() async throws {
        let host = try await makeHost(lines: { Self.running })
        let chrome = ThreadChromeViewModel(threadID: Self.threadID, client: host.client)
        let thread = GoatThreadRef(environmentId: "env-1", threadId: "thr-1")
        func key() -> ThreadChromeReloadKey {
            ThreadChromeReloadKey(threadID: Self.threadID, thread: thread, store: .shared, readiness: chrome.readiness)
        }
        chrome.syncReadiness()
        await chrome.load()
        XCTAssertFalse(chrome.snapshot.canOpenTerminal, "Nothing is known about the folder yet")
        XCTAssertFalse(chrome.snapshot.canOpenFiles)
        let cold = key()

        sendCard(host, ["workspace": ["root": "/repo", "branch": "main"], "projectId": "p1", "projectRoot": "/repo", "cwd": "/repo"])
        chrome.syncReadiness()
        XCTAssertNotEqual(key(), cold, "The header must load again when the folder arrives")
        await chrome.load()
        XCTAssertTrue(chrome.snapshot.canOpenTerminal)
        XCTAssertTrue(chrome.snapshot.canOpenFiles)
        XCTAssertTrue(chrome.snapshot.localWorkspaceAvailable, "Git shows only with a local workspace")

        let ready = key()
        sendCard(host, ["workspace": ["root": "/repo", "branch": "main"], "projectId": "p1", "projectRoot": "/repo", "cwd": "/repo", "title": "Renamed"])
        chrome.syncReadiness()
        XCTAssertEqual(key(), ready, "Other card changes do not reload the header")
    }

    // MARK: TS-12 after an edit

    func testCheckFindsAnEditedMessageTheHostHas() async throws {
        let log = Log(Self.running)
        let host = try await makeHost(lines: { log.lines }, other: { method, _ in
            method == "send_input" ? (false, nil, "The host is busy, try again") : nil
        })
        _ = try host.bridge.enqueueOutbox(
            entryID: "outbox-req-1", clientRequestID: "req-1", environmentID: "env-1", scopeID: "thr-1",
            kind: .threadMessage, payloadJSON: "{\"threadId\":\"thr-1\",\"text\":\"First\"}", attachmentPaths: []
        )
        let vm = await openThread(host)
        XCTAssertTrue(vm.outboxEntries.contains { $0.id == "outbox-req-1" })
        _ = try await host.client.editQueuedMessage(threadID: Self.threadID, entryID: "outbox-req-1", newText: "Edited")
        let requestID = try XCTUnwrap(host.bridge.outboxEntries.first?.clientRequestID)
        XCTAssertNotEqual(requestID, "req-1")
        log.append(Self.line(6, "input.accepted", ["inputId": "in_7", "text": "Edited", "from": "user", "mode": "followup", "clientRequestId": requestID]))
        await vm.checkOutboxDelivery(id: "outbox-req-1")
        XCTAssertFalse(vm.outboxEntries.contains { $0.id == "outbox-req-1" }, vm.sendErrorMessage ?? "")
        XCTAssertNil(vm.sendErrorMessage)
    }

    func testAMessageWithoutAnAnswerWaitsInTheQueueUnderItsRequest() async throws {
        let host = try await makeHost(lines: { Self.running }, other: { method, _ in
            method == "send_input" ? (false, nil, "RPC 'send_input' timed out after 30000 ms") : nil
        })
        let vm = await openThread(host)
        vm.draftText = "Hello there"
        _ = await vm.sendDraft()
        XCTAssertEqual(vm.outboxEntries.map(\.text), ["Hello there"])
        XCTAssertFalse(vm.messages.contains { $0.body == "Hello there" && $0.id.hasPrefix("optimistic-") }, "It shows once")
        XCTAssertEqual(vm.draftText, "", "Sending the draft again would send it twice")
        XCTAssertNotNil(vm.sendErrorMessage)
        let first = try XCTUnwrap(host.bridge.recordedRPCs.first { $0.method == "send_input" }?.clientRequestID)
        XCTAssertEqual(host.bridge.outboxEntries.map(\.clientRequestID), [first])
    }

    func testTheHostIsAskedBackToTheTimeTheMessageWasWritten() async throws {
        let host = try await makeHost(lines: { [] })
        let writtenAt = LiveGoatCoreClientFrames.parseRFC3339Ms("2026-12-22T01:00:00Z")
        let written = UInt64(try XCTUnwrap(writtenAt))
        final class Pages: @unchecked Sendable {
            private let lock = NSLock()
            private var asked: [UInt64] = []
            func next(_ before: UInt64) -> Int { lock.withLock { asked.append(before); return asked.count } }
            var count: Int { lock.withLock { asked.count } }
        }
        let pages = Pages()
        host.bridge.rpcResponder = { method, params in
            guard method == "read_page" else { return (true, "{}", nil) }
            let before = LiveGoatCoreClientProjections.uint64Value(LiveGoatCoreClientProjections.parseJSONObject(params)?["before"]) ?? 0
            let line: [String: Any] = switch pages.next(before) {
            case 1: ["seq": 900, "type": "item.completed", "at": "2026-12-22T01:30:00Z"]
            case 2: ["seq": 400, "type": "input.accepted", "at": "2026-12-22T01:00:02Z", "clientRequestId": "far-back"]
            default: ["seq": 100, "type": "item.completed", "at": "2026-12-21T01:00:00Z"]
            }
            return (true, Self.json(["type": "page", "threadId": "thr-1", "lines": [line], "hasMore": true]), nil)
        }
        let found = try await host.client.hostHasInput(threadID: Self.threadID, machineID: nil, clientRequestID: "far-back", writtenAtMs: written)
        XCTAssertTrue(found, "The newest page alone does not have it")
        XCTAssertEqual(pages.count, 2)
        let missing = try await host.client.hostHasInput(threadID: Self.threadID, machineID: nil, clientRequestID: "nowhere", writtenAtMs: written)
        XCTAssertFalse(missing, "The log before the message was written cannot have it")

        host.bridge.rpcResponder = { _, _ in (true, "{}", nil) }
        do {
            _ = try await host.client.hostHasInput(threadID: Self.threadID, machineID: nil, clientRequestID: "nowhere", writtenAtMs: written)
            XCTFail("An answer without a log proves nothing")
        } catch {}
    }

    func testAQueueAnswerKeepsWhatEachRowAllows() async throws {
        let host = try await makeHost(lines: { Self.running })
        let vm = await openThread(host)
        vm.hostQueuedInputs = [
            ThreadQueuedInputSummary(inputID: "q1", text: "Report", isFromPerson: false),
            ThreadQueuedInputSummary(inputID: "q2", text: "Other model", hasModelOverride: true),
            ThreadQueuedInputSummary(inputID: "q3", text: "Mine"),
        ]
        vm.adoptQueuedInputs(["q3", "q1", "q2", "q4"].map { ThreadQueuedInputSummary(inputID: $0, text: "New \($0)") })
        XCTAssertEqual(vm.hostQueuedInputs.map(\.text), ["New q3", "New q1", "New q2", "New q4"])
        XCTAssertEqual(vm.hostQueuedInputs.map(\.isFromPerson), [true, false, true, true])
        XCTAssertEqual(vm.hostQueuedInputs.map(\.hasModelOverride), [false, false, true, true])
    }
}
