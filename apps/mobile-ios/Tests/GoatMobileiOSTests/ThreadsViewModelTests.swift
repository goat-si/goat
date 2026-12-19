import XCTest
@testable import GoatMobileiOSCore

/// Threads tab view model behaviour against RN (`ThreadsTabHeader.tsx:40-118`, `HomeRouteScreen.tsx:120-132`,
/// `useThreadListActions.ts`, `thread-undo-notice.ts`).
@MainActor
final class ThreadsViewModelTests: XCTestCase {
    private typealias F = ThreadListFixtures
    private let destinations = ThreadsTabDestinations(openMachines: {}, addConnection: {})

    private func row(_ id: String, client: PreviewGoatCoreClient, vm: ThreadsViewModel) async throws -> ThreadListRowModel {
        await F.loadHostPage(vm, client)
        let threads = vm.listedThreads(snapshot: nil)
        await vm.loadLifecycle(threads: threads, client: client)
        for shelf in ThreadListShelf.allCases { vm.toggleShelf(shelf) }
        return try XCTUnwrap(vm.layout(threads: threads, selectedThreadID: nil).rows.first { $0.id == id })
    }

    func testOpeningSearchTurnsTerminalsOffAndCancelReturnsTheEntryRow() {
        let vm = F.viewModel()
        vm.toggleTerminals()
        XCTAssertTrue(vm.showsTerminals)
        vm.openSearch(entryOffset: 240)
        XCTAssertFalse(vm.showsTerminals)
        vm.searchQuery = "fix"
        XCTAssertEqual(vm.cancelSearch(), 240)
        XCTAssertEqual(vm.searchQuery, "")
        XCTAssertFalse(vm.isSearchPresented)
    }

    func testOpeningAThreadOnAPhoneCancelsAnActiveSearchOnly() {
        let vm = F.viewModel()
        vm.openSearch(entryOffset: 512)
        XCTAssertNil(vm.threadWillOpen(stackedLayout: true), "an empty query keeps search open")
        vm.searchQuery = "fix"
        XCTAssertNil(vm.threadWillOpen(stackedLayout: false), "split layouts keep the query")
        XCTAssertEqual(vm.threadWillOpen(stackedLayout: true), 512)
        XCTAssertFalse(vm.isSearchPresented)
    }

    /// Pass 4 dead control: terminal rows must not render inert, so the Terminals entry point waits for ThreadTerminal.
    func testTerminalsEntryPointWaitsForTheThreadTerminalRoute() {
        let vm = F.viewModel()
        vm.toggleTerminals()
        XCTAssertFalse(vm.showsTerminalsChip(terminalRouteAvailable: false))
        XCTAssertFalse(vm.showsTerminalsRoster(terminalRouteAvailable: false), "the list shows instead of inert rows")
        XCTAssertTrue(vm.showsTerminalsChip(terminalRouteAvailable: true))
        XCTAssertTrue(vm.showsTerminalsRoster(terminalRouteAvailable: true))
        vm.toggleTerminals()
        vm.openSearch(entryOffset: nil)
        XCTAssertFalse(vm.showsTerminalsChip(terminalRouteAvailable: true), "RN hides the chip while searching")
    }

    func testResetKeepsTheProjectWhileTerminalsAreShown() {
        let vm = F.viewModel()
        vm.selectProject("goat")
        vm.selectMachine("mac-studio")
        vm.toggleTerminals()
        XCTAssertTrue(vm.showsResetFilters)
        vm.resetFilters()
        XCTAssertNil(vm.selectedMachineID)
        XCTAssertEqual(vm.selectedProjectName, "goat")
        XCTAssertFalse(vm.showsResetFilters, "projects are hidden while Terminals is on")
    }

    /// U1-11: with Terminals on, RN's dock pill is New terminal (`WorkspaceMuseDock.tsx:149-168`).
    func testDockComposeOpensNewTerminalWhileTerminalsAreShown() {
        let vm = F.viewModel()
        XCTAssertEqual(vm.composeTarget(terminalRouteAvailable: true, newTerminalAvailable: true), .newThread)
        vm.toggleTerminals()
        XCTAssertEqual(vm.composeTarget(terminalRouteAvailable: true, newTerminalAvailable: true), .newTerminal)
        XCTAssertEqual(vm.composeTarget(terminalRouteAvailable: false, newTerminalAvailable: true), .newThread,
                       "no roster without the route")
    }

    /// P7T2b-05: RN's dock is New terminal only with a terminal launcher (`terminalComposer` needs `onNewTerminal`,
    /// `WorkspaceMuseDock.tsx:149-152`); without one the tap starts New thread, never a no-op.
    func testDockComposeStaysNewThreadWithoutATerminalLauncher() {
        let vm = F.viewModel()
        vm.toggleTerminals()
        XCTAssertEqual(vm.composeTarget(terminalRouteAvailable: true, newTerminalAvailable: false), .newThread)
    }

