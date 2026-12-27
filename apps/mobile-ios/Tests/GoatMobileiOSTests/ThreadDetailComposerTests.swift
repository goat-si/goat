import Foundation
import XCTest
@testable import GoatMobileiOSCore

private struct ThreadTestBiometricAuthorizer: BiometricApprovalAuthorizer {
    let outcome: BiometricAuthorizationOutcome
    func authorizeApproval(reason: String) async -> BiometricAuthorizationOutcome { outcome }
}

final class ThreadDetailComposerTests: XCTestCase {
    @MainActor
    func testP8B104OpenThreadUsesChangedSettings() throws {
        let suite = "P8B104-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let settings = SettingsPreferences(storage: UserDefaultsPreferenceStorage(defaults: defaults))
        let vm = ThreadDetailViewModel(threadID: "t", client: PreviewGoatCoreClient(), settingsPreferences: settings)
        XCTAssertEqual(vm.effectiveFollowUp, .steer)
        XCTAssertEqual(ComposerReturnKeyDecision.decide(enterBehavior: vm.preferences.enterBehavior, modifiers: []), .send(alternate: false))
        settings.update { $0.followUpBehavior = .queue; $0.composerEnterBehavior = .newline }
        XCTAssertEqual(vm.effectiveFollowUp, .queue)
        XCTAssertEqual(ComposerReturnKeyDecision.decide(enterBehavior: vm.preferences.enterBehavior, modifiers: []), .newline)
    }

    func testMarkdownBlockParserExtractsHeadingsCodeBulletsQuotesAndParagraphs() {
        let sample = """
        ## Summary
        Intro paragraph line.

        - First item
        - Second item

        > Quoted diagnostic note

        ```swift
        let x = 42
        ```
        """
        let blocks = MarkdownBlockParser.parse(sample)
        XCTAssertEqual(blocks.count, 5)
        XCTAssertEqual(blocks[0], .heading(id: 0, level: 2, text: "Summary"))
        XCTAssertEqual(blocks[1], .paragraph(id: 1, text: "Intro paragraph line."))
        XCTAssertEqual(blocks[2], .bulletList(id: 2, items: ["First item", "Second item"]))
        XCTAssertEqual(blocks[3], .blockquote(id: 3, text: "Quoted diagnostic note"))
        XCTAssertEqual(blocks[4], .codeBlock(id: 4, language: "swift", code: "let x = 42"))
    }

