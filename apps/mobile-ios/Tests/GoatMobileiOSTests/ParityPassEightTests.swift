import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Holds a client call until the test releases it, and tells the test when the call has arrived.
@MainActor
private final class HeldCall {
    private var arrival: CheckedContinuation<Void, Never>?
    private var arrived = false
    private var release: CheckedContinuation<Void, Never>?

    func enter() async {
        arrived = true
        arrival?.resume()
        arrival = nil
        await withCheckedContinuation { release = $0 }
    }

    func waitForArrival() async {
        if arrived { return }
        await withCheckedContinuation { arrival = $0 }
    }

    func finish() {
        release?.resume()
        release = nil
    }
}

private func machine(_ id: String, _ name: String) -> MachineSummary {
    MachineSummary(id: id, name: name, transportLabel: "LAN", status: .online, activeThreadCount: 0)
}

private func thread(_ id: String, title: String, machineID: String, machineName: String, archived: Bool = false) -> ThreadSummary {
    ThreadSummary(
        id: id, title: title, projectName: "", machineName: machineName, previewText: "",
        runState: .idle, unreadCount: 0, isPinned: false, isArchived: archived, machineID: machineID
    )
}

/// Pass 8 rows (rn-ios-parity-pass8.md, Appendix A1 and A2, live rows L8-10 and L8-12).
@MainActor
final class ParityPassEightTests: XCTestCase {
    // MARK: Inbox

    private func ask(
        _ id: String = "ask-1",
        canOperate: Bool = true,
        paused: Bool = false,
        routedToParent: Bool = false,
        createdAt: Date? = nil,
        threadID: String = "t1",
        threadTitle: String? = nil
    ) -> InboxDecisionItem {
        InboxDecisionItem(
            id: id, threadID: threadID, kind: .userInput, title: "Pick", summary: "", requiresBiometricApproval: false, machineID: "m", threadTitle: threadTitle, routedToParent: routedToParent,
            questions: [InboxQuestion(id: "q", question: "Which?", options: [InboxQuestionOption(label: "A"), InboxQuestionOption(label: "B")],
                                      allowsCustomAnswer: true)],
            canOperate: canOperate, isPaused: paused, createdAt: createdAt
        )
    }

    private func routes(answer: @escaping @MainActor (String, [String: ThreadUserInputAnswer]) async throws -> Void) -> InboxRoutes {
        InboxRoutes(
            openDecisionInbox: nil, openMachines: nil, openAddEnvironment: nil,
            openThread: { _, _ in }, machineFilterID: { nil },
            answerUserInput: answer, answerSecretRequest: nil, respondHandoff: nil
        )
    }


    /// P8A1-04: options, the custom answer and Submit answers are off while paused, when this connection cannot
    /// answer, and while the answer is being sent (InboxTabScreen.tsx:1161-1168,1185-1191,1510-1539;
    /// PendingUserInputBody.tsx:110-114).
    func testQuestionControlsAreOffWhilePausedUnoperableOrSending() async {
        XCTAssertFalse(inboxQuestionControlsDisabled(item: ask(), inFlight: false))
        XCTAssertTrue(inboxQuestionControlsDisabled(item: ask(), inFlight: true))
        XCTAssertTrue(inboxQuestionControlsDisabled(item: ask(paused: true), inFlight: false))
        XCTAssertTrue(inboxQuestionControlsDisabled(item: ask(canOperate: false), inFlight: false))

        let model = InboxViewModel(scheduler: ManualInboxUndoScheduler())
        let item = ask()
        let question = item.questions[0]
        let key = InboxViewModel.draftKey(itemID: item.id, questionID: "q")
        model.questionSelections[key] = ["A"]
        let held = HeldCall()
        let submit = Task { await model.submitAnswers(item: item, routes: routes { _, _ in await held.enter() }) }
        await held.waitForArrival()
        model.toggleOption(itemID: item.id, question: question, option: question.options[1])
        model.setCustomAnswer(itemID: item.id, question: question, text: "typed while sending")
        XCTAssertEqual(model.questionSelections[key], ["A"], "a tap while sending changes nothing")
        XCTAssertNil(model.customAnswers[key], "typing while sending changes nothing")
        held.finish()
        _ = await submit.value
    }

    /// L8-10: the queue lists person-routed requests first, then the oldest, then by id (RN orderDecisionQueue,
    /// packages/client-runtime/src/state/decisionInbox.ts:416-438).
    func testQueueOrderMatchesRN() {
        let base = Date(timeIntervalSince1970: 1_800_000_000)
        let newer = ask("b-new", createdAt: base.addingTimeInterval(60))
        let older = ask("c-old", createdAt: base)
        let parent = ask("a-parent", routedToParent: true, createdAt: base.addingTimeInterval(-600))
        let tie = ask("a-tie", createdAt: base)
        XCTAssertEqual(inboxOrderedQueue([parent, newer, older, tie]).map(\.id), ["a-tie", "c-old", "b-new", "a-parent"])
    }

