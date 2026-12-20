import XCTest
@testable import GoatMobileiOSCore

private struct QuestionTestAuthorizer: BiometricApprovalAuthorizer {
    let outcome: BiometricAuthorizationOutcome
    func authorizeApproval(reason: String) async -> BiometricAuthorizationOutcome { outcome }
}

/// TICKET-10: pending questions with several questions, multi-select and option values (RN
/// `PendingUserInputCard.tsx`, `PendingUserInputBody.tsx`, `packages/goat2-client/src/shared/userInputDraft.ts`), and
/// approval choices that keep every provider decision apart (`packages/contracts/src/providerPolicy.ts:50-56`).
final class ThreadPendingQuestionsTests: XCTestCase {
    private let scope = ThreadUserInputQuestion(
        id: "scope", header: "Access group", question: "Which targets?",
        options: [
            ThreadUserInputOption(label: "App", value: "app"),
            ThreadUserInputOption(label: "Widget", value: "widget"),
            ThreadUserInputOption(label: "Share extension"),
        ],
        multiSelect: true, allowCustomAnswer: false
    )
    private let timing = ThreadUserInputQuestion(
        id: "timing", header: "Rollout", question: "When?",
        options: [ThreadUserInputOption(label: "Next TestFlight", value: "testflight"), ThreadUserInputOption(label: "After review", value: "after-review")]
    )
    private let note = ThreadUserInputQuestion(id: "note", header: "Note", question: "Anything else?", options: [], required: false)

    private func request(dismissible: Bool = true) -> ThreadAskRequestCard {
        ThreadAskRequestCard(decisionID: "dec-q", questions: [scope, timing, note], dismissible: dismissible)
    }

    @MainActor
    private func loadedViewModel(
        request: ThreadAskRequestCard? = nil,
        approval: ThreadInlineApprovalCard? = nil,
        authorizer: BiometricAuthorizationOutcome = .authorized
    ) async -> (ThreadDetailViewModel, TestGoatCoreClient) {
        let message = ThreadMessageItem(
            id: "m1", role: .assistant, authorLabel: "GOAT", body: "Needs you.", timestampLabel: "9:41", isStreaming: false,
            inlineApproval: approval, askRequest: request
        )
        let client = TestGoatCoreClient(messagesByThreadID: ["thr-keychain": [message]])
        let viewModel = ThreadDetailViewModel(
            threadID: "thr-keychain", machineID: nil, client: client,
            biometricAuthorizer: QuestionTestAuthorizer(outcome: authorizer)
        )
        await viewModel.load()
        return (viewModel, client)
    }

    // MARK: Answer rules

    func testEachQuestionKeepsItsOwnAnswerAndOptionsSendTheirValues() {
        var drafts: [String: ThreadUserInputDraftAnswer] = [:]
        drafts["scope"] = ThreadUserInputDraft.toggling("app", in: scope, draft: drafts["scope"])
        XCTAssertNil(ThreadUserInputDraft.answers(for: [scope, timing, note], drafts: drafts), "Rollout still needs an answer")
        drafts["timing"] = ThreadUserInputDraft.toggling("after-review", in: timing, draft: drafts["timing"])
        XCTAssertEqual(
            ThreadUserInputDraft.answers(for: [scope, timing, note], drafts: drafts),
            ["scope": .choices(["app"]), "timing": .text("after-review")],
            "the optional note gets no entry; each answer stays under its own question"
        )
        // An option without a value sends its trimmed label.
        drafts["scope"] = ThreadUserInputDraft.toggling("Share extension", in: scope, draft: drafts["scope"])
        XCTAssertEqual(ThreadUserInputDraft.answer(for: scope, draft: drafts["scope"]), .choices(["app", "Share extension"]))
        // The closed line shows labels, never the values sent.
        XCTAssertEqual(
            ThreadUserInputDraft.summary(of: ["scope": .choices(["app", "widget"]), "timing": .text("after-review")], questions: [scope, timing]),
            "App, Widget; After review"
        )
    }

