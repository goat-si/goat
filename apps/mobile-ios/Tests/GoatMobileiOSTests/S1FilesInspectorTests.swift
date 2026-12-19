import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// The iPad files inspector column: RN `lib/layout.ts:74-79,377-411` (when and how wide), `ThreadRouteScreen.tsx:
/// 690-727` and `ThreadHeader.tsx:145-152` (the header's Files button), `ThreadFilesRouteScreen.tsx:741-749` (file
/// screens keep the navigator in the column).
@MainActor
final class S1FilesInspectorTests: XCTestCase {
    private let ref = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-ios-scaffold")

    private func padWorkspace(width: CGFloat = 1376) async -> WorkspaceViewModel {
        let navigator = GoatNavigator(
            registry: GoatDestinationRegistry(),
            effects: .none,
            onUnregisteredRoute: { route in XCTFail("Unregistered route \(route.name.rawValue)") }
        )
        let workspace = WorkspaceViewModel(client: TestGoatCoreClient(snapshot: TestGoatCoreClient.sampleSnapshot), identity: .preview, navigator: navigator)
        await workspace.refresh()
        navigator.registry.register(.threadFiles) { _ in Text("Files") }
        navigator.registry.register(.threadFile) { _ in Text("File") }
        navigator.usesColumns = true
        workspace.inspectorViewportWidth = width
        navigator.selectDetail(.thread(.existing(ref)))
        return workspace
    }

    func testTheInspectorNeedsColumnsAndAWindowOfAtLeast820Points() {
        XCTAssertFalse(WorkspaceInspectorLayout.resolve(usesColumns: false, viewportWidth: 1376).supported)
        XCTAssertFalse(WorkspaceInspectorLayout.resolve(usesColumns: true, viewportWidth: 819).supported)
        let wide = WorkspaceInspectorLayout.resolve(usesColumns: true, viewportWidth: 1376)
        XCTAssertTrue(wide.supported)
        XCTAssertEqual(wide.idealWidth, 550, "40% of the window")
        XCTAssertEqual(wide.maxWidth, 825.6, accuracy: 0.01, "60% of the window, or the window less 320")
        let portrait = WorkspaceInspectorLayout.resolve(usesColumns: true, viewportWidth: 820)
        XCTAssertEqual(portrait.idealWidth, 328)
        XCTAssertEqual(portrait.maxWidth, 492, accuracy: 0.01)
        XCTAssertEqual(WorkspaceInspectorLayout.minWidth, 260)
    }

    func testTheThreadHeaderFilesButtonOpensAndClosesTheInspector() async throws {
        let workspace = await padWorkspace()
        XCTAssertFalse(workspace.isFilesInspectorPresented, "Nothing asked for files yet")
        let openFiles = try XCTUnwrap(workspace.threadChromeDestinations(for: ref).openFiles)
        openFiles()
        XCTAssertTrue(workspace.isFilesInspectorPresented)
        XCTAssertEqual(workspace.filesInspector, WorkspaceFilesInspectorContent(context: GoatFilesContext(ref), selectedPath: nil))
        XCTAssertEqual(workspace.navigator.path, [.thread(.existing(ref))], "The column opens beside the thread, no push")

        try XCTUnwrap(workspace.threadChromeDestinations(for: ref).openFiles)()
        XCTAssertFalse(workspace.isFilesInspectorPresented, "Tapping Files again closes it (ThreadHeader.tsx:145-152)")
        openFiles()
        workspace.isFilesInspectorPresented = false
        XCTAssertFalse(workspace.isFilesInspectorPresented, "The pane's Close files closes the column")
    }

    func testWithoutRoomForTheInspectorFilesPushesTheFilesScreen() async throws {
        let workspace = await padWorkspace(width: 700)
        try XCTUnwrap(workspace.threadChromeDestinations(for: ref).openFiles)()
        XCTAssertFalse(workspace.isFilesInspectorPresented)
        XCTAssertEqual(workspace.navigator.path.last, .threadFiles(GoatFilesContext(ref)))
    }

