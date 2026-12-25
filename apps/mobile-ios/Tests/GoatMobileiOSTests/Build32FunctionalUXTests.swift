import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 32 lane L2: eight functional fixes from the Build 30 walkthrough.
@MainActor
final class Build32FunctionalUXTests: XCTestCase {
    private static let en = Locale(identifier: "en_US")
    private static let ko = Locale(identifier: "ko_KR")

    // MARK: P2-5 New bot colour

    func testANewBotIsSavedInTheColourItsPreviewShows() async {
        for shuffled in [false, true] {
            let model = NewBotSheetModel(
                openedOnMachineID: "mac-studio", machineName: "mac-studio",
                onlineMachines: [NewBotSheetModel.MachineChoice(id: "mac-studio", name: "mac-studio")], takenNames: []
            )
            if shuffled { model.shuffle(seed: "another") }
            let shown = model.colorHex
            var sent: [NewBotRequest] = []
            _ = await model.submit(using: { request in
                sent.append(request)
                return BotCreateResult(botID: "bot-new", machineID: request.machineID, sessionThreadID: nil)
            })
            XCTAssertEqual(sent.map(\.colorHex), [shown], "shuffled: \(shuffled)")
        }
    }

    // MARK: P2-6 Steer now

    private static let runningLines: [[String: Any]] = [
        ["seq": 1, "type": "thread.created", "at": "2026-12-22T01:00:01Z", "threadId": "thr-1"],
        ["seq": 2, "type": "input.accepted", "at": "2026-12-22T01:00:02Z", "inputId": "in_1", "text": "Build it", "from": "user", "mode": "followup"],
        ["seq": 3, "type": "run.started", "at": "2026-12-22T01:00:03Z", "runId": "run_1", "inputIds": ["in_1"]],
        ["seq": 4, "type": "input.delivered", "at": "2026-12-22T01:00:04Z", "inputId": "in_1", "runId": "run_1", "as": "turn", "outcome": "accepted"],
        ["seq": 5, "type": "item.completed", "at": "2026-12-22T01:00:05Z", "runId": "run_1", "item": [
            "id": "a1", "type": "assistant_message", "text": "On it", "streaming": false,
        ] as [String: Any]],
    ]

    private func sendRunningCard(_ host: SlowNetHost, canPromote: Bool?) {
        var card: [String: Any] = ["status": "running", "activeRunId": "run_1"]
        if let canPromote { card["canPromoteToSteer"] = canPromote }
        host.sendCard(card)
    }

    func testSteerNowFollowsWhatTheComputerSaysAboutTheTurn() async throws {
        let host = try await SlowNetHost()
        host.bridge.setLog(Self.runningLines)
        sendRunningCard(host, canPromote: false)
        let vm = host.screen()
        await vm.load()
        vm.draftText = "Also add tests"
        XCTAssertEqual(vm.runState.phase, .running)
        XCTAssertFalse(vm.runState.canSteer, "The agent takes no message during its turn")
        guard case .send(let queueOnly) = vm.trailingControl else { return XCTFail("\(vm.trailingControl)") }
        XCTAssertEqual(queueOnly.primaryMode, .queue)
        XCTAssertFalse(queueOnly.offersFollowUpChoice, "No Steer now in the menu")

        for canPromote in [true, nil] as [Bool?] {
            sendRunningCard(host, canPromote: canPromote)
            await vm.refreshSilently(afterSave: false)
            XCTAssertTrue(vm.runState.canSteer, "canPromoteToSteer: \(String(describing: canPromote))")
        }
    }

    func testAnOpenThreadHearsThatItsTurnCannotBeSteered() {
        XCTAssertTrue(ThreadTurnControlState(card: ["id": "t", "canPromoteToSteer": false]).hasLiveControl)
        XCTAssertFalse(ThreadTurnControlState(card: ["id": "t"]).hasLiveControl)
    }

    func testAfterASendTheCardDecidesAboutSteeringEitherWay() async throws {
        let suite = Build23ThreadDetailSteerSyncTests()
        let calls = Build23ThreadDetailSteerSyncTests.Calls()
        let host = try await suite.makeHost(lines: { [] }, calls: calls)
        let vm = await suite.openThread(host)
        // The host refuses while the turn starts, also for an agent that can be steered a moment later.
        suite.sendCard(host, ["canPromoteToSteer": false])
        vm.draftText = "Build it"
        let sent = await vm.sendDraft()
        XCTAssertTrue(sent, vm.sendErrorMessage ?? "")
        XCTAssertEqual(calls.named("send_input").count, 1)
        XCTAssertEqual(vm.runState.phase, .running)
        XCTAssertFalse(vm.runState.canSteer)
        for canPromote in [true, false, true] {
            suite.sendCard(host, ["canPromoteToSteer": canPromote])
            vm.applyTurnControl()
            XCTAssertEqual(vm.runState.canSteer, canPromote, "Without waiting for the next page")
        }
    }

