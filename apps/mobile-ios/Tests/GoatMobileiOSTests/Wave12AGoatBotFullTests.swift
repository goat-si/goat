import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Wave 12A-iOS: GOAT Bot chat, approvals, routines and composer guards (plan T1-T21).
@MainActor
final class Wave12AGoatBotFullTests: XCTestCase {
    private let approval = GoatBotFullFixtures.commandApproval

    // T1
    func testApprovalDoubleTapSendsOneDecision() async {
        let service = ScriptedGoatBotService()
        let viewModel = await GoatBotFullTestHarness.loaded(service)
        await service.hold("respond")
        let first = Task { await viewModel.respond(to: approval, decision: .accept) }
        await service.arrived("respond")
        // Repeat taps run as their own tasks, so a missing guard shows up as extra calls rather than a hang.
        let second = Task { await viewModel.respond(to: approval, decision: .accept) }
        let third = Task { await viewModel.respond(to: approval, decision: .decline) }
        XCTAssertTrue(viewModel.approvalsInFlight.contains(approval.requestID))
        XCTAssertFalse(viewModel.canRespond(to: approval))
        await service.release("respond")
        await first.value
        await second.value
        await third.value
        let calls = await service.count("respond")
        XCTAssertEqual(calls, 1)
    }

    // T2a
    func testNotResumableApprovalCannotRespond() async {
        let service = ScriptedGoatBotService()
        let viewModel = await GoatBotFullTestHarness.loaded(service)
        let dead = GoatBotApproval(requestID: "req-dead", threadTitle: "Run", requestKind: .command, responseCapability: .notResumable)
        XCTAssertFalse(viewModel.canRespond(to: dead))
        await viewModel.respond(to: dead, decision: .accept)
        let calls = await service.count("respond")
        XCTAssertEqual(calls, 0)
        XCTAssertEqual(
            GoatBotApprovalCopy.notResumable,
            "The provider process for this request is no longer available. Interrupt or restart the run to continue."
        )
    }

    // T2b
    func testApprovalWithoutOperateCannotRespond() async {
        let service = ScriptedGoatBotService()
        let viewModel = await GoatBotFullTestHarness.loaded(service)
        let readOnly = GoatBotApproval(requestID: "req-ro", threadTitle: "Run", requestKind: .command, canOperate: false)
        XCTAssertFalse(viewModel.canRespond(to: readOnly))
        await viewModel.respond(to: readOnly, decision: .accept)
        let calls = await service.count("respond")
        XCTAssertEqual(calls, 0)
        XCTAssertEqual(GoatBotApprovalCopy.cannotOperate, "This connection cannot respond to approvals.")
    }

    // T3
    func testApprovalSuccessHoldsLockUntilRemoved() async {
        let service = ScriptedGoatBotService()
        let viewModel = await GoatBotFullTestHarness.loaded(service)
        await viewModel.respond(to: approval, decision: .accept)
        XCTAssertTrue(viewModel.approvalsInFlight.contains(approval.requestID), "success holds the lock")
        XCTAssertNil(viewModel.approvalErrors[approval.requestID])
        viewModel.apply(.approvals([]))
        XCTAssertTrue(viewModel.approvalsInFlight.isEmpty)
        XCTAssertTrue(viewModel.approvals.isEmpty)
    }

    // T4
    func testApprovalNoLongerOpenShowsClosedNotice() async {
        let service = ScriptedGoatBotService()
        let viewModel = await GoatBotFullTestHarness.loaded(service)
        await service.setError("respond", GoatBotServiceError.requestNoLongerOpen)
        await viewModel.respond(to: approval, decision: .accept)
        XCTAssertTrue(viewModel.closedApprovalIDs.contains(approval.requestID))
        XCTAssertFalse(viewModel.approvalsInFlight.contains(approval.requestID))
        XCTAssertNil(viewModel.approvalErrors[approval.requestID])
        XCTAssertFalse(viewModel.canRespond(to: approval))
    }

    // T5
    func testApprovalFailureReleasesLockWithServerMessage() async {
        let service = ScriptedGoatBotService()
        let viewModel = await GoatBotFullTestHarness.loaded(service)
        await service.setError("respond", GoatBotServiceError.failed("Machine is busy"))
        await viewModel.respond(to: approval, decision: .accept)
        XCTAssertEqual(viewModel.approvalErrors[approval.requestID], "Machine is busy")
        XCTAssertTrue(viewModel.canRespond(to: approval), "failure releases the lock")
        await service.setError("respond", GoatBotServiceError.failed(""))
        await viewModel.respond(to: approval, decision: .accept)
        XCTAssertEqual(viewModel.approvalErrors[approval.requestID], "Failed to submit approval decision.")
        await service.setError("respond", CancellationError())
        await viewModel.respond(to: approval, decision: .accept)
        XCTAssertNil(viewModel.approvalErrors[approval.requestID])
        XCTAssertTrue(viewModel.canRespond(to: approval))
    }