    func testPickingAFileOpensItAndTheColumnMarksIt() async throws {
        let workspace = await padWorkspace()
        try XCTUnwrap(workspace.threadChromeDestinations(for: ref).openFiles)()
        workspace.selectInspectorFile("Sources/App.swift")
        let context = GoatFilesContext(ref)
        XCTAssertEqual(workspace.navigator.path, [.thread(.existing(ref)), .threadFile(context, path: "Sources/App.swift")])
        XCTAssertEqual(workspace.filesInspector, WorkspaceFilesInspectorContent(context: context, selectedPath: "Sources/App.swift"))
        XCTAssertTrue(workspace.isFilesInspectorPresented)

        // RN navigate on the focused ThreadFile updates its params (React Navigation 7): no stack of files.
        workspace.selectInspectorFile("README.md")
        XCTAssertEqual(workspace.navigator.path, [.thread(.existing(ref)), .threadFile(context, path: "README.md")])
    }

    func testAnotherThreadDoesNotShowTheFirstThreadsFiles() async throws {
        let workspace = await padWorkspace()
        try XCTUnwrap(workspace.threadChromeDestinations(for: ref).openFiles)()
        let other = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-other")
        workspace.navigator.selectDetail(.thread(.existing(other)))
        XCTAssertNil(workspace.filesInspector, "RN keys the inspector selection by thread (ThreadRouteScreen.tsx:702-705)")
        XCTAssertFalse(workspace.isFilesInspectorPresented)
    }

    /// RN `minimumSecondaryColumnWidth: 320` (`createWorkspaceStackNavigator.ios.tsx:378`, `lib/layout.ts:305-319`):
    /// the sidebar steps aside while the inspector would leave the page under 320 points. RN's sidebar is its list
    /// column, 32% of the window between 280 and 380 points (`lib/layout.ts:24-25,193-216`), not a measured width.
    func testTheSidebarStepsAsideWhenThePageWouldBeTooNarrow() async throws {
        XCTAssertEqual(WorkspaceInspectorLayout.listPaneWidth(viewportWidth: 820), 280)
        XCTAssertEqual(WorkspaceInspectorLayout.listPaneWidth(viewportWidth: 1032), 330)
        XCTAssertEqual(WorkspaceInspectorLayout.listPaneWidth(viewportWidth: 1100), 352)
        XCTAssertEqual(WorkspaceInspectorLayout.listPaneWidth(viewportWidth: 1376), 380)

        let portrait = await padWorkspace(width: 1032)
        XCTAssertFalse(portrait.inspectorSuppressesSidebar, "No inspector, no change")
        try XCTUnwrap(portrait.threadChromeDestinations(for: ref).openFiles)()
        XCTAssertTrue(portrait.inspectorSuppressesSidebar, "1032 - 330 - 413 leaves 289")
        portrait.isFilesInspectorPresented = false
        XCTAssertFalse(portrait.inspectorSuppressesSidebar, "Closing the inspector brings the sidebar back")

        let between = await padWorkspace(width: 1100)
        try XCTUnwrap(between.threadChromeDestinations(for: ref).openFiles)()
        XCTAssertTrue(between.inspectorSuppressesSidebar, "1100 - 352 - 440 leaves 308")

        let landscape = await padWorkspace(width: 1376)
        try XCTUnwrap(landscape.threadChromeDestinations(for: ref).openFiles)()
        XCTAssertFalse(landscape.inspectorSuppressesSidebar, "1376 - 380 - 550 leaves 446")
    }

    /// The split view writes back the suppressed `.detailOnly`; that must not become the person's choice, or the
    /// sidebar would stay hidden after Close files.
    func testSuppressingTheSidebarKeepsThePersonsChoice() {
        let visible = WorkspaceSidebarChoice.visible
        XCTAssertEqual(WorkspaceSidebarChoice.shown(preferred: visible, suppressed: true), .detailOnly)
        XCTAssertEqual(WorkspaceSidebarChoice.shown(preferred: visible, suppressed: false), visible)
        XCTAssertEqual(WorkspaceSidebarChoice.afterWrite(.detailOnly, preferred: visible, suppressed: true), visible)
        XCTAssertEqual(WorkspaceSidebarChoice.afterWrite(.detailOnly, preferred: visible, suppressed: false), .detailOnly,
                       "The sidebar button still hides it when nothing suppresses it")
    }

