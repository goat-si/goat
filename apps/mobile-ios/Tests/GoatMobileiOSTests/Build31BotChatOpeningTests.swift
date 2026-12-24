import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 31: what happens around a bot's chat that opens in place of its thread. Computers named another way, sheets, Back, the chat
/// tab that was asked for, unsent text, and a cold start.
@MainActor
final class Build31BotChatOpeningTests: XCTestCase {
    private typealias Base = Build31BotThreadRoutingTests
    private static let plain = Base.page("thr_plain")
    private static let sheet = GoatRoute.gitOverview(GoatThreadRef(environmentId: Base.studio, threadId: "thr_plain"))

    private func ref(_ thread: String, on machine: String = "") -> GoatThreadRef { GoatThreadRef(environmentId: machine, threadId: thread) }

    private func workspace(_ snapshot: WorkspaceSnapshot = Base.snapshot(), columns: Bool = false) -> WorkspaceViewModel {
        let workspace = Base.workspace(snapshot, columns: columns)
        workspace.navigator.registry.register(.gitOverview) { _ in Text("Git") }
        return workspace
    }

    // MARK: - Computers named another way

    /// The "Sent to GOAT" card names the computer by its Pen node, and the phone knows it by another ID.
    func testANodeNamesThePairedComputer() {
        var resolver = BotThreadResolver(bots: Base.snapshot().bots, threads: [], machines: Base.snapshot().machines)
        XCTAssertEqual(resolver.resolve(ref("goat2-remote:node-1:thr_goat", on: Base.laptop)), .thread, "an unknown computer is never taken for another one")
        resolver.pairedID = { $0 == "node-1" ? Base.studio : $0 }
        let chat = BotConversation(botID: "bot-main", machineID: Base.studio, threadID: Base.session)
        XCTAssertEqual(resolver.resolve(ref("goat2-remote:node-1:thr_goat", on: Base.laptop)), .bot(chat))
        XCTAssertEqual(resolver.resolve(ref(Base.scoped(Base.session, on: "node-1"), on: "node-1")), .bot(chat))
        XCTAssertEqual(resolver.resolve(ref("goat2-remote:node-1:thr_worker", on: Base.laptop)), .thread)
    }

    /// The whole way of the owner's tap: the card finds no listed bot, and its thread ID goes through the feed's own opener.
    func testTheCardOfAMessageToTheBotOpensItsChat() throws {
        let workspace = workspace()
        workspace.navigator.path = [Self.plain]
        let card = ThreadFeedTurnThreadCard(
            threadID: Base.session, childKind: .subthread, via: .send, nodeID: "node-1",
            sent: CrossThreadSend(targetBotID: "bot-main", targetBotName: "GOAT", targetIsBot: true, messagePreview: "Go")
        )
        let context = TurnThreadCardsContext(threadID: Base.scoped("thr_plain"), environmentID: Base.studio, machineNodeID: "node-1", machineName: "Studio")
        guard case .thread(let id) = TurnThreadCardDestination(card: card, listed: nil, context: context) else { return XCTFail("not a thread") }
        try XCTUnwrap(ThreadFeedNavigation.openThread(
            caller: nil, navigator: workspace.navigator, environmentID: Base.studio, currentThreadID: Base.scoped("thr_plain"),
            resolveLinkedThread: { workspace.resolveLinkedThread(threadID: $0, currentEnvironmentID: $1, currentThreadID: $2) }
        ))(id)
        XCTAssertEqual(workspace.navigator.path, [Self.plain, Base.goatChat])
    }

    func testAHubsBotOfAnotherComputerKeepsItsHub() {
        var relayed = Base.bot(on: "hub", session: nil)
        relayed.chatThreadIDs = ["goat2-remote:node-9:thr_far"]
        let resolver = BotThreadResolver(bots: [relayed], threads: [], machines: [Base.machine("hub", name: "Hub")])
        XCTAssertEqual(
            resolver.resolve(ref("goat2-remote:node-9:thr_far", on: "hub")), .bot(BotConversation(botID: "bot-main", machineID: "hub", threadID: "thr_far"))
        )
    }

