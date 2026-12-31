import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Wave 12A-iOS: GOAT Bot chat, approvals, routines and composer guards (plan T1-T21).
@MainActor
final class Wave12AGoatBotFullTests: XCTestCase {
    private let approval = GoatBotFullFixtures.commandApproval

    func testANewChatDoubleTapOpensOneChat() async {
        let service = ScriptedGoatBotService()
        let viewModel = await GoatBotFullTestHarness.loaded(service)
        await service.hold("openChat")
        let first = Task { await viewModel.newChat() }
        await service.arrived("openChat")
        let second = Task { await viewModel.newChat() }
        for _ in 0..<20 { await Task.yield() }
        viewModel.open(bot: GoatBotFullFixtures.bots[1])
        let otherBot = Task { await viewModel.newChat() }
        await service.arrived("openChat", times: 2)
        await service.release("openChat")
        await first.value
        await second.value
        await otherBot.value
        let calls = await service.count("openChat")
        XCTAssertEqual(calls, 2, "one for each bot")
    }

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
