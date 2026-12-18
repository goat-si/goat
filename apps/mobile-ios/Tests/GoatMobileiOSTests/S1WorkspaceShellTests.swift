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
        let workspace = WorkspaceViewModel(client: TestGoatCoreClient(snapshot: snapshot), identity: .preview, navigator: navigator)
        await workspace.refresh()
        return (workspace, counter)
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

    func testTerminalsFilterSwapsThePillToNewTerminalOnlyWithALauncher() async {
        let (workspace, _) = await loadedWorkspace()
        workspace.navigator.registry.register(.newTaskProject) { _ in Text("Choose project") }
        workspace.selectedTab = .threads
        workspace.threadsComposer = .terminal
        XCTAssertEqual(workspace.dockComposerPlaceholder, "New thread", "RN needs onNewTerminal for the swap")
        var launched = 0
        workspace.newTerminalAction = { launched += 1 }
        XCTAssertEqual(workspace.dockComposerPlaceholder, "New terminal")
        workspace.dockComposerTapped()
        XCTAssertEqual(launched, 1)
        XCTAssertEqual(workspace.navigator.path, [])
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

    // MARK: - Root banner (U1-15)

    func testShellHasNoConnectionBanner() throws {
        let sources = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/Workspace")
        for file in ["WorkspaceShellView.swift", "WorkspacePadShell.swift", "WorkspaceMuseDock.swift"] {
            let source = try String(contentsOf: sources.appendingPathComponent(file), encoding: .utf8)
            XCTAssertFalse(source.contains("connectionBannerMessage"), "\(file): RN has no root connection banner")
            XCTAssertFalse(source.contains("\"Retry\""), file)
        }
    }
}