    func testMultiSelectTogglesAndSingleChoiceKeepsASecondTap() {
        var draft = ThreadUserInputDraft.toggling("app", in: scope, draft: nil)
        draft = ThreadUserInputDraft.toggling("widget", in: scope, draft: draft)
        XCTAssertEqual(draft.selectedOptionValues, ["app", "widget"])
        draft = ThreadUserInputDraft.toggling("app", in: scope, draft: draft)
        XCTAssertEqual(draft.selectedOptionValues, ["widget"], "a second tap on a multi-select option clears it")
        XCTAssertEqual(ThreadUserInputDraft.toggling("not-offered", in: scope, draft: draft), draft)

        let picked = ThreadUserInputDraft.toggling("testflight", in: timing, draft: nil)
        XCTAssertEqual(ThreadUserInputDraft.toggling("testflight", in: timing, draft: picked).selectedOptionValues, ["testflight"],
                       "RN selects again on a second tap of a single choice; it does not clear it")
    }

    func testTypedTextAndOptionsReplaceEachOther() {
        let picked = ThreadUserInputDraft.toggling("testflight", in: timing, draft: nil)
        let typed = ThreadUserInputDraft.settingCustomAnswer("Friday", for: timing, draft: picked)
        XCTAssertEqual(ThreadUserInputDraft.answer(for: timing, draft: typed), .text("Friday"))
        XCTAssertFalse(ThreadUserInputDraft.isSelected("testflight", in: timing, draft: typed))
        let repicked = ThreadUserInputDraft.toggling("after-review", in: timing, draft: typed)
        XCTAssertEqual(ThreadUserInputDraft.answer(for: timing, draft: repicked), .text("after-review"))
        // A question that takes only its options ignores typing.
        XCTAssertEqual(ThreadUserInputDraft.settingCustomAnswer("both", for: scope, draft: nil), ThreadUserInputDraftAnswer())
    }

    // MARK: Submit and dismiss

    @MainActor
    func testALaggingRefreshKeepsTheAnsweredRequestLockedOnEveryScreen() async throws {
        let (viewModel, client) = await loadedViewModel(request: request())
        guard case .loaded(let before) = viewModel.loadState else { return XCTFail("thread did not load") }
        client.frozenThreadDetail = before
        let answers: [String: ThreadUserInputAnswer] = ["scope": .choices(["app"]), "timing": .text("testflight")]
        let sent = await viewModel.answerPendingQuestion(decisionID: "dec-q", answers: answers)
        XCTAssertTrue(sent)
        XCTAssertEqual(ThreadPendingRequests.questions(in: viewModel.messages).map(\.decisionID), ["dec-q"], "the lagging update still lists it")
        XCTAssertTrue(viewModel.isDecisionBusy("dec-q"))
        let second = await viewModel.answerPendingQuestion(decisionID: "dec-q", answers: answers)
        XCTAssertFalse(second)

        let otherScreen = ThreadDetailViewModel(threadID: "thr-keychain", machineID: nil, client: client)
        await otherScreen.load()
        XCTAssertTrue(otherScreen.isDecisionBusy("dec-q"), "another screen on the same thread sees the lock")
        let third = await otherScreen.answerPendingQuestion(decisionID: "dec-q", answers: answers)
        XCTAssertFalse(third)
        XCTAssertEqual(client.answeredDecisions.count, 1)

        client.frozenThreadDetail = nil
        await viewModel.refreshSilently()
        XCTAssertTrue(ThreadPendingRequests.questions(in: viewModel.messages).isEmpty)
        XCTAssertFalse(otherScreen.isDecisionBusy("dec-q"), "the update that drops the request releases the lock")
    }

    func testAnInitialAnswerSeedsTheFieldAndIsSentExactlyAsEdited() {
        let message = ThreadUserInputQuestion(
            id: "msg", header: "Commit", question: "Edit the message",
            options: [ThreadUserInputOption(label: "Use as is", value: "as-is")], initialAnswer: "  Proposed message\n"
        )
        let seeded = ThreadUserInputDraft.seeded([message, timing], drafts: [:])
        XCTAssertEqual(seeded["msg"]?.customAnswer, "  Proposed message\n")
        XCTAssertNil(seeded["timing"], "a question without an initial answer starts empty")
        XCTAssertEqual(ThreadUserInputDraft.answer(for: message, draft: seeded["msg"]), .text("  Proposed message\n"), "whitespace is kept")
        let cleared = ThreadUserInputDraft.settingCustomAnswer("", for: message, draft: seeded["msg"])
        XCTAssertEqual(ThreadUserInputDraft.answer(for: message, draft: cleared), .text(""), "an emptied field still answers")
        let picked = ThreadUserInputDraft.toggling("as-is", in: message, draft: cleared)
        XCTAssertEqual(ThreadUserInputDraft.answer(for: message, draft: picked), .text("as-is"))
        let typedAfterPick = ThreadUserInputDraft.settingCustomAnswer("", for: message, draft: picked)
        XCTAssertEqual(typedAfterPick.selectedOptionValues, [], "editing the field of a seeded question drops the picked option")
        XCTAssertEqual(ThreadUserInputDraft.seeded([message], drafts: ["msg": cleared])["msg"], cleared, "a draft already typed is kept")
    }

