import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 27: what the three lanes and Build 26 do together.
@MainActor
final class Build27IntegrationTests: XCTestCase {
    private let key = "sk-" + ["Ab3De5Gh", "7Jk9Mn2P", "q4Rs6Tu8"].joined()

    // MARK: - A sent key (#7100) and a message whose answer got lost

    /// The machine's copy proves that the message went out. The key went with it and must not go with the next message.
    func testAKeyLeavesTheComposerWhenOnlyTheMachinesCopyArrives() async throws {
        let held = try await HeldSendHost(), answer = held.answer, vm = held.vm
        addTeardownBlock { @MainActor in vm.secretStore.clear(vm.draftKey) }
        held.host.bridge.inner.rpcStructuredResponder = { [log = held.log] method, params in
            guard method == "send_input" else { return log.answer(method, params) }
            answer.wait()
            return (false, nil, "internal", "The answer got lost.")
        }
        let chip = vm.secretStore.add(name: "API_KEY", value: key, to: vm.draftKey)
        vm.draftText = "Deploy it"
        let sending = Task { await vm.sendDraft() }
        await eventually("the message left") { held.requestID != nil }
        held.echo("Deploy it \(chip.messageToken)")
        await held.refresh()
        answer.open()
        let sent = await sending.value
        XCTAssertTrue(sent, vm.sendErrorMessage ?? "")
        XCTAssertEqual(vm.composerSecretChips.map(\.name), [], "the next message would carry the key again")
        XCTAssertEqual(vm.secretStore.readySecrets(in: vm.draftKey, requestID: "later", kind: .value).map(\.name), ["API_KEY"])
    }

    /// A timeout keeps the message in the outbox instead of failing. The machine's copy still says that the key went out, and a
    /// request the agent opened since then is one the key is for.
    func testAKeyCountsAsSentWhenTheAnswerTimesOutAfterTheMachinesCopy() async throws {
        for refusal in ["RPC 'send_input' timed out after 10 s", "The answer got lost."] {
            let held = try await HeldSendHost(), answer = held.answer, vm = held.vm
            addTeardownBlock { @MainActor in vm.secretStore.clear(vm.draftKey) }
            held.host.bridge.inner.rpcStructuredResponder = { [log = held.log] method, params in
                guard method == "send_input" else { return log.answer(method, params) }
                answer.wait()
                return (false, nil, nil, refusal)
            }
            let chip = vm.secretStore.add(name: "API_KEY", value: key, to: vm.draftKey)
            vm.draftText = "Deploy it"
            let sending = Task { await vm.sendDraft() }
            await eventually("the message left") { held.requestID != nil }
            held.echo("Deploy it \(chip.messageToken)")
            held.log.append([[
                "v": 1, "seq": 51, "type": "request.opened", "at": "2026-12-22T02:00:01Z", "requestId": "new-key", "kind": "secret",
                "summary": "API key", "secret": ["kind": "value", "label": "API key", "reason": "To deploy"],
            ]])
            await held.refresh()
            XCTAssertEqual(vm.openSecretRequestIDs, ["new-key"], "the agent asks before the answer is lost")
            answer.open()
            let sent = await sending.value
            XCTAssertTrue(sent, refusal)
            XCTAssertNil(vm.sendErrorMessage, "the message is in the thread")
            XCTAssertEqual(vm.composerSecretChips.count, 0, refusal)
            XCTAssertEqual(vm.secretStore.readySecrets(in: vm.draftKey, requestID: "new-key", kind: .value).map(\.name), ["API_KEY"], refusal)
            vm.secretStore.clear(vm.draftKey)
        }
    }