    func testTwoComputersWithOneNameAreNotGuessed() {
        let twins = [Base.machine(Base.studio, name: "Mac"), Base.machine(Base.laptop, name: "Mac")]
        XCTAssertEqual(BotThreadResolver(bots: [Base.bot()], threads: [], machines: twins).resolve(ref(Base.session, on: "Mac")), .thread)
        XCTAssertNotEqual(BotThreadResolver(bots: [Base.bot()], threads: [], machines: [twins[0]]).resolve(ref(Base.session, on: "Mac")), .thread)
    }

    func testALinkToAnotherComputersBotFindsItOrAsks() {
        let far = workspace(Base.snapshot(bots: [Base.bot(session: "thr_other"), Base.bot(on: Base.laptop)], threads: [Base.thread("thr_plain")]))
        far.navigator.path = [Self.plain]
        XCTAssertTrue(far.openLinkedThread(threadID: Base.session, currentEnvironmentID: Base.studio))
        XCTAssertEqual(far.navigator.path.last, .goatBot(botId: "bot-main", rosterEnvironmentId: Base.laptop))
        let both = [Base.bot(), Base.bot(on: Base.laptop)]
        XCTAssertEqual(
            WorkspaceViewModel.resolveLinkedThread(threadID: Base.session, currentEnvironmentID: "env-third", threads: [], machines: [], bots: both), .ambiguous
        )
    }

    /// A card says which bot it belongs to, so a bot that is gone does not open another one.
    func testACardNamesItsBot() {
        func resolve(_ botID: String?, _ bots: [BotRosterItem]) -> BotThreadResolution {
            let card = ThreadSummary(
                id: Base.scoped("thr_old"), title: "", projectName: "", machineName: "", previewText: "", runState: .idle, unreadCount: 0,
                isPinned: false, machineID: Base.studio, botSession: true, botID: botID
            )
            return BotThreadResolver(bots: bots, threads: [card], machines: []).resolve(ref("thr_old", on: Base.studio))
        }
        let ops = Base.bot("bot-ops", session: "thr_ops", isMain: false)
        func closed(_ bot: String) -> BotThreadResolution {
            .bot(BotConversation(botID: bot, machineID: Base.studio, threadID: "thr_old", isOpenChat: false))
        }
        XCTAssertEqual(resolve("bot-ops", [Base.bot(), ops]), closed("bot-ops"))
        XCTAssertEqual(resolve("goat", [Base.bot(), ops]), closed("bot-main"))
        XCTAssertEqual(resolve("bot-archived", [Base.bot()]), .thread)
        XCTAssertEqual(resolve(nil, [Base.bot(), ops]), .thread, "with several bots nobody knows which one")
    }

    func testOnlyABotsOwnCardCarriesItsBot() {
        XCTAssertEqual(LiveGoatCoreClientProjections.extractShellCardLineage(from: ["kind": "bot", "botId": "bot-main"]).botID, "bot-main")
        XCTAssertNil(LiveGoatCoreClientProjections.extractShellCardLineage(from: ["kind": "worker", "botId": "bot-main"]).botID)
    }

    // MARK: - The chat already on screen

    func testAChatWithoutAComputerIsNotTakenForAnotherComputers() {
        let workspace = workspace(Base.snapshot(bots: [Base.bot(), Base.bot(on: Base.laptop, session: "thr_far")]))
        workspace.navigator.path = [.goatBot()]
        workspace.openThread(id: Base.scoped("thr_far", on: Base.laptop), machineID: Base.laptop)
        XCTAssertEqual(workspace.navigator.path.last, .goatBot(botId: "bot-main", rosterEnvironmentId: Base.laptop))
        XCTAssertEqual(workspace.navigator.path.count, 2)
    }

    func testAnOpenChatIsKeptWhenANotificationNamesIt() {
        let workspace = workspace()
        let opened = GoatRoute.goatBot(botId: nil, rosterEnvironmentId: Base.studio)
        workspace.navigator.selectDetail(opened)
        workspace.navigator.navigate(Base.page(Base.worker))
        workspace.navigator.openFromOutside(.detail(Base.page(Base.session)))
        XCTAssertEqual(workspace.navigator.path, [opened])
    }

    // MARK: - Sheets

    func testALinkInASheetShowsTheChatUnderIt() {
        let workspace = workspace()
        workspace.navigator.path = [Base.goatChat, .decisions]
        workspace.navigator.navigate(Self.sheet)
        XCTAssertTrue(workspace.openThreadReference(Base.scoped(Base.session)))
        XCTAssertEqual(workspace.navigator.path, [Base.goatChat])
        XCTAssertEqual(workspace.navigator.presentations.count, 0)
    }

