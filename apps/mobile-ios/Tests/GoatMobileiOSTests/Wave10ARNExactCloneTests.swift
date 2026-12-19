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
        let headerSource = try readSource("Features/Workspace/WorkspaceTabHeader.swift")
        XCTAssertTrue(headerSource.contains(".frame(width: 38, height: 38)"), "Leading avatar must be 38x38 solid bg-primary circle")
        XCTAssertTrue(headerSource.contains(".font(.system(size: 16, weight: .semibold))"), "Leading avatar initial must be 16pt semibold")
        XCTAssertTrue(headerSource.contains(".tracking(0.72)"), "CompactBrandTitle GOAT wordmark must use +0.72 tracking")
        XCTAssertTrue(headerSource.contains(".frame(height: 48)"), "WorkspaceSearchField must be 48pt tall")
        XCTAssertTrue(headerSource.contains("cornerRadius: 24"), "WorkspaceSearchField must use 24pt pill corner radius")
        XCTAssertFalse(headerSource.contains("Divider()"), "WorkspaceTabHeader must NOT render a full-width bottom divider border")

        let shellSource = try readSource("Features/Workspace/WorkspaceShellView.swift")
        let dockSource = try readSource("Features/Workspace/WorkspaceMuseDock.swift")
        let stripSource = try readSource("Features/Workspace/WorkspaceRetainedSlots.swift")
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

        let primitivesSource = try readSource("Features/Workspace/WorkspaceCardPrimitives.swift")
        XCTAssertTrue(primitivesSource.contains("0x2C3038"), "Dark threadSelected fill must be #2C3038")
        XCTAssertTrue(primitivesSource.contains("0xFFFFFF"), "Light threadSelected fill must be #FFFFFF")
        XCTAssertTrue(primitivesSource.contains("cornerRadius: 24"), "RNInsetListSection must use 24pt iOS group corner radius")
    }

    // MARK: - 2. Zero Non-RN Bloat Across All 4 Tabs

    func testThreadsTabUsesFlatBorderlessRowsAndCollapsibleHeaderSearch() throws {
        let tabSource = try readSource("Features/Threads/ThreadsTabView.swift")
        let compSource = try readSource("Features/Threads/ThreadsComponents.swift")

        XCTAssertTrue(tabSource.contains("WorkspaceCompactBrandTitle"), "Threads header must display RN CompactBrandTitle")
        XCTAssertTrue(tabSource.contains("viewModel.isSearchPresented ? \"xmark\" : \"magnifyingglass\""), "Threads trailing button must toggle magnifyingglass / xmark")
        XCTAssertTrue(tabSource.contains("WorkspaceSearchField(\"Search threads\""), "Threads search opens inline WorkspaceSearchField only when tapped")
        XCTAssertFalse(tabSource.contains("Divider()"), "Threads tab must NOT render a full-width header divider")

        XCTAssertFalse(compSource.contains("GoatSearchField("), "Threads filter bar must NOT permanently show a giant search box")
        XCTAssertFalse(compSource.contains(".goatCardStyle("), "Thread rows must be sleek flat borderless rows, never wrapped in bordered cards")
        XCTAssertFalse(compSource.contains(".opacity(thread.isArchived"), "Archived rows must keep WCAG AA contrast without low-opacity dimming")
    }

    func testBotsTabEliminatesDashboardCardsAndQuickPromptButtons() throws {
        let tabSource = try readSource("Features/Bots/BotsTabView.swift")
        let compSource = try readSource("Features/Bots/BotsComponents.swift")

        XCTAssertFalse(tabSource.contains("GoatSearchField("), "Bots tab must NOT render a permanent search bar")
        XCTAssertFalse(tabSource.contains("GoatFilterChip("), "Bots tab must NOT render an Owned only filter chip")
        XCTAssertFalse(tabSource.contains("Divider()"), "Bots tab must NOT render a full-width header divider")
        XCTAssertFalse(compSource.contains("\"Quick prompt\""), "Bot rows must NOT render giant grey Quick prompt buttons")
        XCTAssertFalse(compSource.contains("\"Shared\""), "Bot rows must NOT render Shared pill clutter")
        XCTAssertFalse(compSource.contains(".goatCardStyle("), "Bot rows must be flat RN BotRow items, never bordered dashboard cards")
    }

    func testLibraryTabUsesInsetGroupedListSectionsAndHeaderSearchToggle() throws {
        let tabSource = try readSource("Features/Library/LibraryTabView.swift")

        XCTAssertTrue(tabSource.contains("viewModel.isSearchPresented ? \"xmark\" : \"magnifyingglass\""), "Library header trailing button must toggle magnifyingglass / xmark")
        XCTAssertTrue(tabSource.contains("LibrarySegment.allCases"), "Library must render RN 3-way Files | Memory | Artifacts segmented control")
        XCTAssertTrue(tabSource.contains("viewModel.pathLabel(for: workspace.snapshot)"), "Library must render RN path and machine selector row")
        XCTAssertTrue(tabSource.contains("RNInsetListSection"), "Library rows must sit inside RN inset-grouped list sections")
        XCTAssertFalse(tabSource.contains(".goatCardStyle("), "Library rows must NOT be wrapped in separate floating white pill cards")
        XCTAssertFalse(tabSource.contains("Divider()"), "Library tab must NOT render a full-width header divider")
    }

    // MARK: - 3a. Founder fix: J avatar opens RN AccountMenuPopover; Settings lives there, never in Library

    @MainActor
    func testAccountAvatarOnAllFourTabsOpensRNAccountMenuInsteadOfMachineSwitcher() async throws {
        for tabFile in [
            "Features/Bots/BotsTabView.swift",
            "Features/Threads/ThreadsTabView.swift",
            "Features/Inbox/InboxTabView.swift",
            "Features/Library/LibraryTabView.swift",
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

        let shellSource = try readSource("Features/Workspace/WorkspaceShellView.swift")
        XCTAssertTrue(shellSource.contains("AccountMenuPopover("), "Shell must mount the RN AccountMenuPopover overlay")
        XCTAssertTrue(shellSource.contains("viewModel.isAccountMenuPresented"), "Shell must drive the popover from isAccountMenuPresented")

        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview)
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
            ["Account", "Paired hosts", "Pull requests", "Media Studio", "Usage", "Settings", "Pair a machine"]
        )
        XCTAssertEqual(
            workspace.accountMenuItems.map(\.sfSymbol),
            ["person.crop.circle", "desktopcomputer", "arrow.triangle.pull", "photo.on.rectangle", "chart.bar.xaxis", "gearshape", "qrcode.viewfinder"]
        )
        XCTAssertEqual(workspace.accountMenuItems.map(\.group), [.primary, .primary, .primary, .primary, .primary, .secondary, .secondary])
        XCTAssertEqual(workspace.accountMenuTitle, "GOAT")
        XCTAssertEqual(workspace.accountMenuSubtitle, "2 of 3 paired hosts online")
        XCTAssertEqual(workspace.accountMenuBadge(for: .pairedHosts), "3")
        XCTAssertNil(workspace.accountMenuBadge(for: .pullRequests), "RN passes no open PR count outside demo")
        XCTAssertNil(workspace.accountMenuBadge(for: .settings))

        // Account, Paired hosts, Usage and Pair a machine open their page above the Settings list.
        for (item, page) in [(AccountMenuItem.account, GoatRouteName.settingsAccount), (.pairedHosts, .settingsEnvironments),
                             (.usage, .settingsUsage), (.pairMachine, .settingsEnvironmentNew)] {
            workspace.selectedTab = .threads
            workspace.presentAccountMenu()
            workspace.selectAccountMenuItem(item)
            XCTAssertFalse(workspace.isAccountMenuPresented, "Choosing a row closes the popover first")
            XCTAssertTrue(workspace.navigator.isSettingsOpen, item.title)
            XCTAssertEqual(workspace.navigator.path.map(\.name), [page], item.title)
            workspace.navigator.goBack()
            XCTAssertTrue(workspace.navigator.isSettingsOpen, "Back from \(item.title) lands on the Settings list")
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
        let librarySource = try readSource("Features/Library/LibraryTabView.swift")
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

        let shellSource = try readSource("Features/Workspace/WorkspaceShellView.swift")
        XCTAssertFalse(shellSource.contains("WorkspaceSettingsView("), "Settings is RN's Settings tab, not a sheet")
        let destinationsSource = try readSource("App/Navigation/GoatAppDestinations.swift")
        XCTAssertTrue(destinationsSource.contains("register(.settings)"), "The Settings route is registered so the account menu shows Settings")
        XCTAssertTrue(destinationsSource.contains("SettingsTabRootView("), "The Settings tab draws the RN Settings list")
        XCTAssertFalse(shellSource.contains("PullRequestsSheet("), "Pull requests is RN's pushed PullRequests route, not a sheet")

        // Saved device settings load with the shell, so a saved appearance applies without visiting Library.
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview)
        await workspace.refresh()
        await workspace.loadDeviceSettings()
        XCTAssertNotNil(workspace.deviceSettings.settings)
        XCTAssertEqual(workspace.appearancePreference, workspace.deviceSettings.appearance)
    }

    @MainActor
    func testLibraryRendersOnlyRNFilesMemoryAndArtifactsRows() async throws {
        XCTAssertEqual(LibrarySegment.allCases.map(\.rawValue), ["Files", "Memory", "Artifacts"])

        // Memory: RN draws MEMORY_TAXONOMY_ROWS only in demo mode. Live RN lists the host's memory, or shows
        // "Memory is managed on <machine>" when the phone cannot browse it. Native has no memory client yet,
        // so it shows that card and never a static folder list with nothing behind it.
        let librarySourceForMemory = try readSource("Features/Library/LibraryTabView.swift")
        XCTAssertTrue(librarySourceForMemory.contains("Memory is managed on \\(machineLabel)"))
        XCTAssertTrue(librarySourceForMemory.contains("GoatCardActionButton(\"Browse files\""))
        for demoOnlyRow in ["People & Orgs", "Work & Projects", "External Sources", "MEMORY_TAXONOMY_ROWS"] {
            XCTAssertFalse(librarySourceForMemory.contains(demoOnlyRow), "RN demo-only memory row \(demoOnlyRow) must not ship as a live segment")
            XCTAssertFalse(try readSource("Features/Library/LibraryViewModel.swift").contains(demoOnlyRow))
        }
        let libraryVM = LibraryViewModel()

        // Files: live root of the workspace tree (folders first as the host returns them), never settings or tools.
        let client = PreviewGoatCoreClient()
        await libraryVM.loadFilesRoot(using: client, threadID: nil)
        let fileRows = libraryVM.filteredFileRows()
        XCTAssertEqual(fileRows.map(\.name), ["apps", "crates", "assets", "fixtures", "README.md"])
        XCTAssertTrue(fileRows.allSatisfy { $0.depth == 0 }, "Files segment lists the workspace root only")
        XCTAssertEqual(LibraryViewModel.fileRowSymbol(for: fileRows[0]), "folder.fill")
        XCTAssertEqual(LibraryViewModel.fileRowSymbol(for: fileRows[4]), "doc.text")
        libraryVM.searchQuery = "read"
        XCTAssertEqual(libraryVM.filteredFileRows().map(\.name), ["README.md"])
        libraryVM.searchQuery = ""

        // Artifacts: only the artifacts section, never Pull Requests / Archive / Notes.
        let artifactRows = libraryVM.artifactSections(from: PreviewGoatCoreFixtures.sampleLibrarySections)
        XCTAssertEqual(artifactRows.map(\.id), ["artifacts"])

        let librarySource = try readSource("Features/Library/LibraryTabView.swift")
        XCTAssertTrue(librarySource.contains("FilesBrowserView("), "Tapping a Files row opens the existing files browser")
        XCTAssertTrue(librarySource.contains("loadFilesRoot(using: workspace.client, threadID: nil)"), "Library lists the workspace root, independent of whichever thread is open")
        XCTAssertFalse(librarySource.contains("workspace.selectedThreadID"), "Library Files must not follow the open thread")
        XCTAssertTrue(librarySource.contains("workspace.isMachinePickerPresented = true"), "Machine pill opens MachineSwitcherSheetView")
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
        XCTAssertTrue(tabSource.contains("Inbox machine filter"), "Inbox must render RN machine filter control")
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

        let threadsVM = ThreadsViewModel()
        XCTAssertFalse(threadsVM.isSearchPresented)
        threadsVM.toggleSearch()
        XCTAssertTrue(threadsVM.isSearchPresented)
        threadsVM.searchQuery = "Keychain"
        threadsVM.toggleSearch()
        XCTAssertFalse(threadsVM.isSearchPresented)
        XCTAssertEqual(threadsVM.searchQuery, "", "Closing search must clear active query")

        let allThreads = workspace.snapshot?.threads ?? []
        let projects = threadsVM.availableProjects(from: allThreads)
        XCTAssertEqual(projects, ["goat", "pen-node"])
        threadsVM.selectedProjectName = "pen-node"
        let penThreads = threadsVM.filteredThreads(from: allThreads)
        XCTAssertTrue(penThreads.allSatisfy { $0.projectName == "pen-node" })
        XCTAssertTrue(threadsVM.hasActiveFilters)
        threadsVM.clearAllFilters()
        XCTAssertNil(threadsVM.selectedProjectName)
        XCTAssertFalse(threadsVM.hasActiveFilters)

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
    func testBotsPinnedGridAndFlatUnpinnedSplitAndLibrarySearch() async {
        let bots = PreviewGoatCoreFixtures.sampleBots
        let botsVM = BotsViewModel()

        let pinned = botsVM.pinnedBots(from: bots)
        let unpinned = botsVM.unpinnedBots(from: bots)
        XCTAssertEqual(pinned.map(\.id), ["bot-main"])
        XCTAssertEqual(unpinned.map(\.id), ["bot-ci-shared", "bot-review"], "Needs-attention bots must sort first in unpinned flat list")

        botsVM.togglePin(botID: "bot-review", in: bots)
        XCTAssertEqual(botsVM.pinnedBots(from: bots).map(\.id), ["bot-main", "bot-review"])
        XCTAssertEqual(botsVM.unpinnedBots(from: bots).map(\.id), ["bot-ci-shared"])

        // Main bot cannot be unpinned
        botsVM.togglePin(botID: "bot-main", in: bots)
        XCTAssertEqual(botsVM.pinnedBots(from: bots).first?.id, "bot-main")

        // Library search toggle & filtering + RN segments & path label (dropped GOAT 1 Notes excluded)
        let libraryVM = LibraryViewModel()
        let unfilteredLibrary = libraryVM.filteredSections(from: PreviewGoatCoreFixtures.sampleLibrarySections)
        XCTAssertFalse(unfilteredLibrary.contains(where: { $0.id == "notes" }), "Shipping RN Library dropped legacy GOAT 1 Notes row")
        XCTAssertFalse(libraryVM.isSearchPresented)
        libraryVM.toggleSearch()
        XCTAssertTrue(libraryVM.isSearchPresented)
        libraryVM.searchQuery = "Pull"
        let matched = libraryVM.filteredSections(from: PreviewGoatCoreFixtures.sampleLibrarySections)
        XCTAssertEqual(matched.map(\.id), ["pull-requests"])
        libraryVM.toggleSearch()
        XCTAssertFalse(libraryVM.isSearchPresented)
        XCTAssertEqual(libraryVM.searchQuery, "")

        let snapshot = PreviewGoatCoreFixtures.sampleSnapshot
        XCTAssertEqual(libraryVM.selectedSegment, .files)
        XCTAssertEqual(libraryVM.pathLabel(for: snapshot), "~/Developer/goat · mac-studio")
        libraryVM.selectedSegment = .memory
        XCTAssertEqual(libraryVM.pathLabel(for: snapshot), "~/.goat2/memory · mac-studio")
        libraryVM.selectedSegment = .artifacts
        XCTAssertEqual(libraryVM.pathLabel(for: snapshot), "Artifacts · mac-studio")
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

        // 2. Message GOAT targets main GOAT bot only — NEVER falls back to Reviewer when GOAT is absent
        await workspace.selectMachine(id: "macbookpro2")
        let botsVM = BotsViewModel()
        XCTAssertEqual(botsVM.resolveMainBot(in: workspace.snapshot)?.id, "bot-main")

        let snapshotWithoutMainBot = WorkspaceSnapshot(
            accountInitials: "J",
            activeMachine: workspace.snapshot?.activeMachine,
            machines: workspace.snapshot?.machines ?? [],
            bots: PreviewGoatCoreFixtures.sampleBots.filter { $0.id != "bot-main" },
            threads: workspace.snapshot?.threads ?? [],
            inboxItems: [],
            librarySections: []
        )
        XCTAssertNil(botsVM.resolveMainBot(in: snapshotWithoutMainBot), "Message GOAT must return nil rather than silently targeting Reviewer")

        // Duplicate bot IDs from aggregated rosters must never trap
        let duplicatedBots = PreviewGoatCoreFixtures.sampleBots + [PreviewGoatCoreFixtures.sampleBots[0]]
        XCTAssertEqual(botsVM.pinnedBots(from: duplicatedBots).map(\.id), ["bot-main"])

        // 3. Library machine switch routes against active workspace machine and scopes pathLabel to that machine's project
        let libraryVM = LibraryViewModel()
        libraryVM.selectedSegment = .files
        XCTAssertEqual(libraryVM.pathLabel(for: workspace.snapshot), "~/Developer/pen-node · macbookpro2")

        // 4. Inbox RN controls: Grouped/Focus mode, exact canonical machineID filter (no substring conflation!), kind filter
        let inboxVM = InboxViewModel()
        let snapshot = workspace.snapshot
        let items = snapshot?.inboxItems ?? PreviewGoatCoreFixtures.sampleInboxItems
        XCTAssertEqual(inboxVM.viewMode, .grouped)
        inboxVM.viewMode = .focus
        let firstFocus = inboxVM.focusedItem(in: items, snapshot: snapshot)
        XCTAssertEqual(firstFocus?.position, 1)
        XCTAssertEqual(firstFocus?.total, 5)
        inboxVM.advanceFocus(in: items, snapshot: snapshot)
        XCTAssertEqual(inboxVM.focusedItem(in: items, snapshot: snapshot)?.position, 2)

        // Substring "mac" MUST NOT conflate "mac-studio" and "macbookpro2"
        inboxVM.selectedMachineID = "mac"
        XCTAssertEqual(inboxVM.filteredItems(from: items, in: snapshot), [], "Prefix/substring 'mac' must not match 'mac-studio' or 'macbookpro2'")

        // Exact machineID "macbookpro2" matches only its own item
        inboxVM.selectedMachineID = "macbookpro2"
        XCTAssertEqual(inboxVM.filteredItems(from: items, in: snapshot).map(\.id), ["dec-done-4"])

        inboxVM.selectedMachineID = nil
        inboxVM.kindFilter = .question
        XCTAssertEqual(inboxVM.filteredItems(from: items, in: snapshot).map(\.id), ["dec-ask-2"])
        inboxVM.clearFilters()
        XCTAssertEqual(inboxVM.filteredItems(from: items, in: snapshot).count, 5)
    }

    @MainActor
    func testCGateR3Fix_InboxDuplicateThreadIDAcrossHostsIsOrderIndependentAndGuardsAmbiguity() {
        let base = PreviewGoatCoreFixtures.sampleSnapshot
        let threadOnMacBook = ThreadSummary(
            id: "thr-dup-shared",
            title: "Shared ID on macbookpro2",
            projectName: "pen-node",
            machineName: "macbookpro2",
            previewText: "MacBook run",
            updatedRelativeLabel: "2m",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "macbookpro2"
        )
        let threadOnMacStudio = ThreadSummary(
            id: "thr-dup-shared",
            title: "Shared ID on mac-studio",
            projectName: "goat",
            machineName: "mac-studio",
            previewText: "Studio run",
            updatedRelativeLabel: "1m",
            runState: .needsApproval,
            unreadCount: 1,
            isPinned: false,
            machineID: "mac-studio"
        )
        let studioApproval = InboxDecisionItem(
            id: "dec-dup-studio",
            threadID: "thr-dup-shared",
            kind: .approval,
            title: "Approve signing on Studio",
            summary: "Confirm key",
            sourceLabel: "GOAT · mac-studio",
            ageLabel: "1m",
            requiresBiometricApproval: true,
            bucket: .needsYou
        )
        let ambiguousItem = InboxDecisionItem(
            id: "dec-dup-ambig",
            threadID: "thr-dup-shared",
            kind: .approval,
            title: "Ambiguous host approval",
            summary: "No machine in source",
            sourceLabel: "GOAT",
            ageLabel: "2m",
            requiresBiometricApproval: false,
            bucket: .needsYou
        )

        let orderA = WorkspaceSnapshot(
            accountInitials: base.accountInitials,
            activeMachine: base.activeMachine,
            machines: base.machines,
            bots: base.bots,
            threads: [threadOnMacBook, threadOnMacStudio],
            inboxItems: [studioApproval, ambiguousItem],
            librarySections: []
        )
        let orderB = WorkspaceSnapshot(
            accountInitials: base.accountInitials,
            activeMachine: base.activeMachine,
            machines: base.machines,
            bots: base.bots,
            threads: [threadOnMacStudio, threadOnMacBook],
            inboxItems: [studioApproval, ambiguousItem],
            librarySections: []
        )

        let inboxVM = InboxViewModel()
        for snap in [orderA, orderB] {
            XCTAssertEqual(
                inboxVM.resolvedMachineID(for: studioApproval, in: snap),
                "mac-studio",
                "Duplicate threadID must disambiguate to mac-studio regardless of thread array order"
            )
            XCTAssertEqual(
                inboxVM.resolveThreadOpen(for: studioApproval, in: snap),
                .resolved(threadID: "thr-dup-shared", machineID: "mac-studio")
            )

            inboxVM.selectedMachineID = "macbookpro2"
            XCTAssertEqual(
                inboxVM.filteredItems(from: [studioApproval], in: snap),
                [],
                "mac-studio approval must NOT appear under macbookpro2 in either thread order"
            )
            inboxVM.selectedMachineID = "mac-studio"
            XCTAssertEqual(
                inboxVM.filteredItems(from: [studioApproval], in: snap).map(\.id),
                ["dec-dup-studio"]
            )
            inboxVM.selectedMachineID = nil

            // Ambiguous duplicate threadID with no host in sourceLabel MUST fail closed (nil / .ambiguous)
            XCTAssertNil(inboxVM.resolvedMachineID(for: ambiguousItem, in: snap))
            if case .ambiguous(let msg) = inboxVM.resolveThreadOpen(for: ambiguousItem, in: snap) {
                XCTAssertTrue(msg.contains("multiple machines"))
            } else {
                XCTFail("Ambiguous duplicate threadID must not guess host by array order")
            }
        }

        // Duplicate machine display names ("Studio" on IDs A and B) + disjoint third machine ("Third", ID C)
        let machineA = MachineSummary(id: "env-a", name: "Studio", transportLabel: "Direct LAN", status: .online, activeThreadCount: 1)
        let machineB = MachineSummary(id: "env-b", name: "Studio", transportLabel: "Tailscale Direct", status: .online, activeThreadCount: 1)
        let machineC = MachineSummary(id: "env-c", name: "Third", transportLabel: "Pen Relay", status: .online, activeThreadCount: 0)
        let threadA = ThreadSummary(id: "thr-ab", title: "A", projectName: "goat", machineName: "Studio", previewText: "", updatedRelativeLabel: "1m", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-a")
        let threadB = ThreadSummary(id: "thr-ab", title: "B", projectName: "goat", machineName: "Studio", previewText: "", updatedRelativeLabel: "1m", runState: .idle, unreadCount: 0, isPinned: false, machineID: "env-b")
        let sameNameItem = InboxDecisionItem(id: "dec-same-name", threadID: "thr-ab", kind: .approval, title: "Studio approval", summary: "Verify", sourceLabel: "GOAT · Studio", ageLabel: "1m", requiresBiometricApproval: false, bucket: .needsYou)
        let disjointSourceItem = InboxDecisionItem(id: "dec-disjoint", threadID: "thr-ab", kind: .approval, title: "Third approval", summary: "Verify", sourceLabel: "GOAT · Third", ageLabel: "1m", requiresBiometricApproval: false, bucket: .needsYou)

        let machinesAB = WorkspaceSnapshot(accountInitials: "J", activeMachine: machineA, machines: [machineA, machineB, machineC], bots: [], threads: [threadA, threadB], inboxItems: [sameNameItem, disjointSourceItem], librarySections: [])
        let machinesBA = WorkspaceSnapshot(accountInitials: "J", activeMachine: machineB, machines: [machineB, machineA, machineC], bots: [], threads: [threadA, threadB], inboxItems: [sameNameItem, disjointSourceItem], librarySections: [])

        for snap in [machinesAB, machinesBA] {
            // Same display name across A/B must fail closed identically in BOTH machine orders
            XCTAssertNil(inboxVM.resolvedMachineID(for: sameNameItem, in: snap))
            if case .ambiguous = inboxVM.resolveThreadOpen(for: sameNameItem, in: snap) {} else {
                XCTFail("Duplicate machine display name 'Studio' across IDs A/B must be ambiguous in both machine orders")
            }
            inboxVM.selectedMachineID = "env-a"
            XCTAssertEqual(inboxVM.filteredItems(from: [sameNameItem], in: snap), [])
            inboxVM.selectedMachineID = "env-b"
            XCTAssertEqual(inboxVM.filteredItems(from: [sameNameItem], in: snap), [])
            inboxVM.selectedMachineID = nil

            // Disjoint source "Third" (env-c) against linked {env-a, env-b} must fail closed rather than resolve env-c
            XCTAssertNil(inboxVM.resolvedMachineID(for: disjointSourceItem, in: snap))
            if case .ambiguous = inboxVM.resolveThreadOpen(for: disjointSourceItem, in: snap) {} else {
                XCTFail("Disjoint source 'Third' against linked hosts {env-a, env-b} must be ambiguous")
            }
        }

        // Mixed ID + display-name collision: id="mac-studio" (name="mac-studio") vs id="paired-mac-studio" (name="mac-studio")
        let studioPrimary = MachineSummary(id: "mac-studio", name: "mac-studio", transportLabel: "Direct LAN", status: .online, activeThreadCount: 1)
        let studioPaired = MachineSummary(id: "paired-mac-studio", name: "mac-studio", transportLabel: "Pen Relay", status: .online, activeThreadCount: 1)
        let tPrimary = ThreadSummary(id: "thr-mixed", title: "P", projectName: "goat", machineName: "mac-studio", previewText: "", updatedRelativeLabel: "1m", runState: .idle, unreadCount: 0, isPinned: false, machineID: "mac-studio")
        let tPaired = ThreadSummary(id: "thr-mixed", title: "Q", projectName: "goat", machineName: "mac-studio", previewText: "", updatedRelativeLabel: "1m", runState: .idle, unreadCount: 0, isPinned: false, machineID: "paired-mac-studio")
        let mixedItem = InboxDecisionItem(id: "dec-mixed", threadID: "thr-mixed", kind: .approval, title: "Mixed collision", summary: "Verify", sourceLabel: "GOAT · mac-studio", ageLabel: "1m", requiresBiometricApproval: false, bucket: .needsYou)

        for machinesOrder in [[studioPrimary, studioPaired], [studioPaired, studioPrimary]] {
            for threadsOrder in [[tPrimary, tPaired], [tPaired, tPrimary]] {
                let snap = WorkspaceSnapshot(accountInitials: "J", activeMachine: machinesOrder[0], machines: machinesOrder, bots: [], threads: threadsOrder, inboxItems: [mixedItem], librarySections: [])
                XCTAssertNil(inboxVM.resolvedMachineID(for: mixedItem, in: snap), "Mixed ID+name collision must be ambiguous across all 4 permutations")
                if case .ambiguous = inboxVM.resolveThreadOpen(for: mixedItem, in: snap) {} else {
                    XCTFail("Mixed ID+name collision must return .ambiguous across all 4 permutations")
                }
                inboxVM.selectedMachineID = "mac-studio"
                XCTAssertEqual(inboxVM.filteredItems(from: [mixedItem], in: snap), [])
                inboxVM.selectedMachineID = "paired-mac-studio"
                XCTAssertEqual(inboxVM.filteredItems(from: [mixedItem], in: snap), [])
                inboxVM.selectedMachineID = nil
            }
        }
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