    /// Live run (#6568 round 3): after Submit the card came back with nothing selected. RN keeps an accepted answer locked
    /// with its drafts until the projection drops the request (`use-selected-thread-requests.ts:465-491`; drafts go on
    /// resolution, `:94-108`, or on dismiss, `:509-519`), so the card shows what was sent while it waits.
    @MainActor
    func testASubmittedAnswerStaysSelectedUntilTheRequestResolves() async throws {
        let (viewModel, client) = await loadedViewModel(request: request())
        guard case .loaded(let before) = viewModel.loadState else { return XCTFail("thread did not load") }
        client.frozenThreadDetail = before
        let drafts: [String: ThreadUserInputDraftAnswer] = [
            "scope": ThreadUserInputDraftAnswer(selectedOptionValues: ["app"]),
            "timing": ThreadUserInputDraftAnswer(selectedOptionValues: ["testflight"]),
        ]
        viewModel.pendingQuestionDrafts["dec-q"] = drafts
        let sent = await viewModel.answerPendingQuestion(decisionID: "dec-q", answers: ["scope": .choices(["app"]), "timing": .text("testflight")])
        XCTAssertTrue(sent)
        XCTAssertEqual(ThreadPendingRequests.questions(in: viewModel.messages).map(\.decisionID), ["dec-q"], "the lagging update still lists it")
        XCTAssertTrue(viewModel.isDecisionBusy("dec-q"), "locked")
        XCTAssertEqual(viewModel.pendingQuestionDrafts["dec-q"], drafts, "the card still shows what was sent")

        client.frozenThreadDetail = nil
        await viewModel.refreshSilently()
        XCTAssertTrue(ThreadPendingRequests.questions(in: viewModel.messages).isEmpty)
        XCTAssertNil(viewModel.pendingQuestionDrafts["dec-q"], "resolution drops the drafts")
    }


    /// Review P1 on #6667: a question that closes without our answer (Stop, a timeout, another device) must not lose the
    /// typed text. RN moves unsent answers into the thread's draft before pruning (`use-selected-thread-requests.ts:91-107`,
    /// `user-input-drafts.ts:115-160`, joined by a blank line, `userInputDraft.ts:20-32`).
    @MainActor
    func testAQuestionClosedElsewhereReturnsTheTypedAnswerToTheComposer() async throws {
        let (viewModel, client) = await loadedViewModel(request: request())
        guard case .loaded(let before) = viewModel.loadState else { return XCTFail("thread did not load") }
        viewModel.draftText = "Also check the widget."
        viewModel.pendingQuestionDrafts["dec-q"] = [
            "scope": ThreadUserInputDraftAnswer(selectedOptionValues: ["app"]),
            "note": ThreadUserInputDraftAnswer(customAnswer: "  Ship it Friday  "),
        ]
        client.frozenThreadDetail = before.replacing(
            messages: before.messages.map { $0.replacing(askRequest: .some(nil)) },
            activeModelLabel: before.activeModelLabel, composerConfig: before.composerConfig,
            outboxEntries: before.outboxEntries, isStreamingActive: before.isStreamingActive, runState: before.runState
        )
        await viewModel.refreshSilently()
        XCTAssertEqual(viewModel.draftText, "Also check the widget.\n\nShip it Friday")
        XCTAssertNil(viewModel.pendingQuestionDrafts["dec-q"])
    }

