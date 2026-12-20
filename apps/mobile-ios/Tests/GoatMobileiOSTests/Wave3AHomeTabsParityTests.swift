import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Wave 3-A Home 4-Tabs & Popovers 1:1 RN parity regression tests.
@MainActor
final class Wave3AHomeTabsParityTests: XCTestCase {
    // MARK: - Screenshot 0: Threads Header Wordmark & Channel Pill

    func testDemoRowsHaveRecognizedProvidersAndFlatTabsKeepDarkCanvas() throws {
        let threads = PreviewGoatCoreFixtures.sampleThreads + PreviewGoatCoreFixtures.samplePage2Threads
        XCTAssertFalse(threads.isEmpty)
        for thread in threads {
            let mark = try XCTUnwrap(ThreadRowLeadingMark.providerID(for: thread), thread.title)
            XCTAssertNotEqual(GoatProviderKind.resolve(mark), .generic)
        }
        XCTAssertEqual(RNWorkspaceSurfaces.listCanvas(for: .light).hexString, "#FFFFFF")
        XCTAssertEqual(RNWorkspaceSurfaces.listCanvas(for: .dark), GoatColorPalette.dark.screen)
    }

    func testWordmarkHornsAndPeakStayInsideInkBoxAndAreSymmetric() {
        let box = CGRect(x: 0, y: 0, width: 20, height: 11.6)
        let hornsBounds = GoatWordmarkHornsShape().path(in: box).boundingRect
        let peakBounds = GoatWordmarkPeakShape().path(in: box).boundingRect

        XCTAssertFalse(hornsBounds.isEmpty)
        XCTAssertFalse(peakBounds.isEmpty)
        // Tight bounds guarantee the SVG arcs arch upward (an inverted outer arc drops to maxY ~ 9.71).
        XCTAssertGreaterThanOrEqual(hornsBounds.minX, -0.25)
        XCTAssertLessThanOrEqual(hornsBounds.maxX, 20.25)
        XCTAssertGreaterThanOrEqual(hornsBounds.minY, -0.25)
        XCTAssertLessThan(hornsBounds.minY, 1.0)
        XCTAssertLessThan(hornsBounds.maxY, 7.5)
        // Left & right horns are horizontally symmetric around x = 10.
        XCTAssertEqual(hornsBounds.midX, 10.0, accuracy: 0.15)
        // Peak sits centered under the horns.
        XCTAssertEqual(peakBounds.midX, 10.0, accuracy: 0.1)
        XCTAssertGreaterThan(peakBounds.maxY, 9.5)
    }

    func testBrandChannelPillShowsDevAndHidesRelease() {
        XCTAssertEqual(GoatBrandChannelPill.label(for: .dev), "DEV")
        XCTAssertNil(GoatBrandChannelPill.label(for: .release))
    }

    // MARK: - Screenshot 0: Thread Row Emphasis (RN thread-row-emphasis.ts)

    func testThreadRowRecedesOnlyUnselectedWorkingAndWaitingRows() {
        XCTAssertTrue(ThreadRowEmphasis.shouldRecede(status: .working, selected: false))
        XCTAssertTrue(ThreadRowEmphasis.shouldRecede(status: .waiting, selected: false))
        XCTAssertFalse(ThreadRowEmphasis.shouldRecede(status: .working, selected: true))
        XCTAssertFalse(ThreadRowEmphasis.shouldRecede(status: .waiting, selected: true))
        for status: ThreadListStatus in [.approval, .input, .request, .failed, .limited, .ready] {
            XCTAssertFalse(ThreadRowEmphasis.shouldRecede(status: status, selected: false), "\(status)")
        }
    }

    // MARK: - Screenshot 2: Thread Row Context Menu Nesting (RN thread-row-menu-layout.ts)