    /// L8-10: a row names its thread by the workspace's thread title, then the title the request carried, then "GOAT"
    /// (RN InboxThreadLabel, InboxTabScreen.tsx:112-115).
    func testThreadLabelPrefersTheWorkspaceThread() {
        let threads = [thread("t1", title: "Live title", machineID: "m", machineName: "m")]
        XCTAssertEqual(inboxThreadLabel(for: ask(threadTitle: "Carried"), threads: threads), "Live title")
        XCTAssertEqual(inboxThreadLabel(for: ask(threadID: "t9", threadTitle: "Carried"), threads: threads), "Carried")
        XCTAssertEqual(inboxThreadLabel(for: ask(threadID: "t9"), threads: threads), "GOAT")
    }

    // MARK: Bots (L8-12)

    private func rosterBot(
        activity: BotActivityState = .idle,
        needsYou: Bool = false,
        machineID: String = "env-1",
        asks: Int = 0,
        startedAt: Date? = nil,
        excerpt: String? = nil,
        role: String = ""
    ) -> BotRosterItem {
        BotRosterItem(
            id: "bot-m", name: "Member", roleSummary: role, machineID: machineID, activityState: activity,
            needsYou: needsYou, unreadCount: 0, activeThreadID: "thr-bot", ownedAskCount: asks,
            workingStartedAt: startedAt, latestAnswerExcerpt: excerpt
        )
    }

    /// The bot's line from host values, formatted here (RN botStatusLine, BotsTabScreen.rosterStatus.ts:67-127): the
    /// machine named by id from the workspace ("Paired machine" when unknown), the owned-ask count, the working time
    /// at the current minute, then the latest answer as one plain line.
    func testBotStatusLineFormatsHostValuesLikeRN() {
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        let machines = [machine("env-1", "Studio")]
        func line(_ bot: BotRosterItem, main: Bool = false) -> String {
            BotStatusLine.resolve(bot, isMain: main, now: now, machines: machines).subtitle
        }
        XCTAssertEqual(line(rosterBot(activity: .needsAttention)), "Needs you · Studio")
        XCTAssertEqual(line(rosterBot(activity: .needsAttention, machineID: "env-gone")), "Needs you · Paired machine")
        XCTAssertEqual(line(rosterBot(asks: 1)), "1 item needs you")
        XCTAssertEqual(line(rosterBot(activity: .working, asks: 3)), "3 items need you")
        XCTAssertEqual(line(rosterBot(activity: .working)), "Working · Studio")
        XCTAssertEqual(line(rosterBot(activity: .working, startedAt: now.addingTimeInterval(-30))), "Working · Studio")
        XCTAssertEqual(line(rosterBot(activity: .working, startedAt: now.addingTimeInterval(-5 * 60))), "Working 5m · Studio")
        XCTAssertEqual(line(rosterBot(activity: .working, startedAt: now.addingTimeInterval(-120 * 60))), "Working 2h · Studio")
        XCTAssertEqual(line(rosterBot(activity: .working, startedAt: now.addingTimeInterval(-125 * 60))), "Working 2h 5m · Studio")
        XCTAssertEqual(line(rosterBot(excerpt: "## Done\n- **Merged** [the PR](https://x) with `ci`")), "Done Merged the PR with ci")
        XCTAssertEqual(line(rosterBot(excerpt: "  "), main: true), "Main assistant")
        XCTAssertEqual(line(rosterBot(role: "Reviews pull requests")), "Reviews pull requests")
        XCTAssertEqual(line(rosterBot()), "Member bot")
        let working = BotStatusLine.resolve(rosterBot(activity: .working), isMain: false, now: now, machines: machines)
        XCTAssertTrue(working.working)
        XCTAssertFalse(working.needsYou)
        XCTAssertTrue(BotStatusLine.resolve(rosterBot(asks: 2), isMain: false, now: now, machines: machines).needsYou)
    }

    // MARK: GOAT Bot

    private let sources = GoatBotTriggerSources(
        machines: [GoatBotTriggerMachine(id: "m1", label: "mac studio"), GoatBotTriggerMachine(id: "m2", label: "laptop")],
        threads: [GoatBotTriggerThread(id: "t1", title: "Fix flaky checkout", machine: nil)]
    )

    /// P8A1-05: picking a machine closes the menu, though the inserted @handle still reads as a trigger
    /// (RN GoatBotComposer.tsx:219-237); typing a new trigger opens it again.
    func testPickingAMachineClosesTheMenu() async throws {
        let viewModel = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        viewModel.triggerSources = sources
        viewModel.composerText = "see @lap"
        let laptop = try XCTUnwrap(viewModel.composerSuggestions.first { $0.label == "laptop" })
        viewModel.pickSuggestion(laptop)
        XCTAssertEqual(viewModel.composerText, "see @laptop ")
        XCTAssertEqual(viewModel.composerSuggestions, [])
        viewModel.composerText = "see @laptop and @"
        XCTAssertFalse(viewModel.composerSuggestions.isEmpty)
    }

