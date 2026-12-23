import XCTest
@testable import GoatMobileiOSCore

/// Every composer other than the thread's own, and the files their drafts live in.
@MainActor
final class SecretWaysOutTests: XCTestCase {
    private let key = "sk-" + ["Ab3De5Gh", "7Jk9Mn2P", "q4Rs6Tu8"].joined()
    private var directory = URL(fileURLWithPath: "/")
    private var state: ComposerSecretState { .shared }

    override func setUp() async throws {
        directory = FileManager.default.temporaryDirectory.appendingPathComponent("sv4a-ways-\(UUID().uuidString)")
    }

    override func tearDown() async throws { try? FileManager.default.removeItem(at: directory) }

    private func files() -> String {
        let urls = FileManager.default.enumerator(at: directory, includingPropertiesForKeys: nil)?.compactMap { $0 as? URL } ?? []
        return urls.compactMap { try? String(contentsOf: $0, encoding: .utf8) }.joined()
    }

    func testANewTaskKeepsAKeyOffTheDiskAndAsksBeforeSendingIt() async throws {
        let client = PreviewGoatCoreClient()
        let store = NewTaskDraftStore(fileURL: directory.appendingPathComponent("tasks.json"), scheduler: { _, work in work() })
        let flow = NewTaskFlowStore(client: client, store: store)
        await flow.loadContext()
        let id = "d-\(UUID().uuidString)"
        flow.store.update(id) { $0.environmentId = "mac-studio"; $0.projectId = "proj-goat"; $0.text = "키는 \(self.key)" }
        try flow.store.flushNow()
        XCTAssertTrue(files().contains("키는 API_KEY"))
        XCTAssertFalse(files().contains(key))
        let model = NewTaskDraftViewModel(draftId: id, flow: flow, onOpenThread: { _ in }, makeID: { UUID().uuidString })
        XCTAssertEqual(model.text, "키는 \(key)", "the editor keeps what the person typed")
        let first = await model.send()
        XCTAssertNil(first)
        XCTAssertEqual(state.warning(in: model.secretScope), .found)
        XCTAssertTrue(client.enqueuedNewThreadMessageIDs.isEmpty)
        state.approve(model.text, in: model.secretScope)
        let second = await model.send()
        XCTAssertNotNil(second)
        XCTAssertEqual(client.enqueuedNewThreadMessageIDs.count, 1)
    }

    func testABotChatAsksBeforeSendingAKey() async {
        let model = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        for text in ["키는 \(key)", "/x \(key)"] {
            model.composerText = text
            model.sendWithComposerTriggers()
            XCTAssertEqual(state.warning(in: model.secretScope), .found)
            XCTAssertEqual(model.composerText, text, "nothing left the composer")
            state.dismissWarning(model.secretScope)
        }
        model.composerText = "키는 \(key)"
        state.approve(model.composerText, in: model.secretScope)
        model.sendWithComposerTriggers()
        XCTAssertEqual(model.composerText, "")
    }

