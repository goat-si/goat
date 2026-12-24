import XCTest
@testable import GoatMobileiOSCore

/// Build 31: kept drafts and chats opened by a link work on the same message box, and a bot's conversation that Bot Chat cannot show
/// stays a thread.
@MainActor
final class Build31IntegrationTests: XCTestCase {
    private typealias Base = Build31BotThreadRoutingTests
    private var file: URL!
    private var drafts: ComposerDraftStore!
    private let requests = BotChatTabSelectionStore()

    override func setUp() async throws {
        file = FileManager.default.temporaryDirectory.appendingPathComponent("b31-joined-\(UUID().uuidString)/drafts.json")
        drafts = ComposerDraftStore(fileURL: file, scheduler: { _, work in work() }, notificationCenter: NotificationCenter())
    }

    override func tearDown() async throws {
        try? FileManager.default.removeItem(at: file.deletingLastPathComponent())
    }

    private func openChat() async -> GoatBotFullViewModel {
        let bot = GoatBotFullBot(
            id: "env::main", name: "GOAT", machineName: "Studio", machineID: "env", isConnected: true,
            chats: [GoatBotChat(id: "thr_main", title: "GOAT"), GoatBotChat(id: "thr_main_2", title: "Second")], chatTabsSupported: true, isMain: true
        )
        let model = GoatBotFullViewModel(
            service: ScriptedGoatBotService(bots: [bot]), clock: GoatBotFullFixtures.clock, now: { GoatBotFullFixtures.referenceDate }
        )
        model.draftStore = drafts
        await model.start()
        await GoatBotFullTestHarness.settle(model)
        return model
    }

    /// What a link to the second chat does.
    private func followLink(in model: GoatBotFullViewModel) async {
        requests.request(BotConversation(botID: "env::main", machineID: "env", threadID: "thr_main_2"))
        await model.openRequestedChat(from: requests)
        XCTAssertEqual(model.chatID, "thr_main_2")
    }

    // MARK: - One box, kept drafts and links

    func testSentWordsDoNotComeBackAfterALinkMovedTheScreen() async {
        let model = await openChat()
        model.composerText = "hello"
        await followLink(in: model)
        model.pickChat("thr_main", store: requests)
        model.bringBackText(from: requests)
        XCTAssertEqual(model.composerText, "hello")
        model.sendWithComposerTriggers()
        XCTAssertEqual(model.composerText, "")
        // The screen shows again, for example after a page above it closed.
        model.bringBackText(from: requests)
        XCTAssertEqual(model.composerText, "")
        model.cancelAllTasks()
    }

    func testPhotosComeBackBesideTheKeptWords() async {
        let model = await openChat()
        let photo = ComposerAttachmentItem(id: "a", fileName: "a.png", mimeType: "image/png", sizeLabel: "1 KB", localURI: "file:///none/a.png")
        model.composerText = "look at this"
        model.attachments = [photo]
        await followLink(in: model)
        XCTAssertEqual(model.attachments, [])
        model.pickChat("thr_main", store: requests)
        model.bringBackText(from: requests)
        XCTAssertEqual(model.composerText, "look at this")
        XCTAssertEqual(model.attachments, [photo])
        model.cancelAllTasks()
    }

    func testAChatPickedWhilePhotosArePreparedIsKept() async {
        let model = await openChat()
        await followLink(in: model)
        model.attachmentsBeingFitted = 1
        model.pickChat("thr_main", store: requests)
        XCTAssertNil(requests.pending)
        await model.openRequestedChat(from: requests)
        XCTAssertEqual(model.chatID, "thr_main")
        model.cancelAllTasks()
    }

    // MARK: - Conversations Bot Chat cannot show

    /// The host makes a channel's conversation a bot thread below the bot's session. Bot Chat has no tab for it.
    func testAChannelsConversationStaysAThread() {
        for (id, parent) in [("thr_channel", Base.session), ("thr_slack_1", nil), ("thr_discord_1", nil), ("thr_telegram_1", nil), ("thr_sidecar_1", nil)] {
            let workspace = Base.workspace(Base.snapshot(threads: [Base.thread(id, botSession: true, parent: parent)]))
            workspace.openThread(id: Base.scoped(id), machineID: Base.studio)
            XCTAssertEqual(workspace.navigator.path, [Base.page(id)], id)
        }
    }

    func testAChatKnownToBeClosedStaysAThread() {
        var bot = Base.bot()
        bot.closedChatThreadIDs = ["thr_closed"]
        let threads = [Base.thread("thr_closed", botSession: true), Base.thread("thr_new", botSession: true)]
        let workspace = Base.workspace(Base.snapshot(bots: [bot], threads: threads))
        workspace.openThread(id: Base.scoped("thr_closed"), machineID: Base.studio)
        XCTAssertEqual(workspace.navigator.path, [Base.page("thr_closed")])
        workspace.openThread(id: Base.scoped("thr_new"), machineID: Base.studio)
        XCTAssertEqual(workspace.navigator.path, [Base.goatChat], "a tab the list does not have yet")
    }

    func testTheRosterTellsClosedChatsApart() throws {
        let profile = try XCTUnwrap(LiveGoatCoreClientProjections.parseBotProfile(from: [
            "id": "bot-main", "sessionThreadId": "thr_goat",
            "chatTabs": [["threadId": "thr_open"], ["threadId": "thr_closed", "closedAt": "2026-12-24T00:00:00Z"]],
        ]))
        XCTAssertEqual(profile.openRawThreadIDs, ["thr_goat", "thr_open"])
        XCTAssertEqual(profile.closedRawThreadIDs, ["thr_closed"])
    }
}
