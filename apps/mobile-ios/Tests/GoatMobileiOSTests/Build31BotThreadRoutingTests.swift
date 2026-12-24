import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 31: a bot's own conversation opens in Bot Chat from every place that opens a thread. The work a bot started keeps
/// opening as a thread.
@MainActor
final class Build31BotThreadRoutingTests: XCTestCase {
    static let studio = "env-studio"
    static let laptop = "env-laptop"
    static let session = "thr_goat"
    static let tab = "thr_goat_tab"
    static let worker = "thr_worker"

    static let goatChat = GoatRoute.goatBot(botId: "bot-main", rosterEnvironmentId: studio)

    static func scoped(_ thread: String, on machine: String = studio) -> String {
        HostScopedThreadID.format(environmentID: machine, threadID: thread)
    }

    static func page(_ thread: String, on machine: String = studio) -> GoatRoute {
        .thread(.existing(GoatThreadRef(environmentId: machine, threadId: scoped(thread, on: machine))))
    }

    static func machine(_ id: String, name: String) -> MachineSummary {
        MachineSummary(id: id, name: name, transportLabel: "", status: .online, activeThreadCount: 0)
    }

    static func bot(
        _ id: String = "bot-main", on machine: String = studio, session: String? = session, tabs: [String] = [], isMain: Bool = true
    ) -> BotRosterItem {
        var bot = BotRosterItem(
            id: id, name: id == "bot-main" ? "GOAT" : id, roleSummary: "", machineID: machine, activityState: .idle, needsYou: false,
            unreadCount: 0, activeThreadID: session.map { scoped($0, on: machine) }
        )
        bot.isMain = isMain
        bot.chatThreadIDs = [session].compactMap { $0 } + tabs
        return bot
    }

    static func thread(
        _ id: String, on machine: String = studio, botSession: Bool? = nil, botWorkKind: String? = nil, launchedBy: String? = nil,
        parent: String? = nil, sideChatOf: String? = nil
    ) -> ThreadSummary {
        ThreadSummary(
            id: scoped(id, on: machine), title: id, projectName: "", machineName: machine, previewText: "", runState: .idle, unreadCount: 0,
            isPinned: false, machineID: machine, botSession: botSession, botWorkKind: botWorkKind, launchedBy: launchedBy,
            lineageParentThreadID: parent, sideChatOfThreadID: sideChatOf, parentThreadID: parent
        )
    }

    static func snapshot(
        bots: [BotRosterItem] = [bot(tabs: [tab])],
        threads: [ThreadSummary] = [
            thread(session, botSession: true), thread(tab, botSession: true),
            thread(worker, botWorkKind: "coding", launchedBy: session, parent: session), thread("thr_plain"),
        ],
        machines: [MachineSummary] = [machine(studio, name: "Studio"), machine(laptop, name: "Laptop")]
    ) -> WorkspaceSnapshot {
        WorkspaceSnapshot(
            accountInitials: "G", activeMachine: machines.first, machines: machines, bots: bots, threads: threads, inboxItems: [], librarySections: []
        )
    }