    // T6
    func testRoutineToggleBusyGuardAndReverseErrors() async {
        let service = ScriptedGoatBotService()
        let viewModel = await GoatBotFullTestHarness.loaded(service)
        await service.hold("setRoutineEnabled")
        let first = Task { await viewModel.setRoutineEnabled("rt-ci", enabled: false) }
        await service.arrived("setRoutineEnabled")
        let second = Task { await viewModel.setRoutineEnabled("rt-ci", enabled: false) }
        let routine = viewModel.routines.first { $0.id == "rt-ci" }
        XCTAssertTrue(viewModel.isSwitchDisabled(try XCTUnwrap(routine)))
        await service.release("setRoutineEnabled")
        await first.value
        await second.value
        let calls = await service.count("setRoutineEnabled")
        XCTAssertEqual(calls, 1)
        XCTAssertEqual(viewModel.routines.first { $0.id == "rt-ci" }?.enabled, false)
        XCTAssertEqual(viewModel.routines.last?.enabled, false, "paused routines sort after enabled ones")

        await service.setError("setRoutineEnabled", GoatBotServiceError.failed("offline"))
        await viewModel.setRoutineEnabled("rt-brief", enabled: false)
        XCTAssertEqual(viewModel.routineErrors["rt-brief"], "Couldn't pause this routine: offline")
        XCTAssertEqual(viewModel.routines.first { $0.id == "rt-brief" }?.enabled, true)
        await viewModel.setRoutineEnabled("rt-ci", enabled: true)
        XCTAssertEqual(viewModel.routineErrors["rt-ci"], "Couldn't resume this routine: offline")
    }

    // T7
    func testRunNowRequiresConfirmation() async {
        let service = ScriptedGoatBotService()
        let viewModel = await GoatBotFullTestHarness.loaded(service)
        viewModel.requestRunNow("rt-brief")
        var calls = await service.count("runRoutineNow")
        XCTAssertEqual(calls, 0)
        let confirmation = try? XCTUnwrap(viewModel.pendingRunConfirmation)
        XCTAssertEqual(confirmation?.title, "Run routine on mac-studio?")
        XCTAssertEqual(confirmation?.message, "Start “Morning briefing” now on mac-studio?")
        XCTAssertEqual(confirmation?.confirmText, "Run on mac-studio")
        XCTAssertEqual(confirmation?.cancelText, "Cancel")
        viewModel.cancelRunNow()
        await viewModel.confirmRunNow()
        calls = await service.count("runRoutineNow")
        XCTAssertEqual(calls, 0, "cancel never runs")
        viewModel.requestRunNow("rt-brief")
        await viewModel.confirmRunNow()
        calls = await service.count("runRoutineNow")
        XCTAssertEqual(calls, 1)
        viewModel.requestRunNow("rt-hook")
        XCTAssertNil(viewModel.pendingRunConfirmation, "webhook routines have no Run now")
        await service.setError("runRoutineNow", GoatBotServiceError.failed("busy"))
        viewModel.requestRunNow("rt-ci")
        await viewModel.confirmRunNow()
        XCTAssertEqual(viewModel.runErrors["rt-ci"], "Couldn't run this routine: busy")
    }

    // T8
    func testStaleChatSwitchNeverAppliesOldLoad() async {
        let service = ScriptedGoatBotService()
        await service.hold("loadChat:chat-main")
        let viewModel = GoatBotFullViewModel(service: service, clock: GoatBotFullFixtures.clock, now: { GoatBotFullFixtures.referenceDate })
        await viewModel.start()
        await service.arrived("loadChat")
        let stale = viewModel.loadTask
        let staleGeneration = viewModel.generation
        viewModel.selectChat("chat-release")
        await viewModel.loadTask?.value
        XCTAssertEqual(viewModel.chatID, "chat-release")
        XCTAssertEqual(viewModel.rows.map(\.id), ["chat-release-u", "chat-release-b"])
        await service.release("loadChat:chat-main")
        await stale?.value
        XCTAssertGreaterThan(viewModel.generation, staleGeneration)
        XCTAssertEqual(viewModel.rows.map(\.id), ["chat-release-u", "chat-release-b"], "the old chat's load never lands")
        XCTAssertTrue(viewModel.approvals.isEmpty)
        XCTAssertNil(viewModel.briefing)
    }

