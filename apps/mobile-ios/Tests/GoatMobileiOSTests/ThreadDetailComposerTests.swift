import Foundation
import XCTest
@testable import GoatMobileiOSCore

private struct ThreadTestBiometricAuthorizer: BiometricApprovalAuthorizer {
    let outcome: BiometricAuthorizationOutcome
    func authorizeApproval(reason: String) async -> BiometricAuthorizationOutcome { outcome }
}

final class ThreadDetailComposerTests: XCTestCase {

    @MainActor
    func testOfflineOutboxPreventsDoubleEnqueuePreservesNewerDraftAndResolvesApprovalsWithoutBiometrics() async {
        let client = PreviewGoatCoreClient().settlingPendingQuestions()
        client.simulateOfflineForThreadIDs.insert("thr-keychain")

        // Unknown decision IDs fail closed; a known thread approval resolves with no biometric prompt, as in RN
        // (use-selected-thread-requests.ts:335-362), even with an authorizer that would deny.
        let failClosedVM = ThreadDetailViewModel(
            threadID: "thr-keychain",
            machineID: "mac-studio",
            client: client,
            biometricAuthorizer: ThreadTestBiometricAuthorizer(outcome: .denied("Biometric check failed"))
        )
        // Before load() populates metadata, approving dec-1 MUST fail closed!
        await failClosedVM.resolveInlineApproval(decisionID: "dec-1", action: .approve)
        XCTAssertTrue(failClosedVM.sendErrorMessage?.contains("unknown") == true)

        await failClosedVM.load()
        XCTAssertTrue(failClosedVM.isMachineOffline)

        await failClosedVM.resolveInlineApproval(decisionID: "dec-1", action: .approve)
        XCTAssertEqual(failClosedVM.messages.first?.inlineApproval?.resolutionLabel, "Approved")
        XCTAssertNotEqual(failClosedVM.sendErrorMessage, "Biometric check failed")

        // Offline queueing clears draft before suspension and prevents concurrent double-send
        failClosedVM.draftText = "Offline queued reply 1"
        await failClosedVM.sendDraft()
        XCTAssertEqual(failClosedVM.outboxEntries.count, 1)
        XCTAssertEqual(failClosedVM.draftText, "")

        failClosedVM.draftText = "Offline queued reply 2"
        await failClosedVM.sendDraft()
        XCTAssertEqual(failClosedVM.outboxEntries.count, 2)

        let secondID = failClosedVM.outboxEntries[1].id
        await failClosedVM.cancelOutboxEntry(id: secondID)
        XCTAssertEqual(failClosedVM.outboxEntries.count, 1)

        // Reconnect and retry first outbox entry
        client.simulateOfflineForThreadIDs.remove("thr-keychain")
        let firstID = failClosedVM.outboxEntries[0].id
        await failClosedVM.retryOutboxEntry(id: firstID)
        XCTAssertTrue(failClosedVM.outboxEntries.isEmpty)
        XCTAssertEqual(failClosedVM.messages.last?.body, "Offline queued reply 1")

        // Authorized biometric authorizer succeeds for inline approval
        let authorizedVM = ThreadDetailViewModel(
            threadID: "thr-keychain",
            machineID: "mac-studio",
            client: client,
            biometricAuthorizer: ThreadTestBiometricAuthorizer(outcome: .authorized)
        )
        await authorizedVM.load()
        await authorizedVM.resolveInlineApproval(decisionID: "dec-1", action: .approve)
        XCTAssertEqual(authorizedVM.messages.first?.inlineApproval?.resolutionLabel, "Approved")
    }

    @MainActor
    func testConcurrentOfflineQueueAndCompetingOutboxRetryAreSerializedAndPreserveNewerDraft() async {
        let client = TestGoatCoreClient()
        client.simulateOfflineForThreadIDs.insert("thr-ios-scaffold")

        let vm = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: client)
        await vm.load()
        XCTAssertTrue(vm.isMachineOffline)

        // Pause first offline enqueue mid-flight; attempt double-tap + type newer text during suspension
        client.pauseNextQueueOutbox = true
        vm.draftText = "First offline message"
        let firstEnqueue = Task { @MainActor in
            await vm.sendDraft()
        }
        await client.waitUntilSendPaused()

        // Draft is cleared BEFORE suspension; user types newer text and taps send again while first is in flight
        XCTAssertEqual(vm.draftText, "")
        vm.draftText = "Newer text typed during enqueue"
        await vm.sendDraft() // Must be ignored because isSending == true

        client.resumePausedSend()
        _ = await firstEnqueue.value

        // Exactly 1 outbox entry created and newer draft text survived untouched!
        XCTAssertEqual(vm.outboxEntries.count, 1)
        XCTAssertEqual(vm.outboxEntries[0].text, "First offline message")
        XCTAssertEqual(vm.draftText, "Newer text typed during enqueue")

        // Now bring host online and test competing retries for the same outbox entry ID
        client.simulateOfflineForThreadIDs.remove("thr-ios-scaffold")
        let entryID = vm.outboxEntries[0].id
        client.pauseNextRetryOutbox = true
        let retry1 = Task { @MainActor in
            await vm.retryOutboxEntry(id: entryID)
        }
        await client.waitUntilSendPaused()
        await vm.retryOutboxEntry(id: entryID) // Must be deduplicated by inFlightOutboxIDs
        client.resumePausedSend()
        await retry1.value

        XCTAssertTrue(vm.outboxEntries.isEmpty)
        let deliveredCount = vm.messages.filter { $0.body == "First offline message" }.count
        XCTAssertEqual(deliveredCount, 1)
    }
}
