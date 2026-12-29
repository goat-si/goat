import XCTest
@testable import GoatMobileiOSCore

/// Folder browser rules (RN AddProjectScreen.tsx:546-680 FolderBrowser, use-browse-path-input.ts,
/// use-browse-new-folder.tsx, components/NewFolderSheet.tsx, lib/newFolder.ts, client-runtime state/filesystem.ts:53-70,
/// goat2-client shared/projectPaths.ts and filesystemBrowse.ts, operations/projects.ts:216-339).
final class Wave12CFolderBrowserRulesTests: XCTestCase {

    func testPathSegmentsAndCloneDestinations() {
        XCTAssertEqual(appendFolderBrowsePathSegment("/Users/jun/", "src"), "/Users/jun/src/")
        XCTAssertEqual(appendFolderBrowsePathSegment("/Users/jun/sr", "src"), "/Users/jun/src/")
        XCTAssertEqual(appendFolderBrowsePathSegment(#"C:\Users\"#, "jun"), #"C:\Users\jun\"#)
        XCTAssertEqual(projectCloneDestinationPath("/src", "goat"), "/src/goat")
        XCTAssertEqual(projectCloneDestinationPath("/src/", ""), "/src/")
        XCTAssertEqual(projectCloneDestinationPath(#"C:\src\"#, "a/b"), #"C:\src\a\b"#)
        XCTAssertEqual(
            projectCloneDestinationBrowsePath(browseDirectoryPath: "/src/", selectedDirectoryName: "goat", cloneDirectoryName: "goat", caseSensitive: true),
            "/src/goat/"
        )
        XCTAssertEqual(
            projectCloneDestinationBrowsePath(browseDirectoryPath: "/src/", selectedDirectoryName: "work", cloneDirectoryName: "goat", caseSensitive: true),
            "/src/work/goat"
        )
        XCTAssertEqual(
            projectCloneDestinationBrowsePath(browseDirectoryPath: #"C:\src\"#, selectedDirectoryName: "GOAT", cloneDirectoryName: "goat", caseSensitive: false),
            #"C:\src\GOAT\"#
        )
        XCTAssertEqual(projectAddInitialQuery(nil), "~/")
        XCTAssertEqual(projectAddInitialQuery("Desktop/dev"), "~/Desktop/dev/")
        XCTAssertEqual(projectAddInitialQuery("/srv/code"), "/srv/code/")
    }

    func testCloneDirectoryName() {
        XCTAssertEqual(projectCloneDirectoryName("https://github.com/acme/goat.git"), "goat")
        XCTAssertEqual(projectCloneDirectoryName("git@github.com:acme/goat.git"), "goat")
        XCTAssertEqual(projectCloneDirectoryName("https://github.com/acme/goat?tab=readme"), "goat")
        XCTAssertEqual(projectCloneDirectoryName("https://github.com/"), "")
        XCTAssertEqual(projectCloneDirectoryName("ssh://host:2222"), "")
    }

    func testMissingCloneParentAndNewFolderRules() {
        let missing = ProjectFolderBrowseFailure(failure: "read_directory_failed", pathMissing: true, message: "ENOENT")
        XCTAssertTrue(isMissingCloneParentBrowseFailure(cloning: true, failure: missing))
        XCTAssertFalse(isMissingCloneParentBrowseFailure(cloning: false, failure: missing))
        XCTAssertFalse(isMissingCloneParentBrowseFailure(cloning: true, failure: ProjectFolderBrowseFailure(failure: "read_directory_failed", pathMissing: false, message: "x")))
        let invalid = "Use a plain folder name: no \u{201C}..\u{201D}, control characters or reserved names."
        XCTAssertEqual(projectNewFolderNameProblem("a/b"), invalid)
        XCTAssertEqual(projectNewFolderNameProblem(".."), invalid)
        XCTAssertEqual(projectNewFolderNameProblem("."), invalid)
        XCTAssertNil(projectNewFolderNameProblem("new-app"))
        XCTAssertNil(projectNewFolderNameProblem("  "))
        XCTAssertEqual(projectNewFolderInitialName(typed: "new-app", existingNames: ["src"], caseInsensitive: false), "new-app")
        XCTAssertEqual(projectNewFolderInitialName(typed: "src", existingNames: ["src"], caseInsensitive: false), "")
        XCTAssertEqual(projectNewFolderInitialName(typed: "SRC", existingNames: ["src"], caseInsensitive: true), "")
        XCTAssertEqual(projectNewFolderErrorMessage(ProjectFolderHostRefusal(reason: "already_exists")), "A file or folder with this name already exists.")
        XCTAssertEqual(projectNewFolderErrorMessage(ProjectFolderHostRefusal(reason: "weird", message: " Disk full ")), "Disk full")
        XCTAssertEqual(projectNewFolderErrorMessage(ProjectFolderBrowseFailure(failure: "x", pathMissing: false, message: "y")), "The folder could not be created.")
    }
}