    /// Nothing says that the machine has the message, so the key goes and the person is told, also when the outbox has its own words.
    func testAPersonIsToldThatAKeyWasRemovedFromAWaitingMessage() async throws {
        let held = try await HeldSendHost(), vm = held.vm
        addTeardownBlock { @MainActor in vm.secretStore.clear(vm.draftKey) }
        held.host.bridge.inner.rpcStructuredResponder = { [log = held.log] method, params in
            method == "send_input" ? (false, nil, nil, "RPC 'send_input' timed out after 10 s") : log.answer(method, params)
        }
        _ = vm.secretStore.add(name: "API_KEY", value: key, to: vm.draftKey)
        vm.draftText = "Deploy it"
        let sent = await vm.sendDraft()
        XCTAssertTrue(sent)
        XCTAssertEqual(vm.composerSecretChips.count, 0)
        XCTAssertTrue(vm.secretStore.readySecrets(in: vm.draftKey, requestID: "later", kind: .value).isEmpty)
        let note = vm.sendErrorMessage ?? ""
        XCTAssertTrue(note.contains("private key") || note.contains("비공개 키"), note)
    }

    // MARK: - A key in an Inbox answer (#7100) and the request on screen

    /// The warning is an alert over the card. While it is open the thread can go on to its next request, and "send" then finds no
    /// answer: what was typed went with the first request.
    func testAKeyAgreedToGoesOnlyToTheRequestThatWasOnScreen() async throws {
        typealias Host = Build27InboxHost
        let host = try await Host(), model = InboxViewModel()
        func question(_ seq: Int, _ id: String, _ text: String) -> [String: Any] {
            Host.opened(seq, id, "question", text, ["item": ["type": "user_input_request", "questions": [
                ["id": "name", "header": "Name", "question": text, "options": [["label": "main"]]],
            ]]])
        }
        func open(_ item: InboxDecisionItem) async -> (card: InboxDecisionItem, shown: String?) {
            await model.loadRequest(item, client: host.client)
            return (model.presented(item, client: host.client), model.access(for: item, client: host.client).requestID)
        }
        host.server.lines = [question(1, "q1", "Which token?")]
        let first = await open(try await host.list(Host.summary("question", "Which token?")))
        let scope = SecretAnswerText.scope(first.card.id, in: "inbox")
        addTeardownBlock { @MainActor in ComposerSecretState.shared.dismissWarning(scope) }
        model.customAnswers[InboxViewModel.draftKey(itemID: first.card.id, questionID: "name")] = key

        let held = await model.submitAnswers(item: first.card, routes: host.routes, shown: first.shown)
        XCTAssertFalse(held)
        XCTAssertEqual(host.answers().count, 0, "a key waits for the person")
        XCTAssertNotNil(ComposerSecretState.shared.warning(in: scope))

        host.server.lines = [question(1, "q1", "Which token?"), Host.resolved(2, "q1"), question(3, "q2", "Which name is public?")]
        let next = await open(try await host.list(Host.summary("question", "Which name is public?", at: "2026-12-23T08:05:00Z")))
        XCTAssertEqual(next.card.id, first.card.id, "the hub uses the id again")
        XCTAssertNotEqual(next.shown, first.shown)
        let typed = inboxAnswerPayload(for: next.card, selections: model.questionSelections, customAnswers: model.customAnswers)
        XCTAssertNil(typed, "the alert has no text to agree to")
        ComposerSecretState.shared.approve(typed.map(SecretAnswerText.joined) ?? "", in: scope)
        let sent = await model.submitAnswers(item: next.card, routes: host.routes, shown: next.shown)
        XCTAssertFalse(sent)
        XCTAssertEqual(host.answers().count, 0, "the key must not answer a question nobody was asked about")
    }

