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

    /// RN `minimumSecondaryColumnWidth: 320` (`createWorkspaceStackNavigator.ios.tsx:378`, `lib/layout.ts:308-320`):
    /// the sidebar steps aside while the inspector would leave the page under 320 points.
    func testTheSidebarStepsAsideWhenThePageWouldBeTooNarrow() async throws {
        let portrait = await padWorkspace(width: 1032)
        portrait.padSidebarWidth = 320
        XCTAssertFalse(portrait.inspectorSuppressesSidebar, "No inspector, no change")
        try XCTUnwrap(portrait.threadChromeDestinations(for: ref).openFiles)()
        XCTAssertTrue(portrait.inspectorSuppressesSidebar, "1032 - 320 - 413 leaves 299")
        portrait.isFilesInspectorPresented = false
        XCTAssertFalse(portrait.inspectorSuppressesSidebar, "Closing the inspector brings the sidebar back")

        let landscape = await padWorkspace(width: 1376)
        landscape.padSidebarWidth = 320
        try XCTUnwrap(landscape.threadChromeDestinations(for: ref).openFiles)()
        XCTAssertFalse(landscape.inspectorSuppressesSidebar, "1376 - 320 - 550 leaves 506")
    }

    /// The split view writes back the suppressed `.detailOnly`; that must not become the person's choice, or the
    /// sidebar would stay hidden after Close files.
    func testSuppressingTheSidebarKeepsThePersonsChoice() {
        XCTAssertEqual(WorkspaceSidebarChoice.shown(preferred: .all, suppressed: true), .detailOnly)
        XCTAssertEqual(WorkspaceSidebarChoice.shown(preferred: .all, suppressed: false), .all)
        XCTAssertEqual(WorkspaceSidebarChoice.afterWrite(.detailOnly, preferred: .all, suppressed: true), .all)
        XCTAssertEqual(WorkspaceSidebarChoice.afterWrite(.detailOnly, preferred: .all, suppressed: false), .detailOnly,
                       "The sidebar button still hides it when nothing suppresses it")
    }
}