    /// RN shows the iPad sidebar beside the page, never over it (`sidebarDisplayMode` gives `oneBesideSecondary`
    /// unless the device is a portrait dual screen, `createWorkspaceStackNavigator.ios.tsx:342-354,733-736`), so the
    /// first tap on the page reaches the page. While the files column needs the room, a split view that shows the
    /// sidebar anyway (it did when the column opened over a hidden sidebar, keeper walk of #6685 at 834 pt) is told again.
    func testTheSidebarShowsBesideThePageAndStaysAsideWhileTheColumnNeedsTheRoom() {
        XCTAssertEqual(WorkspaceSidebarChoice.visible, .doubleColumn, "Beside the page, never an overlay")
        XCTAssertEqual(WorkspaceSidebarChoice.afterWrite(.all, preferred: .detailOnly, suppressed: false), .doubleColumn,
                       "A sidebar the person shows comes back beside the page")
        XCTAssertTrue(WorkspaceSidebarChoice.needsReassert(written: .doubleColumn, suppressed: true))
        XCTAssertTrue(WorkspaceSidebarChoice.needsReassert(written: .all, suppressed: true))
        XCTAssertFalse(WorkspaceSidebarChoice.needsReassert(written: .detailOnly, suppressed: true))
        XCTAssertFalse(WorkspaceSidebarChoice.needsReassert(written: .doubleColumn, suppressed: false))
    }

    /// RN's Files column header: "Files" with the project as its subtitle; a thread's column names the thread's project,
    /// else "Files" (`thread-file-navigator-pane.tsx:205-206`, `ThreadRouteScreen.tsx:746`).
    func testTheFilesColumnNamesTheProjectUnderItsTitle() async throws {
        let workspace = await padWorkspace()
        XCTAssertEqual(workspace.filesInspectorSubtitle(for: GoatFilesContext(ref)), "goat", "The thread's project")
        let project = GoatFilesContext(environmentId: "mac-studio", projectId: "proj-pen", cwd: "/srv/pen", projectName: "pen")
        XCTAssertEqual(workspace.filesInspectorSubtitle(for: project), "pen", "A project's files name the project")
        let unknown = GoatFilesContext(GoatThreadRef(environmentId: "mac-studio", threadId: "thr-unknown"))
        XCTAssertEqual(workspace.filesInspectorSubtitle(for: unknown), "Files", "RN falls back to Files")
    }

    /// P15B-02: a project's files without a name or a thread take the project's title from the workspace (RN
    /// `matchedProject?.title`, `ThreadFilesRouteScreen.tsx:299-322`).
    func testAProjectsFilesWithoutANameTakeTheProjectsTitle() async {
        let inProject = ThreadSummary(
            id: "thr-pen", title: "Pen work", projectName: "pen-node", machineName: "mac-studio", previewText: "",
            runState: .idle, unreadCount: 0, isPinned: false, isArchived: false, isOwnedAgent: true,
            machineID: "mac-studio", status: .ready, projectID: "proj-pen", projectTitle: "Pen Node",
            projectWorkspaceRoot: "/srv/pen", updatedAt: nil, providerID: nil
        )
        let snapshot = TestGoatCoreClient.sampleSnapshot.replacingThreads(TestGoatCoreClient.sampleSnapshot.threads + [inProject])
        let workspace = WorkspaceViewModel(client: TestGoatCoreClient(snapshot: snapshot), identity: .preview)
        await workspace.refresh()
        let projectOnly = GoatFilesContext(environmentId: "mac-studio", projectId: "proj-pen")
        XCTAssertEqual(workspace.filesInspectorSubtitle(for: projectOnly), "Pen Node")
        let elsewhere = GoatFilesContext(environmentId: "macbookpro2", projectId: "proj-pen")
        XCTAssertEqual(workspace.filesInspectorSubtitle(for: elsewhere), "Files", "a project id names a project on its machine only")
    }

    /// RN at 834 pt portrait (iPad Pro 11-inch): list column 280 (32% clamped to 280), column 334 (40%), page
    /// 834 - 280 - 334 = 220 < 320, so the sidebar steps aside (`lib/layout.ts:193-216,305-319,377-411`).
    func testAt834PointsTheColumnSendsTheSidebarAside() async throws {
        let workspace = await padWorkspace(width: 834)
        XCTAssertEqual(WorkspaceInspectorLayout.listPaneWidth(viewportWidth: 834), 280)
        XCTAssertEqual(workspace.inspectorLayout.idealWidth, 334)
        try XCTUnwrap(workspace.threadChromeDestinations(for: ref).openFiles)()
        XCTAssertTrue(workspace.inspectorSuppressesSidebar)
        XCTAssertEqual(WorkspaceSidebarChoice.shown(preferred: WorkspaceSidebarChoice.visible, suppressed: true), .detailOnly)
    }