    func testAThreadThatGathersFollowUpsKeepsDoingSoWithoutSteering() {
        func mode(collects: Bool) -> ComposerDispatchMode {
            ComposerSendPresentation.dispatchMode(
                ComposerTrailingControlInput(
                    draftIsEmpty: false, isStopping: false, run: ComposerRunState(phase: .running, canSteer: false, canStop: true),
                    followUp: .steer, isEditingQueuedMessage: false, isLocalCommand: false, deliveryDeferred: false, collectsFollowUps: collects
                ), action: .primary
            )
        }
        XCTAssertEqual(mode(collects: true), .auto)
        XCTAssertEqual(mode(collects: false), .queue)
    }

    // MARK: P2-7 One queued indicator

    func testAMessageWaitingForItsComputerShowsOneLocalizedIndicator() async throws {
        let host = try await SlowNetHost()
        await host.socketState("closed")
        let vm = host.screen()
        vm.draftText = "Run the tests"
        let queued = await vm.sendBeforeLoading()
        XCTAssertTrue(queued, vm.sendErrorMessage ?? "")
        XCTAssertEqual(vm.outboxEntries.count, 1)
        XCTAssertNil(vm.sendErrorMessage, "The queue strip says it; the composer adds no second notice")
        for locale in [Self.en, Self.ko] {
            XCTAssertEqual(vm.queuedOfflineNote(locale: locale), ThreadDetailCopy.queuedOffline("Studio", locale))
        }
    }

    func testAThreadWhoseConnectionJustDroppedSaysWhyItsMessageWaits() async throws {
        let host = try await SlowNetHost()
        host.bridge.setLog(SlowNetHost.messages(1...2))
        let vm = host.screen()
        await vm.load()
        await host.socketState("closed")
        XCTAssertNotEqual(vm.linkState, .offline, "The header waits a few seconds before it says so")
        vm.outboxEntries = [OutboxMessageEntry(id: "o1", threadID: SlowNetHost.threadID, text: "Hi")]
        XCTAssertNotNil(vm.queuedOfflineNote(locale: Self.en))
    }

    func testTheFloatingControlHasNoQueuedCountOfItsOwn() throws {
        let capsule = try Self.source("Features/Threads/Agents/SubagentFloatingCapsuleView.swift")
        XCTAssertFalse(capsule.contains(" queued\""), "The queue strip is the one queued indicator")
        XCTAssertFalse(try Self.source("Features/Threads/Detail/ThreadDetailView.swift").contains("input.queuedCount"))
    }

    func testTheQueueStripHasNoEnglishOnlyText() throws {
        let strip = try Self.source("Features/Threads/Detail/ThreadQueueStripView.swift")
        for text in ["Waiting in outbox", "\"Failed to send\"", "\"Queued attachment\"", "\"Queued message\"", "label: \"", "accessibilityLabel(\""] {
            XCTAssertFalse(strip.contains(text), text)
        }
    }

    // MARK: P2-9 Removing a machine

    func testRemovingAMachineClosesItsPageAndARefusalKeepsIt() async throws {
        let client = RemovableMachines()
        let model = SettingsMachineDetailViewModel(environmentID: "studio", client: client, onRemoved: { _ in })
        await model.load()
        model.requestRemove()
        let prompt = try XCTUnwrap(model.removePrompt)
        client.refuses = true
        let refused = await model.confirmRemove(prompt)
        XCTAssertFalse(refused)
        XCTAssertNotNil(model.actionError)
        client.refuses = false
        let removed = await model.confirmRemove(prompt)
        XCTAssertTrue(removed)
        let page = try Self.source("Features/Settings/Machines/SettingsMachineDetailPage.swift")
        XCTAssertTrue(page.contains("if await model.confirmRemove(prompt), navigator?.closeMachinePage(environmentID: prompt.machineID) != true { dismiss() }"))
    }

