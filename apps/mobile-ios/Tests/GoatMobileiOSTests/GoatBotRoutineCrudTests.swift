import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Parity pass 16: routine create, edit and delete on GOAT Bot Home (RN e9e35007f2, #6416): R16-10 the check-in form,
/// R16-11 Edit and Delete with their copy, R16-15 Edit pushing Scheduled tasks over the chat.
@MainActor
final class GoatBotRoutineCrudTests: XCTestCase {
    private static let writable = GoatBotRoutineAccess(crud: true, canWrite: true, botThreadID: "thread-goat")

    /// The main bot's Home with the given access, plus a webhook work trigger.
    private func service(_ access: GoatBotRoutineAccess, extra: [GoatBotRoutine] = []) async -> ScriptedGoatBotService {
        let service = ScriptedGoatBotService()
        let base = GoatBotFullFixtures.home(botID: "bot-goat")
        let trigger = GoatBotRoutine(id: "rt-work", title: "PR trigger", prompt: "Start work on each PR.", schedule: .webhook,
                                     enabled: true, workTrigger: true)
        await service.setHome(GoatBotHomeSnapshot(botID: "bot-goat", machineLabel: base.machineLabel,
                                                  routines: base.routines + [trigger] + extra, channels: base.channels,
                                                  routineAccess: access))
        return service
    }

    private func loaded(_ access: GoatBotRoutineAccess, extra: [GoatBotRoutine] = [], scheduledTasks: Bool = true,
                        opened: (@MainActor () -> Void)? = nil) async -> (GoatBotFullViewModel, ScriptedGoatBotService) {
        let service = await service(access, extra: extra)
        let viewModel = await GoatBotFullTestHarness.loaded(service)
        viewModel.navigation = GoatBotFullNavigation(openScheduledTasks: { opened?() }, scheduledTasksAvailable: { scheduledTasks })
        return (viewModel, service)
    }

    // MARK: - R16-10 Check in on me

    /// RN settle: a change made while the save runs keeps the form open (it may still need saving), and Cancel during
    /// the save does not let the late reply reopen or close anything else.
    func testCheckInChangedWhileSavingStaysOpen() async {
        let (viewModel, service) = await loaded(Self.writable)
        viewModel.openCheckIn()
        // Fails here, not in a wait for a save that never starts, while the form is missing.
        guard viewModel.showsCheckInFields else { return XCTFail("The check-in form is not open") }
        await service.hold("upsertCheckIn")
        let save = Task { await viewModel.saveCheckIn() }
        await service.arrived("upsertCheckIn")
        XCTAssertTrue(viewModel.checkInSaveDisabled)
        viewModel.setCheckInTime("10:15")
        await service.release("upsertCheckIn")
        await save.value
        XCTAssertTrue(viewModel.routineEdit.checkIn.open)
        XCTAssertEqual(viewModel.routineEdit.checkIn.timeOfDay, "10:15")
        XCTAssertNil(viewModel.routineEdit.checkIn.pending)
    }

    // MARK: - R16-11 Edit and Delete

    /// RN Delete asks "Delete routine?" with the title, then deletes, and the row leaves the list.
    func testDeleteAsksThenRemovesTheRoutine() async {
        let (viewModel, service) = await loaded(Self.writable)
        viewModel.requestDeleteRoutine("rt-ci")
        let confirmation = viewModel.routineEdit.pendingDelete
        XCTAssertEqual(confirmation?.title, "Delete routine?")
        XCTAssertEqual(confirmation?.message, "CI watch")
        XCTAssertEqual(confirmation?.confirmText, "Delete")
        XCTAssertEqual(confirmation?.cancelText, "Cancel")
        viewModel.cancelDeleteRoutine()
        let afterCancel = await service.deletedRoutines
        XCTAssertEqual(afterCancel, [])
        viewModel.requestDeleteRoutine("rt-ci")
        await viewModel.confirmDeleteRoutine()
        let deleted = await service.deletedRoutines
        XCTAssertEqual(deleted, ["rt-ci"])
        XCTAssertFalse(viewModel.routines.contains { $0.id == "rt-ci" })
    }

    /// Review round 1 (P2): a list read that started before a delete finished cannot bring the deleted routine back.
    func testAReloadStartedBeforeADeleteDoesNotRestoreTheRow() async {
        let (viewModel, service) = await loaded(Self.writable)
        await service.hold("loadHome")
        viewModel.reloadHome()
        await service.arrived("loadHome", times: 2)
        viewModel.requestDeleteRoutine("rt-ci")
        await viewModel.confirmDeleteRoutine()
        XCTAssertFalse(viewModel.routines.contains { $0.id == "rt-ci" })
        await service.release("loadHome")
        await viewModel.homeTask?.value
        XCTAssertEqual(viewModel.homePhase, .loaded)
        XCTAssertFalse(viewModel.routines.contains { $0.id == "rt-ci" }, "the older read still listed it")
        XCTAssertTrue(viewModel.routines.contains { $0.id == "rt-brief" })
    }

    /// The dialog may close before its Delete action runs, so the action carries the routine it confirms.
    func testDeleteRunsWhenTheDialogClosesBeforeItsAction() async throws {
        let (viewModel, service) = await loaded(Self.writable)
        viewModel.requestDeleteRoutine("rt-ci")
        let confirmation = try XCTUnwrap(viewModel.routineEdit.pendingDelete)
        viewModel.deleteConfirmationPresented = false
        await viewModel.confirmDeleteRoutine(confirmation)
        let deleted = await service.deletedRoutines
        XCTAssertEqual(deleted, ["rt-ci"])
    }
}