    /// #6680 review P2: while this phone is still sending the answer, the drafts stay; if the call then fails, the typed
    /// text goes back to the composer on the next update instead of being lost.
    @MainActor
    func testAnInFlightAnswerKeepsItsDraftsUntilTheCallSettles() async throws {
        let (viewModel, client) = await loadedViewModel(request: request())
        guard case .loaded(let before) = viewModel.loadState else { return XCTFail("thread did not load") }
        viewModel.pendingQuestionDrafts["dec-q"] = ["note": ThreadUserInputDraftAnswer(customAnswer: "Ship it Friday")]
        ThreadDecisionInFlightBridge.shared.begin("dec-q", scopeKey: viewModel.loadTaskKey)
        client.frozenThreadDetail = before.replacing(
            messages: before.messages.map { $0.replacing(askRequest: .some(nil)) },
            activeModelLabel: before.activeModelLabel, composerConfig: before.composerConfig,
            outboxEntries: before.outboxEntries, isStreamingActive: before.isStreamingActive, runState: before.runState
        )
        await viewModel.refreshSilently()
        XCTAssertNotNil(viewModel.pendingQuestionDrafts["dec-q"], "kept while the call is out")
        XCTAssertFalse(viewModel.draftText.contains("Ship it Friday"), "not returned as though unsent")
        ThreadDecisionInFlightBridge.shared.end("dec-q", scopeKey: viewModel.loadTaskKey)
        await viewModel.refreshSilently()
        client.frozenThreadDetail = nil
        XCTAssertTrue(viewModel.draftText.contains("Ship it Friday"), "the call failed: the text returns to the composer")
        XCTAssertNil(viewModel.pendingQuestionDrafts["dec-q"])
    }

    /// RN keeps the accepted request on screen, locked, until the projection drops it (`:471-473`): no local close.
    @MainActor
    func testAnAcceptedAnswerIsNotClosedLocally() async throws {
        let (viewModel, client) = await loadedViewModel(request: request())
        guard case .loaded(let before) = viewModel.loadState else { return XCTFail("thread did not load") }
        client.frozenThreadDetail = before
        let sent = await viewModel.answerPendingQuestion(decisionID: "dec-q", answers: ["scope": .choices(["app"]), "timing": .text("testflight")])
        XCTAssertTrue(sent)
        XCTAssertNil(viewModel.messages.first?.askRequest?.answeredText, "the host's update closes it, not the phone")
        client.frozenThreadDetail = nil
        await viewModel.refreshSilently()
        XCTAssertFalse(viewModel.isDecisionBusy("dec-q"), "the host's update closes it and releases the lock")
    }

    @MainActor
    func testSubmitSendsEveryAnswerInOneCallAndClosesTheRequest() async {
        let (viewModel, client) = await loadedViewModel(request: request())
        let answers: [String: ThreadUserInputAnswer] = ["scope": .choices(["app", "widget"]), "timing": .text("testflight")]
        let sent = await viewModel.answerPendingQuestion(decisionID: "dec-q", answers: answers)
        XCTAssertTrue(sent)
        XCTAssertEqual(client.answeredDecisions, [TestGoatCoreClient.RecordedAnswers(decisionID: "dec-q", answers: answers)])
        XCTAssertTrue(ThreadPendingRequests.questions(in: viewModel.messages).isEmpty)
        XCTAssertEqual(viewModel.messages.first?.askRequest?.answeredText, "App, Widget; Next TestFlight")
    }

    @MainActor
    func testSubmitWithoutARequiredAnswerSendsNothing() async {
        let (viewModel, client) = await loadedViewModel(request: request())
        let sent = await viewModel.answerPendingQuestion(decisionID: "dec-q", answers: ["scope": .choices(["app"])])
        XCTAssertFalse(sent)
        XCTAssertTrue(client.answeredDecisions.isEmpty)
    }

    @MainActor
    func testDismissClosesWithoutAnsweringOnlyWhenTheRequestAllowsIt() async {
        let (closed, closedClient) = await loadedViewModel(request: request(dismissible: false))
        let refused = await closed.dismissPendingQuestion(decisionID: "dec-q")
        XCTAssertFalse(refused)
        XCTAssertTrue(closedClient.dismissedDecisionIDs.isEmpty)

        let (viewModel, client) = await loadedViewModel(request: request())
        let dismissed = await viewModel.dismissPendingQuestion(decisionID: "dec-q")
        XCTAssertTrue(dismissed)
        XCTAssertEqual(client.dismissedDecisionIDs, ["dec-q"])
        XCTAssertTrue(client.answeredDecisions.isEmpty)
        XCTAssertTrue(ThreadPendingRequests.questions(in: viewModel.messages).isEmpty)
    }