    func testTheRemovedMachinesPageGivesWayToTheList() {
        let registry = GoatDestinationRegistry()
        for name in [GoatRouteName.settings, .settingsEnvironments, .settingsEnvironmentDetail, .settingsMemory, .settingsProviderAccounts] { registry.register(name) { _ in Text(name.rawValue) } }
        let navigator = GoatNavigator(registry: registry, onUnregisteredRoute: { _ in })
        let list = GoatRoute.settingsPage(.settingsEnvironments, .none), page = GoatRoute.settingsEnvironmentDetail(environmentId: "studio")
        navigator.path = [list, page]
        XCTAssertTrue(navigator.closeMachinePage(environmentID: "studio"))
        XCTAssertEqual(navigator.path, [list])
        navigator.path = [page]
        XCTAssertTrue(navigator.closeMachinePage(environmentID: "studio"))
        XCTAssertEqual(navigator.path, [list], "Opened from a link, or the iPad column's own page")
        navigator.path = [.settingsPage(.settingsMemory, .none), page]
        XCTAssertTrue(navigator.closeMachinePage(environmentID: "studio"))
        XCTAssertEqual(navigator.path, [list], "The page under it can belong to the same machine")
        navigator.path = [list, page, .settingsPage(.settingsProviderAccounts, .none), page]
        XCTAssertTrue(navigator.closeMachinePage(environmentID: "studio"))
        XCTAssertEqual(navigator.path, [list], "No page of the removed machine stays")
        navigator.path = [list, .settingsEnvironmentDetail(environmentId: "mini")]
        XCTAssertFalse(navigator.closeMachinePage(environmentID: "studio"))
        XCTAssertEqual(navigator.path.count, 2)
    }

    // MARK: P3-3 A paired computer is not this device

    func testThePairedComputerIsNamedWithoutThisComputer() async throws {
        let host = try await SlowNetHost()
        host.emit(["type": "settings", "settings": ["defaultExecutionMachine": "last"]])
        await host.client.waitForDrainIdle()
        let snapshot = try await host.client.loadHostExecutionSnapshot(environmentID: "env-1")
        XCTAssertEqual(snapshot.choices.map(\.label).last, "Studio")
        XCTAssertFalse(snapshot.choices.contains { $0.label.contains("(") }, "\(snapshot.choices)")
    }

    // MARK: P3-4 The memory folder the computer reports

    func testTheMemoryPathComesFromTheComputer() throws {
        let wire: [String: Any] = [
            "enabled": true, "syncEnabled": true, "deviceId": "d", "fileCount": 1, "conflictCount": 0, "tombstoneCount": 0,
            "updatedAt": "now", "memoryRootPath": "/srv/goat/memory",
        ]
        let status: GoatCoreMemoryStatus = try LiveGoatCoreClient.decodeMemory(wire)
        XCTAssertEqual(HostMemoryStatusSnapshot(status).rootPath, "/srv/goat/memory")
        let older: GoatCoreMemoryStatus = try LiveGoatCoreClient.decodeMemory(wire.merging(["memoryRootPath": " "]) { _, new in new })
        XCTAssertNil(HostMemoryStatusSnapshot(older).rootPath)

        let model = LibraryTabModel(store: InMemoryLibraryMachineStore())
        let mac = MachineSummary(id: "mac", name: "Studio", transportLabel: "", status: .online, activeThreadCount: 0)
        XCTAssertEqual(model.pathLabel(segment: .memory, machine: mac), "~/.goat2/memory · \(mac.name)")
        model.noteMemoryRoot("/srv/goat/memory", machineID: mac.id)
        XCTAssertEqual(model.pathLabel(segment: .memory, machine: mac), "/srv/goat/memory · \(mac.name)")
        model.noteMemoryRoot(nil, machineID: mac.id)
        XCTAssertEqual(model.pathLabel(segment: .memory, machine: mac), "/srv/goat/memory · \(mac.name)", "Kept while the computer is away")
        model.noteMemoryRoot("/other", machineID: "another")
        XCTAssertEqual(model.pathLabel(segment: .memory, machine: mac), "/srv/goat/memory · \(mac.name)")
    }

    func testTheMemoryCardsNameTheReportedFolderInEveryLanguage() {
        for locale in GoatSupportedLocale.allCases.map({ Locale(identifier: $0.rawValue) }) {
            let offline = HostMemoryCopy.offline(root: "/srv/goat/memory", locale: locale)
            let empty = HostMemoryCopy.empty(machine: "Studio", root: "/srv/goat/memory", locale: locale)
            for text in [offline, empty] {
                XCTAssertTrue(text.contains("/srv/goat/memory"), text)
                XCTAssertFalse(text.contains("~/.goat2/memory"), text)
            }
            XCTAssertTrue(HostMemoryCopy.offline(root: nil, locale: locale).contains("~/.goat2/memory"))
        }
    }

    // MARK: P3-7 Header

