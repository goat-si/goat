#if os(iOS)
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// What the thread says when a secret request ends while its sheet is open. Build 30 told a person who had just declined that
/// the request "is already closed": the dock leaves with the answered request, before the answer's refresh is done.
/// The sheet stays behind its privacy cover in a runner without a scene, so the tests press the card's buttons, which run the
/// same flow as the sheet's.
@MainActor
final class SecretRequestDockEndTests: XCTestCase {
    private var client = EndingSecretClient()
    private var savedLocale = GoatL10n.activeLocale

    override func setUp() async throws {
        client = EndingSecretClient()
        savedLocale = GoatL10n.activeLocale
        GoatL10n.setActiveLocale(Locale(identifier: "en"))
    }

    override func tearDown() async throws { GoatL10n.setActiveLocale(savedLocale) }

    private struct Opened { let screen: HostedScreen, viewModel: ThreadDetailViewModel, card: ThreadSecretRequestCard }

    /// A thread with one open request whose sheet is up.
    private func open() async throws -> Opened {
        // Its own id, so the shared stores of the app never mix two tests.
        let card = ThreadSecretRequestCard(
            decisionID: "r-\(UUID().uuidString)", label: "OpenAI key",
            vault: SecretVaultDetails(fieldKind: .value, choices: [VaultChoiceItem(id: "sec_1", name: "openai")])
        )
        try await client.show(card)
        let viewModel = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: nil, client: client)
        await viewModel.load()
        await viewModel.checkSecretRoute(card)
        let screen = HostedScreen(ThreadPendingRequestsView(viewModel: viewModel))
        ComposerSecretState.shared.requestedSheet = viewModel.secretRouteKey(card.decisionID)
        await screen.wait { screen.presented != nil }
        XCTAssertNotNil(screen.presented, "the sheet did not open")
        return Opened(screen: screen, viewModel: viewModel, card: card)
    }

    private func press(_ label: String, _ opened: Opened) async throws {
        let dock: UIView = opened.screen.controller.view
        await opened.screen.wait { HostedScreen.button(label, in: dock) != nil }
        XCTAssertTrue(try XCTUnwrap(HostedScreen.button(label, in: dock), "\(label) is not on the card").accessibilityActivate())
    }

    private var closedElsewhere: String { SecretVaultL10n.notice(.answeredElsewhere) }

    /// The dock is gone, and enough turns passed for its `onDisappear`.
    private func dockLeaves(_ opened: Opened) async {
        await opened.screen.wait { !opened.viewModel.openSecretRequestIDs.contains(opened.card.decisionID) }
        XCTAssertFalse(opened.viewModel.openSecretRequestIDs.contains(opened.card.decisionID))
        await opened.screen.wait(seconds: 1) { opened.viewModel.sendErrorMessage != nil }
    }

    func testDecliningLeavesNoErrorWhileTheThreadRefreshes() async throws {
        let opened = try await open()
        defer { opened.screen.close() }
        client.refresh.hold()
        try await press("Decline", opened)
        await dockLeaves(opened)
        XCTAssertEqual(client.answers, [InboxSecretSubmission(declined: true)])
        XCTAssertNil(opened.viewModel.sendErrorMessage)
        client.refresh.release()
        await opened.screen.wait(seconds: 1) { opened.viewModel.sendErrorMessage != nil }
        XCTAssertNil(opened.viewModel.sendErrorMessage)
    }

    func testSubmittingLeavesNoErrorWhileTheThreadRefreshes() async throws {
        let opened = try await open()
        defer { opened.screen.close() }
        client.refresh.hold()
        try await press("Answer with saved openai", opened)
        await dockLeaves(opened)
        XCTAssertEqual(client.choices.map(\.id), ["sec_1"])
        XCTAssertNil(opened.viewModel.sendErrorMessage)
        client.refresh.release()
        await opened.screen.wait(seconds: 1) { opened.viewModel.sendErrorMessage != nil }
        XCTAssertNil(opened.viewModel.sendErrorMessage)
    }

    /// The computer's update can overtake its reply to the same answer.
    func testAnUpdateThatOvertakesTheReplyLeavesNoError() async throws {
        let opened = try await open()
        defer { opened.screen.close() }
        client.reply.hold()
        try await press("Decline", opened)
        await opened.screen.wait { !self.client.answers.isEmpty }
        try await client.show(opened.card.resolved("Declined"))
        await opened.viewModel.refreshSilently(afterSave: false)
        await dockLeaves(opened)
        XCTAssertNil(opened.viewModel.sendErrorMessage)
        client.reply.release()
        await opened.screen.wait(seconds: 1) { opened.viewModel.sendErrorMessage != nil }
        XCTAssertNil(opened.viewModel.sendErrorMessage)
    }

    func testARequestThatEndsElsewhereSaysSo() async throws {
        let opened = try await open()
        defer { opened.screen.close() }
        try await client.show(opened.card.resolved("Expired"))
        await opened.viewModel.refreshSilently(afterSave: false)
        await dockLeaves(opened)
        XCTAssertEqual(opened.viewModel.sendErrorMessage, closedElsewhere)
        XCTAssertTrue(client.answers.isEmpty)
    }

    /// Someone else was first: the computer refuses this answer, so the person has to hear it.
    func testAnAnswerRefusedBecauseTheRequestEndedSaysSo() async throws {
        let opened = try await open()
        defer { opened.screen.close() }
        client.reply.hold()
        client.refusal = LiveStructuredRPCError(reason: "already_answered", message: "closed")
        try await press("Decline", opened)
        await opened.screen.wait { !self.client.answers.isEmpty }
        try await client.show(opened.card.resolved("Saved"))
        await opened.viewModel.refreshSilently(afterSave: false)
        await opened.screen.wait { opened.viewModel.openSecretRequestIDs.isEmpty }
        client.reply.release()
        await opened.screen.wait { opened.viewModel.sendErrorMessage != nil }
        XCTAssertEqual(opened.viewModel.sendErrorMessage, closedElsewhere)
    }
}

