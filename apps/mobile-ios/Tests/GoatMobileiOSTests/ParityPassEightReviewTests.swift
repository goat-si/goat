import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Pass 8 review findings: requests open on their own machine, member taps carry their machine.
@MainActor
final class ParityPassEightReviewTests: XCTestCase {
    /// Finding 2: a member bot with no session thread opens GoatBot on its own machine, not the active one.
    func testAMemberOpensOnItsOwnMachine() async {
        let member = BotRosterItem(id: "bot-review", name: "Review", roleSummary: "", machineID: "env-b",
                                   activityState: .idle, needsYou: false, unreadCount: 0, activeThreadID: nil)
        XCTAssertEqual(BotsOpenRouting.goatBotRoute(kind: .member, bot: member),
                       .goatBot(botId: "bot-review", rosterEnvironmentId: "env-b"))
        let withSession = BotRosterItem(id: "bot-review", name: "Review", roleSummary: "", machineID: "env-b",
                                        activityState: .idle, needsYou: false, unreadCount: 0, activeThreadID: "thr-1")
        // Round 2: RN finds a member with a session through that session's machine; the native screen has no session
        // lookup, so the roster machine travels with every member tap.
        XCTAssertEqual(BotsOpenRouting.goatBotRoute(kind: .member, bot: withSession),
                       .goatBot(botId: "bot-review", rosterEnvironmentId: "env-b"))

        // End to end: the row's route opens the bot on B although the service lists A's same-id bot first.
        let twins = ["env-a", "env-b"].map { (machine: String) in
            GoatBotFullBot(id: "bot-review", name: "Review", machineName: "studio", machineID: machine, isConnected: true,
                           chats: [GoatBotChat(id: "chat-\(machine)", title: "Review")])
        }
        let model = GoatBotFullViewModel(service: ScriptedGoatBotService(bots: twins), clock: GoatBotFullFixtures.clock,
                                         now: { GoatBotFullFixtures.referenceDate })
        GoatBotRouteScreen.request(BotsOpenRouting.goatBotRoute(kind: .member, bot: withSession), on: model)
        await model.start()
        await GoatBotFullTestHarness.settle(model)
        XCTAssertEqual(model.bot?.machineID, "env-b")
    }




    /// Finding 3: a request opens its thread on its own machine, even when that machine is not in the machine list and
    /// another machine has a thread with the same id (RN opens item.ref).
    func testARequestOpensItsThreadOnItsOwnMachine() async {
        let machine = MachineSummary(id: "env-a", name: "Studio", transportLabel: "LAN", status: .online, activeThreadCount: 1)
        let thread = ThreadSummary(id: "thr-shared", title: "A", projectName: "", machineName: "Studio", previewText: "",
                                   runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-a")
        let snapshot = WorkspaceSnapshot(accountInitials: "J", activeMachine: machine, machines: [machine], bots: [],
                                         threads: [thread], inboxItems: [], librarySections: [])
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(snapshot: snapshot), identity: .preview)
        GoatAppDestinations.register(into: workspace.navigator.registry, workspace: workspace)
        await workspace.refresh()
        let model = InboxViewModel()
        let request = InboxDecisionItem(id: "dec-b", threadID: "thr-shared", kind: .approval, title: "On B", summary: "",
                                        requiresBiometricApproval: false, machineID: "env-b")
        guard case .resolved(let threadID, let machineID) = model.resolveThreadOpen(for: request, in: workspace.snapshot) else {
            return XCTFail("no open target")
        }
        InboxRoutes.workspaceDefault(workspace).openThread(threadID, machineID)
        XCTAssertEqual(workspace.navigator.path, [.thread(.existing(GoatThreadRef(environmentId: "env-b", threadId: "thr-shared")))])
    }
}