    @MainActor
    func testAutocompleteModelPickerRealFileStagingStreamingLeafCommitAndInlineAsk() async throws {
        let client = PreviewGoatCoreClient()
        let vm = ThreadDetailViewModel(
            threadID: "thr-ios-scaffold",
            machineID: "mac-studio",
            client: client,
            biometricAuthorizer: ThreadTestBiometricAuthorizer(outcome: .authorized)
        )
        await vm.load()

        XCTAssertEqual(vm.loadTaskKey, "mac-studio::thr-ios-scaffold")
        XCTAssertTrue(vm.isStreamingActive)
        XCTAssertEqual(vm.messages.count, 3)

        // Detached scroll increments unread pill on streaming tail chunk; finalizing commits text
        vm.updateScrollPinnedToBottom(false)
        vm.appendStreamingChunk(" Checking SwiftUI layout.", for: "msg-3")
        XCTAssertEqual(vm.scrollState.unreadWhileDetachedCount, 1)
        XCTAssertTrue(vm.streamingTailText.contains("Checking SwiftUI layout."))

        vm.finalizeStreamingTail()
        XCTAssertNil(vm.streamingTailMessageID)
        XCTAssertTrue(vm.messages.last?.body.contains("Checking SwiftUI layout.") == true)

        // New message ID resets streaming text instead of concatenating onto prior message
        vm.appendStreamingChunk("Fresh stream", for: "msg-new")
        XCTAssertEqual(vm.streamingTailText, "Fresh stream")

        vm.markJumpedToBottom()
        XCTAssertTrue(vm.scrollState.isPinnedToBottom)
        XCTAssertEqual(vm.scrollState.unreadWhileDetachedCount, 0)

        await vm.stopActiveRun()
        XCTAssertFalse(vm.isStreamingActive)

        // Inline request.ask resolution inside thread feed
        await vm.answerInlineAsk(decisionID: "dec-ask-2", answer: "Grouped by project")
        XCTAssertEqual(vm.messages.last?.askRequest?.answeredText, "Grouped by project")

        // /slash autocomplete from the RN catalog (TICKET-09); @ rows belong to lane 12B
        vm.draftText = "/mo"
        XCTAssertEqual(vm.activeAutocompleteToken?.trigger, .slash)
        XCTAssertEqual(vm.autocompleteSuggestions.first?.title, "/model")

        // Model / effort / mode picker persistence
        let nextConfig = ComposerConfiguration(
            modelID: "gpt-6-3-astra",
            modelLabel: "GPT-6.3 Astra",
            effort: .max,
            runtimeMode: .approvalRequired
        )
        await vm.updateComposerConfiguration(nextConfig)
        XCTAssertEqual(vm.composerConfig, nextConfig)

        // Real file staging copies bytes into app-owned staging while access is active and rejects nonexistent files
        let tempDir = FileManager.default.temporaryDirectory.appendingPathComponent("goat-m3a-\(UUID().uuidString)")
        let stagingDir = FileManager.default.temporaryDirectory.appendingPathComponent("goat-m3a-stage-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer {
            try? FileManager.default.removeItem(at: tempDir)
            try? FileManager.default.removeItem(at: stagingDir)
        }

        // Nonexistent file MUST be rejected (zero staged attachments + explicit error)
        let missingURL = tempDir.appendingPathComponent("does-not-exist.txt")
        vm.stageImportedFileURLs([missingURL], stagingDirectory: stagingDir)
        XCTAssertTrue(vm.stagedAttachments.isEmpty)
        XCTAssertNotNil(vm.sendErrorMessage)

        let patchURL = tempDir.appendingPathComponent("real-diff.patch")
        let patchPayload = Data("diff --git a/a.swift b/a.swift\n".utf8)
        try patchPayload.write(to: patchURL)

        vm.stageImportedFileURLs([patchURL], stagingDirectory: stagingDir)
        XCTAssertEqual(vm.stagedAttachments.count, 1)
        XCTAssertEqual(vm.stagedAttachments[0].fileName, "real-diff.patch")
        // Delete original file to prove staged copy retains bytes after picker dismissal / scope end
        try FileManager.default.removeItem(at: patchURL)
        let stagedFileURL = try XCTUnwrap(URL(string: vm.stagedAttachments[0].localURI))
        XCTAssertEqual(try Data(contentsOf: stagedFileURL), patchPayload)

        vm.draftText = "Review attached patch"
        await vm.sendDraft()
        XCTAssertTrue(vm.stagedAttachments.isEmpty)
        XCTAssertTrue(vm.messages.last?.attachments.map(\.name) == ["real-diff.patch"])
    }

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

    /// A file picked on this phone replaced the reader of the computer's files, and with it what a card says while the computer is offline.
    @MainActor
    func testAFileOnThisPhoneDoesNotHideThatTheComputerIsOffline() async throws {
        let vm = ThreadDetailViewModel(threadID: "t", client: PreviewGoatCoreClient())
        XCTAssertNil(vm.sentAttachmentLoader(host: nil, isHostOffline: true), "a picture is not opened as an empty page")
        let picked = ComposerAttachmentItem(id: "mine", fileName: "a.txt", mimeType: "text/plain", sizeLabel: "1 KB", localURI: "file:///a.txt")
        vm.sentMessages.add("r", rowID: "row", files: ThreadSentFiles(items: [picked]) {})
        let loader = try XCTUnwrap(vm.sentAttachmentLoader(host: nil, isHostOffline: true) as? PhoneFirstAttachmentLoader)
        XCTAssertEqual(loader.picked["mine"], "file:///a.txt")
        XCTAssertTrue(loader.host is OfflineAttachmentLoader)
        XCTAssertNil((vm.sentAttachmentLoader(host: nil) as? PhoneFirstAttachmentLoader)?.host, "not allowed is not offline")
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