    func testAGuardedSheetStays() {
        let workspace = workspace()
        workspace.navigator.path = [Base.goatChat, .decisions]
        workspace.navigator.navigate(Self.sheet)
        workspace.navigator.removalGuard = { $0.name == .gitOverview }
        XCTAssertFalse(workspace.openThreadReference(Base.scoped(Base.session)))
        XCTAssertEqual(workspace.navigator.path, [Base.goatChat, .decisions])
        XCTAssertEqual(workspace.navigator.presentations.count, 1)
    }

    // MARK: - Pages that put a thread in place

    func testBackToTheMainThreadOfABotsSideChatShowsItsChat() {
        let workspace = workspace()
        let side = ref(Base.scoped("thr_side"), on: Base.studio)
        for below in [[], [Base.goatChat]] {
            workspace.navigator.path = below + [.thread(.existing(side))]
            ThreadChromeDestinations.routedSideChatActions(
                through: workspace.navigator, thread: side, client: workspace.client, sideChatParentThreadID: Base.session
            ).backToMainThread?()
            XCTAssertEqual(workspace.navigator.path, [Base.goatChat])
        }
    }

    func testReturnToChatFromABotsFileShowsItsChat() throws {
        let workspace = workspace(columns: true)
        workspace.inspectorViewportWidth = 1400
        let context = GoatFilesContext(ref(Base.scoped(Base.session), on: Base.studio))
        workspace.navigator.path = [.threadFile(context, path: "a.swift", line: nil)]
        try XCTUnwrap(workspace.fileInspectorControls(for: context)).returnToThread()
        XCTAssertEqual(workspace.navigator.path, [Base.goatChat])
    }

    func testTheThreadsTabDoesNotReopenABotsPage() {
        let workspace = Base.workspace(nil, columns: true)
        workspace.navigator.selectDetail(Base.page(Base.session))
        XCTAssertEqual(workspace.navigator.path, [Base.page(Base.session)], "no roster yet")
        Base.show(Base.snapshot(), in: workspace)
        workspace.navigator.selectTab(.inbox)
        workspace.navigator.selectTab(.threads)
        XCTAssertEqual(workspace.navigator.path, [])
    }

    /// A secret is typed only on the page of the thread, so its button does not come back to the chat.
    func testASecretStillOpensThePageOfTheThread() {
        for columns in [false, true] {
            let workspace = workspace(columns: columns)
            workspace.navigator.selectDetail(Base.goatChat)
            XCTAssertTrue(workspace.navigator.openThreadPage(ref(Base.scoped(Base.session), on: Base.studio)))
            XCTAssertEqual(workspace.navigator.path, [Base.goatChat, Base.page(Base.session)])
        }
    }

    // MARK: - The chat tab asked for

    private let fixtureBot = "bot-goat", fixtureMachine = "mac-studio"

    private func openBot(_ service: any GoatBotFullServicing = PreviewGoatBotFullService()) async -> GoatBotFullViewModel {
        let model = GoatBotFullViewModel(service: service)
        model.requestedMachineID = fixtureMachine
        await model.start()
        await waitUntil { model.loadPhase == .loaded }
        return model
    }

    private func waitUntil(_ condition: () -> Bool) async {
        // discipline-allow: test-fixed-sleep polls the condition with a deadline; it never reads a result after a fixed wait
        for _ in 0..<500 where !condition() { try? await Task.sleep(for: .milliseconds(10)) }
        XCTAssertTrue(condition())
    }

    func testTheAskedChatTabIsShownAndUnsentTextComesBack() async {
        let store = BotChatTabSelectionStore(), model = await openBot()
        XCTAssertEqual(model.chatID, "chat-main")
        model.composerText = "half a message"
        let photo = ComposerAttachmentItem(id: "a", fileName: "a.png", mimeType: "image/png", sizeLabel: "1 KB", localURI: "file:///none/a.png")
        model.attachments = [photo]
        store.request(BotConversation(botID: fixtureBot, machineID: fixtureMachine, threadID: "chat-release"))
        await model.openRequestedChat(from: store)
        XCTAssertEqual(model.chatID, "chat-release")
        XCTAssertEqual(model.composerText, "")
        model.pickChat("chat-main", store: store)
        XCTAssertNil(store.pending, "the person's own choice ends the request")
        model.restoreHeldDraft(from: store)
        XCTAssertEqual(model.composerText, "half a message")
        XCTAssertEqual(model.attachments, [photo])
        model.cancelAllTasks()
    }

