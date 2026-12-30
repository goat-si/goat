import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// The thread list, Inbox, the branch picker and prompt links, on the live client with a fake socket.
extension Build26NewTaskListInboxTests {
    private typealias F = ThreadListFixtures

    // MARK: - TH-19, TH-20: Stop and Fork in a row's menu

    private func row(_ thread: ThreadSummary, _ life: ThreadListLifecycle = ThreadListLifecycle()) -> ThreadListRowModel {
        ThreadListRowModel(thread: thread, lifecycle: life, variant: .card, snoozed: false, pinned: false, canMoveUp: false, canMoveDown: false)
    }

    private func thread(_ id: String, parent: String? = nil, runState: ThreadRunState = .idle) -> ThreadSummary {
        ThreadSummary(
            id: "\(Self.env)::\(id)", title: id, projectName: "goat", machineName: "Studio", previewText: "", runState: runState, unreadCount: 0,
            isPinned: false, isArchived: false, machineID: Self.env, projectID: "proj-1", updatedAt: ThreadListFixtures.now, parentThreadID: parent
        )
    }

    private func menu(_ thread: ThreadSummary, client: any GoatCoreClientProtocol) -> [ThreadRowMenuEntry] {
        let vm = F.viewModel()
        var life = ThreadListLifecycle()
        life.canOperate = true
        let context = vm.rowActionContext(for: row(thread, life), destinations: ThreadsTabDestinations(openMachines: {}), client: client)
        return ThreadRowActionResolver.menu(context)
    }

    private func flat(_ entries: [ThreadRowMenuEntry]) -> [ThreadRowMenuEntry] { entries.flatMap { [$0] + flat($0.children) } }

    func testARunningChildCanBeStoppedFromItsRow() {
        let (client, _, _) = makeClient()
        XCTAssertTrue(flat(menu(thread("child", parent: "p", runState: .running), client: client)).contains { $0.action == .stop })
        XCTAssertFalse(flat(menu(thread("child", parent: "p"), client: client)).contains { $0.action == .stop }, "nothing runs")
        XCTAssertFalse(flat(menu(thread("top", runState: .running), client: client)).contains { $0.action == .stop }, "a main thread is stopped inside")
    }

    func testAThreadCanBeForkedFromItsRow() async throws {
        let (client, bridge, _) = makeClient()
        let source = thread("source")
        let fork = flat(menu(source, client: client)).filter { $0.title.hasPrefix("Fork thread") }
        XCTAssertEqual(fork.map(\.title), ["Fork thread", "Fork thread", "Fork thread in new worktree"])
        guard fork.count == 3, let here = fork[1].action, let apart = fork[2].action else { return }
        var opened: [GoatRoute] = []
        let destinations = ThreadsTabDestinations(openMachines: {}, canOpenRoute: { _ in true }, openRoute: { opened.append($0) })
        let vm = F.viewModel()
        for action in [here, apart] {
            await vm.perform(action, on: row(source), client: client, destinations: destinations, refresh: {})
        }
        let calls = bridge.recordedRPCs.filter { $0.method == "fork_thread" }.compactMap { LiveGoatCoreClientProjections.parseJSONObject($0.paramsJSON) }
        XCTAssertEqual(calls.map { $0["threadId"] as? String }, ["source", "source"])
        XCTAssertEqual(calls.map { $0["worktree"] != nil }, [false, true])
        XCTAssertEqual(opened.count, 2, "the fork opens")
        XCTAssertNil(vm.alert)
    }

    // MARK: - RP-13: a computer or app that is too old

    private func hello(_ version: Int, minimum: Int) -> [String: Any] {
        ["type": "phone_hello", "label": "Studio", "hello": ["protocolVersion": version, "minProtocolVersion": minimum, "capabilities": [String]()]]
    }

    func testAProtocolMismatchSaysWhichSideToUpdate() {
        let (client, _, _) = makeClient()
        let facts = client.frames.threadList.facts
        emit(hello(1, minimum: 1), to: client)
        XCTAssertNil(facts.protocolMismatch(environmentID: Self.env))
        emit(hello(3, minimum: 2), to: client)
        XCTAssertEqual(facts.protocolMismatch(environmentID: Self.env), .updateApp)
        emit(hello(0, minimum: 0), to: client)
        XCTAssertEqual(facts.protocolMismatch(environmentID: Self.env), .updateComputer)
        emit(["type": "phone_hello", "label": "Studio"], to: client)
        XCTAssertNil(facts.protocolMismatch(environmentID: Self.env), "a host that names no range says nothing about it")
    }

