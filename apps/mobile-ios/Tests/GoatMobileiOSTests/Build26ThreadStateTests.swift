import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 26, thread screen: sending before a thread loaded, delivery words, setup card, approvals, model picks, work log rows,
/// lost stream text and links.
@MainActor
final class Build26ThreadStateTests: XCTestCase {
    private nonisolated static func line(_ seq: Int, _ type: String, _ fields: [String: Any] = [:]) -> [String: Any] {
        ["v": 1, "seq": seq, "type": type, "at": "2026-12-22T01:00:\(String(format: "%02d", seq))Z"].merging(fields) { _, new in new }
    }

    private nonisolated static var prompt: [String: Any] {
        line(1, "input.accepted", ["inputId": "in-1", "from": ["kind": "user"], "text": "Fix login"])
    }

    // MARK: - Sending before the thread loaded (D1-NEW-16)

    func testAMessageGoesOutBeforeTheThreadLoaded() async throws {
        let host = try await SlowNetHost()
        host.bridge.answersPages = false
        let vm = host.screen()
        let opening = Task { await vm.load() }
        defer { opening.cancel() }
        await eventually("the page is asked for") { !host.bridge.newestPages.isEmpty }
        XCTAssertFalse(vm.isDetailLoaded)
        vm.draftText = "Also run the tests"
        XCTAssertTrue(vm.canSendDraft)
        let sent = await vm.sendDraft()
        XCTAssertTrue(sent)
        XCTAssertEqual(vm.draftText, "")
        XCTAssertNil(vm.sendErrorMessage)
        let queued = try host.bridge.listOutbox(environmentID: "env-1", scopeID: "thr-1")
        let out = host.bridge.sent.filter { $0.kind == "send_input" }.map { $0.value("text") as? String }
        XCTAssertTrue(out == ["Also run the tests"] || queued.count == 1, "\(out) \(queued.count)")
    }

    func testAKeyNeverLeavesAThreadThatHasNotLoadedWithoutAsking() async throws {
        let key = "sk-" + ["Ab3De5Gh", "7Jk9Mn2P", "q4Rs6Tu8"].joined()
        let host = try await SlowNetHost(connected: false)
        await host.socketState("closed")
        let vm = host.screen()
        await vm.load()
        XCTAssertTrue(vm.sendsBeforeLoading || vm.isMachineOffline)
        vm.secretStore.clear(vm.draftKey)
        defer {
            vm.secretStore.clear(vm.draftKey)
            ComposerSecretState.shared.dismissWarning(vm.draftKey)
        }
        vm.draftText = "Use \(key)"
        let typed = await vm.sendDraft()
        XCTAssertFalse(typed)
        XCTAssertEqual(ComposerSecretState.shared.warning(in: vm.draftKey), .found)
        XCTAssertEqual(vm.draftText, "Use \(key)")

        // As a chip it cannot wait in the queue of this phone, so the message stays in the composer.
        vm.keepTypedSecretsPrivate()
        XCTAssertFalse(vm.draftText.contains(key))
        let kept = await vm.sendDraft()
        XCTAssertFalse(kept)
        XCTAssertEqual(vm.sendErrorMessage, ThreadDetailViewModel.keyNeedsConnection)
        XCTAssertEqual(vm.composerSecretChips.count, 1)
        XCTAssertEqual(try host.bridge.listOutbox(environmentID: "env-1", scopeID: "thr-1").count, 0)
    }

    func testAnOfflineColdThreadKeepsTheMessage() async throws {
        let host = try await SlowNetHost()
        await host.socketState("closed")
        let vm = host.screen()
        await vm.load()
        vm.draftText = "Later"
        XCTAssertTrue(vm.canSendDraft)
        let kept = await vm.sendDraft()
        XCTAssertTrue(kept)
        XCTAssertEqual(try host.bridge.listOutbox(environmentID: "env-1", scopeID: "thr-1").count, 1)
        XCTAssertEqual(vm.outboxEntries.map(\.text), ["Later"])

        let waiting = try await SlowNetHost()
        waiting.sendCard(["openAsks": 1])
        await waiting.socketState("closed")
        let asking = waiting.screen()
        await asking.load()
        asking.draftText = "Skip it"
        XCTAssertFalse(asking.canSendDraft, "the card says that a question waits")
        let skipped = await asking.sendDraft()
        XCTAssertFalse(skipped)
    }