    func testRenameRejectsEmptyAndRenamesThroughTheClient() async throws {
        let client = PreviewGoatCoreClient()
        let vm = F.viewModel()
        let target = try await row("thr-pen-route", client: client, vm: vm)
        await vm.perform(.rename, on: target, client: client, destinations: destinations, refresh: {})
        XCTAssertEqual(vm.renameText, target.thread.title)
        vm.renameText = "   "
        await vm.commitRename(client: client, refresh: {})
        XCTAssertEqual(vm.alert, ThreadsAlert(title: "Could not rename thread", message: "Thread title cannot be empty."))
        vm.alert = nil
        await vm.perform(.rename, on: target, client: client, destinations: destinations, refresh: {})
        vm.renameText = "Route table"
        await vm.commitRename(client: client, refresh: {})
        let renamed = try await client.loadWorkspaceSnapshot().threads.first { $0.id == "thr-pen-route" }
        XCTAssertEqual(renamed?.title, "Route table")
    }

    func testDeleteConfirmsWithRNWordingThenRemovesTheThread() async throws {
        let client = PreviewGoatCoreClient()
        let vm = F.viewModel()
        let target = try await row("thr-pen-route", client: client, vm: vm)
        await vm.perform(.delete, on: target, client: client, destinations: destinations, refresh: {})
        XCTAssertEqual(vm.deleteTarget?.id, "thr-pen-route")
        XCTAssertTrue(vm.deletionMessage(for: target.thread).hasSuffix(
            "moves to Recently deleted. You can restore it for 7 days from Settings › Memory & Storage › Archived threads on your computer."))
        await vm.confirmDelete(client: client, refresh: {})
        let threads = try await client.loadWorkspaceSnapshot().threads
        XCTAssertFalse(threads.contains { $0.id == "thr-pen-route" })
    }

    func testSettleOffersUndoThatUnsettles() async throws {
        let client = PreviewGoatCoreClient()
        let vm = F.viewModel()
        let target = try await row("thr-page2-push", client: client, vm: vm)
        await vm.perform(.settle, on: target, client: client, destinations: destinations, refresh: {})
        XCTAssertEqual(vm.undoNotice?.message, "Settled thread")
        await vm.loadLifecycle(threads: [target.thread], client: client)
        XCTAssertTrue(vm.lifecycle.lifecycle(for: "thr-page2-push").settled)
        await vm.undo(client: client, refresh: {})
        XCTAssertNil(vm.undoNotice)
        await vm.loadLifecycle(threads: [target.thread], client: client)
        XCTAssertFalse(vm.lifecycle.lifecycle(for: "thr-page2-push").settled)
    }

    func testPastSnoozeTimeAlertsWithRNCopy() async {
        let vm = F.viewModel()
        await vm.snooze(F.thread("a"), until: F.now.addingTimeInterval(-60), client: PreviewGoatCoreClient(), refresh: {})
        XCTAssertEqual(vm.alert, ThreadsAlert(title: "Could not snooze thread",
                                              message: "That snooze time has passed. Choose another time."))
    }

    func testANewerActionOnTheSameThreadRetiresItsUndo() async throws {
        let client = PreviewGoatCoreClient()
        let vm = F.viewModel()
        let target = try await row("thr-page2-push", client: client, vm: vm)
        await vm.perform(.settle, on: target, client: client, destinations: destinations, refresh: {})
        XCTAssertEqual(vm.undoNotice?.threadID, "thr-page2-push")
        await vm.perform(.copyThreadID, on: target, client: client, destinations: destinations, refresh: {})
        XCTAssertNotNil(vm.undoNotice, "copying does not change the thread")
        await vm.perform(.pin, on: target, client: client, destinations: destinations, refresh: {})
        XCTAssertNil(vm.undoNotice, "Undo must not reverse a settle after a newer pin")
    }

    func testAnEarlierActionFinishingLateCannotReplaceANewerUndo() {
        let vm = F.viewModel()
        let first = vm.beginAction(on: "a", .settle)
        let firstSequence = vm.lastActionSequence
        let second = vm.beginAction(on: "b", .unpin)
        vm.showUndo(ThreadsUndoNotice(kind: .unpinned, threadID: "b", restorePin: true, restoreSnooze: nil),
                    generation: second, sequence: vm.lastActionSequence)
        vm.showUndo(ThreadsUndoNotice(kind: .settled, threadID: "a", restorePin: false, restoreSnooze: nil),
                    generation: first, sequence: firstSequence)
        XCTAssertEqual(vm.undoNotice?.threadID, "b")
    }

    func testConfirmedDeleteRetiresThatThreadsUndo() async throws {
        let client = PreviewGoatCoreClient()
        let vm = F.viewModel()
        let target = try await row("thr-page2-push", client: client, vm: vm)
        await vm.perform(.settle, on: target, client: client, destinations: destinations, refresh: {})
        XCTAssertNotNil(vm.undoNotice)
        await vm.perform(.delete, on: target, client: client, destinations: destinations, refresh: {})
        XCTAssertNotNil(vm.undoNotice, "opening the confirmation changes nothing yet")
        await vm.confirmDelete(client: client, refresh: {})
        XCTAssertNil(vm.undoNotice)
    }