    // MARK: - D1-NEW-21: Inbox before the first answer

    func testInboxWaitsForTheFirstListOfEveryConnectedComputer() {
        let (client, _, _) = makeClient()
        XCTAssertTrue(client.isAwaitingFirstInbox(), "a connected computer has not sent its inbox")
        emit(["type": "inbox", "subId": "i", "items": [], "part": ["snapshotId": "s", "index": 0, "last": false]], to: client)
        XCTAssertTrue(client.isAwaitingFirstInbox(), "half a list is no answer")
        emit(["type": "inbox", "subId": "i", "items": [], "part": ["snapshotId": "s", "index": 1, "last": true]], to: client)
        XCTAssertFalse(client.isAwaitingFirstInbox())
        emit(["type": "phone_hello", "label": "Studio"], to: client)
        XCTAssertFalse(client.isAwaitingFirstInbox(), "a reconnect keeps what was known")
    }

    func testInboxDoesNotWaitForAComputerThatIsAway() {
        let (client, _, _) = makeClient()
        client.lock.withLock {
            client.socketGenerationByEnv[Self.env] = 1
            client.socketIDByEnv[Self.env] = nil
            client.connectionStatusByEnv[Self.env] = .offline
        }
        XCTAssertFalse(client.isAwaitingFirstInbox())
    }

    func testInboxDoesNotWaitAgainEachTimeAComputerThatIsAwayIsRedialed() {
        let (client, _, _) = makeClient()
        client.lock.withLock {
            client.socketGenerationByEnv[Self.env] = 1
            client.socketIDByEnv[Self.env] = nil
            client.connectionStatusByEnv[Self.env] = .connecting
        }
        XCTAssertTrue(client.isAwaitingFirstInbox(), "the first dial of a launch")
        client.lock.withLock { client.socketGenerationByEnv[Self.env] = 2 }
        XCTAssertFalse(client.isAwaitingFirstInbox())
    }

    // MARK: - TH-18: dismissing an optional question

    /// An inbox item as the host builds it (goat2-host-core bot/decisions.rs, goat2-contracts DecisionPending).
    private func request(_ kind: String, _ extra: [String: Any] = [:]) -> [String: Any] {
        let pending: [String: Any] = [
            "threadId": "thr-1", "requestId": "req-1",
            "questions": [["id": "q1", "header": "Color", "question": "Which color?", "options": [["label": "Red"], ["label": "Blue"]]]],
        ]
        return ["type": "inbox", "subId": "i", "items": [[
            "id": "pending:thr-1:req-1", "kind": kind, "status": "open", "source": "pending_request", "counted": true, "title": "Which color?", "context": "",
            "from": ["threadId": "thr-1", "threadTitle": "Paint"], "createdAt": "2026-12-23T01:00:00Z", "updatedAt": "2026-12-23T01:00:00Z",
            "dock": ["threadId": "thr-1", "requestId": "req-1"], "pending": pending.merging(extra) { $1 },
        ]]]
    }

    func testAQuestionCanBeDismissedAndAResendHoldCannot() async throws {
        let (client, bridge, _) = makeClient()
        emit(request("resend"), to: client)
        let item = try XCTUnwrap(client.frames.liveInboxItems().first)
        XCTAssertTrue(item.canOperate)
        XCTAssertFalse(client.canDismissQuestion(itemID: item.id), "the host refuses cancel for it")
        emit(request("question", ["dismissible": false]), to: client)
        XCTAssertFalse(client.canDismissQuestion(itemID: item.id), "a host that says no is followed")
        emit(request("question"), to: client)
        XCTAssertTrue(client.canDismissQuestion(itemID: item.id))
        try await client.dismissDecisionQuestion(decisionID: item.id)
        let sent = bridge.recordedRPCs.last { $0.method == "resolve_request" }.flatMap { LiveGoatCoreClientProjections.parseJSONObject($0.paramsJSON) }
        XCTAssertEqual(sent?["outcome"] as? String, "cancel")
        XCTAssertNil(sent?["answers"])
    }

    // MARK: - NQ-10: a new branch from the picker

