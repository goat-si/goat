import Foundation
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class DemoModeControllerTests: XCTestCase {
    private var support: URL!
    private var suite: String!
    private var defaults: UserDefaults!

    override func setUp() async throws {
        suite = "demo-mode-controller-\(UUID().uuidString)"
        defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        support = FileManager.default.temporaryDirectory.appendingPathComponent(suite, isDirectory: true)
        try FileManager.default.createDirectory(at: support, withIntermediateDirectories: true)
    }

    override func tearDown() async throws {
        defaults.removePersistentDomain(forName: suite)
        try? FileManager.default.removeItem(at: support)
    }

    private func makeController(forgotten: @escaping @MainActor (Set<String>) -> Void = { _ in }) -> DemoModeController {
        DemoModeController(storage: DemoModeStorageGuard(defaults: defaults, domain: suite, support: support)) { forgotten($0) }
    }

    func testTheWayOutRestoresTheStorageAndOpensPairingOnce() async throws {
        var forgotten: Set<String> = []
        let controller = makeController { forgotten = $0 }
        XCTAssertTrue(controller.enter())
        XCTAssertEqual(controller.phase, .active)
        defaults.set("demo", forKey: "goat.demo-only")

        controller.exit()
        XCTAssertEqual(controller.phase, .leaving, "the storage waits until the demo's screens are gone")
        XCTAssertNotNil(defaults.object(forKey: "goat.demo-only"))
        await controller.finishLeaving()

        XCTAssertEqual(controller.phase, .off)
        XCTAssertNil(controller.client)
        XCTAssertNil(defaults.object(forKey: "goat.demo-only"))
        XCTAssertEqual(forgotten, DemoModeFixtures.machineIDs)
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: support.path), [])
        XCTAssertTrue(controller.takePairingRequest())
        XCTAssertFalse(controller.takePairingRequest())
    }

    func testAPairingLinkDuringTheDemoIsKeptForTheRealShell() async throws {
        let controller = makeController(), link = try XCTUnwrap(URL(string: "goat2-native://pair/x"))
        controller.enter()
        controller.exit(link: link)
        await controller.finishLeaving()
        XCTAssertFalse(controller.takePairingRequest(), "the link opens its own page")
        XCTAssertEqual(controller.takePendingLink(), link)
        XCTAssertNil(controller.takePendingLink())
    }

    func testWithoutACopyOfTheStorageTheDemoDoesNotStart() {
        let controller = DemoModeController(storage: nil) { _ in }
        XCTAssertFalse(controller.enter())
        XCTAssertEqual(controller.phase, .off)
    }

    func testEachVisitStartsFromNewSampleData() async throws {
        let controller = makeController()
        controller.enter()
        try await XCTUnwrap(controller.client).resolveDecision(decisionID: "dec-demo-ship", action: .approve)
        controller.exit()
        await controller.finishLeaving()
        controller.enter()
        let items = try await XCTUnwrap(controller.client).loadWorkspaceSnapshot().inboxItems
        XCTAssertTrue(items.contains { $0.id == "dec-demo-ship" })
    }

    /// Every thread answers a message with a finished reply, and the thread with a work log shows both too.
    func testAMessageGetsAFinishedReply() async throws {
        let client = DemoModeFixtures.makeClient()
        for thread in try await client.loadWorkspaceSnapshot().threads {
            let result = try await client.dispatchMessage(threadID: thread.id, text: "Hello", attachments: [], configuration: nil, dispatchMode: .auto)
            XCTAssertEqual(result.runState.phase, .idle, thread.id)
            let detail = try await client.loadThreadDetail(threadID: thread.id, machineID: thread.machineID)
            XCTAssertFalse(detail.isStreamingActive, thread.id)
            XCTAssertEqual(detail.messages.suffix(2).map(\.body), ["Hello", DemoModeText.sampleReply.string()], thread.id)
            if let feed = detail.feed { XCTAssertEqual(feed.entries.count, 8, "six entries and the two new messages") }
        }
    }

    func testEveryRequestInTheInboxCanBeAnswered() async throws {
        let client = DemoModeFixtures.makeClient()
        try await client.resolveDecision(decisionID: "dec-demo-tests", action: .approve)
        try await client.resolveDecision(decisionID: "dec-demo-ship", action: .approve)
        try await client.answerDecision(decisionID: "dec-demo-search", answer: "Newest")
        let left = try await client.loadWorkspaceSnapshot().inboxItems
        XCTAssertTrue(left.isEmpty)
    }

    func testABotKeepsTheConversation() async throws {
        let client = DemoModeFixtures.makeClient(), service = GoatBotRouteScreen.service(for: client)
        let bots = try await service.listBots()
        XCTAssertEqual(bots.first?.name, "GOAT Bot")
        for bot in bots {
            let chat = try XCTUnwrap(bot.chats.first), before = try await service.loadChat(botID: bot.id, chatID: chat.id).rows.count
            try await service.send(botID: bot.id, chatID: chat.id, text: "Hello", attachments: [], clientKey: "k-\(bot.id)")
            let rows = try await service.loadChat(botID: bot.id, chatID: chat.id).rows
            XCTAssertEqual(rows.count, before + 2, bot.id)
            XCTAssertEqual(rows.last?.text, DemoModeText.sampleReply.string(), bot.id)
            XCTAssertFalse(rows.contains(where: \.isStreaming), bot.id)
        }
    }

    /// Sample data cannot pair, and the browser and device views have no sample, so their buttons stay hidden.
    func testTheDemoOffersNoLiveSurface() {
        let workspace = GoatAppRootView.makeWorkspaceViewModel(client: DemoModeFixtures.makeClient(), identity: .preview)
        for name in [GoatRouteName.settingsEnvironmentNew, .pair, .connectionsNew] { XCTAssertTrue(workspace.navigator.canOpen(name)) }
        XCTAssertNil(workspace.liveSurfaceClients.device)
        XCTAssertNil(workspace.liveSurfaceClients.browser)
        XCTAssertFalse(ConnectAppsGoogle.googleDisconnectPurgeConfirmationUIImplemented)
    }

    /// Nothing from the design fixtures or from a real setup is in what a reviewer reads.
    func testTheSampleDataHasNoInternalWords() async throws {
        let client = DemoModeFixtures.makeClient(), snapshot = try await client.loadWorkspaceSnapshot()
        var words = snapshot.threads.map { "\($0.title) \($0.projectName) \($0.machineName)" }
        words += snapshot.bots.map { "\($0.name) \($0.roleSummary)" } + snapshot.inboxItems.map { "\($0.title) \($0.summary)" }
        for thread in snapshot.threads { words += try await client.loadThreadDetail(threadID: thread.id, machineID: nil).messages.map(\.body) }
        for word in ["goat2", "jun", "U9ATA", "keychain", "cutover", "macbookpro2", "mac-studio"] {
            XCTAssertFalse(words.contains { $0.localizedCaseInsensitiveContains(word) }, word)
        }
    }
}
