// discipline-allow: test-bloat-ratio Lost words and wrong-chat sends of the dock, whose production file is in navigation/.
import XCTest
@testable import GoatMobileiOSCore

/// Build 31: unsent words of a bot chat are still there after the chat was left, another tab was opened or the app restarted.
@MainActor
final class Build31BotDraftTests: XCTestCase {
    private var file: URL!
    private var store: ComposerDraftStore!

    override func setUp() async throws {
        file = FileManager.default.temporaryDirectory.appendingPathComponent("b31-drafts-\(UUID().uuidString)/drafts.json")
        store = ComposerDraftStore(fileURL: file, scheduler: { _, work in work() }, notificationCenter: NotificationCenter())
    }

    override func tearDown() async throws {
        try? FileManager.default.removeItem(at: file.deletingLastPathComponent())
    }

    private func bot(_ id: String, _ name: String) -> GoatBotFullBot {
        GoatBotFullBot(
            id: "env::\(id)", name: name, machineName: "Studio", machineID: "env", isConnected: true,
            chats: [GoatBotChat(id: "thr_\(id)", title: name), GoatBotChat(id: "thr_\(id)_2", title: "Second")], chatTabsSupported: true, isMain: id == "main"
        )
    }

    private var bots: [GoatBotFullBot] { [bot("main", "GOAT"), bot("ops", "Ops"), bot("night", "Ops Night"), bot("party", "🎉 Party")] }

    /// The model the route makes each time the chat is opened.
    private func open(_ service: ScriptedGoatBotService? = nil, bots: [GoatBotFullBot]? = nil, store: ComposerDraftStore? = nil) async -> GoatBotFullViewModel {
        let model = GoatBotFullViewModel(
            service: service ?? ScriptedGoatBotService(bots: bots ?? self.bots), clock: GoatBotFullFixtures.clock, now: { GoatBotFullFixtures.referenceDate }
        )
        model.draftStore = store ?? self.store
        await model.start()
        await GoatBotFullTestHarness.settle(model)
        return model
    }

    // MARK: Leaving and coming back

    func testUnsentWordsAreThereWhenTheChatIsOpenedAgain() async {
        var model: GoatBotFullViewModel? = await open()
        model?.composerText = "Half a thought"
        model = nil
        let again = await open()
        XCTAssertEqual(again.composerText, "Half a thought")
    }

    func testUnsentWordsSurviveARestart() async {
        let model = await open()
        model.composerText = "Half a thought"
        store.flush()
        let restarted = ComposerDraftStore(fileURL: file, scheduler: { _, work in work() }, notificationCenter: NotificationCenter())
        let again = await open(store: restarted)
        XCTAssertEqual(again.composerText, "Half a thought")
    }

    /// After a restart the chat can be on screen before the file was read.
    func testWordsReadLateFillAnEmptyBox() async throws {
        let model = await open()
        model.composerText = "Half a thought"
        store.flush()
        let again = await open(store: ComposerDraftStore(fileURL: file, notificationCenter: NotificationCenter()))
        // The notice of the store comes from its own queue.
        await wait { again.composerText == "Half a thought" }
        XCTAssertEqual(again.composerText, "Half a thought")
    }

    func testWordsReadLateLeaveTypedWordsAlone() async throws {
        let model = await open()
        model.composerText = "Something new"
        store.postDraftChange(for: try XCTUnwrap(model.draftKey), hydrated: true)
        model.draftWasRead(key: try XCTUnwrap(model.draftKey))
        await settleNotices()
        XCTAssertEqual(model.composerText, "Something new")
    }

    private func wait(until done: () -> Bool) async {
        let deadline = ContinuousClock.now.advanced(by: .seconds(10))
        while !done(), ContinuousClock.now < deadline { await Task.yield() }
    }

    private func settleNotices() async { for _ in 0..<20 { await Task.yield() } }

    // MARK: One chat open twice

    /// Bot, thread, another bot, thread, the first bot again: the chat is on the way back too, and must not offer sent words.
    func testWordsSentFromAnotherScreenOfTheChatAreGoneHere() async throws {
        let below = await open()
        below.composerText = "hello"
        let above = await open()
        XCTAssertEqual(above.composerText, "hello")
        above.sendWithComposerTriggers()
        await wait { below.composerText.isEmpty }
        XCTAssertEqual(below.composerText, "")
    }

    func testWordsTypedOnAnotherScreenOfTheChatShowHere() async throws {
        let below = await open()
        let above = await open()
        above.composerText = "newer"
        await wait { below.composerText == "newer" }
        XCTAssertEqual(below.composerText, "newer")
        below.composerText = "newer still"
        await wait { above.composerText == "newer still" }
        XCTAssertEqual(above.composerText, "newer still")
        await settleNotices()
        XCTAssertEqual(below.composerText, "newer still")
    }