    func testAnOldDraftIsCleanedWhenItsThreadOpens() async throws {
        let url = directory.appendingPathComponent("drafts.json")
        func store() -> ComposerDraftStore { ComposerDraftStore(fileURL: url, scheduler: { _, work in work() }) }
        let threadKey = ComposerDraftStore.key(environmentID: nil, threadID: "thr-ios-scaffold")
        let first = store()
        first.setDraft("MARKER", attachments: [], for: threadKey)
        first.flush()
        let written = try String(contentsOf: url, encoding: .utf8)
        try written.replacingOccurrences(of: "MARKER", with: "키는 \(key)").write(to: url, atomically: true, encoding: .utf8)
        let model = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: nil, client: PreviewGoatCoreClient(), draftStore: store())
        model.flushDraft()
        XCTAssertEqual(model.draftText, "키는 \(key)")
        XCTAssertFalse(files().contains(key))
        let fork = store()
        fork.setDraft("fork \(key)", attachments: [], for: "other")
        fork.flush()
        XCTAssertFalse(files().contains(key), "every caller of the store is covered")
    }

    func testASubmittedTaskKeepsItsKeyOffTheDiskAndStillCountsAsSent() throws {
        let url = directory.appendingPathComponent("tasks.json")
        func store() -> NewTaskDraftStore { NewTaskDraftStore(fileURL: url, scheduler: { _, work in work() }) }
        let first = store()
        first.update("d") { $0.text = "키는 \(self.key)" }
        _ = try first.beginSubmission("d", threadId: "t", commandId: "c", messageId: "m", createdAt: Date(timeIntervalSince1970: 1))
        XCTAssertFalse(files().contains(key))
        // The app ended before the draft was cleared. The task exists, so the draft must go.
        let restarted = store()
        XCTAssertTrue(restarted.completeSubmission("d", messageId: "m"))
        XCTAssertTrue(restarted.records.isEmpty)
    }

    func testEveryOldDraftIsCleanedOnce() throws {
        let url = directory.appendingPathComponent("drafts.json")
        func store() -> ComposerDraftStore { ComposerDraftStore(fileURL: url, scheduler: { _, work in work() }) }
        let first = store()
        first.setDraft("MARKER", attachments: [], for: "never-opened")
        first.flush()
        let written = try String(contentsOf: url, encoding: .utf8)
        try written.replacingOccurrences(of: "MARKER", with: "키는 \(key)").write(to: url, atomically: true, encoding: .utf8)
        _ = store()
        XCTAssertFalse(files().contains(key))
        XCTAssertTrue(files().contains("키는 API_KEY"))
    }

    func testATypedAnswerAsksBeforeAKeyGoesOut() {
        let scope = SecretAnswerText.scope("q-\(UUID().uuidString)", in: "thread")
        let answers: [String: ThreadUserInputAnswer] = ["a": .text("그냥 답"), "b": .text("키는 \(key)"), "c": .choices(["x"])]
        XCTAssertTrue(SecretAnswerText.allows(["a": .text("그냥 답")], in: scope))
        XCTAssertFalse(SecretAnswerText.allows(answers, in: scope))
        XCTAssertEqual(state.warning(in: scope), .found)
        state.approve(SecretAnswerText.joined(answers), in: scope)
        XCTAssertFalse(SecretAnswerText.allows(["b": .text("키는 \(key)x")], in: scope), "another text asks again")
        state.approve(SecretAnswerText.joined(answers), in: scope)
        XCTAssertTrue(SecretAnswerText.allows(answers, in: scope))
        XCTAssertEqual(SecretAnswerText.withoutKeys("키는 \(key)"), "키는 API_KEY")
        state.dismissWarning(scope)
    }

    func testTheInboxAsksBeforeATypedAnswerCarriesAKey() async {
        let id = "ask-\(UUID().uuidString)", scope = SecretAnswerText.scope(id, in: "inbox")
        let item = InboxDecisionItem(
            id: id, threadID: "t", kind: .userInput, title: "Pick", summary: "", requiresBiometricApproval: false, machineID: "m",
            questions: [InboxQuestion(id: "q", question: "Which?", options: [InboxQuestionOption(label: "A")], allowsCustomAnswer: true)]
        )
        var answers = 0
        let routes = InboxRoutes(
            openDecisionInbox: nil, openMachines: nil, openAddEnvironment: nil, openThread: { _, _ in }, machineFilterID: { nil },
            answerUserInput: { _, _ in answers += 1 }, answerSecretRequest: nil, respondHandoff: nil
        )
        let model = InboxViewModel()
        model.setCustomAnswer(itemID: id, question: item.questions[0], text: "키는 \(key)")
        let first = await model.submitAnswers(item: item, routes: routes)
        XCTAssertFalse(first)
        XCTAssertEqual(answers, 0)
        XCTAssertEqual(state.warning(in: scope), .found)
        state.approve("키는 \(key)", in: scope)
        let second = await model.submitAnswers(item: item, routes: routes)
        XCTAssertTrue(second)
        XCTAssertEqual(answers, 1)
    }

    func testABotQuestionAsksBeforeATypedAnswerCarriesAKey() async {
        let model = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        let question = ThreadUserInputQuestion(
            id: "q", header: "", question: "Which key?", options: [], multiSelect: false, allowCustomAnswer: true, required: true
        )
        let request = GoatBotQuestionRequest(
            requestID: "req-key", kind: .question, questions: [question], dismissible: true, canRespond: true, canOperate: true
        )
        model.questions = [request]
        model.setQuestionCustomAnswer(requestID: "req-key", questionID: "q", text: "키는 \(key)")
        await model.submitQuestion(request)
        XCTAssertEqual(state.warning(in: model.questionSecretScope("req-key")), .found)
        XCTAssertNil(model.questionErrors["req-key"], "the bot's machine was not called")
        XCTAssertEqual(model.questions.count, 1)
        model.hideKeysInQuestion("req-key")
        XCTAssertEqual(model.questionDrafts["req-key"]?["q"]?.customAnswer, "키는 API_KEY")
        state.dismissWarning(model.questionSecretScope("req-key"))
    }

    func testPlanFeedbackAndCardsNeverCarryAKeyUnasked() async {
        let model = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: nil, client: PreviewGoatCoreClient(), draftStore: nil)
        await model.load()
        let count = model.messages.count
        let card = await model.sendCardPrompt("키는 \(key)")
        XCTAssertFalse(card)
        XCTAssertNotNil(model.sendErrorMessage)
        XCTAssertFalse(model.sendErrorMessage?.contains(key) ?? true)
        let plan = ThreadProposedPlanCard(planID: "plan-\(UUID().uuidString)", title: "Plan", markdown: "x")
        let revised = await model.rejectOrReviseProposedPlan(plan, feedback: "키는 \(key)")
        XCTAssertFalse(revised)
        XCTAssertEqual(state.warning(in: SecretAnswerText.scope(plan.planID, in: "plan")), .found)
        XCTAssertEqual(model.messages.count, count)
        state.dismissWarning(SecretAnswerText.scope(plan.planID, in: "plan"))
    }

    func testAnOldNewTaskDraftIsCleanedWithoutAnEdit() throws {
        let url = directory.appendingPathComponent("tasks.json")
        func store() -> NewTaskDraftStore { NewTaskDraftStore(fileURL: url, scheduler: { _, work in work() }) }
        let first = store()
        first.update("d") { $0.text = "MARKER" }
        try first.flushNow()
        let written = try String(contentsOf: url, encoding: .utf8)
        try written.replacingOccurrences(of: "MARKER", with: "키는 \(key)").write(to: url, atomically: true, encoding: .utf8)
        _ = store()
        XCTAssertFalse(files().contains(key))
        XCTAssertTrue(files().contains("키는 API_KEY"))
    }

    func testANotificationReplyNeverCarriesAKey() async {
        let client = PreviewGoatCoreClient()
        let outcome = await InteractiveNotificationActionCoordinator.handleAction(
            actionIdentifier: InteractiveNotificationActionCoordinator.replyActionIdentifier, userText: "키는 \(key)",
            userInfo: ["threadId": "thr-ios-scaffold"], client: client
        )
        guard case .rejected(let reason) = outcome else { return XCTFail("\(outcome)") }
        XCTAssertFalse(reason.contains(key))
        XCTAssertTrue(InteractiveNotificationActionCoordinator.keyRefusals.remove("thr-ios-scaffold"), "the follow-up says why")
        XCTAssertFalse(InteractiveNotificationActionCoordinator.keyRefusals.remove("thr-ios-scaffold"))
    }

    func testAnAnswerNeverMovesToAnotherConnection() async throws {
        let bridge = FakeNativeClientBridge()
        let machines = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        machines.savePairedMachines([PersistedPairedMachineRecord(
            environmentID: "env-1", nodeID: "node-1", displayName: "My Mac",
            remoteNoisePubB64: Data(repeating: 0x42, count: 32).base64EncodedString(),
            relays: [], direct: [], hostAddress: "", routeKindRaw: "tailscale_direct"
        )])
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: machines, enableNetworkMonitor: false)
        _ = try await client.loadWorkspaceSnapshot()
        bridge.rpcResponder = { _, _ in (true, "{}", nil) }
        let choice = VaultChoiceItem(id: "sec_1", name: "Key")
        let check = try await client.openSecretIntake(threadID: "env-1::thr-1", requestID: "r1")
        XCTAssertEqual(check.reply, .notReported)
        XCTAssertEqual(check.machineName, "My Mac", "the name this phone paired")
        let pin = try XCTUnwrap(check.pin)
        XCTAssertNotNil(pin.socketID)
        for moved in [SecretRoutePin(environmentID: "env-1", nodeID: nil, socketID: "gone"), SecretRoutePin(environmentID: "env-1", nodeID: nil, socketID: nil),
                      SecretRoutePin(environmentID: "hub", nodeID: nil, socketID: nil),
                      SecretRoutePin(environmentID: "env-1", nodeID: "other", socketID: pin.socketID)] {
            do {
                try await client.answerThreadSecretRequest(threadID: "env-1::thr-1", requestID: "r1", choice: choice, pin: moved)
                XCTFail("sent over another connection")
            } catch { XCTAssertTrue(error is SecretRouteMoved) }
            let saved = await client.createVaultSecret(threadID: "env-1::thr-1", name: "K", marker: "m", value: SecretBytes("v"), pin: moved)
            XCTAssertEqual(saved, .routeMoved)
        }
        XCTAssertTrue(bridge.recordedRPCs.allSatisfy { !["answer_secret_request", "create_secret"].contains($0.method) })
        try await client.answerThreadSecretRequest(threadID: "env-1::thr-1", requestID: "r1", choice: choice, pin: pin)
        XCTAssertEqual(bridge.recordedRPCs.filter { $0.method == "answer_secret_request" }.count, 1)
    }
}