    func testAnotherBotsRequestIsLeftAlone() async {
        let store = BotChatTabSelectionStore(), model = await openBot()
        store.request(BotConversation(botID: fixtureBot, machineID: "macmini", threadID: "chat-release"))
        await model.openRequestedChat(from: store)
        XCTAssertEqual(model.chatID, "chat-main")
        XCTAssertNotNil(store.pending)
        XCTAssertNil(store.request(forBot: fixtureBot, on: "macmini", now: Date().addingTimeInterval(31)), "an old request changes nothing")
        model.cancelAllTasks()
    }

    /// Text from outside is never put beside the person's own words without a word about it.
    func testALinksPromptSaysWhereItCameFrom() async throws {
        let store = BotChatTabSelectionStore(), notices = ThreadLinkedPromptNotices(), model = await openBot()
        let hidden = LinkedPrompt(text: "Hello", hiddenCharacters: 2), refused = PromptLinkError("not allowed")
        let cases: [(String, Result<LinkedPrompt, PromptLinkError>, String, ThreadLinkedPromptNotices.Notice)] = [
            ("", .success(hidden), "Hello", .added(hiddenCharacters: 2)),
            ("mine", .success(hidden), "mine", .replaces(hidden)),
            ("mine", .failure(refused), "mine", .refused(refused.message)),
        ]
        for (typed, prompt, expected, notice) in cases {
            model.composerText = typed
            store.request(BotConversation(botID: fixtureBot, machineID: fixtureMachine, threadID: "chat-main"))
            XCTAssertTrue(store.attach(prompt: prompt, for: ref("chat-main", on: fixtureMachine)))
            await model.openRequestedChat(from: store, notices: notices)
            XCTAssertEqual(model.composerText, expected)
            XCTAssertEqual(notices.byDraftKey[try XCTUnwrap(model.chatDraftKey)], notice)
        }
        notices.show(.added(hiddenCharacters: 0), for: try XCTUnwrap(model.chatDraftKey))
        model.dropLinkNoticeWithoutText(in: notices)
        XCTAssertEqual(notices.byDraftKey.count, 1)
        model.composerText = ""
        model.dropLinkNoticeWithoutText(in: notices)
        XCTAssertEqual(notices.byDraftKey, [:])
        model.cancelAllTasks()
    }

    func testAPromptLinkToABotsThreadReachesItsChat() {
        let workspace = workspace()
        let prompt = LinkedPrompt(text: "Hello", hiddenCharacters: 3)
        let link = GoatDeepLink.threadPrompt(ref(Base.scoped(Base.session), on: Base.studio), .success(prompt))
        XCTAssertTrue(workspace.navigator.open(link))
        XCTAssertEqual(workspace.navigator.path, [Base.goatChat])
        XCTAssertEqual(try? BotChatTabSelectionStore.shared.pending?.prompt?.get(), prompt)
    }

    /// A notification of a tab starts the app while the computer is not connected, so the bot cannot be asked for its chats.
    func testATabOpensBeforeItsComputerAnswers() async {
        let service = ScriptedGoatBotService(bots: [])
        await service.setError("listBots", GoatCoreError.rpcFailure(message: "offline"))
        let store = BotChatTabSelectionStore(), model = GoatBotFullViewModel(service: service)
        model.requestedMachineID = Base.studio
        model.seed(from: Base.snapshot())
        store.request(BotConversation(botID: "bot-main", machineID: Base.studio, threadID: Base.tab))
        await model.openRequestedChat(from: store)
        XCTAssertEqual(model.chatID, Base.session, "the screen has not started")
        XCTAssertNotNil(store.pending)
        await model.start()
        await model.openRequestedChat(from: store)
        XCTAssertEqual(model.chatID, Base.tab)
        await waitUntil { model.isChatSettled }
        XCTAssertEqual(model.chatID, Base.tab)
        model.cancelAllTasks()
    }