    /// The box here shows a queued message, which the other screen knows nothing about.
    func testAQueuedEditIsNotReplacedFromAnotherScreen() async throws {
        let below = await editing()
        let above = await open()
        above.composerText = "newer"
        await settleNotices()
        XCTAssertEqual(below.composerText, "Queued, changed")
        below.cancelQueuedEdit()
        XCTAssertEqual(below.composerText, "newer")
    }

    func testEveryChatKeepsItsOwnWords() async {
        let model = await open()
        model.composerText = "for the first chat"
        model.selectChat("thr_main_2")
        XCTAssertEqual(model.composerText, "")
        model.composerText = "for the second chat"
        model.open(botID: "env::ops")
        XCTAssertEqual(model.composerText, "")
        model.open(botID: "env::main")
        XCTAssertEqual(model.composerText, "for the first chat")
        model.selectChat("thr_main_2")
        XCTAssertEqual(model.composerText, "for the second chat")
    }

    func testTheSameChatOpenedAsAThreadHasItsOwnDraft() async throws {
        let model = await open()
        XCTAssertNotEqual(model.draftKey, ComposerDraftStore.key(environmentID: "env", threadID: "thr_main"))
        model.composerText = "Half a thought"
        store.removeDrafts(environmentID: "env")
        XCTAssertNil(store.draft(for: try XCTUnwrap(model.draftKey)), "a removed computer takes its drafts along")
    }

    func testAKeyIsNotWrittenToTheFile() async throws {
        let key = "sk-" + ["Ab3De5Gh", "7Jk9Mn2P", "q4Rs6Tu8"].joined()
        let model = await open()
        model.composerText = "Use \(key)"
        store.flush()
        XCTAssertFalse(try String(contentsOf: file, encoding: .utf8).contains(key))
        XCTAssertEqual(model.composerText, "Use \(key)", "the box still has it")
    }

    // MARK: Sending

    func testSendingTakesTheWordsAway() async throws {
        let model = await open()
        model.composerText = "Done now"
        model.sendWithComposerTriggers()
        XCTAssertEqual(model.composerText, "")
        XCTAssertNil(store.draft(for: try XCTUnwrap(model.draftKey)))
        let again = await open()
        XCTAssertEqual(again.composerText, "")
    }

    /// A photo that is too slow keeps Send off, and the words stay.
    func testAMessageThatCannotGoYetKeepsItsWords() async throws {
        let model = await open()
        model.composerText = "With a photo"
        model.attachmentsBeingFitted = 1
        model.sendWithComposerTriggers()
        XCTAssertEqual(store.draft(for: try XCTUnwrap(model.draftKey))?.text, "With a photo")
    }

    // MARK: Words from the dock

    private let dockSuite = "dock-\(UUID().uuidString)"

    private func dock(_ text: String, pressed: ContinuousClock.Instant = .now) throws -> WorkspaceDockDraft {
        let defaults = try XCTUnwrap(UserDefaults(suiteName: dockSuite))
        addTeardownBlock { [dockSuite] in defaults.removePersistentDomain(forName: dockSuite) }
        let dock = WorkspaceDockDraft(defaults: defaults)
        dock[.bots] = text
        dock.hand(.bots, sends: true, at: pressed)
        return dock
    }

    /// The screen while its first chat still loads, with the words of the dock on their way.
    private func opening(_ dock: WorkspaceDockDraft) async -> (GoatBotFullViewModel, ScriptedGoatBotService, Task<Void, Never>) {
        let service = ScriptedGoatBotService(bots: bots)
        for chat in ["thr_main", "thr_main_2"] { await service.setChat(GoatBotChatSnapshot(botID: "env::main", chatID: chat, rows: [])) }
        await service.hold("loadChat:thr_main")
        let model = GoatBotFullViewModel(service: service)
        model.draftStore = store
        let taking = Task { await model.takeDockMessage(from: dock) }
        await model.start()
        await service.arrived("loadChat")
        return (model, service, taking)
    }

    func testDockWordsGoOnceToTheChatThatOpened() async throws {
        let dock = try dock("ship it")
        let (model, service, taking) = await opening(dock)
        await service.release("loadChat:thr_main")
        await taking.value
        await service.arrived("send")
        let sent = await service.sent.map(\.text)
        XCTAssertEqual(sent, ["ship it"])
        XCTAssertEqual([model.chatID, model.composerText, dock[.bots]], ["thr_main", "", ""])
    }