    func testAColdThreadThatWaitsForAnAnswerTakesNoMessage() async throws {
        for card: [String: Any] in [["openAsks": 1], ["needsYou": ["kind": "approval"]]] {
            let host = try await SlowNetHost()
            host.sendCard(card)
            host.bridge.answersPages = false
            let vm = host.screen()
            vm.draftText = "Skip it"
            XCTAssertFalse(vm.canSendDraft, "\(card)")
            let sent = await vm.sendDraft()
            XCTAssertFalse(sent)
            XCTAssertEqual(vm.draftText, "Skip it")
        }
    }

    // MARK: - Approvals (D1-NEW-08, NQ-12)

    func testAnApprovalInAScriptNamesTheBlockedCall() throws {
        let request = Self.line(3, "request.opened", ["requestId": "req-1", "runId": "r1", "kind": "approval", "summary": "Allow this call?", "codeCellApproval": [
            "cellId": "c", "lineageId": "l", "blockedStep": 1, "blockedPath": "files.delete", "blockedArgsSummary": "{\"path\":\"/tmp/a\"}",
            "completedSteps": [["stepIndex": 0, "path": "files.list", "status": "completed"]],
        ]])
        let lines = [Self.prompt, Self.line(2, "run.started", ["runId": "r1"]), request]
        let messages = LiveGoatCoreClientProjections.projectThreadPage(lines: lines, activeMarkdownOverride: nil).messages
        let card = try XCTUnwrap(ThreadPendingRequests.approvals(in: messages).first)
        let cell = try XCTUnwrap(card.codeCell)
        XCTAssertEqual(cell.blockedPath, "files.delete")
        XCTAssertEqual(cell.arguments, #"{"path":"/tmp/a"}"#)
        XCTAssertEqual(cell.completedSteps.map { [$0.path, $0.status] }, [["files.list", "completed"]])
        XCTAssertEqual(card.resolved("Approved").codeCell, cell)
    }

    // MARK: - Lost stream text (RP-11)

    func testAGapInTheStreamAsksForTheWholeText() async throws {
        let host = try await SlowNetHost()
        host.bridge.setLog([Self.prompt, Self.line(2, "run.started", ["runId": "r1"])])
        let vm = host.screen()
        await vm.load()
        await vm.waitForLiveRefreshIdle()
        host.emit(["type": "thread_caught_up", "subId": "sub-7", "threadId": "thr-1", "seq": 2])
        await host.client.waitForDrainIdle()
        func resyncs() -> [String] { host.bridge.rawTexts.filter { $0.contains("resync_item") } }

        vm.applyStreamingDelta("Hello ", offsetUTF16: 0, itemID: "m1")
        vm.applyStreamingDelta("!", offsetUTF16: 11, itemID: "m1")
        vm.applyStreamingDelta("?", offsetUTF16: 12, itemID: "m1")
        XCTAssertEqual(vm.streamingTail.text, "Hello ", "nothing goes behind the hole")
        XCTAssertEqual(resyncs().count, 1)
        let frame = try XCTUnwrap(resyncs().first.flatMap(LiveGoatCoreClientProjections.parseJSONObject))
        XCTAssertEqual([frame["subId"] as? String, frame["itemId"] as? String], ["sub-7", "m1"])
        vm.applyStreamingDelta("Hello world!?", offsetUTF16: 0, itemID: "m1")
        XCTAssertEqual(vm.streamingTail.text, "Hello world!?")
    }
}