/// Holds calls back until the test lets them go.
@MainActor
private final class HeldCall {
    private var isHeld = false
    private var waiting: [CheckedContinuation<Void, Never>] = []

    func hold() { isHeld = true }
    func pass() async { if isHeld { await withCheckedContinuation { waiting.append($0) } } }
    func release() {
        isHeld = false
        let ready = waiting
        waiting = []
        ready.forEach { $0.resume() }
    }
}

@MainActor
private final class EndingSecretClient: GoatCoreClientForwarding, SecretVaultActionsClient {
    let base = PreviewGoatCoreClient()
    let refresh = HeldCall()
    let reply = HeldCall()
    var refusal: (any Error)?
    private(set) var answers: [InboxSecretSubmission] = []
    private(set) var choices: [VaultChoiceItem] = []
    private var detail: ThreadDetailSnapshot?

    nonisolated init() {}
    nonisolated var readyForwardingTarget: (any GoatCoreClientProtocol)? { base }
    nonisolated func forwardingTarget(operation: String) async throws -> any GoatCoreClientProtocol { base }

    func show(_ card: ThreadSecretRequestCard) async throws {
        let shown = try await base.loadThreadDetail(threadID: "thr-ios-scaffold", machineID: nil)
        detail = shown.replacing(
            messages: [ThreadMessageItem(id: "m", role: .assistant, authorLabel: "GOAT", body: "x", timestampLabel: "", isStreaming: false, secretRequest: card)],
            activeModelLabel: shown.activeModelLabel, composerConfig: shown.composerConfig, outboxEntries: [], isStreamingActive: false, runState: .idle
        )
    }

    func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot {
        await refresh.pass()
        if let detail { return detail }
        return try await base.loadThreadDetail(threadID: threadID, machineID: machineID)
    }

    func openSecretIntake(threadID: String, requestID: String, request: SecretRequestFacts) async throws -> SecretIntakeCheck {
        SecretIntakeCheck(reply: .notReported)
    }

    func answerThreadSecretRequest(
        threadID: String, requestID: String, submission: InboxSecretSubmission, expectedKind: InboxSecretRequestKind, pin: SecretRoutePin?
    ) async throws {
        answers.append(submission)
        try await finish(submission.declined ? "Declined" : "Saved")
    }

    func answerThreadSecretRequest(threadID: String, requestID: String, choice: VaultChoiceItem, pin: SecretRoutePin?) async throws {
        choices.append(choice)
        try await finish("Saved")
    }

    private func finish(_ label: String) async throws {
        await reply.pass()
        if let refusal { throw refusal }
        // The computer has the answer from here on, as a later read shows.
        if let card = detail?.messages.first?.secretRequest, card.isPending { try await show(card.resolved(label)) }
    }

    func createVaultSecret(threadID: String, name: String, marker: String, value: SecretBytes, pin: SecretRoutePin?) async -> VaultSaveResult { .refused }
    func findVaultSecret(threadID: String, marker: String, pin: SecretRoutePin?) async throws -> (id: String, name: String)? { nil }
}
#endif