    func testAKeyAgreedToGoesOutWhenTheRequestIsStillThere() async throws {
        typealias Host = Build27InboxHost
        let host = try await Host(), model = InboxViewModel()
        host.server.lines = [Host.opened(1, "q1", "question", "Which token?", ["item": ["type": "user_input_request", "questions": [
            ["id": "name", "header": "Name", "question": "Which token?", "options": [["label": "main"]]],
        ]]])]
        let item = try await host.list(Host.summary("question", "Which token?"))
        await model.loadRequest(item, client: host.client)
        let card = model.presented(item, client: host.client), scope = SecretAnswerText.scope(card.id, in: "inbox")
        model.customAnswers[InboxViewModel.draftKey(itemID: card.id, questionID: "name")] = key
        let shown = model.access(for: item, client: host.client).requestID
        let held = await model.submitAnswers(item: card, routes: host.routes, shown: shown)
        XCTAssertFalse(held)
        ComposerSecretState.shared.approve(key, in: scope)
        let sent = await model.submitAnswers(item: card, routes: host.routes, shown: shown)
        XCTAssertTrue(sent, model.itemErrors[card.id] ?? "")
        XCTAssertEqual(host.answers().last?.params["requestId"] as? String, "q1")
    }

    // MARK: - A computer that is removed

    /// Two lanes added a line at the same place. Both have to run, and only for that computer.
    func testARemovedComputerLeavesNoFileTextAndNoLocalStart() async throws {
        let id = UUID().uuidString, gone = "gone-\(id)", kept = "kept-\(id)"
        let (client, _, _) = try await Build22GitWorktreesFilesTests.makeClient()
        let drafts = FileDraftStore.shared, journal = ThreadWorkLocallyJournal.shared
        func scope(_ computer: String) -> FilesScope { FilesScope(environmentId: computer, threadId: "thr", cwd: "/work") }
        for computer in [gone, kept] {
            let editor = FileEditModel(
                scope: scope(computer), path: "notes.txt", file: GoatEditableFile(contents: "one", version: "v1", textFormat: nil),
                client: client, drafts: drafts, draftKey: .init(scope: scope(computer), path: "notes.txt")
            )
            editor.draft = "mine"
            try journal.willSend(
                LocalThreadStart(paramsJSON: "{}", transportEnvironmentID: computer, ownerEnvironmentID: computer),
                for: GoatThreadRef(environmentId: computer, threadId: "thr")
            )
        }
        drafts.flush()
        addTeardownBlock { @MainActor in
            drafts.removeDrafts(environmentID: kept)
            try journal.discardStarts(environmentID: kept)
        }

        await client.discardOwnedData(ofRemovedMachine: gone)

        XCTAssertNil(drafts.editor(scope: scope(gone), path: "notes.txt", client: client), "neither in memory nor on disk")
        XCTAssertNil(try journal.unanswered(GoatThreadRef(environmentId: gone, threadId: "thr")))
        XCTAssertEqual(drafts.editor(scope: scope(kept), path: "notes.txt", client: client)?.draft, "mine")
        XCTAssertNotNil(try journal.unanswered(GoatThreadRef(environmentId: kept, threadId: "thr")))
    }

    // MARK: - Links the Rust parser refuses

    func testRustChecksANoteInAFolderAndAnUnreadableComputerNameWithoutWhatItRefuses() throws {
        func checked(_ text: String) throws -> String { GoatDeepLink.urlForCoreCheck(try XCTUnwrap(URL(string: text))).absoluteString }
        XCTAssertEqual(try checked("goat2://notes/env-1/folder%2Fdeep%2fnote.md"), "goat2://notes/env-1/folder-deep-note.md")
        XCTAssertEqual(try checked("goat2://threads/thr_1?machine=a%5Cb"), "goat2://threads/thr_1")
        XCTAssertEqual(try checked("goat2://threads/thr_1?machine=a%5Cb&message=m1"), "goat2://threads/thr_1?message=m1")
        for text in [
            "goat2://notes/env-1/..%2Fnote.md", "goat2://notes/env-1/a%2F%2Fb", "goat2://notes/env%2F1/note.md", "goat2://notes/env-1/note.md",
            "goat2://threads/thr_1?machine=node%3Ab", "goat2://threads/a%5Cb", "goat2://pair?machine=a%5Cb",
            "goat2://threads/env-1/thr_1?machine=a%0Ab", "goat2://threads/thr_1?machine=a%00",
        ] {
            XCTAssertEqual(try checked(text), text, "Rust sees the link as it came")
        }
    }

