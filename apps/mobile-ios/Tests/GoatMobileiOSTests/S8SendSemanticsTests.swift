import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// RN send semantics at 65516bca12. Citations live on the production types.
final class S8SendSemanticsTests: XCTestCase {
    func testFollowUpDefaultsToSteerAndForcesSteerOnlyWhileAnApprovalIsOpen() {
        XCTAssertEqual(ComposerFollowUpBehavior.default, .steer)
        XCTAssertEqual(
            ComposerFollowUpBehavior.resolve(preference: .steer, approvalOpen: false, userInputRequestOpen: false),
            .steer
        )
        XCTAssertEqual(
            ComposerFollowUpBehavior.resolve(preference: .queue, approvalOpen: false, userInputRequestOpen: false),
            .queue
        )
        XCTAssertEqual(
            ComposerFollowUpBehavior.resolve(preference: .queue, approvalOpen: true, userInputRequestOpen: false),
            .steer
        )
        XCTAssertEqual(
            ComposerFollowUpBehavior.resolve(preference: .queue, approvalOpen: true, userInputRequestOpen: true),
            .queue
        )
    }

    func testTrailingControlPrioritizesStopThenResumeThenSendPresentation() {
        XCTAssertEqual(
            ComposerTrailingControl.resolve(makeInput(draftEmpty: true, canStop: true, canResume: true)),
            .stop(accessibilityLabel: "Stop agent")
        )
        XCTAssertEqual(
            ComposerTrailingControl.resolve(makeInput(draftEmpty: true, stopping: true, canStop: true)),
            .stop(accessibilityLabel: "Stopping agent")
        )
        XCTAssertEqual(
            ComposerTrailingControl.resolve(makeInput(draftEmpty: true, canResume: true)),
            .resume
        )
        XCTAssertEqual(ComposerTrailingControl.resumeAccessibilityLabel, "Resume thread")

        let typingWhileStoppable = sendPresentation(
            ComposerTrailingControl.resolve(makeInput(canStop: true, phase: .running, canSteer: true))
        )
        XCTAssertEqual(typingWhileStoppable.label, "Steer")
    }

    func testSendPresentationTableMatchesRNIncludingLongPress() {
        let editing = sendPresentation(ComposerTrailingControl.resolve(makeInput(
            phase: .running, canSteer: true, editing: true, deferred: true
        )))
        XCTAssertEqual(editing.label, "Update queued message")
        XCTAssertEqual(editing.icon, .checkmark)
        XCTAssertTrue(editing.longPressItems.isEmpty)
        XCTAssertNil(editing.menuAccessibilityLabel)

        let local = sendPresentation(ComposerTrailingControl.resolve(makeInput(
            phase: .running, canSteer: true, local: true, deferred: true
        )))
        XCTAssertEqual(local.label, "Send")
        XCTAssertEqual(local.icon, .arrowUp)
        XCTAssertTrue(local.longPressItems.isEmpty)
        XCTAssertEqual(local.primaryMode, .steer)

        let localWhilePreparing = sendPresentation(ComposerTrailingControl.resolve(makeInput(
            phase: .preparing, canSteer: true, local: true
        )))
        XCTAssertEqual(localWhilePreparing.label, "Send")
        XCTAssertEqual(localWhilePreparing.primaryMode, .queue)

        let idle = sendPresentation(ComposerTrailingControl.resolve(makeInput()))
        XCTAssertEqual(idle.label, "Send")
        XCTAssertEqual(idle.icon, .arrowUp)
        XCTAssertEqual(idle.primaryMode, .auto)
        XCTAssertNil(idle.alternateMode)
        XCTAssertTrue(idle.longPressItems.isEmpty)

        let deferred = sendPresentation(ComposerTrailingControl.resolve(makeInput(queueCount: 2, deferred: true)))
        XCTAssertEqual(deferred.label, "Queue")
        XCTAssertEqual(deferred.icon, .trayAndArrowUp)
        XCTAssertEqual(deferred.primaryMode, .auto)
        XCTAssertTrue(deferred.longPressItems.isEmpty)

        let steer = sendPresentation(ComposerTrailingControl.resolve(makeInput(
            phase: .running, canSteer: true, followUp: .steer
        )))
        XCTAssertEqual(steer.label, "Steer")
        XCTAssertEqual(steer.icon, .arrowTurnLeftUp)
        XCTAssertEqual(steer.primaryMode, .steer)
        XCTAssertEqual(steer.alternateMode, .queue)
        XCTAssertEqual(steer.menuAccessibilityLabel, "Choose how to send this message")
        XCTAssertEqual(steer.longPressItems.map(\.title), ["Steer now", "Queue"])
        XCTAssertEqual(steer.longPressItems.map(\.subtitle), [
            "Interrupt what the agent is doing",
            "Run after the current turn",
        ])
        XCTAssertEqual(steer.longPressItems.map(\.isCurrent), [true, false])

        let queue = sendPresentation(ComposerTrailingControl.resolve(makeInput(
            phase: .running, canSteer: true, followUp: .queue
        )))
        XCTAssertEqual(queue.label, "Queue")
        XCTAssertEqual(queue.icon, .listNumber)
        XCTAssertEqual(queue.primaryMode, .queue)
        XCTAssertEqual(queue.alternateMode, .steer)
        XCTAssertEqual(queue.longPressItems.map(\.title), ["Queue", "Steer now"])
        XCTAssertEqual(queue.longPressItems.map(\.isCurrent), [true, false])

        let cannotSteer = sendPresentation(ComposerTrailingControl.resolve(makeInput(phase: .running, canSteer: false)))
        XCTAssertEqual(cannotSteer.label, "Queue")
        XCTAssertEqual(cannotSteer.icon, .listNumber)
        XCTAssertEqual(cannotSteer.primaryMode, .queue)
        XCTAssertTrue(cannotSteer.longPressItems.isEmpty)

        for phase in [ComposerRunPhase.preparing, .starting] {
            let setup = sendPresentation(ComposerTrailingControl.resolve(makeInput(phase: phase, canSteer: true)))
            XCTAssertEqual(setup.label, "Queue", phase.rawValue)
            XCTAssertEqual(setup.icon, .listNumber)
            XCTAssertEqual(setup.primaryMode, .queue)
            XCTAssertTrue(setup.longPressItems.isEmpty)
        }
    }

