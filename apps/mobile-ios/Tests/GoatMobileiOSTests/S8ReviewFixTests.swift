import XCTest
@testable import GoatMobileiOSCore

/// Regressions for the S8 C-Gate round 1 findings.
final class S8ReviewFixTests: XCTestCase {
    /// P1: rapid apply-on-tap writes must reach the host in tap order and leave the newest choice applied.
    @MainActor
    func testConfigurationWritesApplyInTapOrderWhenTheFirstIsSlow() async throws {
        let client = TestGoatCoreClient()
        let vm = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: client)
        await vm.load()
        var first = vm.composerConfig
        first.runtimeMode = .approvalRequired
        var second = vm.composerConfig
        second.runtimeMode = .autoAcceptEdits

        client.pauseNextConfigurationUpdate = true
        let firstWrite = Task { await vm.updateComposerConfiguration(first) }
        guard await waitUntilPolled("first configuration write paused", { client.isConfigurationUpdatePaused }) else { return }
        let secondWrite = Task { await vm.updateComposerConfiguration(second) }
        await waitUntilPolled("newest tap shown", { vm.composerConfig.runtimeMode == .autoAcceptEdits })
        XCTAssertEqual(vm.composerConfig.runtimeMode, .autoAcceptEdits, "The newest tap shows at once")
        client.releaseConfigurationUpdate()
        await firstWrite.value
        await secondWrite.value

        XCTAssertEqual(client.recordedComposerConfigurations.map(\.runtimeMode), [.approvalRequired, .autoAcceptEdits])
        XCTAssertEqual(vm.composerConfig.runtimeMode, .autoAcceptEdits)
    }

    /// P1: Stop and send sends only after a committed, non-empty transcript and a sendable draft.
    func testStopAndSendRequiresACommittedTranscript() {
        XCTAssertTrue(ComposerDictationButtons.shouldSendAfterStop(transcript: "hello", phaseAfter: .idle, canSend: true))
        XCTAssertFalse(ComposerDictationButtons.shouldSendAfterStop(transcript: nil, phaseAfter: .idle, canSend: true))
        XCTAssertFalse(ComposerDictationButtons.shouldSendAfterStop(transcript: "", phaseAfter: .idle, canSend: true))
        XCTAssertFalse(ComposerDictationButtons.shouldSendAfterStop(transcript: "hello", phaseAfter: .error, canSend: true))
        XCTAssertFalse(ComposerDictationButtons.shouldSendAfterStop(transcript: "hello", phaseAfter: .cancelled, canSend: true))
        XCTAssertFalse(ComposerDictationButtons.shouldSendAfterStop(transcript: "hello", phaseAfter: .idle, canSend: false))
    }

    /// P2: an active run's Stop wins over the recording "Stop and send" (RN ThreadComposer.tsx:1162-1177).
    func testAgentStopWinsOverStopAndSend() {
        let recording = ComposerDictationButtons.resolve(state: VoiceInputState(phase: .recording), isAvailable: true)
        XCTAssertEqual(
            ComposerActionSlot.resolve(trailing: .stop(accessibilityLabel: "Stop agent"), dictation: recording),
            .trailing
        )
        let idleSend = ComposerTrailingControl.send(
            ComposerSendPresentation(label: "Send", icon: .arrowUp, primaryMode: .auto, alternateMode: nil, menuAccessibilityLabel: nil, longPressItems: [])
        )
        XCTAssertEqual(ComposerActionSlot.resolve(trailing: idleSend, dictation: recording), .stopAndSend)
        let preparing = ComposerDictationButtons.resolve(state: VoiceInputState(phase: .preparing), isAvailable: true)
        XCTAssertEqual(ComposerActionSlot.resolve(trailing: idleSend, dictation: preparing), .hidden)
        XCTAssertEqual(
            ComposerActionSlot.resolve(trailing: idleSend, dictation: ComposerDictationButtons.resolve(state: .idle, isAvailable: true)),
            .trailing
        )
    }

    /// P2: the 5 s grace starts when a live connection begins reconnecting and clears once connected.
    func testReconnectGraceStartsOnLiveToReconnectingTransition() {
        let now = Date(timeIntervalSince1970: 1_700_000_000)
        XCTAssertEqual(
            ComposerConnectionNotice.liveReconnectStart(previous: .connected, next: .reconnecting, previousStart: nil, now: now),
            now
        )
        XCTAssertEqual(
            ComposerConnectionNotice.liveReconnectStart(previous: .reconnecting, next: .connecting, previousStart: now, now: now.addingTimeInterval(2)),
            now
        )
        XCTAssertNil(ComposerConnectionNotice.liveReconnectStart(previous: .offline, next: .reconnecting, previousStart: nil, now: now))
        XCTAssertNil(ComposerConnectionNotice.liveReconnectStart(previous: .reconnecting, next: .connected, previousStart: now, now: now))
    }

    /// P2: provider commands expand only at the start of a message (RN use-composer-command-menu.ts:228-300).
    func testProviderCommandsOnlyAtMessageStart() {
        var context = ComposerSlashContext()
        context.providerCommands = [ComposerProviderSlashCommand(name: "review", description: "Review")]
        XCTAssertEqual(ComposerSlashCommandCatalog.commands(context).map(\.name), ["model", "review"])
        context.atMessageStart = false
        XCTAssertEqual(ComposerSlashCommandCatalog.commands(context).map(\.name), ["model"])
    }

    /// R2 P1: a failed newest write rolls back to the last configuration the host confirmed, never to an
    /// optimistic predecessor that also failed.
    @MainActor
    func testFailedWritesRollBackToTheLastConfirmedConfiguration() async throws {
        let client = TestGoatCoreClient()
        let vm = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: client)
        await vm.load()
        let confirmed = vm.composerConfig
        var first = confirmed
        first.runtimeMode = .approvalRequired
        var second = confirmed
        second.runtimeMode = .autoAcceptEdits

        client.pauseNextConfigurationUpdate = true
        let firstWrite = Task { await vm.updateComposerConfiguration(first) }
        guard await waitUntilPolled("first configuration write paused", { client.isConfigurationUpdatePaused }) else { return }
        let secondWrite = Task { await vm.updateComposerConfiguration(second) }
        guard await waitUntilPolled("second write shown before the host rejects it", { vm.composerConfig.runtimeMode == .autoAcceptEdits }) else { return }
        client.forcedError = .rpcFailure(message: "host rejected")
        client.releaseConfigurationUpdate()
        await firstWrite.value
        await secondWrite.value

        XCTAssertEqual(vm.composerConfig, confirmed)
    }

    /// R2 P1: the open picker follows the parent's rollback after the person already edited.
    func testPickerSessionFollowsParentRollbackAfterAnEdit() {
        let models = PreviewGoatCoreFixtures.sampleModels
        let confirmed = ComposerConfiguration(modelID: models[0].id, modelLabel: models[0].displayName, effort: .high)
        var session = ComposerPickerSession(models: models, config: confirmed)
        var edited = session.state
        edited.setRuntime(.approvalRequired)
        XCTAssertNotNil(session.update(edited))
        session.reconcile(models: models, config: confirmed, traits: [:], extras: ComposerPickerExtras())
        XCTAssertEqual(session.state.config.runtimeMode, confirmed.runtimeMode)
    }

    /// R2 P2: a cold load that is already reconnecting gets no live-reconnect grace.
    func testColdReconnectingLoadHasNoGrace() {
        XCTAssertNil(ComposerConnectionNotice.liveReconnectStart(previous: nil, next: .reconnecting, previousStart: nil, now: Date()))
    }
}