    /// P14B-04: RN subtracts the horizontal safe area and uses the inspector column's own width, which the person can
    /// drag, in place of its starting width (`lib/layout.ts:306-320`, `nativeInspectorWidth`).
    func testTheSidebarRuleCountsTheSafeAreaAndTheColumnsOwnWidth() async throws {
        let landscape = await padWorkspace(width: 1376)
        try XCTUnwrap(landscape.threadChromeDestinations(for: ref).openFiles)()
        XCTAssertFalse(landscape.inspectorSuppressesSidebar, "1376 - 380 - 550 leaves 446")
        landscape.inspectorColumnWidth = 700
        XCTAssertTrue(landscape.inspectorSuppressesSidebar, "a column dragged to 700 leaves 296")
        landscape.inspectorColumnWidth = 650
        XCTAssertFalse(landscape.inspectorSuppressesSidebar, "650 leaves 346")
        landscape.inspectorHorizontalSafeArea = 40
        XCTAssertTrue(landscape.inspectorSuppressesSidebar, "40 points of safe area leave 306")

        let between = await padWorkspace(width: 1100)
        try XCTUnwrap(between.threadChromeDestinations(for: ref).openFiles)()
        XCTAssertTrue(between.inspectorSuppressesSidebar, "1100 - 352 - 440 leaves 308")
        between.inspectorColumnWidth = 400
        XCTAssertFalse(between.inspectorSuppressesSidebar, "a column narrowed to 400 leaves 348: the sidebar comes back")
    }

    /// RN `togglePrimarySidebar` (`AdaptiveWorkspaceLayout.tsx:401-411`): while the inspector suppresses the
    /// sidebar, Toggle sidebar closes the inspector and shows the sidebar.
    func testToggleSidebarWhileTheInspectorSuppressesItClosesTheInspectorAndShowsTheSidebar() async throws {
        let workspace = await padWorkspace(width: 1032)
        try XCTUnwrap(workspace.threadChromeDestinations(for: ref).openFiles)()
        XCTAssertTrue(workspace.inspectorSuppressesSidebar)

        for preferred in [WorkspaceSidebarChoice.visible, .detailOnly] {
            workspace.isFilesInspectorPresented = true
            let next = workspace.toggledPadSidebar(from: preferred)
            XCTAssertFalse(workspace.isFilesInspectorPresented, "The inspector closes")
            XCTAssertEqual(WorkspaceSidebarChoice.shown(preferred: next, suppressed: workspace.inspectorSuppressesSidebar),
                           WorkspaceSidebarChoice.visible, "The sidebar shows")
        }

        XCTAssertEqual(workspace.toggledPadSidebar(from: WorkspaceSidebarChoice.visible), .detailOnly,
                       "Nothing suppresses it: the button hides it")
        XCTAssertEqual(workspace.toggledPadSidebar(from: .detailOnly), WorkspaceSidebarChoice.visible)
    }

    /// RN `ProjectFiles` is `ThreadFilesTreeScreen` without a thread, so it draws its own browser and no column
    /// (`ThreadFilesRouteScreen.tsx:366`). A file it opens is RN `NewTaskFile`, the file screen, which keeps the
    /// project's navigator in the column (`Stack.tsx:874-877`, `ThreadFilesRouteScreen.tsx:530-532,722-749`).
    func testProjectFilesHasNoColumnButAProjectFileKeepsTheNavigatorBesideIt() async throws {
        let workspace = await padWorkspace()
        workspace.navigator.registry.register(.projectFiles) { _ in Text("Project files") }
        let route = GoatRoute.projectFiles(environmentId: "mac-studio", projectId: "proj-goat", cwd: "/srv/goat", projectName: "goat")
        workspace.navigator.selectDetail(route)
        XCTAssertNil(workspace.filesInspector, "The project tree is the page itself")

        // FilesBrowserView opens a project's file as ThreadFile with the project's context.
        let context = GoatFilesContext(environmentId: "mac-studio", projectId: "proj-goat", cwd: "/srv/goat", projectName: "goat")
        workspace.navigator.navigate(.threadFile(context, path: "README.md"))
        XCTAssertEqual(workspace.filesInspector, WorkspaceFilesInspectorContent(context: context, selectedPath: "README.md"))
        XCTAssertTrue(workspace.isFilesInspectorPresented)

        workspace.selectInspectorFile("Package.swift")
        XCTAssertEqual(workspace.navigator.path, [route, .threadFile(context, path: "Package.swift")],
                       "A file picked in the column replaces the focused file")
    }