    func testDeliveryDeferredMatchesConnectionQueueAndUploads() {
        XCTAssertFalse(ComposerSendPresentation.deliveryDeferred(
            phase: .connected, queueCount: 0, attachmentUploading: false
        ))
        XCTAssertTrue(ComposerSendPresentation.deliveryDeferred(
            phase: .offline, queueCount: 0, attachmentUploading: false
        ))
        XCTAssertTrue(ComposerSendPresentation.deliveryDeferred(
            phase: .reconnecting, queueCount: 0, attachmentUploading: false
        ))
        XCTAssertTrue(ComposerSendPresentation.deliveryDeferred(
            phase: .connected, queueCount: 1, attachmentUploading: false
        ))
        XCTAssertTrue(ComposerSendPresentation.deliveryDeferred(
            phase: .connected, queueCount: 0, attachmentUploading: true
        ))
    }

    func testPlaceholderCoversAskAndBothDeclineCopies() {
        XCTAssertEqual(ComposerPlaceholder.resolve(pendingApprovalSupportsFeedback: nil), "Ask anything")
        XCTAssertEqual(ComposerPlaceholder.resolve(pendingApprovalSupportsFeedback: true), "Decline with feedback")
        XCTAssertEqual(ComposerPlaceholder.resolve(pendingApprovalSupportsFeedback: false), "Decline with a message")
    }