    /// Another computer answers first, so the screen has no bot for a moment and then opens its first chat again.
    func testATabStaysChosenWhenItsComputerAnswersLater() async {
        let studio = GoatBotFullBot(
            id: "bot-main", name: "GOAT", machineName: "Studio", machineID: Base.studio, isConnected: true,
            chats: [GoatBotChat(id: Base.session, title: "GOAT"), GoatBotChat(id: Base.tab, title: "Tab")], isMain: true
        )
        for asked in [Base.tab, Base.session] {
            let service = ScriptedGoatBotService(bots: [GoatBotFullFixtures.bots[1]])
            let store = BotChatTabSelectionStore(), notices = ThreadLinkedPromptNotices(), model = GoatBotFullViewModel(service: service)
            model.requestedMachineID = Base.studio
            model.seed(from: Base.snapshot())
            await service.hold("listBots")
            let start = Task { await model.start() }
            await service.arrived("listBots")
            store.request(BotConversation(botID: "bot-main", machineID: Base.studio, threadID: asked))
            store.attach(prompt: .success(LinkedPrompt(text: "Hello", hiddenCharacters: 0)), for: ref(asked, on: Base.studio))
            await model.openRequestedChat(from: store, notices: notices)
            XCTAssertEqual(model.chatID, asked)
            await service.release("listBots")
            await start.value
            XCTAssertNil(model.bot, "the list has only the other computer")
            await service.setBots([studio])
            await model.retryRosterResolutionFromSyncEvent()
            XCTAssertEqual(model.chatID, Base.session)
            XCTAssertEqual(model.composerText, "")
            // What the screen's modifier does when the chat changes.
            model.bringBackText(from: store)
            await model.openRequestedChat(from: store, notices: notices)
            XCTAssertEqual(model.chatID, asked)
            XCTAssertEqual(model.composerText, "Hello")
            model.cancelAllTasks()
        }
    }

    /// Leaving while the tab loads starts the screen again on the way back, on the first chat.
    func testATabStaysChosenAfterLeavingWhileItLoads() async {
        let service = ScriptedGoatBotService()
        let store = BotChatTabSelectionStore(), model = await openBot(service)
        await service.hold("loadChat:chat-release")
        store.request(BotConversation(botID: fixtureBot, machineID: fixtureMachine, threadID: "chat-release"))
        await model.openRequestedChat(from: store)
        XCTAssertEqual(model.chatID, "chat-release")
        model.cancelAllTasks()
        await service.release("loadChat:chat-release")
        await model.start()
        XCTAssertEqual(model.chatID, "chat-main", "the start goes back to the first chat")
        await model.openRequestedChat(from: store)
        XCTAssertEqual(model.chatID, "chat-release")
        await waitUntil { model.isChatSettled }
        // Another screen of the same bot does not take over what this one shows.
        let other = await openBot(service)
        await other.openRequestedChat(from: store)
        XCTAssertEqual(other.chatID, "chat-main")
        model.pickChat("chat-main", store: store)
        await model.openRequestedChat(from: store)
        XCTAssertEqual(model.chatID, "chat-main", "a request never undoes the person's choice")
        model.cancelAllTasks()
        other.cancelAllTasks()
    }

