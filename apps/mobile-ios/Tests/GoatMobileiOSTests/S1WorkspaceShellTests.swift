import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Workspace shell behavior against RN `lib/layout.ts`, `workspace-tabs-state.ts`, `WorkspaceMuseDock.tsx`,
/// `workspace-dock-keyboard.ts` and `AccountMenuPopover.tsx`.
@MainActor
final class S1WorkspaceShellTests: XCTestCase {
    @MainActor
    private final class HapticCounter {
        var count = 0
    }

    private func loadedWorkspace(snapshot: WorkspaceSnapshot = TestGoatCoreClient.sampleSnapshot) async -> (WorkspaceViewModel, HapticCounter) {
        let counter = HapticCounter()
        let navigator = GoatNavigator(
            registry: GoatDestinationRegistry(),
            effects: GoatNavigatorEffects(dismissKeyboard: {}, selectionHaptic: { counter.count += 1 }),
            onUnregisteredRoute: { route in XCTFail("Unregistered route \(route.name.rawValue)") }
        )
        // A fresh fleet store per test: the app's store persists picks (RN goat.fleet.ui.v1).
        let suite = "S1WorkspaceShellTests.\(UUID().uuidString)"
        addTeardownBlock { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let fleetUI = FleetUIStore(defaults: UserDefaults(suiteName: suite)!)
        let workspace = WorkspaceViewModel(
            client: TestGoatCoreClient(snapshot: snapshot), identity: .preview, navigator: navigator, fleetUI: fleetUI
        )
        await workspace.refresh()
        return (workspace, counter)
    }

    // MARK: - Machines sheet picks (pass 7: P7T2b-03, P7T1a-12, P7T1a-03)

    private func failingWorkspace() async -> (WorkspaceViewModel, PreviewGoatCoreClient, WorkspaceFailureRecorder) {
        let client = PreviewGoatCoreClient()
        let suite = "S1WorkspaceShellTests.\(UUID().uuidString)"
        addTeardownBlock { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let workspace = WorkspaceViewModel(client: client, identity: .preview, fleetUI: FleetUIStore(defaults: UserDefaults(suiteName: suite)!))
        let recorder = WorkspaceFailureRecorder()
        recorder.attach(to: workspace)
        await workspace.refresh()
        return (workspace, client, recorder)
    }

    /// RN drops a failed pull's outcome (pullRefreshController.ts:89 stores lastOutcome, use-environment-pull-refresh.ts:
    /// 132-133 never returns it); a lost connection shows through the machine's state in the status pill instead.
    func testFailedRefreshKeepsTheLoadedWorkspaceAndIsLogged() async {
        let (workspace, client, recorder) = await failingWorkspace()
        let before = workspace.snapshot
        XCTAssertNotNil(before)
        client.forcedError = .rpcFailure(message: "Host did not answer")
        await workspace.refresh()
        XCTAssertEqual(workspace.snapshot, before, "The loaded lists stay")
        XCTAssertEqual(recorder.entries, ["refresh: Host did not answer"])
    }

    /// RN's Machines-sheet pick is local state and cannot fail (fleetModel.ts:739-769); the pick stands and the
    /// core's failure is logged.
    func testFailedMachineSwitchKeepsThePickAndIsLogged() async {
        let (workspace, client, recorder) = await failingWorkspace()
        let before = workspace.snapshot
        workspace.fleetUI.recordPick("macbookpro2", from: .threads)
        client.forcedError = .rpcFailure(message: "Temporary host switch failure")
        await workspace.selectMachine(id: "macbookpro2")
        XCTAssertEqual(workspace.snapshot, before)
        XCTAssertEqual(workspace.fleetUI.selectedEnvironmentId, "macbookpro2", "The tabs still filter on the pick")
        XCTAssertEqual(recorder.entries, ["selectMachine: Temporary host switch failure"])
    }

    func testFirstLoadFailureShowsTheFailedStateInsteadOfLogging() async {
        let client = PreviewGoatCoreClient()
        client.forcedError = .rpcFailure(message: "Host did not answer")
        let workspace = WorkspaceViewModel(client: client, identity: .preview)
        let recorder = WorkspaceFailureRecorder()
        recorder.attach(to: workspace)
        await workspace.refresh()
        XCTAssertEqual(workspace.loadState, .failed("Host did not answer"))
        XCTAssertEqual(recorder.entries, [])
    }

    func testAllMachinesInTheMachinesSheetClearsTheMediaStudioMachine() async {
        let (workspace, _) = await loadedWorkspace()
        workspace.navigator.registry.register(.mediaStudio) { _ in Text("Media") }
        // RN selectedMediaEnvironment reads fleetUi.selectedEnvironmentId (AccountMenuPopover.tsx:155-162).
        workspace.fleetUI.recordPick("cc-linux-01", from: .threads)
        XCTAssertEqual(workspace.selectedMediaMachine?.id, "cc-linux-01")
        XCTAssertEqual(workspace.accountMenuBadge(for: .mediaStudio), "cc-linux-01")

        workspace.fleetUI.recordPick(nil, from: .bots)
        XCTAssertNil(workspace.selectedMediaMachine, "All machines is no machine")
        XCTAssertNil(workspace.accountMenuBadge(for: .mediaStudio))
        workspace.presentAccountMenu()
        workspace.selectAccountMenuItem(.mediaStudio)
        XCTAssertTrue(workspace.isPickingMediaMachine, "Two machines and none chosen: the card lists machines")
        XCTAssertEqual(workspace.navigator.path, [])
    }

    func testPairAMachineFromTheMachinesSheetOpensAddEnvironmentUnderSettings() async {
        let (workspace, _) = await loadedWorkspace()
        workspace.navigator.registry.register(.settings) { _ in Text("Settings") }
        workspace.navigator.registry.register(.settingsEnvironments) { _ in Text("Environments") }
        workspace.navigator.registry.register(.settingsEnvironmentNew) { _ in Text("Add Environment") }
        // Every Machines sheet passes onPairMachine: openSettings("SettingsEnvironmentNew") (BotsTabScreen.tsx:966,
        // ThreadListFilters.tsx:470, InboxTabScreen.tsx:1609, LibraryTabScreen.tsx:718).
        for tab in WorkspaceTab.allCases {
            workspace.navigator.selectTab(tab)
            workspace.presentPairing()
            XCTAssertTrue(workspace.navigator.isSettingsOpen, "\(tab)")
            XCTAssertEqual(workspace.navigator.path.map(\.name), [.settingsEnvironmentNew], "\(tab)")
            workspace.dismissPairing()
        }
        // Inside Settings (Environments > Add) the card is pushed on the Settings stack.
        let environments = try? XCTUnwrap(GoatRoute.settingsPageRoute(.settingsEnvironments))
        workspace.navigator.openSettings(environments!)
        workspace.presentPairing()
        XCTAssertEqual(workspace.navigator.path.map(\.name), [.settingsEnvironments, .settingsEnvironmentNew])
    }

    // MARK: - Layout rule (U1-12, U1-13)

    func testPhonesKeepTheDockInLandscapeAndIPadSplitsOnRegularWidth() {
        // iPhone Pro Max landscape: regular width class, 932 x 430, 59 pt side insets.
        XCTAssertEqual(
            WorkspaceShellLayout.resolve(isPad: false, horizontalSizeClassIsRegular: true, width: 932, height: 430, horizontalSafeArea: 118),
            .phoneDock
        )
        XCTAssertEqual(
            WorkspaceShellLayout.resolve(isPad: false, horizontalSizeClassIsRegular: false, width: 393, height: 852, horizontalSafeArea: 0),
            .phoneDock
        )
        // iPad 13-inch landscape and portrait, and a half-width Split View (regular, 678 pt).
        XCTAssertEqual(
            WorkspaceShellLayout.resolve(isPad: true, horizontalSizeClassIsRegular: true, width: 1376, height: 1032, horizontalSafeArea: 0),
            .padSplit
        )
        XCTAssertEqual(
            WorkspaceShellLayout.resolve(isPad: true, horizontalSizeClassIsRegular: true, width: 678, height: 1032, horizontalSafeArea: 0),
            .padSplit
        )
        // Usable width under sidebar 280 + detail 320, or a compact Slide Over window: no columns, no dock.
        XCTAssertEqual(
            WorkspaceShellLayout.resolve(isPad: true, horizontalSizeClassIsRegular: true, width: 640, height: 1032, horizontalSafeArea: 60),
            .padCollapsed
        )
        XCTAssertEqual(
            WorkspaceShellLayout.resolve(isPad: true, horizontalSizeClassIsRegular: false, width: 375, height: 1032, horizontalSafeArea: 0),
            .padCollapsed
        )
        XCTAssertTrue(WorkspaceShellLayout.phoneDock.usesDock)
        XCTAssertFalse(WorkspaceShellLayout.padCollapsed.usesDock, "RN never shows the dock on iPad")
        XCTAssertTrue(WorkspaceShellLayout.padSplit.usesColumns)
    }

    // MARK: - Dock (U1-09, U1-10, U1-11, U1-17, U1-21)

    func testDockLeavesWhileTheKeyboardIsUpAndReturnsAfterBackground() {
        let keyboard = WorkspaceKeyboardState()
        XCTAssertFalse(keyboard.isVisible)
        keyboard.handle(.willShow)
        XCTAssertTrue(keyboard.isVisible)
        keyboard.handle(.didHide)
        XCTAssertFalse(keyboard.isVisible)
        keyboard.handle(.didShow)
        keyboard.handle(.enteredBackground)
        XCTAssertFalse(keyboard.isVisible, "iOS sends no hide when backgrounding; the dock must come back")
    }

    func testDockComposerPushesGoatBotOrStartsANewTaskWithOneHaptic() async {
        let (workspace, haptics) = await loadedWorkspace()
        workspace.navigator.registry.register(.goatBot) { _ in Text("GOAT Bot") }
        workspace.navigator.registry.register(.newTaskProject) { _ in Text("Choose project") }

        XCTAssertEqual(workspace.selectedTab, .bots)
        XCTAssertEqual(workspace.dockComposerPlaceholder, "Message GOAT")
        workspace.dockComposerTapped()
        XCTAssertEqual(workspace.navigator.path, [.goatBot()], "Message GOAT pushes GoatBot, no prompt sheet")
        XCTAssertEqual(haptics.count, 1)
        workspace.navigator.popToWorkspace()

        workspace.navigator.dockSelect(.threads)
        XCTAssertEqual(haptics.count, 2)
        workspace.dockComposerTapped()
        XCTAssertEqual(workspace.navigator.path, [.newTaskProject(defaultMachine: true)], "Without a draft resolver New thread opens Choose project")
        XCTAssertEqual(haptics.count, 3)
        XCTAssertNil(workspace.activePairingViewModel, "New thread never opens the pairing sheet")
    }

    func testTheDockKeepsItsWordsUntilAScreenTakesThem() async throws {
        let suite = "dock-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let dock = WorkspaceDockDraft(defaults: defaults)
        dock[.threads] = " fix the build "
        dock.hand(.threads, sends: true)
        dock.keep()
        XCTAssertNil(dock.take(for: .threads), "The person came back from the list of projects")
        XCTAssertEqual(WorkspaceDockDraft(defaults: defaults)[.threads], " fix the build ", "Kept through a restart")
        dock.hand(.threads, sends: true)
        XCTAssertNil(dock.take(for: .bots))
        XCTAssertEqual(dock.take(for: .threads), .init(tab: .threads, text: "fix the build", sends: true))
        XCTAssertEqual(dock[.threads], "")
    }

    func testTerminalsFilterSwapsThePillToNewTerminalOnlyWithALauncher() async {
        let (workspace, _) = await loadedWorkspace()
        workspace.newTerminalAction = nil
        workspace.navigator.registry.register(.newTaskProject) { _ in Text("Choose project") }
        let filter = ThreadsTabFilterStore()
        workspace.threadsTabFilter = filter
        workspace.selectedTab = .threads
        filter.selection = .terminals
        XCTAssertEqual(workspace.dockComposerPlaceholder, "New thread", "RN needs onNewTerminal for the swap")
        XCTAssertNil(ThreadsTabDestinations.workspaceDefaults(workspace).newTerminal, "No launcher: the roster hides New terminal")
        var launched = 0
        workspace.newTerminalAction = { launched += 1 }
        XCTAssertEqual(workspace.dockComposerPlaceholder, "New terminal")
        workspace.dockComposerTapped()
        XCTAssertEqual(launched, 1)
        XCTAssertEqual(workspace.navigator.path, [])

        // RN hands the same openTerminalLauncher to the dock and the Terminals roster (WorkspaceRootScreen.tsx:529,557).
        ThreadsTabDestinations.workspaceDefaults(workspace).newTerminal?()
        XCTAssertEqual(launched, 2)

        filter.selection = .all
        XCTAssertEqual(workspace.dockComposerPlaceholder, "New thread", "Back on All the pill starts a thread")
        workspace.selectedTab = .inbox
        filter.selection = .terminals
        XCTAssertNil(workspace.dockComposerPlaceholder, "Only Bots and Threads have a pill (WorkspaceMuseDock.tsx:147-150)")
    }

    /// RN opens NewTerminalSheet from the dock pill and the Terminals roster with one openTerminalLauncher
    /// (WorkspaceRootScreen.tsx:273-274, 529, 557-561).
    func testTheShellOpensTheNewTerminalLauncherFromTheDockAndTheRoster() async throws {
        let (workspace, haptics) = await loadedWorkspace()
        let filter = ThreadsTabFilterStore()
        workspace.threadsTabFilter = filter
        workspace.navigator.registry.register(.threadTerminal) { _ in Text("Terminal") }
        XCTAssertNotNil(workspace.newTerminalAction, "The shell sets the launcher action")
        XCTAssertFalse(workspace.isNewTerminalLauncherPresented)

        workspace.selectedTab = .threads
        filter.selection = .terminals
        XCTAssertEqual(workspace.dockComposerPlaceholder, "New terminal")
        workspace.dockComposerTapped()
        XCTAssertTrue(workspace.isNewTerminalLauncherPresented, "The dock pill opens the launcher")
        XCTAssertEqual(haptics.count, 1)
        XCTAssertEqual(workspace.navigator.path, [])

        workspace.isNewTerminalLauncherPresented = false
        let roster = ThreadsTabDestinations.workspaceDefaults(workspace)
        XCTAssertNotNil(roster.openTerminal, "The roster shows with the ThreadTerminal route")
        try XCTUnwrap(roster.newTerminal, "The roster's New terminal is shown")()
        XCTAssertTrue(workspace.isNewTerminalLauncherPresented, "The roster's New terminal opens the same launcher")
    }

    func testSettingsTabHidesTheComposerPill() async {
        let (workspace, _) = await loadedWorkspace()
        workspace.navigator.registry.register(.settings) { _ in Text("Settings") }
        workspace.navigator.selectSettingsTab()
        XCTAssertNil(workspace.dockComposerPlaceholder)
    }

    func testComposerPillAndNewThreadShowOnlyOnceTheirScreensExist() async {
        let (workspace, _) = await loadedWorkspace()
        XCTAssertNil(workspace.dockComposerPlaceholder, "No GoatBot screen: no Message GOAT pill")
        workspace.selectedTab = .threads
        XCTAssertNil(workspace.dockComposerPlaceholder, "No new-task screen: no New thread pill")
        XCTAssertFalse(workspace.canStartNewTask)
        workspace.dockComposerTapped()
        workspace.startNewTask()
        XCTAssertEqual(workspace.navigator.path, [], "Nothing opens and nothing is refused")
        workspace.navigator.registry.register(.goatBot) { _ in Text("GOAT Bot") }
        workspace.selectedTab = .bots
        XCTAssertEqual(workspace.dockComposerPlaceholder, "Message GOAT")
    }

    func testMediaStudioUsesTheMachineChosenInMachinesNotTheActiveHost() async {
        let (workspace, _) = await loadedWorkspace()
        workspace.navigator.registry.register(.mediaStudio) { _ in Text("Media") }
        XCTAssertNotNil(workspace.snapshot?.activeMachine, "The core always reports an active host")
        XCTAssertNil(workspace.selectedMediaMachine, "RN's fleet selection starts empty")
        workspace.presentAccountMenu()
        workspace.selectAccountMenuItem(.mediaStudio)
        XCTAssertTrue(workspace.isPickingMediaMachine, "Two machines and no choice: the card lists machines")
        workspace.dismissAccountMenu()

        // A choice in Machines is the sheet's shared pick plus the focus switch (lane S1b, single writer).
        workspace.fleetUI.recordPick("cc-linux-01", from: .threads)
        await workspace.selectMachine(id: "cc-linux-01")
        XCTAssertEqual(workspace.selectedMediaMachine?.id, "cc-linux-01")
        XCTAssertEqual(workspace.accountMenuBadge(for: .mediaStudio), "cc-linux-01")
        workspace.presentAccountMenu()
        workspace.selectAccountMenuItem(.mediaStudio)
        XCTAssertEqual(workspace.navigator.path, [.mediaStudio(environmentId: "cc-linux-01")])
    }

    // MARK: - Account popover (U1-01 to U1-08)

    func testMediaStudioWithSeveralMachinesAndNoneChosenListsMachinesInPlace() async throws {
        let sample = TestGoatCoreClient.sampleSnapshot
        XCTAssertGreaterThan(sample.machines.count, 1)
        let unselected = WorkspaceSnapshot(
            accountInitials: sample.accountInitials,
            activeMachine: nil,
            machines: sample.machines,
            bots: sample.bots,
            threads: sample.threads,
            inboxItems: sample.inboxItems,
            librarySections: sample.librarySections
        )
        let (workspace, _) = await loadedWorkspace(snapshot: unselected)
        workspace.navigator.registry.register(.mediaStudio) { _ in Text("Media") }
        XCTAssertEqual(workspace.accountMenuItems, [.mediaStudio])
        XCTAssertNil(workspace.accountMenuBadge(for: .mediaStudio))

        workspace.presentAccountMenu()
        workspace.selectAccountMenuItem(.mediaStudio)
        XCTAssertTrue(workspace.isAccountMenuPresented, "The card stays and swaps to the machine list")
        XCTAssertTrue(workspace.isPickingMediaMachine)
        let second = sample.machines[1]
        workspace.selectMediaMachine(id: second.id)
        XCTAssertFalse(workspace.isAccountMenuPresented)
        XCTAssertFalse(workspace.isPickingMediaMachine)
        XCTAssertEqual(workspace.navigator.path, [.mediaStudio(environmentId: second.id)])

        workspace.presentAccountMenu()
        XCTAssertFalse(workspace.isPickingMediaMachine, "Reopening starts on the rows (RN closeAll resets the picker)")
    }

    func testMediaStudioRowHidesWithoutMachines() async {
        let sample = TestGoatCoreClient.sampleSnapshot
        let empty = WorkspaceSnapshot(
            accountInitials: sample.accountInitials,
            activeMachine: nil,
            machines: [],
            bots: [],
            threads: [],
            inboxItems: [],
            librarySections: []
        )
        let (workspace, _) = await loadedWorkspace(snapshot: empty)
        workspace.navigator.registry.register(.mediaStudio) { _ in Text("Media") }
        workspace.navigator.registry.register(.pullRequests) { _ in Text("Pull requests") }
        XCTAssertEqual(workspace.accountMenuItems, [.pullRequests])
        XCTAssertEqual(workspace.accountMenuSubtitle, "No hosts paired")
    }

    // MARK: - Threads status pill (U1-22)

    // MARK: - Online counts (RN use-fleet-machine-counts.ts:122, fleetModel.ts:81-83 and :141)

    private static let degradedFleet: [MachineSummary] = [
        MachineSummary(id: "mac", name: "mac", transportLabel: "Direct LAN", status: .online, activeThreadCount: 1),
        MachineSummary(id: "relay", name: "relay", transportLabel: "Pen Relay", status: .degraded, activeThreadCount: 1),
        MachineSummary(id: "off", name: "off", transportLabel: "Direct LAN", status: .offline, activeThreadCount: 0),
    ]

    func testAccountMenuHeaderCountsADegradedConnectionAsOnline() async {
        let sample = TestGoatCoreClient.sampleSnapshot
        let snapshot = WorkspaceSnapshot(
            accountInitials: sample.accountInitials,
            activeMachine: Self.degradedFleet[0],
            machines: Self.degradedFleet,
            bots: [],
            threads: [],
            inboxItems: [],
            librarySections: []
        )
        let (workspace, _) = await loadedWorkspace(snapshot: snapshot)
        XCTAssertEqual(workspace.accountMenuSubtitle, "2 of 3 paired hosts online")
    }

    func testMachinePillCountsADegradedConnectionAsOnline() {
        let all = WorkspaceMachinePill(machine: nil, machines: Self.degradedFleet) {}
        XCTAssertEqual(all.displayLabel, "All machines · 2/3")
        XCTAssertEqual(all.accessibilityLabel, "All machines, 2 of 3 online")

        let relayOnly = WorkspaceMachinePill(machine: Self.degradedFleet[1]) {}
        XCTAssertEqual(relayOnly.displayLabel, "relay · 1/1")
        XCTAssertEqual(relayOnly.dot, .online, "RN MachinePill.tsx:30-36 colors the dot from the online count only")

        let offlineOnly = WorkspaceMachinePill(machine: Self.degradedFleet[2]) {}
        XCTAssertEqual(offlineOnly.displayLabel, "off · 0/1")
        XCTAssertEqual(offlineOnly.dot, .muted)

        let waiting = WorkspaceMachinePill(machine: nil, machines: Self.degradedFleet, needsYouCount: 1) {}
        XCTAssertEqual(waiting.dot, .attention)
        XCTAssertEqual(WorkspaceMachinePill(machine: nil) {}.dot, .muted)
    }

    private func workspace(active: MachineSummary, machines: [MachineSummary]) async -> WorkspaceViewModel {
        let snapshot = WorkspaceSnapshot(
            accountInitials: "G",
            activeMachine: active,
            machines: machines,
            bots: [],
            threads: [],
            inboxItems: [],
            librarySections: []
        )
        return await loadedWorkspace(snapshot: snapshot).0
    }

    func testThreadsStatusPillStaysSilentForADegradedConnection() async {
        // RN's status pill speaks only when no environment is connected (workspace-connection-status.ts:110-175).
        let relay = await workspace(active: Self.degradedFleet[1], machines: Self.degradedFleet)
        XCTAssertFalse(relay.connectionIsDegraded)
        XCTAssertNil(ThreadsTabView(workspace: relay).quietConnectionSubtitle)

        let offline = await workspace(active: Self.degradedFleet[2], machines: Self.degradedFleet)
        XCTAssertTrue(offline.connectionIsDegraded)
        XCTAssertEqual(ThreadsTabView(workspace: offline).quietConnectionSubtitle, "off · Offline")
    }

    func testTerminalsRosterTreatsADegradedConnectionAsConnected() async {
        // RN: enabled environments whose connection state is connected (ThreadsTerminalsView.tsx:33-38).
        let workspace = await workspace(active: Self.degradedFleet[0], machines: Self.degradedFleet)
        XCTAssertEqual(ThreadsTabView(workspace: workspace).connectedMachineIDs, ["mac", "relay"])
    }

    func testBotsTabTreatsADegradedHomeLikeAnOnlineOne() async {
        // RN counts fleet machines whose status is online, which is RN's connected (BotsTabScreen.tsx:418-420).
        let relay = Self.degradedFleet[1]
        let online = MachineSummary(id: relay.id, name: relay.name, transportLabel: relay.transportLabel, status: .online, activeThreadCount: 1)
        let degradedState = BotsTabView(workspace: await workspace(active: relay, machines: [relay])).bodyState
        let onlineState = BotsTabView(workspace: await workspace(active: online, machines: [online])).bodyState
        XCTAssertEqual(degradedState, onlineState)
    }

    /// The account menu with the app's real registrations: Paired hosts, Settings and Pair a machine have screens
    /// on the trunk and open RN's destinations (AccountMenuPopover.tsx:294-345).
    func testAccountMenuRowsWithTheAppRegistry() async {
        let (workspace, _) = await loadedWorkspace()
        GoatAppDestinations.register(into: workspace.navigator.registry, workspace: workspace)
        let items = workspace.accountMenuItems
        for item in [AccountMenuItem.pairedHosts, .settings, .pairMachine] {
            XCTAssertTrue(items.contains(item), "\(item.title) has a registered screen")
        }
        XCTAssertEqual(items.filter { $0 == .pairedHosts || $0 == .settings || $0 == .pairMachine }, [.pairedHosts, .settings, .pairMachine])

        // Paired hosts and Pair a machine push their page above the originating tab on iPhone (so Back returns
        // to that tab instead of jumping into Settings); Settings selects the Settings tab in place.
        for (item, page) in [(AccountMenuItem.pairedHosts, GoatRouteName.settingsEnvironments), (.pairMachine, .settingsEnvironmentNew)] {
            workspace.selectedTab = .threads
            workspace.presentAccountMenu()
            workspace.selectAccountMenuItem(item)
            XCTAssertFalse(workspace.isAccountMenuPresented)
            XCTAssertFalse(workspace.navigator.isSettingsOpen, item.title)
            XCTAssertEqual(workspace.navigator.selectedTab, .threads, item.title)
            XCTAssertEqual(workspace.navigator.path.map(\.name), [page], item.title)
            workspace.navigator.goBack()
            XCTAssertEqual(workspace.navigator.activeSlot, .tab(.threads), item.title)
        }
        workspace.presentAccountMenu()
        workspace.selectAccountMenuItem(.settings)
        XCTAssertTrue(workspace.navigator.isSettingsOpen)
        XCTAssertEqual(workspace.navigator.path, [])
        XCTAssertNil(workspace.activePairingViewModel, "Pair a machine never opens the old pairing sheet")
    }

    func testPadSettingsTabShowsOnlyOnceSettingsIsRegistered() async {
        let (workspace, _) = await loadedWorkspace()
        XCTAssertEqual(workspace.padTabSlots, WorkspaceTab.allCases.map { .tab($0) }, "No Settings screen: no dead Settings item")
        workspace.navigator.registry.register(.settings) { _ in Text("Settings") }
        XCTAssertEqual(workspace.padTabSlots.last, .settings)
        XCTAssertTrue(workspace.navigator.selectSettingsTab(), "The item it shows opens Settings")
    }

    func testStatusPillOpensEnvironmentsOnlyWhenThatScreenExists() async throws {
        let (workspace, _) = await loadedWorkspace()
        XCTAssertNil(workspace.openEnvironmentSettingsAction, "No Environments screen: the pill is not a button")
        workspace.navigator.registry.register(.settingsEnvironments) { _ in Text("Environments") }
        let open = try XCTUnwrap(workspace.openEnvironmentSettingsAction)
        workspace.selectedTab = .threads
        open()
        XCTAssertTrue(workspace.navigator.isSettingsOpen)
        XCTAssertEqual(workspace.navigator.path.map(\.name), [.settingsEnvironments])
    }
}