    func testDockWordsNeverGoToAChatPickedMeanwhile() async throws {
        let dock = try dock("ship it")
        let (model, service, taking) = await opening(dock)
        model.pickChat("thr_main_2")
        await model.loadTask?.value
        await taking.value
        await service.release("loadChat:thr_main")
        let sends = await service.count("send")
        XCTAssertEqual(sends, 0)
        XCTAssertEqual([model.composerText, dock[.bots]], ["", "ship it"])
    }

    /// The limit counts from Send, also while the chat loads.
    func testDockWordsThatCameTooLateWaitInTheComposer() async throws {
        let dock = try dock("ship it", pressed: .now - WorkspaceDockDraft.sendLimit)
        let (model, service, taking) = await opening(dock)
        await service.release("loadChat:thr_main")
        await taking.value
        let sends = await service.count("send")
        XCTAssertEqual(sends, 0)
        XCTAssertEqual([model.composerText, dock[.bots]], ["ship it", ""])
    }

    func testDockWordsStayWithoutAChatThatKeepsThem() async throws {
        let failing = ScriptedGoatBotService(bots: bots)
        await failing.setError("listBots", GoatBotServiceError.failed("offline"))
        for service in [ScriptedGoatBotService(bots: []), failing] {
            let dock = try dock("ship it")
            let model = await open(service)
            XCTAssertTrue(model.isChatSettled)
            let taking = Task { await model.takeDockMessage(from: dock) }
            await settleNotices()
            taking.cancel()
            await taking.value
            dock.keep()
            XCTAssertEqual(WorkspaceDockDraft(defaults: try XCTUnwrap(UserDefaults(suiteName: dockSuite)))[.bots], "ship it")
        }
        // Back in the list, the person sends again once the computer answers.
        await failing.setError("listBots", nil)
        await failing.setChat(GoatBotChatSnapshot(botID: "env::main", chatID: "thr_main", rows: []))
        let model = await open(failing)
        await model.takeDockMessage(from: try dock("ship it"))
        await failing.arrived("send")
        let sent = await failing.sent.map(\.text)
        XCTAssertEqual(sent, ["ship it"])
    }

    /// While a queued message is edited the box is not a draft, so nothing there would keep the words.
    func testDockWordsWaitForTheEndOfAnEdit() async throws {
        let dock = try dock("ship it")
        let model = await editing()
        let taking = Task { await model.takeDockMessage(from: dock) }
        await settleNotices()
        XCTAssertEqual([model.composerText, dock[.bots]], ["Queued, changed", "ship it"])
        model.cancelQueuedEdit()
        await taking.value
        XCTAssertTrue(model.composerText.hasSuffix("ship it"))
        XCTAssertEqual(store.draft(for: try XCTUnwrap(model.draftKey))?.text, model.composerText)
    }

    func testDockWordsNeverGoToAnotherBot() async throws {
        let dock = try dock("ship it")
        for (bot, computer) in [("ops", nil), (nil, "other")] as [(String?, String?)] {
            let peer = await open()
            (peer.requestedBotID, peer.requestedMachineID) = (bot, computer)
            await peer.takeDockMessage(from: dock)
            XCTAssertEqual([peer.composerText, dock[.bots]], ["", "ship it"])
        }
        // A recipient without words is not an empty box either.
        let model = await open()
        try pick("Ops", in: model)
        model.composerText = ""
        await model.takeDockMessage(from: dock)
        XCTAssertEqual([model.composerText, model.addressedBotTarget?.name], ["ship it", "Ops"])
    }

    // MARK: A draft for another bot

    private func pick(_ name: String, in model: GoatBotFullViewModel) throws {
        model.composerText = "@"
        model.pickSuggestion(try XCTUnwrap(model.composerSuggestions.first { $0.kind == .bot && $0.bot?.name == name }, name))
        XCTAssertEqual(model.addressedBotTarget?.name, name)
    }

    /// "Night build failed" to Ops must not become "build failed" to Ops Night, and a name that starts with a symbol still counts.
    func testADraftForAnotherBotStillGoesThere() async throws {
        for (name, id) in [("Ops", "ops"), ("🎉 Party", "party")] {
            let model = await open()
            try pick(name, in: model)
            model.composerText = "Night build failed"
            let again = await open()
            XCTAssertNil(again.addressedBotTarget)
            XCTAssertTrue(again.composerText.hasSuffix("Night build failed"), again.composerText)
            let read = readTypedBotAddress(
                text: again.composerText, bots: again.resolvedTriggerSources.bots, currentBotID: "env::main", machines: again.resolvedTriggerSources.machines
            )
            guard case .bot(let target, let words) = read else { return XCTFail("\(name): \(read)") }
            XCTAssertEqual(HostScopedThreadID.rawThreadID(from: target.botID), id)
            XCTAssertEqual(words, "Night build failed")
        }
    }