    @MainActor
    func testAFailedSubmitRaisesTheAlertAndKeepsTheRequestOpen() async {
        let (viewModel, client) = await loadedViewModel(request: request())
        client.forcedError = .coreBindingNotAttached(operation: "answerDecision")
        let sent = await viewModel.answerPendingQuestion(decisionID: "dec-q", answers: ["scope": .choices(["app"]), "timing": .text("testflight")])
        XCTAssertFalse(sent)
        XCTAssertEqual(viewModel.pendingRequestError?.title, "Could not send answer")
        XCTAssertEqual(ThreadPendingRequests.questions(in: viewModel.messages).map(\.decisionID), ["dec-q"])
        XCTAssertFalse(viewModel.isDecisionBusy("dec-q"))
    }

    func testDefaultClientForwardsOnlyTheShapeTheSingleAnswerCallCarries() async {
        let client = UnconfiguredGoatCoreClient()
        func operation(_ answers: [String: ThreadUserInputAnswer]) async -> String? {
            do {
                try await client.answerDecision(decisionID: "dec-q", answers: answers)
                return nil
            } catch GoatCoreError.coreBindingNotAttached(let operation) {
                return operation
            } catch {
                return "\(error)"
            }
        }
        let single = await operation(["q": .text("yes")])
        XCTAssertEqual(single, "answerDecision(dec-q)", "one typed or single-choice answer reaches answerDecision(decisionID:answer:)")
        let several = await operation(["a": .text("x"), "b": .text("y")])
        XCTAssertEqual(several, "answerDecision(dec-q, 2 answers)", "several answers are never joined into one string")
        let multi = await operation(["a": .choices(["x"])])
        XCTAssertEqual(multi, "answerDecision(dec-q, 1 answers)", "a multi-select answer is never flattened")
    }

    // MARK: Approval decisions

    func testEveryProviderDecisionReachesTheClientUnchanged() {
        for decision in [ThreadApprovalDecision.accept, .acceptForSession, .acceptAlways, .decline, .cancel] {
            XCTAssertEqual(decision.action.providerDecision, decision)
        }
        XCTAssertNotEqual(ThreadApprovalDecision.cancel.action, ThreadApprovalDecision.decline.action)
        XCTAssertFalse(InboxDecisionAction.cancel.isApproval)
        XCTAssertTrue(InboxDecisionAction.approveAlways.isApproval)
    }

    @MainActor
    func testCancelIsSentAsCancelAndSkipsTheBiometricGate() async {
        let approval = ThreadInlineApprovalCard(
            decisionID: "dec-1", title: "Sign in", summary: "", requiresBiometricApproval: true,
            options: [ThreadApprovalOption(decision: .accept, label: "Continue"), ThreadApprovalOption(decision: .cancel, label: "Cancel")]
        )
        let (viewModel, client) = await loadedViewModel(approval: approval, authorizer: .denied("no face"))
        await viewModel.resolveInlineApproval(decisionID: "dec-1", action: ThreadApprovalDecision.cancel.action)
        XCTAssertEqual(client.resolvedDecisions, [TestGoatCoreClient.RecordedDecision(decisionID: "dec-1", action: .cancel)])
        XCTAssertEqual(viewModel.messages.first?.inlineApproval?.resolutionLabel, "Cancelled")
    }

    @MainActor
    func testAllowAlwaysResolvesWithoutABiometricPrompt() async {
        let approval = ThreadInlineApprovalCard(
            decisionID: "dec-1", title: "Run a command", summary: "swift test", requiresBiometricApproval: true,
            options: [ThreadApprovalOption(decision: .acceptAlways, label: "Always allow")]
        )
        let (viewModel, client) = await loadedViewModel(approval: approval, authorizer: .denied("no face"))
        await viewModel.resolveInlineApproval(decisionID: "dec-1", action: ThreadApprovalDecision.acceptAlways.action)
        XCTAssertEqual(client.resolvedDecisions, [TestGoatCoreClient.RecordedDecision(decisionID: "dec-1", action: .approveAlways)])
        XCTAssertEqual(viewModel.messages.first?.inlineApproval?.resolutionLabel, "Approved")
    }
}