    // MARK: - One chip on six screens

    private func image(_ view: some View, width: CGFloat? = nil) throws -> CGImage {
        let renderer = ImageRenderer(content: view.frame(width: width).environment(\.goatPalette, .light)
            .environment(\.reviewForceMaterialFallback, true).environment(\.locale, Locale(identifier: "ko")))
        renderer.scale = 4
        return try XCTUnwrap(renderer.cgImage)
    }

    func testTheInboxChipIsAsTallAsTheChipsOfTheThreadsList() throws {
        for selected in [false, true] {
            let inbox = try image(InboxKindFilterChip(title: "승인", count: 2, isSelected: selected) {})
            let threads = try image(Button {} label: { WorkspaceChipLabel(label: "터미널 2", systemImage: "terminal", isSelected: selected) }
                .buttonStyle(WorkspaceChipStyle(isSelected: selected, isGlass: true)))
            for chip in [inbox, threads] {
                XCTAssertEqual(CGFloat(chip.height) / 4, 44, accuracy: 0.5)
                XCTAssertEqual(try Build27ChipTests.rows(chip) / 4, 34, accuracy: 0.6)
            }
        }
    }

    /// The goal line of one lane, and the terminal chip and the Stop of the live screens of another, name the same work.
    func testTheGoalStaysOneLineBesideTerminalsAndUse() async throws {
        let line = try XCTUnwrap(ThreadStatusLine.resolve(.init(
            goal: ThreadProviderGoalSnapshot(objective: "Ship it", status: "active", tokensUsed: 433_000, timeUsedSeconds: 2_160, checks: 2),
            isWorking: true, agents: .init(live: 2, total: 2), tasks: [.init(label: "pnpm --filter web test --watch --reporter verbose")], stop: .tasks
        ), locale: Locale(identifier: "ko")))
        let height = CGFloat(try image(ThreadStatusLineView(line: line, onOpen: {}, onStop: {}), width: 393).height) / 4
        XCTAssertEqual(height, ThreadStatusLineView.height + ThreadStatusLineView.bottomGap, accuracy: 0.5)
        XCTAssertNil(ThreadsFilterRow.terminalsBadge(0), "no terminal, no number")
        XCTAssertEqual(ThreadsFilterRow.terminalsBadge(1), 1)
    }

    func testEveryFilterStripUsesTheSameGlassChip() throws {
        let sources = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Sources/Features")
        for path in [
            "Threads/List/ThreadsFilterRow.swift", "Inbox/InboxTabView.swift", "PRs/PullRequestsListFiltersView.swift",
            "Threads/List/ThreadsTerminalsView.swift", "Artifacts/ArtifactsBrowserView.swift", "Issues/ForgeIssuesListView.swift",
        ] {
            let chips = try String(contentsOf: sources.appendingPathComponent(path), encoding: .utf8).components(separatedBy: .newlines)
                .filter { $0.contains("WorkspaceChipStyle(") || $0.contains(".workspaceChipMenu(") }
            XCTAssertFalse(chips.isEmpty, path)
            for chip in chips { XCTAssertTrue(chip.contains("isGlass: true"), "\(path): \(chip)") }
        }
    }

    // MARK: - The merged texts and the build

    func testNoTextOfAnyLaneIsLostAndEveryTextHasNineLanguages() throws {
        let texts = try Build27LiveStack.catalog()
        XCTAssertGreaterThanOrEqual(texts.count, 1_908, "1,740 of Build 26 and 41, 112 and 15 of the lanes")
        let languages: Set = ["en", "de", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh"]
        for (key, found) in texts { XCTAssertEqual(Set(found), languages, key) }
    }
}