    /// P8A1-07: /clear is offered before the workspace has loaded; RN has trigger sources whenever the bot has a
    /// machine (useGoatBotTriggerSources.ts:106-117).
    func testClearIsOfferedBeforeTheWorkspaceLoads() async {
        let viewModel = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        viewModel.triggerSources = nil
        viewModel.composerText = "/"
        XCTAssertEqual(viewModel.composerSuggestions.map(\.label), ["/clear"])
    }

    /// P8A1-08: no header, chat tabs or composer until a bot is open (RN GoatBotRouteScreen.tsx:266-286).
    func testChatChromeWaitsForAnOpenBot() async {
        let service = ScriptedGoatBotService()
        let fresh = GoatBotFullViewModel(service: service)
        XCTAssertFalse(fresh.showsChatChrome, "nothing is open before loading")
        let empty = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService(bots: []))
        XCTAssertNil(empty.bot)
        XCTAssertFalse(empty.showsChatChrome, "an empty roster opens no bot")
        let loaded = await GoatBotFullTestHarness.loaded(service)
        XCTAssertTrue(loaded.showsChatChrome)
    }

    /// P8A2-04: the roster's machine is matched by id, so two machines with one name never swap bots
    /// (RN useMobileBotRoster.ts:534,555-577).
    func testRosterMachineIsMatchedByID() async {
        let twins = [
            GoatBotFullBot(id: "bot-review", name: "Review", machineName: "studio", machineID: "m1", isConnected: true,
                           chats: [GoatBotChat(id: "chat-1", title: "Review")]),
            GoatBotFullBot(id: "bot-review", name: "Review", machineName: "studio", machineID: "m2", isConnected: true,
                           chats: [GoatBotChat(id: "chat-2", title: "Review")]),
        ]
        let viewModel = GoatBotFullViewModel(service: ScriptedGoatBotService(bots: twins), clock: GoatBotFullFixtures.clock,
                                             now: { GoatBotFullFixtures.referenceDate })
        viewModel.requestedBotID = "bot-review"
        viewModel.requestedMachineID = "m2"
        await viewModel.start()
        await GoatBotFullTestHarness.settle(viewModel)
        XCTAssertEqual(viewModel.bot?.machineID, "m2")

        let missing = GoatBotFullViewModel(service: ScriptedGoatBotService(bots: twins), clock: GoatBotFullFixtures.clock,
                                           now: { GoatBotFullFixtures.referenceDate })
        missing.requestedBotID = "bot-review"
        missing.requestedMachineID = "m3"
        await missing.start()
        XCTAssertNil(missing.bot)
        XCTAssertTrue(missing.botUnavailable)
    }

    func testRosterRawBotIDMatchesOnlyItsScopedMachine() async {
        let bots = ["m1", "m2"].map { machine in
            GoatBotFullBot(id: HostScopedThreadID.format(environmentID: machine, threadID: "bot-review"),
                           name: "Review", machineName: machine, machineID: machine, isConnected: true,
                           chats: [GoatBotChat(id: "chat", title: "Review")])
        }
        let model = GoatBotFullViewModel(service: ScriptedGoatBotService(bots: bots), clock: GoatBotFullFixtures.clock,
                                         now: { GoatBotFullFixtures.referenceDate })
        model.requestedBotID = "bot-review"
        model.requestedMachineID = "m2"
        await model.start()
        XCTAssertEqual(model.bot?.id, "m2::bot-review")
    }

    /// P8A1-06: @ lists live threads only, names their machine from the workspace by id, and a thread on the bot's own
    /// machine needs no "(on …)" even when another machine shares its name (useGoatBotTriggerSources.ts:76-103).
    func testThreadSourcesSkipArchivedAndUseMachineIDs() async throws {
        let snapshot = WorkspaceSnapshot(
            accountInitials: "G", activeMachine: nil, machines: [machine("m1", "studio"), machine("m2", "studio")],
            bots: [],
            threads: [
                thread("t-live", title: "Live", machineID: "m2", machineName: "raw-host"),
                thread("t-old", title: "Old", machineID: "m1", machineName: "studio", archived: true),
            ],
            inboxItems: [], librarySections: []
        )
        let built = try XCTUnwrap(GoatBotRouteScreen.triggerSources(snapshot))
        XCTAssertEqual(built.threads.map(\.id), ["t-live"])
        XCTAssertEqual(built.threads.first?.machine, "studio")
        XCTAssertEqual(built.threads.first?.machineID, "m2")

        let viewModel = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService(bots: [
            GoatBotFullBot(id: "bot-goat", name: "GOAT Bot", machineName: "studio", machineID: "m1", isConnected: true,
                           chats: [GoatBotChat(id: "chat-main", title: "GOAT Bot")], isMain: true),
        ]))
        viewModel.triggerSources = built
        viewModel.composerText = "@Liv"
        XCTAssertEqual(viewModel.composerSuggestions.first?.description, "Thread · studio")
    }
}
