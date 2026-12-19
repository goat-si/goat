import XCTest
@testable import GoatMobileiOSCore

/// The iPad file navigator pane (RN `thread-file-navigator-pane.tsx`).
@MainActor
final class ThreadFileNavigatorPaneTests: XCTestCase {
    private let thread = GoatFilesContext(environmentId: "mac", threadId: "t1", projectName: "goat")

    /// RN :51-60: the pane stays mounted across thread switches; a query only filters the workspace it was typed in.
    func testSearchBelongsToTheWorkspaceItWasTypedIn() {
        let pane = ThreadFileNavigatorModel(context: thread, client: PreviewGoatCoreClient())
        pane.browser.searchQuery = "readme"
        pane.show(context: thread, rootDirectoryPath: nil)
        XCTAssertEqual(pane.browser.searchQuery, "readme")
        pane.show(context: GoatFilesContext(environmentId: "mac", threadId: "t2"), rootDirectoryPath: nil)
        XCTAssertEqual(pane.browser.searchQuery, "")
    }

    /// RN :97-103: the open file marks the tree, except right after New folder selected the folder it made.
    func testOpenFileMarksTheTreeUnlessAFolderWasJustMade() async {
        let pane = ThreadFileNavigatorModel(context: thread, client: PreviewGoatCoreClient())
        await pane.browser.load()
        XCTAssertEqual(pane.highlightedPath(openFile: "README.md"), "README.md")
        pane.openFile("apps/mobile-ios/Package.swift")
        XCTAssertEqual(pane.highlightedPath(openFile: "apps/mobile-ios/Package.swift"), "apps/mobile-ios/Package.swift")
        // A cancelled New folder sheet leaves the selection alone, even after a folder was expanded.
        if let apps = pane.browser.scopedEntries.first(where: { $0.path == "crates" }) { await pane.browser.toggleDirectory(apps) }
        pane.folderCreated()
        XCTAssertEqual(pane.highlightedPath(openFile: "apps/mobile-ios/Package.swift"), "apps/mobile-ios/Package.swift")
        let created = await pane.browser.createFolder("apps/new-folder")
        XCTAssertTrue(created)
        pane.folderCreated()
        XCTAssertEqual(pane.highlightedPath(openFile: "apps/mobile-ios/Package.swift"), "apps/new-folder")
    }

    /// RN :104-111: New folder works on the thread's workspace tree; a folder opened on its own has none.
    func testNewFolderOnlyOnTheWorkspaceTree() async {
        let workspace = ThreadFileNavigatorModel(context: thread, client: PreviewGoatCoreClient())
        await workspace.browser.loadWriteCapability()
        XCTAssertTrue(workspace.canCreateFolder)
        let folder = ThreadFileNavigatorModel(context: thread, rootDirectoryPath: "apps", client: PreviewGoatCoreClient())
        await folder.browser.loadWriteCapability()
        XCTAssertFalse(folder.canCreateFolder)
    }
}