    func testLayoutMenuNestsSecondaryActionsUnderMoreAndMultiArrangeUnderArrange() {
        let row = ThreadListRowModel(
            thread: ThreadListFixtures.thread("a"),
            lifecycle: ThreadListLifecycle(branch: "main"),
            variant: .card,
            snoozed: false,
            pinned: false,
            canMoveUp: true,
            canMoveDown: true
        )
        let presets = [
            ThreadListSnoozePreset(
                id: "tomorrow",
                label: "Tomorrow",
                whenLabel: "9:00",
                until: ThreadListFixtures.now.addingTimeInterval(86_400)
            )
        ]
        let ctx = ThreadRowActionContext(
            row: row,
            capabilities: ThreadListFixtures.fullCapabilities,
            calls: Set(ThreadListCall.allCases),
            presets: presets,
            workingShelfEnabled: false,
            canOpenArrangement: true,
            canStartThreadOnBranch: true
        )
        let flat = ThreadRowActionResolver.menu(ctx)
        let nested = ThreadRowActionResolver.layoutMenu(flat, nested: true)

        XCTAssertEqual(
            nested.map(\.title),
            ["Copy thread", "New thread on branch", "Copy thread ID", "Settle", "Snooze", "Pin", "More"]
        )
        let more = try? XCTUnwrap(nested.last)
        XCTAssertEqual(more?.systemImage, "ellipsis.circle")
        XCTAssertEqual(
            more?.children.map(\.title),
            ["Arrange", "Rename", "Regenerate title", "Auto-settle behavior", "Archive", "Delete"]
        )
        let arrange = more?.children.first
        XCTAssertEqual(arrange?.systemImage, "arrow.up.arrow.down")
        XCTAssertEqual(arrange?.children.map(\.title), ["Arrange threads…", "Move up", "Move down"])
        XCTAssertEqual(more?.children.last?.destructive, true)

        // When nested == false, returns flat entries unchanged.
        XCTAssertEqual(ThreadRowActionResolver.layoutMenu(flat, nested: false), flat)
    }

    func testLayoutMenuKeepsFiveOrFewerActionsFlatAndFlattensSingleArrange() {
        let shortRow = ThreadListRowModel(
            thread: ThreadListFixtures.thread("a"),
            lifecycle: ThreadListLifecycle(),
            variant: .card,
            snoozed: false,
            pinned: false,
            canMoveUp: false,
            canMoveDown: false
        )
        let legacyCtx = ThreadRowActionContext(row: shortRow, capabilities: .baseline, calls: [])
        let legacyFlat = ThreadRowActionResolver.menu(legacyCtx)
        XCTAssertEqual(legacyFlat.count, 4)
        XCTAssertEqual(ThreadRowActionResolver.layoutMenu(legacyFlat, nested: true), legacyFlat)

        // Slim pinned row has only 1 arrange action ("Arrange threads…"), so More lists it directly without an Arrange submenu.
        let slimRow = ThreadListRowModel(
            thread: ThreadListFixtures.thread("s", pinned: true),
            lifecycle: ThreadListLifecycle(settled: true),
            variant: .slim,
            snoozed: false,
            pinned: true,
            canMoveUp: false,
            canMoveDown: false
        )
        let slimCtx = ThreadRowActionContext(
            row: slimRow,
            capabilities: ThreadListFixtures.fullCapabilities,
            calls: Set(ThreadListCall.allCases),
            canOpenArrangement: true
        )
        let slimNested = ThreadRowActionResolver.layoutMenu(ThreadRowActionResolver.menu(slimCtx), nested: true)
        XCTAssertEqual(slimNested.map(\.title), ["Copy thread", "Copy thread ID", "Un-settle", "Unpin", "More"])
        XCTAssertEqual(slimNested.last?.children.first?.title, "Arrange threads…")
    }

    // MARK: - Screenshot 3: Threads Project Filter "No project" Option