    /// RN `ThreadFilesTreeScreen` with the column and a thread draws the thread with the tree in the column
    /// (`ThreadFilesRouteScreen.tsx:366,455-476`), and a file picked there replaces the Files page (`:421-423`).
    func testThreadFilesWithTheColumnShowsTheThreadAndAPickedFileReplacesIt() async throws {
        let workspace = await padWorkspace()
        let context = GoatFilesContext(ref)
        workspace.navigator.navigate(.threadFiles(context))
        XCTAssertEqual(workspace.threadFilesPageThread(context), ref, "The page is the thread")
        XCTAssertEqual(workspace.filesInspector, WorkspaceFilesInspectorContent(context: context, selectedPath: nil))

        workspace.selectInspectorFile("README.md")
        XCTAssertEqual(workspace.navigator.path, [.thread(.existing(ref)), .threadFile(context, path: "README.md")],
                       "The file replaces the Files page")

        let narrow = await padWorkspace(width: 700)
        XCTAssertNil(narrow.threadFilesPageThread(context), "Without the column the page is the Files browser")
        let project = GoatFilesContext(environmentId: "mac-studio", projectId: "proj-goat", cwd: "/srv/goat")
        XCTAssertNil(workspace.threadFilesPageThread(project), "Without a thread the page is the Files browser")
    }

    /// RN `FileHeader` with the files inspector (`ThreadFilesHeaders.tsx:96-118`): `sidebar.right` shows or hides
    /// the navigator, and Return to chat brings back the file's thread, or the empty detail without one
    /// (`ThreadFilesRouteScreen.tsx:867-878`).
    func testAFileInSplitViewOffersReturnToChatAndTheNavigatorToggle() async throws {
        let workspace = await padWorkspace()
        let context = GoatFilesContext(ref)
        try XCTUnwrap(workspace.threadChromeDestinations(for: ref).openFiles)()
        workspace.selectInspectorFile("README.md")
        let controls = try XCTUnwrap(workspace.fileInspectorControls(for: context))
        XCTAssertTrue(controls.isNavigatorVisible)

        controls.toggleNavigator()
        XCTAssertFalse(workspace.isFilesInspectorPresented, "Hide file navigator closes the column")
        XCTAssertEqual(workspace.fileInspectorControls(for: context)?.isNavigatorVisible, false)
        controls.toggleNavigator()
        XCTAssertTrue(workspace.isFilesInspectorPresented, "Show file navigator opens it again")

        controls.returnToThread()
        XCTAssertEqual(workspace.navigator.path, [.thread(.existing(ref))], "Return to chat shows the thread")

        let project = GoatFilesContext(environmentId: "mac-studio", projectId: "proj-goat", cwd: "/srv/goat")
        workspace.navigator.navigate(.threadFile(project, path: "README.md"))
        try XCTUnwrap(workspace.fileInspectorControls(for: project)).returnToThread()
        XCTAssertEqual(workspace.navigator.path, [], "Without a thread RN returns to the empty detail")

        let narrow = await padWorkspace(width: 700)
        XCTAssertNil(narrow.fileInspectorControls(for: context), "Without the column the file keeps its usual chrome")
    }

    /// RN `NewTaskFile` is the file screen, so a draft's file keeps the project's navigator in the column
    /// (`Stack.tsx:874-878`, `ThreadFilesRouteScreen.tsx:530-532,722-749`), and a file picked there is pushed as
    /// another `NewTaskFile` (`ThreadFilesRouteScreen.tsx:703-712`).
    func testADraftsFileKeepsTheProjectNavigatorBesideIt() async throws {
        let workspace = await padWorkspace()
        workspace.navigator.registry.register(.newTaskFile) { _ in Text("Draft file") }
        let draftFiles = GoatFilesContext(environmentId: "mac-studio", projectId: "proj-goat", cwd: "/srv/goat", projectName: "goat")
        workspace.draftFilesContext = { draftFiles }
        workspace.navigator.navigate(.newTaskFile(path: "README.md"))
        XCTAssertEqual(workspace.filesInspector, WorkspaceFilesInspectorContent(context: draftFiles, selectedPath: "README.md"))
        XCTAssertTrue(workspace.isFilesInspectorPresented)

        let depth = workspace.navigator.path.count
        workspace.selectInspectorFile("Package.swift")
        XCTAssertEqual(workspace.navigator.path.last, .newTaskFile(path: "Package.swift"))
        XCTAssertEqual(workspace.navigator.path.count, depth + 1, "RN pushes the draft's next file")

        workspace.draftFilesContext = { nil }
        XCTAssertNil(workspace.filesInspector, "No column while the draft has no project files")
    }
}