    func testConnectionNoticeStringsAgeBucketsAndGrace() throws {
        let base = Date(timeIntervalSince1970: 1_700_000_000)
        func notice(
            phase: ComposerConnectionPhase,
            label: String? = "Studio",
            captured: Date? = base,
            now: Date,
            liveStart: Date? = nil
        ) -> ComposerConnectionNotice? {
            ComposerConnectionNotice.resolve(
                phase: phase,
                machineLabel: label,
                snapshotCapturedAt: captured,
                now: now,
                liveReconnectStartedAt: liveStart
            )
        }

        XCTAssertNil(notice(phase: .connected, now: base))
        XCTAssertNil(notice(phase: .refused, now: base))
        XCTAssertNil(notice(phase: .offline, captured: nil, now: base))

        let justNow = try XCTUnwrap(notice(phase: .offline, now: base.addingTimeInterval(30)))
        XCTAssertEqual(justNow.title, "Studio is offline")
        XCTAssertEqual(justNow.detail, "Showing last state just now")
        XCTAssertFalse(justNow.showsSpinner)
        XCTAssertEqual(justNow.symbolName, "wifi.slash")
        XCTAssertEqual(justNow.rowText, "Studio is offline · Showing last state just now")
        XCTAssertEqual(justNow.accessibilityLabel, "Studio is offline. Showing last state just now")

        let oneMinute = try XCTUnwrap(notice(phase: .offline, now: base.addingTimeInterval(60)))
        XCTAssertEqual(oneMinute.detail, "Showing last state 1 min ago")
        let fiftyNine = try XCTUnwrap(notice(phase: .offline, now: base.addingTimeInterval(59 * 60)))
        XCTAssertEqual(fiftyNine.detail, "Showing last state 59 min ago")
        let oneHour = try XCTUnwrap(notice(phase: .offline, now: base.addingTimeInterval(60 * 60)))
        XCTAssertEqual(oneHour.detail, "Showing last state 1 h ago")
        let fortySevenHours = try XCTUnwrap(notice(phase: .offline, now: base.addingTimeInterval(47 * 60 * 60)))
        XCTAssertEqual(fortySevenHours.detail, "Showing last state 47 h ago")
        let twoDays = try XCTUnwrap(notice(phase: .offline, now: base.addingTimeInterval(48 * 60 * 60)))
        XCTAssertEqual(twoDays.detail, "Showing last state 2 d ago")

        let reconnecting = try XCTUnwrap(notice(phase: .reconnecting, now: base.addingTimeInterval(10 * 60)))
        XCTAssertEqual(reconnecting.title, "Reconnecting to Studio…")
        XCTAssertTrue(reconnecting.showsSpinner)
        XCTAssertNil(reconnecting.symbolName)
        XCTAssertEqual(reconnecting.detail, "Showing last state 10 min ago")

        let connecting = try XCTUnwrap(notice(phase: .connecting, label: nil, now: base.addingTimeInterval(10 * 60)))
        XCTAssertEqual(connecting.title, "Reconnecting to This machine…")

        let liveStart = base
        XCTAssertNil(notice(
            phase: .connecting,
            now: liveStart.addingTimeInterval(4.9),
            liveStart: liveStart
        ))
        let afterGrace = try XCTUnwrap(notice(
            phase: .reconnecting,
            now: liveStart.addingTimeInterval(5),
            liveStart: liveStart
        ))
        XCTAssertEqual(afterGrace.detail, "Showing last state just now")
        let away = try XCTUnwrap(notice(phase: .connecting, now: liveStart.addingTimeInterval(1)))
        XCTAssertEqual(away.title, "Reconnecting to Studio…")
    }

    func testReturnKeyDecisionMatrix() {
        let cases: [(ComposerEnterBehavior, ComposerReturnKeyModifiers, ComposerReturnKeyDecision)] = [
            (.send, [], .send(alternate: false)),
            (.send, .shift, .newline),
            (.send, .command, .send(alternate: true)),
            (.send, [.command, .shift], .send(alternate: true)),
            (.newline, [], .newline),
            (.newline, .shift, .newline),
            (.newline, .command, .send(alternate: false)),
            (.newline, [.command, .shift], .send(alternate: true)),
        ]
        for (behavior, modifiers, expected) in cases {
            XCTAssertEqual(
                ComposerReturnKeyDecision.decide(enterBehavior: behavior, modifiers: modifiers),
                expected,
                "\(behavior.rawValue) \(modifiers)"
            )
        }
        XCTAssertEqual(ComposerEnterBehavior.default, .send)
    }

    func testPreferencesDecodeFollowUpAndEnterBehaviorFromGoatPreferencesBlob() throws {
        let full = ComposerPreferences.decode(jsonData: Data(
            #"{"themeId":"porcelain","followUpBehavior":"queue","composerEnterBehavior":"newline"}"#.utf8
        ))
        XCTAssertEqual(full.followUpBehavior, .queue)
        XCTAssertEqual(full.enterBehavior, .newline)

        let unknown = ComposerPreferences.decode(jsonData: Data(
            #"{"followUpBehavior":"restart","composerEnterBehavior":"ask"}"#.utf8
        ))
        XCTAssertEqual(unknown, .default)
        XCTAssertEqual(ComposerPreferences.decode(jsonData: nil), .default)
        XCTAssertEqual(ComposerPreferences.decode(jsonData: Data("[]".utf8)), .default)

        let suite = "s8-preferences-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defaults.removePersistentDomain(forName: suite)
        defaults.set(
            try JSONSerialization.data(withJSONObject: ["followUpBehavior": "queue"]),
            forKey: ComposerPreferences.storageKey
        )
        let loaded = ComposerPreferences.load(from: defaults)
        XCTAssertEqual(loaded.followUpBehavior, .queue)
        XCTAssertEqual(loaded.enterBehavior, .send)
        XCTAssertEqual(ComposerPreferences.storageKey, "goat.preferences")
        defaults.removePersistentDomain(forName: suite)
    }