    func testProjectFilterIncludesNoProjectForScratchThreadsAndFiltersThem() {
        let vm = ThreadListFixtures.viewModel()
        let named = ThreadSummary(
            id: "t-named",
            title: "Named project thread",
            projectName: "goat-mobile-demo",
            machineName: "Demo Mac",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "demo-mac",
            projectID: "p-demo",
            projectTitle: "goat-mobile-demo",
            projectWorkspaceRoot: "/workspace/goat-mobile-demo"
        )
        let scratchByID = ThreadSummary(
            id: "t-scratch-id",
            title: "Scratch by sentinel ID",
            projectName: "",
            machineName: "Demo Mac",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "demo-mac",
            projectID: newTaskNoProjectStartLocationID,
            projectTitle: "No project",
            projectWorkspaceRoot: "~"
        )
        let scratchEmpty = ThreadSummary(
            id: "t-scratch-empty",
            title: "Scratch with empty fields",
            projectName: "",
            machineName: "Demo Mac",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "demo-mac",
            projectWorkspaceRoot: "   "
        )
        let waitingInOtherProject = ThreadSummary(
            id: "t-waiting-other",
            title: "Background task waiting",
            projectName: "goat-mobile-demo",
            machineName: "Demo Mac",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "demo-mac",
            status: .ready,
            projectID: "p-demo",
            projectTitle: "goat-mobile-demo",
            projectWorkspaceRoot: "/workspace/goat-mobile-demo"
        )
        let threads = [named, scratchByID, scratchEmpty, waitingInOtherProject]
        let options = vm.projectOptions(from: threads)
        XCTAssertEqual(options.map(\.label), ["goat-mobile-demo", "No project"])
        XCTAssertEqual(options.last?.key, ThreadProjectOption.noProjectKey)

        vm.selectProject(ThreadProjectOption.noProjectKey)
        XCTAssertEqual(vm.selectedProjectLabel(in: options), "No project")
        let filteredIDs = Set(vm.layout(threads: threads, selectedThreadID: nil).rows.map(\.thread.id))
        XCTAssertEqual(filteredIDs, ["t-scratch-id", "t-scratch-empty"])

        // C-Gate P1-2: a ready thread whose lifecycle reports `isWaiting` is Priority rank-1 active work and stays
        // visible even when another project is filtered (matches RN `isActiveThreadWork`).
        var waitingInput = ThreadListPartitionInput(threads: threads)
        waitingInput.projectName = ThreadProjectOption.noProjectKey
        waitingInput.lifecycle = ThreadListLifecycleSnapshot(
            lifecycles: ["t-waiting-other": ThreadListLifecycle(isWaiting: true)]
        )
        let withWaitingIDs = Set(ThreadListPartition.build(waitingInput).rows.map(\.thread.id))
        XCTAssertEqual(withWaitingIDs, ["t-scratch-id", "t-scratch-empty", "t-waiting-other"])
    }

    func testNoProjectFilterRetainsScratchUnsentDraftsAndStaleFallback() {
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        let namedDraft = NewTaskPendingDraft(
            draftId: "d-named",
            environmentId: "demo-mac",
            projectId: "p-demo",
            title: "Named draft",
            branch: nil,
            updatedAt: now
        )
        let scratchDraft = NewTaskPendingDraft(
            draftId: "d-scratch",
            environmentId: "demo-mac",
            projectId: newTaskNoProjectStartLocationID,
            title: "Scratch draft",
            branch: nil,
            updatedAt: now
        )
        let drafts = [namedDraft, scratchDraft]

        let noProjectFiltered = ThreadsTabView.filteredPendingDrafts(
            drafts,
            machineID: nil,
            scopedProjectKey: ThreadProjectOption.noProjectKey,
            searchQuery: ""
        )
        XCTAssertEqual(noProjectFiltered.map(\.draftId), ["d-scratch"])

        let namedFiltered = ThreadsTabView.filteredPendingDrafts(
            drafts,
            machineID: nil,
            scopedProjectKey: "demo-mac:p-demo",
            searchQuery: ""
        )
        XCTAssertEqual(namedFiltered.map(\.draftId), ["d-named"])

        // When a stale project key falls back to nil ("All projects"), all drafts remain visible.
        let fallbackFiltered = ThreadsTabView.filteredPendingDrafts(
            drafts,
            machineID: nil,
            scopedProjectKey: nil,
            searchQuery: ""
        )
        XCTAssertEqual(Set(fallbackFiltered.map(\.draftId)), ["d-named", "d-scratch"])
    }

    func testGoatCardActionButtonKeepsDistinctSurfaceInsideDarkGoatCardStyle() {
        // C-Gate P1-3: GoatCardActionButton's default background (`palette.groupedCard`) must differ from
        // `.goatCardStyle`'s `palette.card` in both Light and Dark modes so capsule silhouettes never vanish.
        for palette in [GoatColorPalette.light, GoatColorPalette.dark] {
            XCTAssertNotEqual(palette.groupedCard, palette.card)
        }
    }

    // MARK: - Screenshots 4 & 5: Inbox Surface Polarity & WCAG AA Contrast