    func testABranchThatDoesNotExistCanBeCreatedAndIsPicked() async throws {
        let (client, bridge, _) = makeClient()
        deliverProject(to: client)
        let draft = await openDraft(client)
        let picker = NewTaskBranchListModel(flow: draft.flow, draftId: "draft", debounceScheduler: { _, work in work() })
        await picker.loadInitial()
        XCTAssertNil(picker.creatableBranchName, "nothing typed")
        picker.updateQuery("main")
        await picker.waitForCurrentLoad()
        XCTAssertNil(picker.creatableBranchName, "main exists")
        picker.updateQuery("fix login")
        await picker.waitForCurrentLoad()
        XCTAssertEqual(picker.creatableBranchName, "fix-login")
        let created = await picker.createBranch()
        XCTAssertTrue(created)
        let call = bridge.recordedRPCs.last { $0.method == "git_create_branch" }.flatMap { LiveGoatCoreClientProjections.parseJSONObject($0.paramsJSON) }
        XCTAssertEqual(call?["branch"] as? String, "fix-login")
        XCTAssertEqual(call?["cwd"] as? String, "/w/goat")
        XCTAssertEqual(call?["checkout"] as? Bool, true)
        XCTAssertEqual(call?["cwdOnlyIntent"] as? String, "local_draft")
        XCTAssertEqual(draft.workspace.branch?.name, "fix-login")
        XCTAssertEqual(draft.workspace.branch?.current, true)
        draft.toggleWorkspaceMode()
        XCTAssertEqual(draft.workspace.mode, .worktree)
        XCTAssertNil(picker.creatableBranchName, "a new worktree starts from a branch that exists, as on Web")
    }

    // MARK: - CT-36: thread links in a linked prompt

    func testAThreadInALinkedPromptBecomesAMention() async throws {
        let (client, bridge, _) = makeClient()
        deliverProject(to: client)
        emit(["type": "cards_changed", "cards": [["id": "thr_wave", "kind": "user", "title": "Wave", "status": "idle", "updatedAt": "2026-12-20T10:00:00Z", "appliedSeq": 1, "cardSeq": 1]]], to: client)
        let draft = await openDraft(client)
        let code = String(repeating: "\u{60}", count: 1) + "[Thread: Code](thread:thr_code)" + String(repeating: "\u{60}", count: 1)
        let prompt = "See [Thread: Wave](thread:thr_wave), [Thread: Here](thread:\(Self.env):thr_wave) and [Thread: Far](thread:unknown-host:thr_far) \(code)"
        draft.flow.fill(draftId: "draft", environmentId: Self.env, request: NewTaskLinkedDraftRequest(prompt: LinkedPrompt(text: prompt, hiddenCharacters: 0)))
        draft.syncFromStore()
        XCTAssertTrue(draft.composerText.hasPrefix("See @Wave, @Here"), draft.composerText)
        XCTAssertTrue(draft.text.contains("(thread:unknown-host:thr_far)"), "a thread the phone cannot place is not renamed to a local one")
        XCTAssertTrue(draft.text.contains(code), "code stays as written")
        draft.configuration = ComposerConfiguration(modelID: "default")
        _ = await draft.send()
        let records = try XCTUnwrap(starts(bridge).first?.params["contextRecords"] as? [[String: Any]])
        let named = records.map { [$0["threadId"] as? String, ($0["machine"] as? [String: Any])?["nodeId"] as? String] }
        XCTAssertEqual(named, [["thr_wave", nil], ["thr_far", "unknown-host"]], "the agent gets each thread to read, and the computer of the far one")
    }

    func testALinkedModelKeepsItsAccount() async throws {
        let (client, _, _) = makeClient()
        deliverProject(to: client)
        deliverProviders([provider("claude-home"), provider("claude-work")], to: client)
        let draft = await openDraft(client)
        draft.flow.fill(draftId: "draft", environmentId: Self.env, request: NewTaskLinkedDraftRequest(provider: "claude-work", model: "opus"))
        XCTAssertEqual(draft.flow.store.record("draft")?.configuration?.configuration.providerInstanceID, "claude-work")
    }

    // MARK: - CT-32: dictation after an emoji

    func testDictationGoesInAtTheCaretAfterAnEmoji() throws {
        let text = "👨‍👩‍👧 go now", caret = ("👨‍👩‍👧 go" as NSString).length
        let draft = NewTaskDictationCaret.snapshot(owner: "o", text: text, cursorUTF16: caret)
        guard case .commit(let next, let cursor) = VoiceTranscriptInserter.resolveCommit(captured: draft, current: draft, transcript: "home") else {
            return XCTFail("The words are put in")
        }
        XCTAssertEqual(next, "👨‍👩‍👧 go home now")
        XCTAssertEqual(NewTaskDictationCaret.utf16Offset(in: next, afterCharacters: cursor), ("👨‍👩‍👧 go home" as NSString).length)
    }
}
