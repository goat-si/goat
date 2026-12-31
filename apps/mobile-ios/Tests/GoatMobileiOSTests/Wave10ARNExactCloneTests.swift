import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(AppKit)
import AppKit
#endif

final class Wave10ARNExactCloneTests: XCTestCase {
    private static var sourcesRoot: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // GoatMobileiOSTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // mobile-ios
            .appendingPathComponent("Sources")
    }

    private func readSource(_ relativePath: String, file: StaticString = #filePath, line: UInt = #line) throws -> String {
        let url = Self.sourcesRoot.appendingPathComponent(relativePath)
        guard FileManager.default.fileExists(atPath: url.path) else {
            XCTFail("Missing source file at \(url.path)", file: file, line: line)
            return ""
        }
        return try String(contentsOf: url, encoding: .utf8)
    }

    // MARK: - 3a. Founder fix: J avatar opens RN AccountMenuPopover; Settings lives there, never in Library

    @MainActor
    func testAccountAvatarOnAllFourTabsOpensRNAccountMenuInsteadOfMachineSwitcher() async throws {
        for tabFile in [
            "Features/Bots/Tab/BotsTabView.swift",
            "Features/Threads/List/ThreadsTabView.swift",
            "Features/Inbox/InboxTabView.swift",
            "Features/Library/Memory/LibraryTabView.swift",
        ] {
            let source = try readSource(tabFile)
            XCTAssertTrue(
                source.contains("onAccountTap: { workspace.presentAccountMenu() }"),
                "\(tabFile): J avatar must open the RN AccountMenuPopover"
            )
            XCTAssertFalse(
                source.contains("onAccountTap: { workspace.isMachinePickerPresented = true }"),
                "\(tabFile): J avatar must NOT open MachineSwitcherSheetView directly"
            )
        }

        let shellSource = try readSource("Navigation/WorkspaceShellView.swift")
        XCTAssertTrue(shellSource.contains("AccountMenuPopover("), "Shell must mount the RN AccountMenuPopover overlay")
        XCTAssertTrue(shellSource.contains("viewModel.isAccountMenuPresented"), "Shell must drive the popover from isAccountMenuPresented")

        let fleetSuite = "Wave10ARNExactCloneTests.\(UUID().uuidString)"
        addTeardownBlock { UserDefaults.standard.removePersistentDomain(forName: fleetSuite) }
        let workspace = WorkspaceViewModel(
            client: PreviewGoatCoreClient(), identity: .preview, fleetUI: FleetUIStore(defaults: UserDefaults(suiteName: fleetSuite)!)
        )
        await workspace.refresh()
        XCTAssertFalse(workspace.isAccountMenuPresented)
        workspace.presentAccountMenu()
        XCTAssertTrue(workspace.isAccountMenuPresented)
        XCTAssertFalse(workspace.isMachinePickerPresented, "Avatar tap must not jump straight to the machine switcher")

        // RN rows (AccountMenuPopover.tsx:294-345) show once their screens exist; none are registered yet.
        XCTAssertEqual(workspace.accountMenuItems, [])
        let registry = workspace.navigator.registry
        for name: GoatRouteName in [.settingsAccount, .settingsEnvironments, .pullRequests, .mediaStudio, .settingsUsage, .settings, .settingsEnvironmentNew] {
            registry.register(name) { _ in Text(name.rawValue) }
        }
        XCTAssertEqual(
            workspace.accountMenuItems.map(\.title),
            ["Account", "Paired hosts", "Pull requests", "Media Studio", "Usage", "Settings", "Pair a computer"]
        )
        XCTAssertEqual(
            workspace.accountMenuItems.map(\.sfSymbol),
            ["person.crop.circle", "desktopcomputer", "arrow.triangle.pull", "photo.on.rectangle", "chart.bar.xaxis", "gearshape", "qrcode.viewfinder"]
        )
        XCTAssertEqual(workspace.accountMenuItems.map(\.group), [.primary, .primary, .primary, .primary, .primary, .secondary, .secondary])
        XCTAssertEqual(workspace.accountMenuTitle, "GOAT")
        // Two online hosts and the degraded relay: RN counts every connected host (use-fleet-machine-counts.ts:122).
        XCTAssertEqual(workspace.accountMenuSubtitle, "3 of 3 paired hosts online")
        XCTAssertEqual(workspace.accountMenuBadge(for: .pairedHosts), "3")
        XCTAssertNil(workspace.accountMenuBadge(for: .pullRequests), "RN passes no open PR count outside demo")
        XCTAssertNil(workspace.accountMenuBadge(for: .settings))

        // Account, Paired hosts, Usage and Pair a machine push their page above the originating tab on iPhone
        // so Back returns directly to that tab instead of jumping into the Settings list.
        for (item, page) in [(AccountMenuItem.account, GoatRouteName.settingsAccount), (.pairedHosts, .settingsEnvironments),
                             (.usage, .settingsUsage), (.pairMachine, .settingsEnvironmentNew)] {
            workspace.selectedTab = .threads
            workspace.presentAccountMenu()
            workspace.selectAccountMenuItem(item)
            XCTAssertFalse(workspace.isAccountMenuPresented, "Choosing a row closes the popover first")
            XCTAssertFalse(workspace.navigator.isSettingsOpen, item.title)
            XCTAssertEqual(workspace.navigator.path.map(\.name), [page], item.title)
            workspace.navigator.goBack()
            XCTAssertFalse(workspace.navigator.isSettingsOpen, "Back from \(item.title) returns to originating tab")
            XCTAssertEqual(workspace.navigator.activeSlot, .tab(.threads), item.title)
        }

        // Pull requests pushes over the tab; Back returns to the tab, not Settings.
        workspace.selectedTab = .inbox
        workspace.presentAccountMenu()
        workspace.selectAccountMenuItem(.pullRequests)
        XCTAssertFalse(workspace.navigator.isSettingsOpen)
        XCTAssertEqual(workspace.navigator.path, [.pullRequests])
        workspace.navigator.goBack()
        XCTAssertEqual(workspace.selectedTab, .inbox)

        // Settings selects the Settings tab in place, and the popover stays shut while it is open.
        workspace.presentAccountMenu()
        workspace.selectAccountMenuItem(.settings)
        XCTAssertTrue(workspace.navigator.isSettingsOpen)
        XCTAssertEqual(workspace.navigator.path, [])
        workspace.presentAccountMenu()
        XCTAssertFalse(workspace.isAccountMenuPresented, "RN suppresses the popover while Settings is open")
        workspace.selectedTab = .bots
        XCTAssertFalse(workspace.navigator.isSettingsOpen)

        // Media Studio: a machine chosen in Machines opens Media (badge: its name, since there are several machines).
        let active = try XCTUnwrap(workspace.snapshot?.activeMachine)
        XCTAssertNil(workspace.accountMenuBadge(for: .mediaStudio), "No machine chosen yet")
        // A choice in Machines is the sheet's shared pick plus the focus switch (lane S1b, single writer).
        workspace.fleetUI.recordPick(active.id, from: .threads)
        await workspace.selectMachine(id: active.id)
        XCTAssertEqual(workspace.accountMenuBadge(for: .mediaStudio), active.name)
        workspace.presentAccountMenu()
        workspace.selectAccountMenuItem(.mediaStudio)
        XCTAssertFalse(workspace.isAccountMenuPresented)
        XCTAssertEqual(workspace.navigator.path, [.mediaStudio(environmentId: active.id)])
        workspace.navigator.popToWorkspace()

        workspace.presentAccountMenu()
        workspace.dismissAccountMenu()
        XCTAssertFalse(workspace.isAccountMenuPresented)
        XCTAssertFalse(workspace.isMachinePickerPresented, "No row opens the Hosts sheet")

        let emptyWorkspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview)
        XCTAssertEqual(emptyWorkspace.accountMenuSubtitle, "No hosts paired")
        XCTAssertNil(emptyWorkspace.accountMenuBadge(for: .pairedHosts))
    }

    func testInboxDisabledSendPillKeepsAccessibleOpaqueContrastInLightAndDark() throws {
        for palette in [GoatColorPalette.light, GoatColorPalette.dark] {
            let disabled = InboxSendPillStyle.colors(isEnabled: false, palette: palette)
            XCTAssertGreaterThanOrEqual(
                disabled.foreground.contrastRatio(against: disabled.background),
                4.5,
                "Disabled Send label must keep >= 4.5:1 on its opaque fill"
            )
            let enabled = InboxSendPillStyle.colors(isEnabled: true, palette: palette)
            XCTAssertGreaterThanOrEqual(enabled.foreground.contrastRatio(against: enabled.background), 4.5)
            XCTAssertNotEqual(disabled.background, enabled.background, "Disabled state must stay visibly distinct")
        }
        let compSource = try readSource("Features/Inbox/InboxComponents.swift")
        XCTAssertTrue(compSource.contains("InboxSendPillStyle.colors("), "Send pill must use the opaque Inbox send style")
        XCTAssertFalse(compSource.contains("GoatPrimaryButton(\n                            \"Send\""), "Send must not use the 45% opacity primary button")
    }

    func testInboxTabMatchesRNHeaderClockBadgeAnd20ptCardSpec() throws {
        let tabSource = try readSource("Features/Inbox/InboxTabView.swift")
        let compSource = try readSource("Features/Inbox/InboxComponents.swift")

        XCTAssertTrue(tabSource.contains("trailingSymbol: \"clock\""), "Inbox header trailing button must use clock (Decision history)")
        XCTAssertTrue(tabSource.contains(".background(palette.primary.color)"), "Inbox header count badge must use bg-primary capsule")
        XCTAssertTrue(tabSource.contains("InboxViewMode.allCases"), "Inbox must render RN Grouped | Focus view mode toggle")
        XCTAssertTrue(tabSource.contains("InboxKindFilter.allCases"), "Inbox must render RN request-kind filter control")
        XCTAssertTrue(tabSource.contains("WorkspaceMachinePill("), "Inbox must render the RN machine pill (shared native pill)")
        XCTAssertFalse(tabSource.contains("Divider()"), "Inbox tab must NOT render a full-width header divider")
        XCTAssertTrue(compSource.contains(".rnInboxCardStyle(palette, radius: 20)"), "Inbox decision cards must use 20pt rounded cardAlt surface")
        XCTAssertTrue(compSource.contains(".textFieldStyle(.plain)"), "Inbox custom answer TextField must use plain style")
        XCTAssertTrue(compSource.contains("RoundedRectangle(cornerRadius: 16, style: .continuous)"), "Inbox custom answer & option tiles must use 16pt radius")
    }

    // MARK: - 3. Behavioral Contracts for New Wave 10A Controls

    @MainActor
    func testThreadsSearchToggleProjectFilterAndMuseComposerTrigger() async {
        let client = PreviewGoatCoreClient()
        let workspace = WorkspaceViewModel(client: client, identity: .preview)
        await workspace.refresh()

        let threadsVM = ThreadListFixtures.viewModel()
        XCTAssertFalse(threadsVM.isSearchPresented)
        threadsVM.openSearch(entryOffset: 320)
        XCTAssertTrue(threadsVM.isSearchPresented)
        threadsVM.searchQuery = "Keychain"
        XCTAssertEqual(threadsVM.cancelSearch(), 320, "Cancel returns the pre-search offset")
        XCTAssertFalse(threadsVM.isSearchPresented)
        XCTAssertEqual(threadsVM.searchQuery, "", "Closing search must clear active query")

        let allThreads = workspace.snapshot?.threads ?? []
        XCTAssertEqual(threadsVM.projectOptions(from: allThreads).map(\.label), ["goat", "pen-node"])
        // The filter keys a project by its option key (`<machine>:<project id>`), never by its label.
        let penKey = threadsVM.projectOptions(from: allThreads).first { $0.label == "pen-node" }?.key
        threadsVM.selectProject(penKey)
        let penRows = threadsVM.layout(threads: allThreads, selectedThreadID: nil).rows
        XCTAssertFalse(penRows.isEmpty)
        XCTAssertTrue(penRows.allSatisfy { $0.thread.projectKey == penKey || $0.thread.runState == .running || $0.thread.runState == .needsApproval })
        XCTAssertTrue(threadsVM.showsResetFilters)
        threadsVM.resetFilters()
        XCTAssertNil(threadsVM.selectedProjectName)
        XCTAssertFalse(threadsVM.showsResetFilters)
    }

    @MainActor
    func testBotsPinnedGridAndFlatUnpinnedSplit() async {
        let suite = "wave10.bots." + UUID().uuidString
        let defaults = UserDefaults(suiteName: suite)!
        defaults.removePersistentDomain(forName: suite)
        defer { defaults.removePersistentDomain(forName: suite) }
        let bots = PreviewGoatCoreFixtures.sampleBots
        let botsVM = BotsViewModel(pinStore: UserDefaultsBotPinStore(defaults: defaults), computerID: "mac-studio")
        let sections = botsVM.sections(for: bots)
        XCTAssertEqual(sections.pinned.map(\.id), ["bot-main", "bot-ci-shared", "bot-review"])
        XCTAssertEqual(sections.unpinned.map(\.id), ["bot-scribe", "bot-builder", "bot-triage", "bot-watch"],
                       "Members go by name, as in the shared core; needs-you does not reorder rows")
        botsVM.unpin(botID: "bot-review", in: bots)
        XCTAssertEqual(botsVM.sections(for: bots).pinned.map(\.id), ["bot-main", "bot-ci-shared"])
        XCTAssertEqual(botsVM.sections(for: bots).unpinned.map(\.id), ["bot-review", "bot-scribe", "bot-builder", "bot-triage", "bot-watch"])
        botsVM.unpin(botID: "bot-main", in: bots)
        XCTAssertEqual(botsVM.sections(for: bots).pinned.first?.id, "bot-main")

    }

    @MainActor
    func testCGateR1AndR2Fixes_ConsumeOnceComposeMainBotOnlyLibraryMachineRoutingAndExactInboxMachineID() async {
        // 1. A Thread draft from the new-task resolver becomes the Threads page (AdaptiveWorkspaceLayout.tsx:547-566).
        let client = PreviewGoatCoreClient()
        let workspace = WorkspaceViewModel(client: client, identity: .preview)
        await workspace.refresh()
        workspace.selectedTab = .library
        let draft = GoatRoute.thread(.draft(GoatThreadDraft(requestId: "req-1", environmentId: "mac-studio")))
        workspace.navigator.registry.register(.thread) { _ in Text("Draft") }
        workspace.newTaskDestination = { draft }
        workspace.startNewTask()
        XCTAssertEqual(workspace.selectedTab, .threads)
        XCTAssertEqual(workspace.navigator.path, [draft])

        // 2. Message GOAT opens GoatBot with a nil id, never a member such as Reviewer.
        await workspace.selectMachine(id: "macbookpro2")
        XCTAssertNil(BotsDockRoute.goatBotID)
        let duplicatedBots = PreviewGoatCoreFixtures.sampleBots + [PreviewGoatCoreFixtures.sampleBots[0]]
        let duplicated = BotRosterLayout(duplicatedBots).sections
        XCTAssertEqual(duplicated.pinned.map(\.id), ["bot-main", "bot-ci-shared", "bot-review"])

        // 3. Library follows the shared machine selection (RN LibraryTabScreen.tsx:154-185)
        let libraryModel = LibraryTabModel(store: InMemoryLibraryMachineStore())
        XCTAssertEqual(
            libraryModel.activeMachine(in: workspace.snapshot?.machines ?? [], sharedID: workspace.snapshot?.activeMachine?.id)?.id,
            "macbookpro2"
        )

        // 4. Inbox RN controls: Grouped/Focus mode, exact canonical machineID filter (no substring conflation!), kind filter
        let inboxVM = InboxViewModel()
        let snapshot = workspace.snapshot
        let items = snapshot?.inboxItems ?? PreviewGoatCoreFixtures.sampleInboxItems
        XCTAssertEqual(inboxVM.viewMode, .grouped)
        inboxVM.viewMode = .focus
        let firstFocus = inboxVM.focusedItem(in: items)
        XCTAssertEqual(firstFocus?.position, 1)
        XCTAssertEqual(firstFocus?.total, 5)
        inboxVM.advanceFocus(in: items)
        XCTAssertEqual(inboxVM.focusedItem(in: items)?.position, 2)

        // Substring "mac" MUST NOT conflate "mac-studio" and "macbookpro2"
        inboxVM.selectedMachineID = "mac"
        XCTAssertEqual(inboxVM.filteredItems(from: items, in: snapshot), [], "Prefix/substring 'mac' must not match 'mac-studio' or 'macbookpro2'")

        // Exact machineID "macbookpro2" matches only its own item
        inboxVM.selectedMachineID = "macbookpro2"
        XCTAssertEqual(inboxVM.filteredItems(from: items, in: snapshot).map(\.id), ["dec-handoff-4", "dec-secret-5"])

        inboxVM.selectedMachineID = nil
        inboxVM.kindFilter = .userInput
        XCTAssertEqual(inboxVM.filteredItems(from: items, in: snapshot).map(\.id), ["dec-ask-2"])
        inboxVM.clearFilters()
        XCTAssertEqual(inboxVM.filteredItems(from: items, in: snapshot).count, 5)
    }

    /// L8-10: a request names its machine by id (RN DecisionItem.ref.environmentId, InboxTabScreen.tsx:601-608), so a
    /// thread id shared by two hosts, or two machines with one name, never move it to another machine.
    @MainActor
    func testCGateR3Fix_InboxDuplicateThreadIDAcrossHostsUsesTheItemsMachine() {
        let machineA = MachineSummary(id: "env-a", name: "Studio", transportLabel: "Direct LAN", status: .online, activeThreadCount: 1)
        let machineB = MachineSummary(id: "env-b", name: "Studio", transportLabel: "Tailscale Direct", status: .online, activeThreadCount: 1)
        let threadA = ThreadSummary(id: "thr-ab", title: "A", projectName: "goat", machineName: "Studio", previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-a")
        let threadB = ThreadSummary(id: "thr-ab", title: "B", projectName: "goat", machineName: "Studio", previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-b")
        let onB = InboxDecisionItem(id: "dec-b", threadID: "thr-ab", kind: .approval, title: "Approve on B", summary: "", requiresBiometricApproval: false, machineID: "env-b")
        let inboxVM = InboxViewModel()
        for threads in [[threadA, threadB], [threadB, threadA]] {
            let snap = WorkspaceSnapshot(accountInitials: "J", activeMachine: machineA, machines: [machineA, machineB], bots: [], threads: threads, inboxItems: [onB], librarySections: [])
            XCTAssertEqual(inboxVM.resolvedMachineID(for: onB, in: snap), "env-b")
            XCTAssertEqual(inboxVM.resolveThreadOpen(for: onB, in: snap), .resolved(threadID: "thr-ab", machineID: "env-b"))
            inboxVM.selectedMachineID = "env-a"
            XCTAssertEqual(inboxVM.filteredItems(from: [onB], in: snap), [])
            inboxVM.selectedMachineID = "env-b"
            XCTAssertEqual(inboxVM.filteredItems(from: [onB], in: snap).map(\.id), ["dec-b"])
            inboxVM.selectedMachineID = nil
        }
        XCTAssertEqual(inboxMachineKey(for: onB, machines: [machineA, machineB]).label, "Studio")
        XCTAssertEqual(inboxMachineKey(for: onB, machines: []).label, "env-b", "an unknown machine reads as its id, as in RN")
    }
}