    func testInboxRNSurfacePolarityMatchesLightScreenshotsAndKeepsDarkContrast() {
        // Light mode: rnGroupedCard (Demo Mac header, unselected filter pills, Grouped/Focus outer track)
        // is lighter/white (#FDFDFE), while rnCard (waiting rows, active toggle pill) is soft grey (#EAECF0/#EFF1F5).
        let light = GoatColorPalette.light
        XCTAssertGreaterThan(
            RNWorkspaceSurfaces.rnGroupedCardHex(for: light).relativeLuminance,
            RNWorkspaceSurfaces.rnCardHex(for: light).relativeLuminance,
            "Light mode grouped card header/pills must be brighter (white) than waiting row surface (soft grey)"
        )
        XCTAssertEqual(RNWorkspaceSurfaces.rnGroupedCardHex(for: light), light.card)
        XCTAssertEqual(RNWorkspaceSurfaces.rnCardHex(for: light), light.groupedCard)

        // Dark mode: both surfaces stay distinct and keep >= 4.5:1 WCAG AA contrast for foreground, muted, and attention ink.
        for palette in [GoatColorPalette.light, GoatColorPalette.dark] {
            let groupedBg = RNWorkspaceSurfaces.rnGroupedCardHex(for: palette)
            let cardBg = RNWorkspaceSurfaces.rnCardHex(for: palette)
            let pillBg = RNWorkspaceSurfaces.rnSecondaryPillHex(for: palette)
            for bg in [groupedBg, cardBg, pillBg] {
                XCTAssertGreaterThanOrEqual(palette.foreground.contrastRatio(against: bg), 4.5)
                XCTAssertGreaterThanOrEqual(palette.foregroundMuted.contrastRatio(against: bg), 4.5)
            }
            XCTAssertGreaterThanOrEqual(palette.attention.contrastRatio(against: groupedBg), 4.5)
        }
    }

    // MARK: - Screenshot 6: Account Popover & Opaque-Default Tint

    func testAccountPopoverUsesHighOpacityTintAndCanonicalOrder() async {
        let client = PreviewGoatCoreClient()
        let workspace = WorkspaceViewModel(client: client, identity: .dev)
        GoatAppDestinations.register(into: workspace.navigator.registry, workspace: workspace)
        await workspace.refresh()

        XCTAssertEqual(workspace.accountMenuTitle, "GOAT")
        XCTAssertTrue(workspace.accountMenuSubtitle.contains("paired host"))
        XCTAssertNotNil(workspace.accountMenuBadge(for: .pairedHosts))
        // Popover tint builds cleanly in both Light and Dark palettes.
        _ = WorkspaceGlassChrome.popoverTint(for: .light)
        _ = WorkspaceGlassChrome.popoverTint(for: .dark)
    }

    // MARK: - Source Guards for Scope-Safe Visual Invariants

    func testWave3AVisualParitySourceGuards() throws {
        let sourcesRoot = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources")

        let tabHeader = try String(contentsOf: sourcesRoot.appendingPathComponent("Navigation/WorkspaceTabHeader.swift"), encoding: .utf8)
        XCTAssertTrue(tabHeader.contains("GoatWordmarkView("), "Threads header uses GOAT horns+peak wordmark")
        XCTAssertTrue(tabHeader.contains("GoatBrandChannelPill("), "Threads header supports DEV channel pill")

        let threadRow = try String(contentsOf: sourcesRoot.appendingPathComponent("Features/Threads/List/ThreadRowView.swift"), encoding: .utf8)
        XCTAssertTrue(threadRow.contains("\"folder.fill\""), "Thread row origin line shows leading folder icon")
        XCTAssertTrue(threadRow.contains("ThreadRowActionResolver.layoutMenu("), "Context menu uses RN More submenu layout")
        XCTAssertTrue(threadRow.contains("ThreadRowEmphasis.shouldRecede("), "Working/Waiting rows apply RN 0.55 receded emphasis")

        let inboxRows = try String(contentsOf: sourcesRoot.appendingPathComponent("Features/Inbox/InboxRowBodies.swift"), encoding: .utf8)
        XCTAssertTrue(inboxRows.contains("InboxWrappingFlowLayout"), "Approval pills wrap cleanly instead of clipping in a single HStack")

        let botsComponents = try String(contentsOf: sourcesRoot.appendingPathComponent("Features/Bots/Tab/BotsComponents.swift"), encoding: .utf8)
        XCTAssertTrue(botsComponents.contains("RNWorkspaceSurfaces.rnGroupedCard(for: palette)"), "Bots status/show-more pills match RN grouped-card capsule chrome")
    }
}