    @MainActor
    func testDispatchModeReachesRecordingClientForTapMenuAndIdle() async throws {
        let running = PreviewGoatCoreClient().settlingPendingQuestions()
        let runningVM = ThreadDetailViewModel(
            threadID: "thr-ios-scaffold",
            machineID: "mac-studio",
            client: running
        )
        await runningVM.load()
        XCTAssertEqual(runningVM.runState.phase, .running)
        runningVM.draftText = "steer this"
        await runningVM.sendDraft(action: .primary)
        runningVM.draftText = "queue this"
        await runningVM.sendDraft(action: .alternate)
        XCTAssertEqual(running.recordedDispatchModes, [.steer, .queue])
        XCTAssertEqual(runningVM.messages.last?.body, "queue this")
        XCTAssertEqual(runningVM.runState.queueCount, 1)
        XCTAssertTrue(runningVM.isStreamingActive)

        let preferred = PreviewGoatCoreClient().settlingPendingQuestions()
        let preferredVM = ThreadDetailViewModel(
            threadID: "thr-ios-scaffold",
            machineID: "mac-studio",
            client: preferred,
            preferences: ComposerPreferences(followUpBehavior: .queue, enterBehavior: .newline)
        )
        await preferredVM.load()
        preferredVM.draftText = "after this turn"
        await preferredVM.sendDraft()
        XCTAssertEqual(preferred.recordedDispatchModes, [.queue])

        let forced = PreviewGoatCoreClient()
        forced.messagesByThreadID["thr-ios-scaffold"] = [openApprovalMessage()]
        let forcedVM = ThreadDetailViewModel(
            threadID: "thr-ios-scaffold",
            machineID: "mac-studio",
            client: forced,
            preferences: ComposerPreferences(followUpBehavior: .queue, enterBehavior: .send)
        )
        await forcedVM.load()
        forcedVM.draftText = "approve and steer"
        await forcedVM.sendDraft()
        XCTAssertEqual(forced.recordedDispatchModes, [.steer])

        let asking = PreviewGoatCoreClient()
        asking.messagesByThreadID["thr-ios-scaffold"] = [openApprovalMessage(), openAskMessage()]
        let askingVM = ThreadDetailViewModel(
            threadID: "thr-ios-scaffold",
            machineID: "mac-studio",
            client: asking,
            preferences: ComposerPreferences(followUpBehavior: .queue, enterBehavior: .send)
        )
        await askingVM.load()
        askingVM.draftText = "answer first"
        XCTAssertFalse(askingVM.isComposerSlotHidden)
        XCTAssertFalse(askingVM.canSendDraft)
        let didSend = await askingVM.sendDraft()
        XCTAssertFalse(didSend)
        XCTAssertEqual(askingVM.draftText, "answer first")
        XCTAssertTrue(askingVM.outboxEntries.isEmpty)
        XCTAssertEqual(asking.recordedDispatchModes, [])

        let idle = PreviewGoatCoreClient().settlingPendingQuestions()
        idle.streamingActiveByThreadID["thr-ios-scaffold"] = false
        let idleVM = ThreadDetailViewModel(
            threadID: "thr-ios-scaffold",
            machineID: "mac-studio",
            client: idle
        )
        await idleVM.load()
        idleVM.draftText = "hello"
        await idleVM.sendDraft()
        XCTAssertEqual(idle.recordedDispatchModes, [.auto])
        XCTAssertEqual(idleVM.messages.last?.body, "hello")
    }

