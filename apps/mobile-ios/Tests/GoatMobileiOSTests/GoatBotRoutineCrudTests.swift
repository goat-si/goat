import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Parity pass 16: routine create, edit and delete on GOAT Bot Home (RN e9e35007f2, #6416): R16-10 the check-in form,
/// R16-11 Edit and Delete with their copy, R16-15 Edit pushing Scheduled tasks over the chat.
@MainActor
final class GoatBotRoutineCrudTests: XCTestCase {
    private static let writable = GoatBotRoutineAccess(crud: true, canWrite: true, botThreadID: "thread-goat")
    private static let noWrite = GoatBotRoutineAccess(crud: true, canWrite: false, botThreadID: "thread-goat")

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

    /// RN MobileBotRoutines.tsx:104-117: on a host with routine create, edit and delete, the form shows only while this
    /// phone can write. An older host keeps today's rows and the desktop note.
    func testCheckInShowsOnlyOnACapableHostWithWrite() async {
        let (writable, _) = await loaded(Self.writable)
        XCTAssertTrue(writable.showsCheckInButton)
        XCTAssertFalse(writable.showsCheckInFields)
        let (noWrite, _) = await loaded(Self.noWrite)
        XCTAssertFalse(noWrite.showsCheckInForm)
        let (older, _) = await loaded(.readOnly)
        XCTAssertFalse(older.showsCheckInForm)
        XCTAssertEqual(older.routinesFootnote, "Edit or delete routines on desktop.")
    }

    /// RN MobileBotCheckInForm.tsx:59-60: a bot that already has its check-in shows no button until the form is open.
    func testExistingCheckInHidesTheButton() async {
        let existing = GoatBotRoutine(id: GoatBotCheckIn.routineID(botThreadID: "thread-goat"), title: "Morning ping",
                                      prompt: GoatBotCheckIn.prompt, schedule: .daily(weekdays: [1], timeOfDay: "08:00"), enabled: true)
        let (viewModel, _) = await loaded(Self.writable, extra: [existing])
        XCTAssertTrue(viewModel.checkInExists)
        XCTAssertFalse(viewModel.showsCheckInButton)
        XCTAssertEqual(GoatBotRoutineCrudCopy.checkInHelp(botName: "GOAT Bot", existing: true),
                       "GOAT Bot already checks in on you. Save to change when.")
    }

    /// Defaults to 09:00 Monday to Friday, the last day cannot be removed, and Save sends one upsert keyed by the bot's thread
    /// with the weekdays in order, closes the form and reads the list again.
    func testCheckInDefaultsGuardAndSave() async {
        let (viewModel, service) = await loaded(Self.writable)
        viewModel.openCheckIn()
        XCTAssertTrue(viewModel.showsCheckInFields)
        XCTAssertEqual(viewModel.routineEdit.checkIn.timeOfDay, "09:00")
        XCTAssertEqual(viewModel.routineEdit.checkIn.weekdays, [1, 2, 3, 4, 5])
        XCTAssertEqual(GoatBotCheckIn.weekOrder.map { GoatBotCheckIn.weekdayLabels[$0] }, ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"])
        for day in [1, 2, 3, 4, 5] { viewModel.toggleCheckInDay(day) }
        XCTAssertEqual(viewModel.routineEdit.checkIn.weekdays, [5], "the last selected day stays")
        viewModel.toggleCheckInDay(0)
        viewModel.setCheckInTime("07:30")
        let loadsBefore = await service.count("loadHome")
        await viewModel.saveCheckIn()
        let sent = await service.checkIns
        XCTAssertEqual(sent.count, 1)
        XCTAssertEqual(sent.first?.botThreadID, "thread-goat")
        XCTAssertEqual(sent.first?.timeOfDay, "07:30")
        XCTAssertEqual(sent.first?.weekdays, [0, 5])
        XCTAssertEqual(GoatBotCheckIn.routineID(botThreadID: "thread-goat"), "goat-bot-check-in:thread-goat")
        XCTAssertFalse(viewModel.routineEdit.checkIn.open)
        XCTAssertNil(viewModel.routineEdit.checkIn.pending)
        await viewModel.homeTask?.value
        let loadsAfter = await service.count("loadHome")
        XCTAssertEqual(loadsAfter, loadsBefore + 1)
    }

    /// RN: a refused save keeps the form open with "Couldn't save the check-in: {error}".
    func testCheckInSaveFailureShowsTheError() async {
        let (viewModel, service) = await loaded(Self.writable)
        await service.setError("upsertCheckIn", GoatBotServiceError.failed("host refused"))
        viewModel.openCheckIn()
        await viewModel.saveCheckIn()
        XCTAssertTrue(viewModel.routineEdit.checkIn.open)
        XCTAssertEqual(viewModel.routineEdit.checkIn.error, "Couldn't save the check-in: host refused")
    }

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

    /// RN MobileBotRoutines.tsx:364-379, 90-96: Edit and Delete show on a capable host. Without settings:write they stay
    /// disabled and the permission note replaces the desktop note.
    func testChipsAndFootnoteFollowWritePermission() async throws {
        let (writable, _) = await loaded(Self.writable)
        let routine = try XCTUnwrap(writable.routines.first)
        XCTAssertTrue(writable.showsRoutineCrudControls)
        XCTAssertTrue(writable.showsRoutineEdit)
        XCTAssertFalse(writable.isRoutineCrudDisabled(routine))
        XCTAssertNil(writable.routinesFootnote)

        let (noWrite, _) = await loaded(Self.noWrite)
        XCTAssertTrue(noWrite.showsRoutineCrudControls)
        XCTAssertTrue(noWrite.isRoutineCrudDisabled(routine))
        XCTAssertEqual(noWrite.routinesFootnote, "Settings write permission is required on this device.")
        noWrite.requestDeleteRoutine(routine.id)
        XCTAssertNil(noWrite.routineEdit.pendingDelete)

        let (older, _) = await loaded(.readOnly)
        XCTAssertFalse(older.showsRoutineCrudControls)
        XCTAssertFalse(older.showsRoutineEdit)
    }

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

    /// RN: a refused delete keeps the row and shows "Couldn't delete this routine: {error}" under it.
    func testDeleteFailureShowsUnderTheRow() async {
        let (viewModel, service) = await loaded(Self.writable)
        await service.setError("deleteRoutine", GoatBotServiceError.failed("not the owner"))
        viewModel.requestDeleteRoutine("rt-ci")
        await viewModel.confirmDeleteRoutine()
        XCTAssertTrue(viewModel.routines.contains { $0.id == "rt-ci" })
        XCTAssertEqual(viewModel.routineEdit.deleteErrors["rt-ci"], "Couldn't delete this routine: not the owner")
        XCTAssertFalse(viewModel.routinesBusy.contains("rt-ci"))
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

    /// P17B-06: on iPadOS the dialog also closes by a tap outside or Escape, which must drop the pending delete
    /// (RN Dialog.confirm, MobileBotRoutines.tsx:287-294).
    func testDismissingTheDeleteDialogDropsThePendingDelete() async {
        let (viewModel, service) = await loaded(Self.writable)
        viewModel.requestDeleteRoutine("rt-ci")
        XCTAssertTrue(viewModel.deleteConfirmationPresented)
        viewModel.deleteConfirmationPresented = false
        XCTAssertNil(viewModel.routineEdit.pendingDelete)
        await viewModel.confirmDeleteRoutine()
        let deleted = await service.deletedRoutines
        XCTAssertEqual(deleted, [])
    }

    /// The relay's device check found the delete confirmation drawn as an anchored popover with no Cancel on iOS 27. RN's
    /// Dialog.confirm is a system alert with Cancel first and a destructive Delete (Dialog.tsx:10-19,
    /// MobileBotRoutines.tsx:285-295).
    func testDeleteConfirmationIsAnAlertWithCancel() async throws {
        let (viewModel, _) = await loaded(Self.writable)
        viewModel.requestDeleteRoutine("rt-ci")
        let alert = try XCTUnwrap(viewModel.routineEdit.pendingDelete?.alert)
        XCTAssertEqual(alert.title, "Delete routine?")
        XCTAssertEqual(alert.message, "CI watch")
        XCTAssertEqual(alert.actions, [.init("Cancel", role: .cancel), .init("Delete", role: .destructive)])
    }

    /// Run now asks through the same RN Dialog.confirm (MobileBotRoutines.tsx:238-251).
    func testRunConfirmationIsAnAlertWithCancel() {
        let alert = GoatBotRunConfirmation(routineID: "rt-ci", routineTitle: "CI watch", machineLabel: "mac-studio").alert
        XCTAssertEqual(alert.title, "Run routine on mac-studio?")
        XCTAssertEqual(alert.actions, [.init("Cancel", role: .cancel), .init("Run on mac-studio", role: .standard)])
    }

    /// Home presents both confirmations as system alerts; a confirmation dialog would hide Cancel in a popover.
    func testHomeConfirmationsAreSystemAlerts() throws {
        let path = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().appendingPathComponent("Sources/Features/GoatBotFull/GoatBotRoutinesAndApprovalsView.swift")
        let file = try String(contentsOf: path, encoding: .utf8)
        XCTAssertFalse(file.contains(".confirmationDialog("))
        XCTAssertEqual(file.components(separatedBy: ".goatBotConfirmAlert(").count - 1, 2)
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

    /// P17B-07: a saved check-in refreshes the routines in place, without the loading line (RN reads the list from its
    /// subscription, MobileBotCheckInForm.tsx:96-106).
    func testASavedCheckInRefreshesTheRoutinesInPlace() async {
        let (viewModel, service) = await loaded(Self.writable)
        viewModel.openCheckIn()
        await service.hold("loadHome")
        await viewModel.saveCheckIn()
        XCTAssertEqual(viewModel.homePhase, .loaded)
        XCTAssertFalse(viewModel.routines.isEmpty)
        await service.arrived("loadHome", times: 2)
        await service.release("loadHome")
        await viewModel.homeTask?.value
        XCTAssertEqual(viewModel.homePhase, .loaded)
    }

    /// RN MobileBotRoutines.tsx:357-361: a work trigger rotates its secret from Edit when this phone can manage it there.
    func testWorkTriggerNoteNamesEditOnlyWhenEditCanOpen() async throws {
        let (writable, _) = await loaded(Self.writable)
        let trigger = try XCTUnwrap(writable.routines.first { $0.id == "rt-work" })
        XCTAssertEqual(writable.webhookNote(for: trigger),
                       "Signed deliveries to the webhook URL start work in its project. Rotate its signing secret from Edit.")
        let (noPage, _) = await loaded(Self.writable, scheduledTasks: false)
        XCTAssertFalse(noPage.showsRoutineEdit)
        XCTAssertEqual(noPage.webhookNote(for: trigger),
                       "Signed deliveries to the webhook URL start work in its project. Manage the URL and signing secret on web or desktop.")
        let (noWrite, _) = await loaded(Self.noWrite)
        XCTAssertEqual(noWrite.webhookNote(for: trigger),
                       "Signed deliveries to the webhook URL start work in its project. Manage the URL and signing secret on web or desktop.")
    }

    /// RN editRoutine: Edit opens Settings › Scheduled tasks only for a phone that can manage routines.
    func testEditOpensScheduledTasksOnlyWithWrite() async {
        var opens = 0
        let (writable, _) = await loaded(Self.writable, opened: { opens += 1 })
        writable.editRoutine("rt-ci")
        XCTAssertEqual(opens, 1)
        let (noWrite, _) = await loaded(Self.noWrite, opened: { opens += 1 })
        noWrite.editRoutine("rt-ci")
        XCTAssertEqual(opens, 1)
    }

    /// The Preview hosts report routine create, edit and delete. The shipping client without the calls stays read-only.
    func testPreviewIsCapableAndTheShippingClientIsReadOnly() async throws {
        let preview = try await PreviewGoatBotFullService().loadHome(botID: "bot-goat")
        XCTAssertEqual(preview.routineAccess, GoatBotRoutineAccess(crud: true, canWrite: true, botThreadID: "bot-goat"))
        let shipping = ClientGoatBotFullService(client: UnconfiguredGoatCoreClient())
        do {
            try await shipping.deleteRoutine(botID: "bot-goat", routineID: "rt-ci")
            XCTFail("Expected the call to fail closed")
        } catch let error as GoatCoreError {
            XCTAssertEqual(error, .coreBindingNotAttached(operation: "deleteScheduledTask"))
        }
    }

    // MARK: - R16-15 Edit pushes Scheduled tasks over the chat

    /// RN GoatBotScreen.tsx:705-720,1042-1049: Edit closes Home, and once the sheet has gone Scheduled tasks is pushed
    /// on the chat's stack, so Back returns to the bot.
    func testEditClosesHomeThenPushesScheduledTasksOverTheChat() async throws {
        let navigator = GoatNavigator(registry: GoatDestinationRegistry(), effects: .none, onUnregisteredRoute: { _ in })
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview, navigator: navigator)
        let state = GoatBotRouteState()
        let navigation = GoatBotRouteScreen.navigation(workspace: workspace, state: state, openURL: { _ in })
        XCTAssertFalse(navigation.scheduledTasksAvailable(), "hidden until the Settings lane registers the page")
        state.isHomePresented = true
        navigation.openScheduledTasks()
        XCTAssertTrue(state.isHomePresented)

        navigator.registry.register(.settingsScheduledTasks) { _ in EmptyView() }
        navigator.registry.register(.goatBot) { _ in EmptyView() }
        XCTAssertTrue(navigation.scheduledTasksAvailable())
        navigator.navigate(.goatBot(botId: nil, rosterEnvironmentId: nil))
        navigation.openScheduledTasks()
        XCTAssertFalse(state.isHomePresented)
        XCTAssertEqual(navigator.path, [.goatBot(botId: nil, rosterEnvironmentId: nil)], "nothing opens over the sheet")
        state.homeDismissed(navigator: navigator)
        let page = try XCTUnwrap(GoatRoute.settingsPageRoute(.settingsScheduledTasks))
        XCTAssertEqual(navigator.path, [.goatBot(botId: nil, rosterEnvironmentId: nil), page])
        XCTAssertFalse(navigator.isSettingsOpen)
        state.homeDismissed(navigator: navigator)
        XCTAssertEqual(navigator.path.count, 2, "pushed once")
    }

    /// The app's own registrations (#6739 registers Scheduled tasks): Edit shows, and the page it pushes can be drawn.
    func testTheAppRegistersScheduledTasksForEdit() async throws {
        let navigator = GoatNavigator(registry: GoatDestinationRegistry(), effects: .none, onUnregisteredRoute: { route in
            XCTFail("Unregistered route \(route.name.rawValue)")
        })
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview, navigator: navigator)
        GoatAppDestinations.register(into: navigator.registry, workspace: workspace)
        let state = GoatBotRouteState()
        let navigation = GoatBotRouteScreen.navigation(workspace: workspace, state: state, openURL: { _ in })
        XCTAssertTrue(navigation.scheduledTasksAvailable())
        navigator.navigate(.goatBot(botId: nil, rosterEnvironmentId: nil))
        state.isHomePresented = true
        navigation.openScheduledTasks()
        state.homeDismissed(navigator: navigator)
        let page = try XCTUnwrap(GoatRoute.settingsPageRoute(.settingsScheduledTasks))
        XCTAssertEqual(navigator.path, [.goatBot(botId: nil, rosterEnvironmentId: nil), page])
    }
}
