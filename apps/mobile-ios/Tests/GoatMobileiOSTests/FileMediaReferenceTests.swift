import XCTest
@testable import GoatMobileiOSCore

/// O1-6651-03: Copy relative path follows RN `mediaFileReference` (`runtime/mediaReference.ts:33-58`).
final class FileMediaReferenceTests: XCTestCase {
    func testRelativePathOnlyInsideTheWorkspaceRoot() {
        XCTAssertEqual(FileMediaReference.reference(path: "/repo/assets/a.png", workspaceRoot: "/repo").relativePath, "assets/a.png")
        XCTAssertEqual(FileMediaReference.reference(path: "/repo/sub/../a.png", workspaceRoot: "/repo/").relativePath, "a.png")
        XCTAssertNil(FileMediaReference.reference(path: "/other/a.png", workspaceRoot: "/repo").relativePath)
        XCTAssertNil(FileMediaReference.reference(path: "/repo", workspaceRoot: "/repo").relativePath, "the root itself has no relative path")
        XCTAssertNil(FileMediaReference.reference(path: "/repository/a.png", workspaceRoot: "/repo").relativePath)
        XCTAssertNil(FileMediaReference.reference(path: "assets/a.png", workspaceRoot: nil).relativePath, "no workspace root, no relative path")
        XCTAssertNil(FileMediaReference.reference(path: "/repo/a.png", workspaceRoot: nil).relativePath)
    }

    func testWindowsRootsCompareWithoutCase() {
        XCTAssertEqual(
            FileMediaReference.reference(path: #"c:\Repo\Assets\a.png"#, workspaceRoot: #"C:\repo"#).relativePath,
            "Assets/a.png"
        )
        XCTAssertNil(FileMediaReference.reference(path: #"D:\Repo\a.png"#, workspaceRoot: #"C:\Repo"#).relativePath)
        XCTAssertNil(FileMediaReference.reference(path: "/repo/a.png", workspaceRoot: #"C:\repo"#).relativePath)
    }

    func testResolvedPathJoinsWithTheRootsSeparator() {
        XCTAssertEqual(FileMediaReference.resolvedPath("assets/a.png", workspaceRoot: "/repo"), "/repo/assets/a.png")
        XCTAssertEqual(FileMediaReference.resolvedPath("/abs/a.png", workspaceRoot: "/repo"), "/abs/a.png")
        XCTAssertEqual(FileMediaReference.resolvedPath(#"Assets\a.png"#, workspaceRoot: #"C:\Repo"#), #"C:\Repo\Assets\a.png"#)
        XCTAssertEqual(FileMediaReference.resolvedPath("assets/a.png", workspaceRoot: nil), "assets/a.png")
    }

    /// A thread whose workspace root the screen does not know offers no Copy relative path (RN: no workspace, no
    /// `relativePath`).
    @MainActor
    func testMediaActionsOmitCopyRelativePathWithoutAWorkspaceRoot() async throws {
        let rooted = FileScreenViewModel(
            scope: FilesScope(environmentId: "mac", threadId: "t1", cwd: "/repo"),
            client: PreviewGoatCoreClient(), path: "assets/goat-icon.png", line: nil
        )
        await rooted.load()
        XCTAssertEqual(rooted.mediaActions?.source.relativePath, "assets/goat-icon.png")
        let unrooted = FileScreenViewModel(
            scope: FilesScope(environmentId: "mac", threadId: "t1"),
            client: PreviewGoatCoreClient(), path: "assets/goat-icon.png", line: nil
        )
        await unrooted.load()
        let media = try XCTUnwrap(unrooted.mediaActions)
        XCTAssertNil(media.source.relativePath)
        XCTAssertEqual(media.actions.map(\.title), ["Copy full path", "Copy image", "Save or share"])
    }
}

/// O1-6651-02: a previewed image offers its media actions on touch and hold, with RN's hint
/// (`WorkspaceFileImagePreview.tsx:31-40`).
@MainActor
final class FileMediaActionsMenuTests: XCTestCase {
    func testHintOnlyWhileThereAreMediaActions() async throws {
        XCTAssertNil(FileMediaActionsMenu.accessibilityHint(for: nil))
        let image = FileScreenViewModel(
            scope: FilesScope(environmentId: "mac", threadId: "t1", cwd: "/repo"),
            client: PreviewGoatCoreClient(), path: "assets/goat-icon.png", line: nil
        )
        XCTAssertNil(FileMediaActionsMenu.accessibilityHint(for: image.mediaActions), "no hint before the image loads")
        await image.load()
        XCTAssertEqual(FileMediaActionsMenu.accessibilityHint(for: image.mediaActions), "Touch and hold for media actions")
    }
}