    func testAFailedLifecycleRefreshKeepsTheLastKnownState() async throws {
        let client = PreviewGoatCoreClient()
        let vm = F.viewModel()
        _ = try await row("thr-pen-route", client: client, vm: vm)
        XCTAssertTrue(vm.lifecycle.lifecycle(for: "thr-pen-route").settled)
        client.forcedError = .rpcFailure(message: "offline")
        await vm.loadLifecycle(threads: [F.thread("thr-pen-route")], client: client)
        XCTAssertTrue(vm.lifecycle.lifecycle(for: "thr-pen-route").settled)
        XCTAssertFalse(vm.lifecycle.calls.isEmpty)
    }

    func testAFailedHostPageStaysRetryable() async throws {
        let client = PreviewGoatCoreClient()
        let vm = F.viewModel()
        client.forcedError = .rpcFailure(message: "offline")
        await F.loadHostPage(vm, client)
        XCTAssertTrue(vm.pager.failed)
        XCTAssertTrue(vm.listedThreads(snapshot: nil).isEmpty, "no fallback list without the host")
        let token = vm.reloadToken
        vm.showMore()
        XCTAssertEqual(vm.reloadToken, token + 1, "Retry asks the host again")
        client.forcedError = nil
        await F.loadHostPage(vm, client)
        XCTAssertFalse(vm.pager.failed)
        XCTAssertFalse(vm.listedThreads(snapshot: nil).isEmpty)
    }

    func testNextSnoozeWakeIsTheEarliestPendingOne() async throws {
        let client = PreviewGoatCoreClient()
        let vm = ThreadsViewModel(preferences: F.viewModel().preferences, tabFilter: ThreadsTabFilterStore(),
                                  effects: ThreadsPlatformEffects(copy: { _ in }, lightImpact: {}))
        _ = try await row("thr-page2-markdown", client: client, vm: vm)
        let wake = try XCTUnwrap(vm.nextSnoozeWake(threads: vm.listedThreads(snapshot: nil)))
        XCTAssertGreaterThan(wake, Date())
        let tick = vm.clockTick
        vm.snoozeWakeReached()
        XCTAssertEqual(vm.clockTick, tick + 1)
    }

    func testCopyThreadWritesTheComposerReference() async {
        var copied: [String] = []
        let vm = F.viewModel(copied: { copied.append($0) })
        let thread = ThreadSummary(id: "t1", title: "Fix [login]\nflow", projectName: "goat", machineName: "m",
                                   previewText: "", runState: .idle, unreadCount: 0, isPinned: false)
        let model = ThreadListRowModel(thread: thread, lifecycle: ThreadListLifecycle(), variant: .card, snoozed: false,
                                       pinned: false, canMoveUp: false, canMoveDown: false)
        await vm.perform(.copyThread, on: model, client: PreviewGoatCoreClient(), destinations: destinations, refresh: {})
        await vm.perform(.copyThreadID, on: model, client: PreviewGoatCoreClient(), destinations: destinations, refresh: {})
        XCTAssertEqual(copied, ["[Fix login flow](goat-context://v1/thread/thread_t1)", "t1"])
    }

    func testClientWithoutTheExtensionReportsAnEmptyLifecycle() async {
        let vm = F.viewModel()
        await vm.loadLifecycle(threads: [F.thread("a")], client: UnconfiguredGoatCoreClient())
        XCTAssertEqual(vm.lifecycle, .empty)
    }

    func testRemovedMachineDropsItsFilterAndPagedThreads() {
        let vm = F.viewModel()
        vm.selectMachine("gone")
        vm.invalidateForMachineChange(validMachineIDs: ["mac-studio"])
        XCTAssertNil(vm.selectedMachineID)
    }

    func testTerminalRosterListsOnlyConnectedMachinesAndTheChosenOne() async {
        let vm = F.viewModel()
        await vm.loadTerminals(client: PreviewGoatCoreClient())
        let all = vm.terminalSessions
        XCTAssertFalse(all.isEmpty)
        let machine = all[0].environmentID
        XCTAssertEqual(vm.scopedTerminalSessions(connectedMachineIDs: []), [], "RN lists terminals of connected machines only")
        XCTAssertEqual(vm.scopedTerminalSessions(connectedMachineIDs: [machine]).map(\.environmentID),
                       all.filter { $0.environmentID == machine }.map(\.environmentID))
        vm.selectMachine("other")
        XCTAssertEqual(vm.scopedTerminalSessions(connectedMachineIDs: [machine, "other"]).count,
                       all.filter { $0.environmentID == "other" }.count)
    }
}