    func testTheHeaderNamesTheMachineOnce() {
        let snapshot = ThreadChromeSnapshot(threadID: "t")
        func line(_ project: String?, _ machine: String, title: String) -> String? {
            ThreadHeaderLogic.subtitle(snapshot: snapshot, projectLabel: project, machineName: machine, title: title)
        }
        XCTAssertNil(line(nil, "mac-studio", title: "mac-studio"), "A missing thread is titled after its machine")
        XCTAssertEqual(line("goat", "mac-studio", title: "goat"), "mac-studio")
        XCTAssertEqual(line("goat", "mac-studio", title: "Fix login"), "goat · mac-studio")
        var syncing = snapshot
        syncing.syncLabel = "mac-studio · Offline"
        XCTAssertEqual(ThreadHeaderLogic.subtitle(snapshot: syncing, projectLabel: nil, machineName: "mac-studio", title: "mac-studio"), "Offline")
        XCTAssertEqual(ThreadHeaderLogic.subtitle(snapshot: syncing, projectLabel: nil, machineName: "mac-studio", title: "Fix login"), "mac-studio · Offline")
    }

    // MARK: P3-9 Optional questions

    private func ask(_ questions: [InboxQuestion]) -> InboxDecisionItem {
        InboxDecisionItem(id: "ask-1", threadID: "t", kind: .userInput, title: "Pick", summary: "", requiresBiometricApproval: false,
                          machineID: "m", questions: questions)
    }

    func testAnOptionalNoteDoesNotHoldBackTheAnswer() {
        let pick = InboxQuestion(id: "pick", question: "Which?", options: [InboxQuestionOption(label: "A")], allowsCustomAnswer: true)
        let note = InboxQuestion(id: "note", question: "Anything else?", allowsCustomAnswer: true, required: false)
        let mustType = InboxQuestion(id: "why", question: "Why?", allowsCustomAnswer: true)
        let chosen = [InboxViewModel.draftKey(itemID: "ask-1", questionID: "pick"): Set(["A"])]
        XCTAssertEqual(inboxAnswerPayload(for: ask([pick, note]), selections: chosen, customAnswers: [:]), ["pick": .text("A")])
        XCTAssertEqual(
            inboxAnswerPayload(for: ask([pick, note]), selections: chosen,
                               customAnswers: [InboxViewModel.draftKey(itemID: "ask-1", questionID: "note"): "Soon"]),
            ["pick": .text("A"), "note": .text("Soon")]
        )
        XCTAssertNil(inboxAnswerPayload(for: ask([pick, note]), selections: [:], customAnswers: [:]), "The required question still needs an answer")
        XCTAssertNil(inboxAnswerPayload(for: ask([pick, mustType]), selections: chosen, customAnswers: [:]), "Required free text still needs words")
        XCTAssertNil(inboxAnswerPayload(for: ask([note]), selections: [:], customAnswers: [:]), "Nothing answered is nothing to send")
    }

    func testTheInboxReadsWhichQuestionsAreOptional() throws {
        let (item, _) = try XCTUnwrap(LiveGoatCoreClientFrames().parseDecisionItem([
            "id": "ask-1", "source": "pending_request", "kind": "question", "status": "open",
            "pending": ["threadId": "t", "requestId": "ask-1", "questions": [
                ["id": "pick", "question": "Which?", "options": [["label": "A"]]],
                ["id": "note", "question": "Anything else?", "required": false],
            ] as [[String: Any]]] as [String: Any],
        ], environmentID: "env-1", envName: "Studio", nowMs: 0))
        XCTAssertEqual(item.questions.map(\.required), [true, false])
        let saved = Data(#"{"id":"q","question":"Q","options":[],"multiSelect":false,"allowsCustomAnswer":true}"#.utf8)
        XCTAssertTrue(try JSONDecoder().decode(InboxQuestion.self, from: saved).required, "Saved by an older app")
        let optional = InboxQuestion(id: "q", question: "Q", required: false)
        XCTAssertEqual(try JSONDecoder().decode(InboxQuestion.self, from: JSONEncoder().encode(optional)), optional)
    }

    private static func source(_ path: String, filePath: String = #filePath) throws -> String {
        let root = URL(fileURLWithPath: filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        return try String(contentsOf: root.appendingPathComponent("Sources/" + path), encoding: .utf8)
    }
}

@MainActor
private final class RemovableMachines: SettingsMachinesClienting {
    var refuses = false
    func loadMachines() async throws -> [SettingsMachineRecord] { [SettingsMachineRecord(id: "studio", label: "Mac Studio", status: .online)] }
    func removeMachine(id: String) async throws {
        if refuses { throw GoatCoreError.rpcFailure(message: "Unlock the phone and try again.") }
    }
    func reconnectMachine(id: String) async throws -> SettingsMachineRecord { SettingsMachineRecord(id: id, label: id, status: .online) }
}