    @MainActor
    func testResumeAppendsContinuationOrSurfacesTheRNAlertTitle() async {
        let client = PreviewGoatCoreClient()
        client.streamingActiveByThreadID["thr-ios-scaffold"] = false
        let vm = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: client)
        await vm.load()
        await vm.resumeThread()
        XCTAssertNil(vm.resumeFailureTitle)
        XCTAssertTrue(vm.messages.contains { $0.body == "Continue where you left off." })

        client.forcedError = .rpcFailure(message: "network down")
        await vm.resumeThread()
        XCTAssertEqual(vm.resumeFailureTitle, "Could not resume thread")
    }

    func testComposerSourceDropsOutboxStripAndKeepsEditorContract() throws {
        let source = try ComposerSourceScan.composerSources()
        XCTAssertFalse(source.contains("Offline · Outbox"))
        XCTAssertFalse(source.contains("ThreadOutboxStripView"))
        XCTAssertTrue(source.contains("stop.fill"))
        XCTAssertTrue(source.contains(#"systemName: "play""#))
        XCTAssertTrue(source.contains("Choose how to send this message"))
        XCTAssertTrue(source.contains(".contextMenu"))
        XCTAssertTrue(source.contains("wantsPriorityOverSystemBehavior"))
        XCTAssertTrue(source.contains("markedTextRange"))
        XCTAssertTrue(source.contains("sizeThatFits"))
        XCTAssertTrue(source.contains(".textFieldStyle(.plain)"))
        XCTAssertTrue(source.contains("ComposerCapsuleLayout("))
        XCTAssertTrue(source.contains("OpaqueComposerActionButtonStyle"))
        XCTAssertTrue(source.contains("TimelineView(.everyMinute)"))
        XCTAssertTrue(source.contains("wifi.slash"))
    }


    @MainActor
    func testStoppingARunningTurnOffersResumeThread() async {
        let client = PreviewGoatCoreClient()
        let vm = ThreadDetailViewModel(threadID: "thr-ios-scaffold", machineID: "mac-studio", client: client)
        await vm.load()
        XCTAssertEqual(vm.trailingControl, .stop(accessibilityLabel: "Stop agent"))
        await vm.stopActiveRun()
        XCTAssertTrue(vm.runState.canResume)
        XCTAssertEqual(vm.trailingControl, .resume)
    }

    private func makeInput(
        draftEmpty: Bool = false,
        stopping: Bool = false,
        canStop: Bool = false,
        canResume: Bool = false,
        phase: ComposerRunPhase = .idle,
        canSteer: Bool = false,
        queueCount: Int = 0,
        followUp: ComposerFollowUpBehavior = .steer,
        editing: Bool = false,
        local: Bool = false,
        deferred: Bool = false
    ) -> ComposerTrailingControlInput {
        ComposerTrailingControlInput(
            draftIsEmpty: draftEmpty,
            isStopping: stopping,
            run: ComposerRunState(
                phase: phase,
                canSteer: canSteer,
                canStop: canStop,
                canResume: canResume,
                queueCount: queueCount
            ),
            followUp: followUp,
            isEditingQueuedMessage: editing,
            isLocalCommand: local,
            deliveryDeferred: deferred
        )
    }

    private func sendPresentation(_ control: ComposerTrailingControl) -> ComposerSendPresentation {
        guard case .send(let presentation) = control else {
            XCTFail("Expected send presentation, got \(control)")
            return ComposerSendPresentation(
                label: "",
                icon: .arrowUp,
                primaryMode: .auto,
                alternateMode: nil,
                menuAccessibilityLabel: nil,
                longPressItems: []
            )
        }
        return presentation
    }

    private func openApprovalMessage() -> ThreadMessageItem {
        ThreadMessageItem(
            id: "msg-approval-open",
            role: .assistant,
            authorLabel: "GOAT",
            body: "Need approval",
            timestampLabel: "Now",
            isStreaming: false,
            inlineApproval: ThreadInlineApprovalCard(
                decisionID: "dec-open",
                title: "Run command",
                summary: "Allow the command",
                requiresBiometricApproval: false
            )
        )
    }

    private func openAskMessage() -> ThreadMessageItem {
        ThreadMessageItem(
            id: "msg-ask-open",
            role: .assistant,
            authorLabel: "GOAT",
            body: "Which one?",
            timestampLabel: "Now",
            isStreaming: false,
            askRequest: ThreadAskRequestCard(
                decisionID: "ask-open",
                question: "Which one?",
                options: ["A", "B"]
            )
        )
    }
}

