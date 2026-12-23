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

    // MARK: - 1. Shared Header & Floating Muse Dock RN Contracts

    func testMuseDockShowsComposerOnlyOnBotsAndThreadsWithExactRadiiAndPlaceholders() {
        XCTAssertTrue(WorkspaceTab.bots.showsMuseComposer)
        XCTAssertTrue(WorkspaceTab.threads.showsMuseComposer)
        XCTAssertFalse(WorkspaceTab.inbox.showsMuseComposer)
        XCTAssertFalse(WorkspaceTab.library.showsMuseComposer)

        XCTAssertEqual(WorkspaceTab.bots.museComposerPlaceholder, "Message GOAT")
        XCTAssertEqual(WorkspaceTab.threads.museComposerPlaceholder, "New thread")
        XCTAssertNil(WorkspaceTab.inbox.museComposerPlaceholder)
        XCTAssertNil(WorkspaceTab.library.museComposerPlaceholder)

        XCTAssertEqual(WorkspaceTab.bots.museDockCornerRadius, 28)
        XCTAssertEqual(WorkspaceTab.threads.museDockCornerRadius, 28)
        XCTAssertEqual(WorkspaceTab.inbox.museDockCornerRadius, 30)
        XCTAssertEqual(WorkspaceTab.library.museDockCornerRadius, 30)
    }

    @MainActor
    func testWorkspaceTabHeaderAndMuseDockSourceMatchRNExactSpec() throws {
        let headerSource = try readSource("Navigation/WorkspaceTabHeader.swift")
        XCTAssertTrue(headerSource.contains(".frame(width: 38, height: 38)"), "Leading avatar must be 38x38 solid bg-primary circle")
        XCTAssertTrue(headerSource.contains(".font(.system(size: 16, weight: .semibold))"), "Leading avatar initial must be 16pt semibold")
        XCTAssertTrue(headerSource.contains(".tracking(0.72)"), "CompactBrandTitle GOAT wordmark must use +0.72 tracking")
        XCTAssertTrue(headerSource.contains(".frame(height: 48)"), "WorkspaceSearchField must be 48pt tall")
        XCTAssertTrue(headerSource.contains("cornerRadius: 24"), "WorkspaceSearchField must use 24pt pill corner radius")
        XCTAssertFalse(headerSource.contains("Divider()"), "WorkspaceTabHeader must NOT render a full-width bottom divider border")

        let shellSource = try readSource("Navigation/WorkspaceShellView.swift")
        let dockSource = try readSource("Navigation/WorkspaceMuseDock.swift")
        let stripSource = try readSource("Navigation/WorkspaceRetainedSlots.swift")
        XCTAssertTrue(stripSource.contains("RNWorkspaceSurfaces.threadSelected(for: palette)"), "Muse dock active pill must use RN threadSelected fill")
        XCTAssertTrue(stripSource.contains("matchedGeometryEffect(id: \"workspace-tab-strip-pill\""), "Muse dock active indicator must slide across slots")
        XCTAssertTrue(dockSource.contains(".padding(7)"), "Muse dock inner padding must be 7pt")
        XCTAssertTrue(shellSource.contains(".padding(.horizontal, 14)"), "Muse dock outer horizontal inset must be 14pt")
        XCTAssertTrue(stripSource.contains(".frame(maxWidth: .infinity, minHeight: 48)"), "Muse dock tab slots must be minHeight 48pt")
        XCTAssertFalse(dockSource.contains("needsYouCount)\")"), "iPhone Muse dock Inbox icon must use 8pt attention dot only, never numeric pill")

        // Verify single-generic public signature WorkspaceTabHeader<Text> remains source-compatible.
        let _: WorkspaceTabHeader<Text> = WorkspaceTabHeader(
            accountInitials: "J",
            trailingSymbol: "plus",
            trailingAccessibilityLabel: "Add",
            onAccountTap: {},
            onTrailingTap: {}
        ) {
            Text("Title")
        }

        let primitivesSource = try readSource("Navigation/WorkspaceCardPrimitives.swift")
        XCTAssertTrue(primitivesSource.contains("0x2C3038"), "Dark threadSelected fill must be #2C3038")
        XCTAssertTrue(primitivesSource.contains("0xFFFFFF"), "Light threadSelected fill must be #FFFFFF")
        XCTAssertTrue(primitivesSource.contains("cornerRadius: 24"), "RNInsetListSection must use 24pt iOS group corner radius")
    }

    // MARK: - 2. Zero Non-RN Bloat Across All 4 Tabs

    func testThreadsTabUsesFlatBorderlessRowsAndCollapsibleHeaderSearch() throws {
        let tabSource = try readSource("Features/Threads/List/ThreadsTabView.swift")
        let compSource = try readSource("Features/Threads/List/ThreadRowView.swift")

        XCTAssertTrue(tabSource.contains("WorkspaceCompactBrandTitle"), "Threads header must display RN CompactBrandTitle")
        XCTAssertTrue(tabSource.contains("viewModel.isSearchPresented ? \"xmark\" : \"magnifyingglass\""), "Threads trailing button must toggle magnifyingglass / xmark")
        XCTAssertTrue(tabSource.contains("ThreadsSearchField(text:"), "Threads search opens the inline search field only when tapped")
        XCTAssertFalse(tabSource.contains("Divider()"), "Threads tab must NOT render a full-width header divider")

        XCTAssertFalse(compSource.contains("GoatSearchField("), "Threads filter bar must NOT permanently show a giant search box")
        XCTAssertFalse(compSource.contains(".goatCardStyle("), "Thread rows must be sleek flat borderless rows, never wrapped in bordered cards")
        XCTAssertFalse(compSource.contains(".opacity(thread.isArchived"), "Archived rows must keep WCAG AA contrast without low-opacity dimming")
    }

    func testBotsTabEliminatesDashboardCardsAndQuickPromptButtons() throws {
        let tabSource = try readSource("Features/Bots/Tab/BotsTabView.swift")
        let compSource = try readSource("Features/Bots/Tab/BotsComponents.swift")

        XCTAssertFalse(tabSource.contains("GoatSearchField("), "Bots tab must NOT render a permanent search bar")
        XCTAssertFalse(tabSource.contains("GoatFilterChip("), "Bots tab must NOT render an Owned only filter chip")
        XCTAssertFalse(tabSource.contains("Divider()"), "Bots tab must NOT render a full-width header divider")
        XCTAssertFalse(compSource.contains("\"Quick prompt\""), "Bot rows must NOT render giant grey Quick prompt buttons")
        XCTAssertFalse(compSource.contains("\"Shared\""), "Bot rows must NOT render Shared pill clutter")
        XCTAssertFalse(compSource.contains(".goatCardStyle("), "Bot rows must be flat RN BotRow items, never bordered dashboard cards")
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

    @MainActor
    func testSettingsOpensFromAccountMenuAndIsAbsentFromLibrary() async throws {
        let librarySource = try readSource("Features/Library/Memory/LibraryTabView.swift")
        for misplaced in [
            "\"Appearance\"",
            "\"Notification privacy\"",
            "\"Storage & cache\"",
            "\"Diagnostics & build\"",
            "AppearanceSettingsCard",
            "\"Connected machines\"",
            "\"Developer surfaces\"",
            "PullRequestsView(",
            "DiffViewerView(",
            "TerminalView(",
            "openArchivedThreads",
            "\"Notes\"",
        ] {
            XCTAssertFalse(librarySource.contains(misplaced), "LibraryTabView must not contain \(misplaced); it is not part of RN LibraryTabScreen")
        }

        let shellSource = try readSource("Navigation/WorkspaceShellView.swift")
        XCTAssertFalse(shellSource.contains("WorkspaceSettingsView("), "Settings is RN's Settings tab, not a sheet")
        let destinationsSource = try readSource("App/Navigation/GoatAppDestinations.swift")
        XCTAssertTrue(destinationsSource.contains("register(.settings)"), "The Settings route is registered so the account menu shows Settings")
        XCTAssertTrue(destinationsSource.contains("SettingsTabRootView("), "The Settings tab draws the RN Settings list")
        XCTAssertFalse(shellSource.contains("PullRequestsSheet("), "Pull requests is RN's pushed PullRequests route, not a sheet")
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

        // Dock composer (WorkspaceMuseDock.tsx:154-170): Message GOAT opens GoatBot, New thread starts a new task.
        workspace.navigator.registry.register(.goatBot) { _ in Text("GOAT Bot") }
        workspace.navigator.registry.register(.newTaskProject) { _ in Text("Choose project") }
        workspace.selectedTab = .bots
        XCTAssertEqual(workspace.dockComposerPlaceholder, "Message GOAT")
        workspace.dockComposerTapped()
        XCTAssertEqual(workspace.navigator.path, [.goatBot()])
        XCTAssertEqual(workspace.selectedTab, .bots)
        workspace.navigator.popToWorkspace()

        workspace.selectedTab = .threads
        XCTAssertEqual(workspace.dockComposerPlaceholder, "New thread")
        workspace.dockComposerTapped()
        XCTAssertEqual(workspace.navigator.path, [.newTaskProject(defaultMachine: true)])
        workspace.navigator.popToWorkspace()

        workspace.selectedTab = .inbox
        XCTAssertNil(workspace.dockComposerPlaceholder)
        workspace.dockComposerTapped()
        XCTAssertEqual(workspace.navigator.path, [])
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
        XCTAssertEqual(sections.pinned.map(\.id), ["bot-main", "bot-review", "bot-ci-shared"])
        XCTAssertEqual(sections.unpinned.map(\.id), ["bot-builder", "bot-triage", "bot-scribe", "bot-watch"],
                       "Roster order stays put; needs-you does not reorder rows")
        botsVM.unpin(botID: "bot-review", in: bots)
        XCTAssertEqual(botsVM.sections(for: bots).pinned.map(\.id), ["bot-main", "bot-ci-shared"])
        XCTAssertEqual(botsVM.sections(for: bots).unpinned.map(\.id), ["bot-review", "bot-builder", "bot-triage", "bot-scribe", "bot-watch"])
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
        let duplicated = BotRosterSections.resolve(
            entries: BotRosterEntry.entries(from: duplicatedBots),
            customPinnedIds: nil,
            showAll: false
        )
        XCTAssertEqual(duplicated.pinned.map(\.id), ["bot-main", "bot-review", "bot-ci-shared"])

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

    // MARK: - 4. Visual Verification Snapshot Generator (8 PNGs: 4 Tabs x Light/Dark @ 393x852pt 2x)

    #if os(macOS)
    @MainActor
    func testRenderWave10ALightAndDarkSnapshotsForAllFourTabs() async throws {
        guard ProcessInfo.processInfo.environment["GOAT_WAVE10A_RENDER_SHOTS"] == "1" else {
            return
        }

        let outputDir = URL(fileURLWithPath: "/tmp/wave10a-ios-shots", isDirectory: true)
        try FileManager.default.createDirectory(at: outputDir, withIntermediateDirectories: true)

        // (tab, file slug, open account menu, Library segment)
        let shots: [(WorkspaceTab, String, Bool, LibrarySegment?)] = [
            (.bots, "bots", false, nil),
            (.threads, "threads", false, nil),
            (.inbox, "inbox", false, nil),
            (.library, "library", false, .files),
            (.library, "library_memory", false, .memory),
            (.library, "library_artifacts", false, .artifacts),
            (.threads, "account_menu", true, nil),
        ]
        let schemes: [(ColorScheme, String)] = [
            (.light, "light"),
            (.dark, "dark"),
        ]

        let phoneSize = CGSize(width: 393, height: 852)

        for (tab, tabSlug, opensAccountMenu, librarySegment) in shots {
            for (scheme, schemeSlug) in schemes {
                let client = PreviewGoatCoreClient()
                let workspace = WorkspaceViewModel(client: client, identity: .preview)
                workspace.selectedTab = tab
                workspace.librarySegment = librarySegment ?? .files
                await workspace.refresh()
                if opensAccountMenu {
                    workspace.presentAccountMenu()
                }

                let palette = GoatColorPalette.resolved(for: scheme)
                let rootView = WorkspaceShellView(viewModel: workspace)
                    .environment(\.goatPalette, palette)
                    .environment(\.colorScheme, scheme)
                    .frame(width: phoneSize.width, height: phoneSize.height)
                    .background(palette.screen.color)

                let pngData = try await renderSwiftUIViewToPNG(rootView, size: phoneSize, scale: 2.0, scheme: scheme)
                let fileURL = outputDir.appendingPathComponent("\(tabSlug)_\(schemeSlug).png")
                try pngData.write(to: fileURL)
                XCTAssertGreaterThan(pngData.count, 4_000, "Rendered snapshot \(fileURL.lastPathComponent) must be non-empty")
            }
        }
    }

    @MainActor
    private func renderSwiftUIViewToPNG<V: View>(
        _ view: V,
        size: CGSize,
        scale: CGFloat,
        scheme: ColorScheme
    ) async throws -> Data {
        let hosting = NSHostingView(rootView: view)
        hosting.frame = CGRect(origin: .zero, size: size)
        hosting.appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)

        let window = NSWindow(
            contentRect: CGRect(origin: .zero, size: size),
            styleMask: [.borderless],
            backing: .buffered,
            defer: false
        )
        window.appearance = hosting.appearance
        window.contentView = hosting
        window.layoutIfNeeded()
        hosting.layoutSubtreeIfNeeded()
        // Let `.task` loads (Library files root, device settings) settle before capturing.
        for _ in 0..<6 {
            // discipline-allow: test-fixed-sleep image-capture settle for SwiftUI .task loads; no child process or deadline
            try await Task.sleep(for: .milliseconds(100))
            hosting.layoutSubtreeIfNeeded()
        }
        hosting.layoutSubtreeIfNeeded()

        let pixelWidth = Int(size.width * scale)
        let pixelHeight = Int(size.height * scale)
        guard let rep = NSBitmapImageRep(
            bitmapDataPlanes: nil,
            pixelsWide: pixelWidth,
            pixelsHigh: pixelHeight,
            bitsPerSample: 8,
            samplesPerPixel: 4,
            hasAlpha: true,
            isPlanar: false,
            colorSpaceName: .deviceRGB,
            bytesPerRow: 0,
            bitsPerPixel: 0
        ) else {
            throw NSError(domain: "Wave10ASnapshot", code: 1, userInfo: [NSLocalizedDescriptionKey: "Failed to create bitmap rep"])
        }
        rep.size = size
        hosting.cacheDisplay(in: hosting.bounds, to: rep)

        guard let png = rep.representation(using: .png, properties: [:]) else {
            throw NSError(domain: "Wave10ASnapshot", code: 2, userInfo: [NSLocalizedDescriptionKey: "Failed to encode PNG"])
        }
        return png
    }
    #endif
}
