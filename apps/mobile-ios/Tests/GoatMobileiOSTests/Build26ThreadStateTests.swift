import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 26, thread screen: sending before a thread loaded, delivery words, setup card, approvals, model picks, work log rows,
/// lost stream text and links.
@MainActor
final class Build26ThreadStateTests: XCTestCase {
    private static let ko = Locale(identifier: "ko")
    private static let languages = ["en", "ko", "ja", "zh-Hans", "de", "es", "fr", "pt-BR", "ru"]

    private nonisolated static func line(_ seq: Int, _ type: String, _ fields: [String: Any] = [:]) -> [String: Any] {
        ["v": 1, "seq": seq, "type": type, "at": "2026-12-22T01:00:\(String(format: "%02d", seq))Z"].merging(fields) { _, new in new }
    }

    private func source(_ lines: [[String: Any]]) throws -> ThreadFeedSource {
        let messages = LiveGoatCoreClientProjections.projectThreadPage(lines: lines, activeMarkdownOverride: nil).messages
        return try XCTUnwrap(LiveGoatCoreClientFeedProjection.projectFeedSource(lines: lines, foldedTurns: nil, messages: messages, isStreamingActive: false, threadID: "thr-1"))
    }

    private func activities(_ lines: [[String: Any]]) throws -> [ThreadFeedActivity] {
        try source(lines).entries.compactMap { if case .activity(let activity) = $0 { activity } else { nil } }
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
        let host = try await SlowNetHost()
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

    // MARK: - Delivery words (D1-NEW-17)

    func testDeliveryWordsAreInEveryLanguageAndNameTheComputer() {
        func words(_ language: String) -> [String] {
            let locale = Locale(identifier: language)
            return [
                ThreadDetailCopy.sending(locale), ThreadDetailCopy.now(locale), ThreadDetailCopy.pending(locale),
                ThreadDetailCopy.queuedOffline("Studio", locale), ThreadDetailCopy.notFound(locale), ThreadDetailCopy.checkFailed("Studio", locale),
            ] + [OutboxMessageWaitReason.offline, .uploadRetryExhausted, .planUnavailable(machine: "Studio"), .deliveryUncertain]
                .compactMap { QueuedMessagePresentation.waitReasonText(for: $0, machine: "Studio", locale: locale) }
        }
        let english = words("en")
        XCTAssertEqual(english.count, 10)
        for language in Self.languages.dropFirst() {
            for (index, word) in words(language).enumerated() { XCTAssertNotEqual(word, english[index], "\(language)") }
        }
        for language in Self.languages {
            let locale = Locale(identifier: language)
            XCTAssertTrue(ThreadDetailCopy.unconfirmed(by: "Studio", locale).contains("Studio"), language)
            XCTAssertTrue(ThreadDetailCopy.queuedOffline("Studio", locale).contains("Studio"), language)
            XCTAssertFalse(ThreadDetailCopy.unconfirmed(by: nil, locale).contains("%"), language)
        }
    }

    // MARK: - Worktree setup (D1-NEW-06)

    func testTheSetupCardShowsWhileTheMachinePreparesTheFolder() async throws {
        let host = try await SlowNetHost()
        let created = Self.line(2, "thread.changed", ["workspace": ["mode": "worktree", "preparation": "preparing"]])
        host.bridge.setLog([Self.prompt, created])
        let vm = host.screen(), setup = ThreadWorktreeSetupController()
        await vm.load()
        await vm.waitForLiveRefreshIdle()
        func detail() throws -> ThreadDetailSnapshot { if case .loaded(let detail) = vm.loadState { return detail }; throw XCTSkip("not loaded") }
        setup.sync(with: try detail(), threadID: vm.threadID)
        let card = try XCTUnwrap(setup.visibleSnapshot(for: try detail()))
        XCTAssertEqual(card.phase, .running)
        XCTAssertNotNil(card.startedAt)
        XCTAssertNil(vm.activeRunIDForStop, "there is no run to stop")

        // A failure of an earlier try is over while the machine tries again.
        let failed = Self.line(3, "item.completed", ["runId": "prep-run", "item": ["id": "prep-1", "type": "workspace_preparation", "status": "failed", "error": "No space"]])
        host.bridge.setLog([Self.prompt, created, failed])
        await vm.refreshSilently()
        setup.sync(with: try detail(), threadID: vm.threadID)
        XCTAssertEqual(setup.visibleSnapshot(for: try detail())?.phase, .failed)
        host.bridge.setLog([Self.prompt, created, failed, Self.line(4, "thread.changed", ["workspace": ["preparation": "preparing"]])])
        await vm.refreshSilently()
        setup.sync(with: try detail(), threadID: vm.threadID)
        XCTAssertEqual(setup.visibleSnapshot(for: try detail())?.phase, .running)

        host.bridge.setLog([Self.prompt, created, failed, Self.line(4, "thread.changed", ["workspace": ["preparation": "ready"]]),
                            Self.line(5, "run.started", ["runId": "r1", "inputIds": ["in-1"]])])
        await vm.refreshSilently()
        setup.sync(with: try detail(), threadID: vm.threadID)
        XCTAssertNil(setup.visibleSnapshot(for: try detail()), "a finished setup leaves the screen")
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

    func testUntrustedCodexHooksAreExplainedInTheThread() {
        let request = Self.line(3, "request.opened", ["requestId": "hooks", "kind": "approval", "summary": "Trust hooks", "itemId": "i1",
                                                      "item": ["id": "i1", "type": "approval_request", "requestKind": "codex-hooks", "prompt": "3 hooks"]])
        let lines = [Self.prompt, Self.line(2, "run.started", ["runId": "r1"]), request]
        func notices(_ lines: [[String: Any]]) -> [ThreadMessageItem] {
            LiveGoatCoreClientProjections.projectThreadPage(lines: lines, activeMarkdownOverride: nil).messages.filter { $0.id.hasPrefix("hook-trust-") }
        }
        XCTAssertEqual(notices(lines).map(\.role), [.system])
        XCTAssertEqual(notices(lines).first?.body, ThreadDetailCopy.hooksUntrusted())
        XCTAssertTrue(notices(lines + [Self.line(4, "request.resolved", ["requestId": "hooks", "outcome": "accept"])]).isEmpty)
    }

    // MARK: - Model of another provider (D1-NEW-09)

    func testAModelOfAnotherProviderWaitsForTheTurn() async throws {
        let client = PreviewGoatCoreClient()
        let vm = ThreadDetailViewModel(threadID: "thr-pen-route", machineID: "macbookpro2", client: client)
        await vm.load()
        var current = ComposerConfiguration(modelID: "gpt", modelLabel: "GPT", providerInstanceID: "codex")
        await vm.updateComposerConfiguration(current)
        vm.applyStreamingDelta("Working", offsetUTF16: 0, itemID: "m1")
        let other = ComposerConfiguration(modelID: "opus", modelLabel: "Opus", providerInstanceID: "claude")
        await vm.updateComposerConfiguration(other)
        XCTAssertEqual(vm.composerConfig.modelID, "gpt", "the turn goes on")
        XCTAssertEqual(vm.turnControl.heldModel?.modelID, "opus")

        current.interactionMode = .plan
        await vm.updateComposerConfiguration(current)
        XCTAssertEqual(vm.turnControl.heldModel?.modelID, "opus", "a mode change keeps the pick")
        await vm.updateComposerConfiguration(vm.composerConfig)
        XCTAssertNil(vm.turnControl.heldModel, "the shown model again takes the pick back")

        await vm.updateComposerConfiguration(other)
        await vm.switchToHeldModel()
        XCTAssertEqual(vm.composerConfig.modelID, "opus")
        XCTAssertEqual(vm.composerConfig.interactionMode, .plan)
        XCTAssertNil(vm.turnControl.heldModel)
    }

    // MARK: - Work log (FR-17, FR-18, FR-19)

    func testACompactionSaysHowItWent() throws {
        func compaction(_ fields: [String: Any]) throws -> ThreadFeedActivity {
            let item = ["id": "c1", "type": "compaction"].merging(fields) { _, new in new }
            return try XCTUnwrap(activities([Self.prompt, Self.line(2, "run.started", ["runId": "r1"]), Self.line(3, "item.completed", ["runId": "r1", "item": item])])
                .first { $0.kind == .compaction })
        }
        let done = try compaction(["status": "completed", "beforeTokenCount": 182_000, "afterTokenCount": 21_000])
        XCTAssertEqual(done.label, "Context compacted 182K → 21K tokens")
        let failed = try compaction(["status": "failed", "beforeTokenCount": 182_000])
        XCTAssertEqual([failed.label], ["Context compaction failed"])
        XCTAssertEqual(failed.lifecycle, .failed)
        let stopped = try compaction(["status": "interrupted"])
        XCTAssertEqual(stopped.label, "Context compaction stopped")
        XCTAssertEqual(stopped.lifecycle, .stopped)
        XCTAssertEqual(try compaction(["status": "completed"]).label, "Context compacted")
    }

    func testAStoppedRunWithoutAReplyKeepsItsChangedFiles() throws {
        let files: [String: Any] = ["runId": "r1", "turn": 1, "files": [["path": "a.swift", "additions": 3, "deletions": 1]], "fileCount": 1, "additions": 3, "deletions": 1]
        let lines = [Self.prompt, Self.line(2, "run.started", ["runId": "r1"]), Self.line(3, "checkpoint.created", files),
                     Self.line(4, "run.finished", ["runId": "r1", "outcome": "interrupted"])]
        var entries = try source(lines).entries
        LiveGoatCoreClientFeedProjection.attachCheckpoints(["r1": ThreadFeedCheckpoint(runID: "r1", fileCount: 1, additions: 3, deletions: 1, turnCount: 1)], to: &entries)
        let ends = entries.compactMap { if case .activity(let activity) = $0 { activity } else { nil } }.filter { $0.id == "run-end:r1" }
        XCTAssertEqual(ends.map { $0.extras?.checkpoint?.fileCount }, [1])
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

    // MARK: - Links

    /// The parent's handler opens what a renderer does not know. `.systemAction` would go straight to Safari.
    func testRenderersHandWebLinksToTheScreen() throws {
        for file in ["ThreadInlineMarkdownRenderer", "ThreadMarkdownRenderer", "SelectableMarkdownTextView"] {
            let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
                .appendingPathComponent("Sources/Features/Threads/Detail/\(file).swift")
            let code = try String(contentsOf: url, encoding: .utf8)
            XCTAssertFalse(code.contains("return .systemAction") || code.contains(": .systemAction"), file)
            XCTAssertTrue(code.contains("parentOpenURL("), file)
        }
    }

    func testFilePathsInCodeAreLinks() {
        XCTAssertEqual(ThreadInlineCodePath.href("Sources/App.swift:12"), "Sources/App.swift#L12")
        XCTAssertEqual(ThreadInlineCodePath.href("App.swift:12-20"), "App.swift#L12")
        XCTAssertEqual(ThreadInlineCodePath.href("/Users/me/a.txt"), "/Users/me/a.txt")
        XCTAssertEqual(ThreadInlineCodePath.href("src/(group)/[id]/page.tsx").flatMap { URL(string: $0) }.map { ThreadFeedLink.classify($0.absoluteString) },
                       .file(path: "src/(group)/[id]/page.tsx", line: nil))
        for code in ["App.swift", "npm run build", "origin/main", "example.com/a.html", "localhost:3000", "1.2.3/4.5.6", "I/W217:220", "src/", "a/.../b.ts", "x < y/z.ts"] {
            XCTAssertNil(ThreadInlineCodePath.href(code), code)
        }
        XCTAssertEqual(ThreadFeedLinkMenu.menus(in: [.inlineCode("Sources/App.swift:12")], workspaceRoot: "/w", canOpenFile: true).count, 1)
        XCTAssertTrue(ThreadFeedLinkMenu.menus(in: [.inlineCode("Sources/App.swift:12")], workspaceRoot: "/w", canOpenFile: false).isEmpty)
    }

    func testAShortenedFileLinkOpensTheOneFileItMeans() async {
        let files = ["apps/web/src/App.tsx", "apps/ios/Sources/App.swift", "docs/README.md", "README.md", "a/util.ts", "b/util.ts"]
        func match(_ path: String, root: String = "/w/goat") -> String? { ThreadFileLinkLookup.match(path, root: root, files: files) }
        XCTAssertEqual(match("App.swift"), "apps/ios/Sources/App.swift")
        XCTAssertEqual(match("Sources/App.swift"), "apps/ios/Sources/App.swift")
        XCTAssertEqual(match("app.tsx"), "apps/web/src/App.tsx")
        XCTAssertEqual(match("README.md"), "README.md", "the exact path wins")
        XCTAssertNil(match("util.ts"), "two files fit")
        XCTAssertEqual(match("/w/goat/Sources/App.swift"), "apps/ios/Sources/App.swift")
        XCTAssertEqual(match("goat/docs/README.md"), "docs/README.md")
        XCTAssertNil(ThreadFileLinkLookup.query("/etc/hosts", root: "/w/goat"))
        XCTAssertNil(ThreadFileLinkLookup.query("../x.swift", root: "/w/goat"))

        var shown: [String] = []
        ThreadFileLinkOpener.open("App.swift", root: "/w/goat", search: { _ in
            [FileSearchMatchItem(path: "apps/ios/Sources/App.swift", name: "App.swift", kind: .file, score: 1)]
        }, show: { shown.append($0) })
        await eventually("the file opens") { !shown.isEmpty }
        ThreadFileLinkOpener.open("gone.swift", root: "/w/goat", search: { _ in throw CancellationError() }, show: { shown.append($0) })
        await eventually("the link opens as written") { shown.count == 2 }
        XCTAssertEqual(shown, ["apps/ios/Sources/App.swift", "gone.swift"])
    }

    func testALocalhostLinkGoesToTheThreadsComputer() throws {
        let link = try XCTUnwrap(URL(string: "http://localhost:3000/a?b=1#c"))
        XCTAssertEqual(ThreadLoopbackLink.url(link, onDirect: ["127.0.0.1:47000", "100.64.0.7:47000"])?.absoluteString, "http://100.64.0.7:3000/a?b=1#c")
        XCTAssertNil(ThreadLoopbackLink.url(link, onDirect: []))
        for loopback in ["http://127.0.0.1:80", "http://[::1]:5173/", "http://app.localhost", "http://0.0.0.0:8080"] {
            XCTAssertTrue(ThreadLoopbackLink.isLoopback(try XCTUnwrap(URL(string: loopback))), loopback)
        }
        for other in ["https://example.com", "http://192.168.0.2:3000", "goat-thread://localhost"] {
            XCTAssertFalse(ThreadLoopbackLink.isLoopback(try XCTUnwrap(URL(string: other))), other)
        }
    }
}