    // T9
    func testStreamingAppendsOnlyAtHeldEndAndResyncsOnMismatch() async {
        let service = ScriptedGoatBotService()
        let viewModel = await GoatBotFullTestHarness.loaded(service)
        let held = "Running the checkout suite now".utf16.count
        viewModel.apply(.appendText(rowID: "b-2", offset: held, text: " — 3 of 12"))
        XCTAssertEqual(viewModel.rows.first { $0.id == "b-2" }?.text, "Running the checkout suite now — 3 of 12")
        XCTAssertNil(viewModel.markdownByRowID["b-2"], "streaming rows are not parsed per delta")
        viewModel.apply(.finishRow(rowID: "b-2"))
        XCTAssertNotNil(viewModel.markdownByRowID["b-2"])
        XCTAssertEqual(viewModel.resyncCount, 0)

        let loadsBefore = await service.count("loadChat")
        viewModel.apply(.appendText(rowID: "b-1", offset: 3, text: "zzz"))
        XCTAssertEqual(viewModel.resyncCount, 1)
        XCTAssertFalse(viewModel.rows.isEmpty, "loaded rows stay while resyncing")
        await viewModel.loadTask?.value
        let loadsAfter = await service.count("loadChat")
        XCTAssertEqual(loadsAfter, loadsBefore + 1)
        XCTAssertFalse(viewModel.rows.contains { $0.text.contains("zzz") })
        if viewModel.resyncCount == 1 { await service.arrived("chatEvents", times: 2) }

        viewModel.apply(.removeRow(rowID: "missing"))
        XCTAssertEqual(viewModel.resyncCount, 2, "an unknown row resyncs too")
        await viewModel.loadTask?.value
    }

    // T10
    func testRecoverableErrorKeepsLoadedRows() async {
        let service = ScriptedGoatBotService()
        let viewModel = await GoatBotFullTestHarness.loaded(service)
        let rows = viewModel.rows
        await service.setError("loadChat", GoatBotServiceError.failed("Computer offline"))
        viewModel.retry()
        await viewModel.loadTask?.value
        XCTAssertEqual(viewModel.rows, rows)
        XCTAssertEqual(viewModel.banner, "Computer offline")
        XCTAssertEqual(viewModel.loadPhase, .loaded)
    }

    // T11
    func testOpenArtifactPresentsAndCallsBack() async {
        let service = ScriptedGoatBotService()
        let viewModel = await GoatBotFullTestHarness.loaded(service)
        var opened: [GoatBotArtifactRef] = []
        viewModel.navigation.openArtifact = { opened.append($0) }
        viewModel.openArtifact(GoatBotFullFixtures.artifact)
        // The artifact opens on the open chat's machine (pass-7 fix-check: a label is never machine identity).
        let owned = GoatBotArtifactRef(
            artifactID: GoatBotFullFixtures.artifact.artifactID, title: GoatBotFullFixtures.artifact.title,
            version: GoatBotFullFixtures.artifact.version, machineLabel: GoatBotFullFixtures.artifact.machineLabel,
            machineID: viewModel.bot?.machineID
        )
        XCTAssertEqual(viewModel.presentedArtifact, owned)
        XCTAssertEqual(opened, [owned])
        XCTAssertEqual(GoatBotFullFixtures.artifact.accessibilityLabel, "Open Release notes draft")
    }

    // T15
    func testStopReplacesSendAndGuardsDoubleStop() async {
        let service = ScriptedGoatBotService()
        let viewModel = await GoatBotFullTestHarness.loaded(service)
        XCTAssertTrue(viewModel.showsStop)
        viewModel.composerText = "more"
        XCTAssertFalse(viewModel.showsStop, "a draft brings Send back")
        viewModel.composerText = ""
        await service.hold("stopTurn")
        let first = Task { await viewModel.stop() }
        await service.arrived("stopTurn")
        let second = Task { await viewModel.stop() }
        XCTAssertTrue(viewModel.stopPending)
        XCTAssertEqual(GoatBotChatCopy.stopping("GOAT Bot"), "Stopping GOAT Bot's current turn")
        await service.release("stopTurn")
        await first.value
        await second.value
        let calls = await service.count("stopTurn")
        XCTAssertEqual(calls, 1)
        viewModel.apply(.turnRunning(false))
        XCTAssertFalse(viewModel.stopPending)
        XCTAssertFalse(viewModel.showsStop)
    }