    static func workspace(_ snapshot: WorkspaceSnapshot? = snapshot(), columns: Bool = false) -> WorkspaceViewModel {
        let navigator = GoatNavigator(
            registry: GoatDestinationRegistry(), effects: .none, onUnregisteredRoute: { XCTFail("Unregistered route \($0.name.rawValue)") }
        )
        for name in [GoatRouteName.goatBot, .pullRequest, .decisions, .threadFile, .threadBackgroundWork] {
            navigator.registry.register(name) { _ in Text(name.rawValue) }
        }
        navigator.usesColumns = columns
        navigator.linkSchemes = ["goat2"]
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview, navigator: navigator)
        if let snapshot { show(snapshot, in: workspace) }
        return workspace
    }

    static func show(_ snapshot: WorkspaceSnapshot, in workspace: WorkspaceViewModel) {
        workspace.applyPreparedSnapshotUpdate(WorkspaceViewModel.prepareSnapshotUpdate(
            previous: workspace.snapshot, previousTitles: [:], previousLiveToken: nil, wasHotShell: false,
            isCurrentlyLoaded: workspace.snapshot != nil, next: snapshot, nextLiveToken: nil
        ))
    }

    /// What the thread feed does with a tapped card, child row or `goat-thread://` link.
    private func tapInFeed(_ thread: String, of workspace: WorkspaceViewModel, onAmbiguous: @escaping @MainActor @Sendable () -> Void = {}) throws {
        let open = try XCTUnwrap(ThreadFeedNavigation.openThread(
            caller: nil, navigator: workspace.navigator, environmentID: Self.studio, currentThreadID: Self.scoped("thr_plain"),
            resolveLinkedThread: { workspace.resolveLinkedThread(threadID: $0, currentEnvironmentID: $1, currentThreadID: $2) },
            onAmbiguous: onAmbiguous
        ))
        open(thread)
    }

    // MARK: - Lists

    func testABotsConversationOpensItsChatFromTheThreadsList() {
        let workspace = Self.workspace()
        workspace.navigator.selectTab(.threads)
        workspace.openThread(id: Self.scoped(Self.session), machineID: Self.studio)
        XCTAssertEqual(workspace.navigator.path, [Self.goatChat])
        XCTAssertEqual(workspace.selectedTab, .bots)
    }

    func testARawIDWithoutAComputerOpensTheOnlyBotThatHasIt() {
        let workspace = Self.workspace(Self.snapshot(bots: [Self.bot(on: Self.laptop)], threads: []))
        workspace.openThread(id: Self.session)
        XCTAssertEqual(workspace.navigator.path, [.goatBot(botId: "bot-main", rosterEnvironmentId: Self.laptop)])
    }

    func testAChatTabOpensItsBot() {
        let workspace = Self.workspace()
        workspace.openThread(id: Self.scoped(Self.tab), machineID: Self.studio)
        XCTAssertEqual(workspace.navigator.path, [Self.goatChat])
    }

    func testAMemberBotOpensItsOwnChat() {
        let workspace = Self.workspace(Self.snapshot(bots: [Self.bot(), Self.bot("bot-ops", session: "thr_ops", isMain: false)]))
        workspace.openThread(id: Self.scoped("thr_ops"), machineID: Self.studio)
        XCTAssertEqual(workspace.navigator.path, [.goatBot(botId: "bot-ops", rosterEnvironmentId: Self.studio)])
    }

    func testABotCardTheRosterDoesNotNameOpensTheOnlyBotOfItsComputer() {
        let workspace = Self.workspace(Self.snapshot(threads: [Self.thread("thr_old_tab", botSession: true)]))
        workspace.openThread(id: Self.scoped("thr_old_tab"), machineID: Self.studio)
        XCTAssertEqual(workspace.navigator.path, [Self.goatChat])
    }

    // MARK: - Inside a thread

    func testALinkInAThreadPushesTheBotChat() throws {
        for link in [Self.session, Self.tab, Self.scoped(Self.session)] {
            let workspace = Self.workspace()
            workspace.navigator.path = [Self.page("thr_plain")]
            try tapInFeed(link, of: workspace)
            XCTAssertEqual(workspace.navigator.path, [Self.page("thr_plain"), Self.goatChat], link)
            workspace.navigator.goBack()
            XCTAssertEqual(workspace.navigator.path, [Self.page("thr_plain")], "Back returns to the thread")
        }
    }

    func testALinkToTheChatRightBelowGoesBack() throws {
        // The Bots tab opens the main bot without its ID.
        for below in [Self.goatChat, .goatBot(botId: nil, rosterEnvironmentId: Self.studio), .goatBot()] {
            let workspace = Self.workspace()
            workspace.navigator.path = [below, Self.page("thr_plain")]
            try tapInFeed(Self.session, of: workspace)
            XCTAssertEqual(workspace.navigator.path, [below])
        }
    }

    func testALinkToTheOpenChatDoesNothing() {
        let workspace = Self.workspace()
        workspace.navigator.path = [Self.page("thr_plain"), Self.goatChat]
        XCTAssertTrue(workspace.openLinkedThread(threadID: Self.session, currentEnvironmentID: Self.studio))
        XCTAssertEqual(workspace.navigator.path, [Self.page("thr_plain"), Self.goatChat])
    }

    // MARK: - Other places

    func testInboxAndDecisionsOpenTheBotChat() {
        let workspace = Self.workspace()
        let routes = InboxRoutes.workspaceDefault(workspace)
        routes.openThread(Self.scoped(Self.session), Self.studio)
        XCTAssertEqual(workspace.navigator.path, [Self.goatChat])
        workspace.navigator.path = [.decisions]
        routes.openThread(Self.scoped(Self.tab), Self.studio)
        XCTAssertEqual(workspace.navigator.path, [Self.goatChat])
        workspace.navigator.path = [.decisions]
        routes.openLinkedThread?(Self.session, Self.studio, Self.worker)
        XCTAssertEqual(workspace.navigator.path, [.decisions, Self.goatChat])
    }

    func testAPullRequestsThreadOpensTheBotChatAboveIt() {
        let workspace = Self.workspace()
        let pullRequest = GoatRoute.pullRequest(environmentId: Self.studio, projectId: "p", repository: "a/b", number: 1)
        workspace.navigator.path = [pullRequest]
        PullRequestThreadNavigationHelper.openLinkedThread(
            PullRequestLinkedThread(id: Self.session, environmentId: "", title: "GOAT"),
            target: GoatPullRequestTarget(environmentId: Self.studio, projectId: "p", repository: "a/b", number: 1), navigator: workspace.navigator
        )
        XCTAssertEqual(workspace.navigator.path, [pullRequest, Self.goatChat])
    }

    func testDeepLinksAndNotificationsOpenTheBotChat() throws {
        let workspace = Self.workspace()
        XCTAssertTrue(workspace.navigator.open(url: try XCTUnwrap(URL(string: "goat2://threads/\(Self.studio)/\(Self.session)"))))
        XCTAssertEqual(workspace.navigator.path, [Self.goatChat])
        let push = try XCTUnwrap(GoatDeepLink.fromNotificationUserInfo(["environmentId": Self.studio, "threadId": Self.tab]))
        workspace.navigator.selectDetail(Self.page("thr_plain"))
        XCTAssertTrue(workspace.navigator.openFromOutside(push))
        XCTAssertEqual(workspace.navigator.path, [Self.goatChat])
    }

    func testALinkOnAnotherPageAndACallOpenTheBotChat() {
        let workspace = Self.workspace()
        workspace.navigator.path = [.decisions]
        XCTAssertTrue(workspace.openThreadReference(Self.scoped(Self.session)))
        XCTAssertEqual(workspace.navigator.path, [.decisions, Self.goatChat])
        workspace.navigator.path = [Self.page("thr_plain")]
        workspace.navigator.openThreadFromLiveCall(GoatThreadRef(environmentId: Self.studio, threadId: Self.session))
        XCTAssertEqual(workspace.navigator.path, [Self.page("thr_plain"), Self.goatChat])
    }

    // MARK: - What stays a thread

    func testWorkABotStartedOpensAsAThread() throws {
        let workspace = Self.workspace()
        workspace.openThread(id: Self.scoped(Self.worker), machineID: Self.studio)
        XCTAssertEqual(workspace.navigator.path, [Self.page(Self.worker)])
        InboxRoutes.workspaceDefault(workspace).openThread(Self.scoped(Self.worker), Self.studio)
        XCTAssertEqual(workspace.navigator.path, [Self.page(Self.worker)])
        workspace.navigator.path = [Self.goatChat]
        workspace.openThread(id: Self.scoped(Self.worker), machineID: Self.studio)
        XCTAssertEqual(workspace.navigator.path, [Self.goatChat, Self.page(Self.worker)])
        workspace.navigator.path = [Self.page("thr_plain")]
        try tapInFeed(Self.worker, of: workspace)
        XCTAssertEqual(workspace.navigator.path, [Self.page("thr_plain"), Self.page(Self.worker)])
    }

    func testASideChatOfABotOpensAsAThread() {
        let workspace = Self.workspace(Self.snapshot(threads: [Self.thread("thr_side", botSession: true, sideChatOf: Self.session)]))
        workspace.openThread(id: Self.scoped("thr_side"), machineID: Self.studio)
        XCTAssertEqual(workspace.navigator.path, [Self.page("thr_side")])
    }

    // MARK: - Two computers

    func testTheSameIDOnTwoComputersOpensNeitherWithoutAComputer() {
        let both = Self.snapshot(
            bots: [Self.bot(), Self.bot(on: Self.laptop)],
            threads: [Self.thread(Self.session, botSession: true), Self.thread(Self.session, on: Self.laptop, botSession: true)]
        )
        let workspace = Self.workspace(both)
        workspace.openThread(id: Self.session)
        XCTAssertEqual(workspace.navigator.path, [])
        XCTAssertEqual(workspace.navigator.linkAlert, .ambiguousThread)
        workspace.navigator.linkAlert = nil
        workspace.openThread(id: Self.session, machineID: Self.laptop)
        XCTAssertEqual(workspace.navigator.path, [.goatBot(botId: "bot-main", rosterEnvironmentId: Self.laptop)])
    }

    func testAnotherComputersThreadWithABotsIDStaysAThread() {
        let workspace = Self.workspace(Self.snapshot(threads: [Self.thread(Self.session, on: Self.laptop)]))
        workspace.openThread(id: Self.scoped(Self.session, on: Self.laptop), machineID: Self.laptop)
        XCTAssertEqual(workspace.navigator.path, [Self.page(Self.session, on: Self.laptop)])
    }

    // MARK: - iPad columns

    func testColumnsShowTheBotChatInTheDetailColumn() throws {
        let workspace = Self.workspace(columns: true)
        workspace.navigator.selectDetail(Self.page("thr_plain"))
        try tapInFeed(Self.session, of: workspace)
        XCTAssertEqual(workspace.navigator.path, [Self.goatChat])
        XCTAssertEqual(workspace.selectedTab, .bots)
        workspace.openThread(id: Self.scoped(Self.worker), machineID: Self.studio)
        XCTAssertEqual(workspace.navigator.path, [Self.page(Self.worker)])
        XCTAssertEqual(workspace.selectedTab, .threads)
    }
}