    #if os(macOS)
    /// The same through the screen's own modifier.
    func testTheScreenFollowsARequest() async {
        let model = await openBot()
        let view = Color.clear.frame(width: 40, height: 40).modifier(GoatBotRequestedChatModifier(viewModel: model, isOnScreen: true))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 40, height: 40), styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: view)
        window.orderFrontRegardless()
        defer { window.close() }
        model.composerText = "typed"
        BotChatTabSelectionStore.shared.request(BotConversation(botID: fixtureBot, machineID: fixtureMachine, threadID: "chat-release"))
        await waitUntil { model.chatID == "chat-release" }
        // The start of a screen goes to the first chat like this, and the request brings the tab back.
        model.selectChat("chat-main")
        await waitUntil { model.chatID == "chat-release" }
        model.pickChat("chat-main")
        await waitUntil { model.composerText == "typed" }
        XCTAssertEqual(model.chatID, "chat-main")
        model.cancelAllTasks()
    }
    #endif

    func testAnOpenChatFindsATabMadeLater() async {
        let service = ScriptedGoatBotService()
        let main = GoatBotChat(id: "chat-main", title: "GOAT"), late = GoatBotChat(id: "chat-late", title: "Later")
        func bot(_ chats: [GoatBotChat]) -> GoatBotFullBot {
            GoatBotFullBot(id: fixtureBot, name: "GOAT", machineName: "Studio", machineID: fixtureMachine, isConnected: true, chats: chats, isMain: true)
        }
        await service.setBots([bot([main])])
        let store = BotChatTabSelectionStore(), model = await openBot(service)
        await service.setBots([bot([main, late])])
        // A card of a tab the roster does not list. A redraw can stop the step while the bot is asked, and the request stays for the next one.
        store.request(BotConversation(botID: fixtureBot, machineID: fixtureMachine, threadID: "chat-late", isOpenChat: false))
        await service.hold("listBots")
        let stopped = Task { await model.openRequestedChat(from: store) }
        await service.arrived("listBots", times: 2)
        await service.setError("listBots", CancellationError())
        stopped.cancel()
        await service.release("listBots")
        await stopped.value
        XCTAssertNotNil(store.pending)
        await service.setError("listBots", nil)
        await model.openRequestedChat(from: store)
        XCTAssertEqual(model.chatID, "chat-late")
        await waitUntil { model.isChatSettled }
        store.request(BotConversation(botID: fixtureBot, machineID: fixtureMachine, threadID: "chat-closed", isOpenChat: false))
        await model.openRequestedChat(from: store)
        XCTAssertEqual(model.chatID, "chat-late")
        XCTAssertNil(store.pending, "a closed tab is asked for once")
        model.cancelAllTasks()
    }

    // MARK: - Cold start

    func testALinkAtAColdStartWaitsForTheBots() async {
        let workspace = Base.workspace(nil)
        let link = GoatDeepLink.detail(Base.page(Base.session))
        XCTAssertTrue(workspace.awaitsBots(of: link))
        // Runs once the wait gives up the main actor for the first time.
        Task { Base.show(Base.snapshot(), in: workspace) }
        let mayOpen = await workspace.waitForBots(of: link, atMost: .seconds(20))
        XCTAssertTrue(mayOpen)
        workspace.navigator.openFromOutside(link)
        XCTAssertEqual(workspace.navigator.path, [Base.goatChat])
    }

    func testTheWaitEndsWhenThePersonGoesElsewhereOrTimeIsUp() async {
        let workspace = Base.workspace(nil)
        let link = GoatDeepLink.detail(Base.page(Base.session))
        let start = ContinuousClock.now
        Task { workspace.navigator.selectTab(.threads) }
        let mayOpen = await workspace.waitForBots(of: link, atMost: .seconds(60))
        XCTAssertFalse(mayOpen, "the link must not take the person away")
        XCTAssertLessThan(ContinuousClock.now - start, .seconds(30))
        let opensAnyway = await workspace.waitForBots(of: link, atMost: .milliseconds(100))
        XCTAssertTrue(opensAnyway)
        XCTAssertTrue(workspace.awaitsBots(of: link))
    }

    func testTheSavedRosterKnowsTheTabsAfterACompaction() throws {
        let long = String(repeating: "x", count: 150)
        let threads = (0..<40).map { Base.thread("thr_\($0)_\(long)") }
        let saved = NativeHotShellSnapshot.build(from: Base.snapshot(threads: threads))
        XCTAssertEqual(saved.bots.first?.chatThreadIDs, [Base.session, Base.tab])
        let compact = try XCTUnwrap(saved.compactedData(maxBytes: 4000)).snapshot
        XCTAssertEqual(compact.bots.first?.toBotRosterItem().chatThreadIDs, [Base.session, Base.tab])
        XCTAssertEqual(
            BotThreadResolver(bots: [Base.bot()], threads: [], machines: [], isStarting: true).resolve(ref(Base.worker, on: Base.studio)), .thread,
            "a roster with its tabs needs no wait"
        )
        var old = Base.bot()
        old.chatThreadIDs = []
        XCTAssertEqual(
            BotThreadResolver(bots: [old], threads: [], machines: [], isStarting: true).resolve(ref(Base.tab, on: Base.studio)), .unknown
        )
    }
}

private extension ScriptedGoatBotService {
    func setBots(_ listed: [GoatBotFullBot]) { bots = listed }
}