    // T16
    func testFailedSendCaptionStates() async {
        let service = ScriptedGoatBotService()
        let viewModel = await GoatBotFullTestHarness.loaded(service)
        XCTAssertEqual(GoatBotFailureReason.connection.text, "Lost connection to the computer.")
        XCTAssertEqual(GoatBotRejection.notAccepted.text(botName: "GOAT Bot"), "GOAT Bot did not accept this message")
        XCTAssertTrue(viewModel.canEdit(rowID: "u-2"))
        viewModel.retry(rowID: "u-2")
        XCTAssertEqual(viewModel.rows.first { $0.id == "u-2" }?.delivery, .sending)
        await service.arrived("send")
        viewModel.discard(rowID: "u-1")
        XCTAssertFalse(viewModel.rows.contains { $0.id == "u-1" })
        viewModel.edit(rowID: "u-2")
        XCTAssertEqual(viewModel.composerText, "Ship the notes when CI passes.")
        XCTAssertFalse(viewModel.rows.contains { $0.id == "u-2" })
    }

    // T19
    func testComposerMenuItemsFollowRN() async {
        let service = ScriptedGoatBotService()
        let viewModel = await GoatBotFullTestHarness.loaded(service)
        XCTAssertEqual(
            viewModel.composerMenuItems.map(\.title),
            ["Photo Library", "Take Photo", "Choose Files", "New routine", "Reset session", "Reset bot memory"]
        )
        let photosOnly = ScriptedGoatBotService(bots: [
            GoatBotFullBot(id: "bot-goat", name: "GOAT Bot", machineName: "mac-studio", isConnected: true,
                           chats: [GoatBotChat(id: "chat-main", title: "GOAT Bot")], maxUploadBytes: nil),
        ])
        let photosViewModel = await GoatBotFullTestHarness.loaded(photosOnly)
        XCTAssertFalse(photosViewModel.composerMenuItems.contains(.chooseFiles))
        let offline = ScriptedGoatBotService(bots: [GoatBotFullFixtures.bots[2]])
        let offlineViewModel = await GoatBotFullTestHarness.loaded(offline)
        XCTAssertEqual(offlineViewModel.composerMenuItems, [.photoLibrary, .takePhoto, .chooseFiles])
        XCTAssertFalse(offlineViewModel.chatCanSend)
        XCTAssertTrue(offlineViewModel.showsComposerMenuButton, "a dimmed + stays where attachments exist")
        viewModel.newRoutine()
        XCTAssertEqual(viewModel.composerText, "Set up a routine: ")
    }

    // T20
    func testResetBotMemoryNeedsConfirmation() async {
        let service = ScriptedGoatBotService()
        let viewModel = await GoatBotFullTestHarness.loaded(service)
        viewModel.requestResetBotMemory()
        var calls = await service.count("resetBotMemory")
        XCTAssertEqual(calls, 0)
        XCTAssertTrue(viewModel.pendingMemoryReset)
        XCTAssertEqual(GoatBotChatCopy.resetMemoryTitle("GOAT Bot"), "Reset GOAT Bot's memory?")
        viewModel.cancelResetBotMemory()
        await viewModel.confirmResetBotMemory()
        calls = await service.count("resetBotMemory")
        XCTAssertEqual(calls, 0)
        viewModel.requestResetBotMemory()
        await viewModel.confirmResetBotMemory()
        calls = await service.count("resetBotMemory")
        XCTAssertEqual(calls, 1)
        XCTAssertEqual(viewModel.alert?.message, "Bot memory reset. Active sessions will start fresh without prior memory.")
        await service.setError("resetSession", GoatBotServiceError.failed("no session"))
        await viewModel.resetSession()
        XCTAssertEqual(viewModel.alert?.title, "Could not reset the bot session")
    }