    func testADraftForABotThatIsGoneIsRefused() async throws {
        let model = await open()
        try pick("Ops", in: model)
        model.composerText = "Night build failed"
        let service = ScriptedGoatBotService(bots: [bot("main", "GOAT"), bot("party", "🎉 Party")])
        let again = await open(service)
        let before = again.composerText
        again.sendWithComposerTriggers()
        XCTAssertNotNil(again.unknownBotHandle)
        XCTAssertEqual(again.composerText, before)
        let sent = await service.sent
        XCTAssertTrue(sent.isEmpty)
    }

    func testAnAddressedMessageLeavesNoDraft() async throws {
        let model = await open()
        try pick("Ops", in: model)
        model.composerText = "Deploy"
        XCTAssertNotNil(store.draft(for: try XCTUnwrap(model.draftKey)))
        model.sendWithComposerTriggers()
        XCTAssertEqual(model.composerText, "")
        XCTAssertNil(store.draft(for: try XCTUnwrap(model.draftKey)))
    }

    func testADraftForTheOnlyOtherBotIsRefusedWhenThatBotIsGone() async throws {
        let model = await open()
        try pick("Ops", in: model)
        model.composerText = "Night build failed"
        let service = ScriptedGoatBotService(bots: [bot("main", "GOAT")])
        let again = await open(service)
        let before = again.composerText
        again.sendWithComposerTriggers()
        XCTAssertEqual(again.unknownBotHandle, "@Ops")
        XCTAssertEqual(again.composerText, before)
        let sent = await service.sent
        XCTAssertTrue(sent.isEmpty)
    }

    // MARK: A queued message being changed

    private func editing() async -> GoatBotFullViewModel {
        let model = await open()
        model.composerText = "My draft"
        let row = GoatBotChatRow(id: "in-1", kind: .user, text: "Queued", createdAt: Date(timeIntervalSince1970: 0), delivery: .queued)
        model.replaceRows([row])
        model.beginQueuedEdit(row)
        model.composerText = "Queued, changed"
        return model
    }

    func testLeavingAnEditBringsTheDraftBack() async throws {
        let model = await editing()
        XCTAssertEqual(store.draft(for: try XCTUnwrap(model.draftKey))?.text, "My draft", "the edit is not a draft")
        let again = await open()
        XCTAssertEqual(again.composerText, "My draft", "also when the chat is left in the middle of it")
        model.cancelQueuedEdit()
        XCTAssertEqual(model.composerText, "My draft")
        XCTAssertEqual(store.draft(for: try XCTUnwrap(model.draftKey))?.text, "My draft")
    }

    func testWordsOfAnEditThatCameTooLateJoinTheDraft() async throws {
        let model = await editing()
        model.replaceRows([])
        await model.submitQueuedEdit()
        XCTAssertNil(model.queuedEdit)
        XCTAssertEqual(model.composerText, "My draft\n\nQueued, changed")
        XCTAssertEqual(store.draft(for: try XCTUnwrap(model.draftKey))?.text, "My draft\n\nQueued, changed")
    }

    /// The draft is for Ops, the edited message was for this bot.
    func testWordsOfAnEditDoNotGoToTheBotTheDraftIsFor() async throws {
        let model = await open()
        try pick("Ops", in: model)
        model.composerText = "My draft"
        let row = GoatBotChatRow(id: "in-1", kind: .user, text: "Queued", createdAt: Date(timeIntervalSince1970: 0), delivery: .queued)
        model.beginQueuedEdit(row)
        model.composerText = "Queued, changed"
        await model.submitQueuedEdit()
        XCTAssertTrue(model.composerText.hasPrefix("Queued, changed\n\n"), model.composerText)
        XCTAssertTrue(model.composerText.hasSuffix("My draft"), model.composerText)
        let read = readTypedBotAddress(
            text: model.composerText, bots: model.resolvedTriggerSources.bots, currentBotID: "env::main", machines: model.resolvedTriggerSources.machines
        )
        XCTAssertEqual(read, .none)
    }

    /// Edit on a failed message would mix two messages in one box.
    func testAFailedMessageIsNotEditedDuringAnotherEdit() async throws {
        let model = await editing()
        let failed = GoatBotChatRow(id: "local-1", kind: .user, text: "Failed", createdAt: Date(timeIntervalSince1970: 1), delivery: .failed(rejection: nil, reason: nil))
        model.replaceRows(model.rows + [failed])
        XCTAssertFalse(model.canEdit(rowID: "local-1"))
        model.edit(rowID: "local-1")
        XCTAssertEqual(model.composerText, "Queued, changed")
        XCTAssertTrue(model.rows.contains { $0.id == "local-1" })
        model.cancelQueuedEdit()
        XCTAssertTrue(model.canEdit(rowID: "local-1"))
    }
}