    // T21
    func testAttachmentOnlySendAndRemove() async throws {
        let service = ScriptedGoatBotService()
        let viewModel = await GoatBotFullTestHarness.loaded(service)
        viewModel.apply(.turnRunning(false))
        viewModel.stageData(Data("hello".utf8), fileName: "notes.txt", mimeType: "text/plain", failureTitle: GoatBotChatCopy.attachFailed)
        viewModel.stageData(Data("a".utf8), fileName: "b.txt", mimeType: "text/plain", failureTitle: GoatBotChatCopy.attachFailed)
        XCTAssertEqual(viewModel.attachments.count, 2)
        let removed = try XCTUnwrap(viewModel.attachments.last)
        viewModel.removeAttachment(id: removed.id)
        XCTAssertFalse(FileManager.default.fileExists(atPath: try XCTUnwrap(URL(string: removed.localURI)).path))
        XCTAssertTrue(viewModel.canSubmit, "attachments alone are a draft")
        viewModel.send()
        await service.arrived("send")
        let sent = await service.sent
        XCTAssertEqual(sent.last?.attachments, 1)
        XCTAssertTrue(viewModel.attachments.isEmpty)
        let big = Data(count: GoatBotAttachmentLimits.maxImageBytes + 1)
        viewModel.stageData(big, fileName: "huge.png", mimeType: "image/png", failureTitle: GoatBotChatCopy.attachFailed)
        // A photo this large is made smaller first, away from the main thread. This one is no picture.
        let deadline = ContinuousClock.now.advanced(by: .seconds(10))
        // discipline-allow: test-fixed-sleep looks again until the photo is settled, with a deadline
        while viewModel.attachmentsBeingFitted > 0, ContinuousClock.now < deadline { try await Task.sleep(for: .milliseconds(5)) }
        XCTAssertEqual(viewModel.attachmentAlert?.message, "'huge.png' exceeds the 10 MB attachment limit.")
    }
    // C-gate P1-1: another chat never shows this chat's draft. Build 33 keeps the files with their chat, as Build31BotDraftTests keeps
    // the words. They were deleted before, also a photo just taken that exists nowhere else.
    func testChatSwitchKeepsStagedFilesWithTheirChat() async throws {
        let service = ScriptedGoatBotService()
        let viewModel = await GoatBotFullTestHarness.loaded(service)
        viewModel.composerText = "for the main chat"
        viewModel.stageData(Data("x".utf8), fileName: "a.txt", mimeType: "text/plain", failureTitle: GoatBotChatCopy.attachFailed)
        let staged = try XCTUnwrap(viewModel.attachments.first)
        viewModel.selectChat("chat-release")
        XCTAssertEqual(viewModel.composerText, "")
        XCTAssertTrue(viewModel.attachments.isEmpty)
        let file = try XCTUnwrap(URL(string: staged.localURI))
        XCTAssertTrue(FileManager.default.fileExists(atPath: file.path))
        viewModel.stageData(Data("y".utf8), fileName: "b.txt", mimeType: "text/plain", failureTitle: GoatBotChatCopy.attachFailed)
        let other = viewModel.attachments
        XCTAssertEqual(other.map(\.fileName), ["b.txt"])
        viewModel.selectChat("chat-main")
        XCTAssertEqual(viewModel.attachments, [staged])
        XCTAssertEqual(try Data(contentsOf: file), Data("x".utf8))
        viewModel.selectChat("chat-release")
        XCTAssertEqual(viewModel.attachments, other)
        await viewModel.loadTask?.value
    }

    // C-gate P1-2: a reset result never lands on the chat the person switched to.
    func testResetResultDoesNotAlertAnotherChat() async {
        let service = ScriptedGoatBotService()
        let viewModel = await GoatBotFullTestHarness.loaded(service)
        await service.hold("resetBotMemory")
        viewModel.requestResetBotMemory()
        let reset = Task { await viewModel.confirmResetBotMemory() }
        await service.arrived("resetBotMemory")
        viewModel.selectChat("chat-release")
        await service.release("resetBotMemory")
        await reset.value
        XCTAssertNil(viewModel.alert)
        XCTAssertFalse(viewModel.resetBusy, "the new chat is not left busy")
        await viewModel.loadTask?.value
    }
    // C-gate P1-1: a photo pick that started on another chat never lands here.
    func testStalePickIsDropped() async {
        let service = ScriptedGoatBotService()
        let viewModel = await GoatBotFullTestHarness.loaded(service)
        let pickedUnder = viewModel.generation
        viewModel.selectChat("chat-release")
        viewModel.stageData(
            Data("x".utf8),
            fileName: "late.jpg",
            mimeType: "image/jpeg",
            failureTitle: GoatBotChatCopy.attachFailed,
            expectedGeneration: pickedUnder
        )
        XCTAssertTrue(viewModel.attachments.isEmpty)
        viewModel.reportAttachmentFailure(title: GoatBotChatCopy.attachFailed, message: "Failed to read 'late.jpg'.", expectedGeneration: pickedUnder)
        XCTAssertNil(viewModel.attachmentAlert, "a stale pick's failure stays silent")
        XCTAssertEqual(GoatBotChatCopy.cameraUnavailableTitle, "Camera unavailable")
        XCTAssertEqual(
            GoatBotChatCopy.cameraUnavailableMessage,
            "This device has no camera to take a photo with. Choose one from your Photo Library instead."
        )
        await viewModel.loadTask?.value
    }
}
