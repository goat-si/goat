import XCTest
@testable import GoatMobileiOSCore

/// Folder browser rules (RN AddProjectScreen.tsx:546-680 FolderBrowser, use-browse-path-input.ts,
/// use-browse-new-folder.tsx, components/NewFolderSheet.tsx, lib/newFolder.ts, client-runtime state/filesystem.ts:53-70,
/// goat2-client shared/projectPaths.ts and filesystemBrowse.ts, operations/projects.ts:216-339).
final class Wave12CFolderBrowserRulesTests: XCTestCase {
    func testBrowsePathSplitsDirectoryAndFilter() {
        let typed = projectFolderBrowsePath("/Users/jun/sr", isWindows: false)
        XCTAssertTrue(typed.isBrowsing)
        XCTAssertEqual(typed.directoryPath, "/Users/jun/")
        XCTAssertEqual(typed.filterQuery, "sr")
        XCTAssertEqual(typed.parentPath, "/Users/")
        XCTAssertTrue(typed.canBrowseUp)

        let folder = projectFolderBrowsePath("~/src/", isWindows: false)
        XCTAssertEqual(folder.directoryPath, "~/src/")
        XCTAssertEqual(folder.filterQuery, "")
        XCTAssertEqual(folder.parentPath, "~/")

        let root = projectFolderBrowsePath("/", isWindows: false)
        XCTAssertEqual(root.directoryPath, "/")
        XCTAssertNil(root.parentPath)
        XCTAssertFalse(root.canBrowseUp)

        XCTAssertFalse(projectFolderBrowsePath("src", isWindows: false).isBrowsing)
        XCTAssertFalse(projectFolderBrowsePath("~", isWindows: false).isBrowsing)
        XCTAssertFalse(projectFolderBrowsePath(#"C:\src"#, isWindows: false).isBrowsing)
        let drive = projectFolderBrowsePath("D:", isWindows: true)
        XCTAssertEqual(drive.directoryPath, #"D:\"#)
        XCTAssertEqual(drive.filterQuery, "")
        let windows = projectFolderBrowsePath(#"C:\Users\jun\pro"#, isWindows: true)
        XCTAssertEqual(windows.directoryPath, #"C:\Users\jun\"#)
        XCTAssertEqual(windows.filterQuery, "pro")
        XCTAssertEqual(windows.parentPath, #"C:\Users\"#)
    }

    func testFilterHidesDotFoldersAndRanksPrefixBeforeContains() {
        let entries = ["notes", ".git", "app-src", "src", "resources", "Source"].map {
            ProjectFolderBrowseEntry(name: $0, fullPath: "/r/" + $0)
        }
        XCTAssertEqual(filterProjectFolderEntries(entries, query: "").map(\.name), ["notes", "app-src", "src", "resources", "Source"])
        XCTAssertEqual(filterProjectFolderEntries(entries, query: "src").map(\.name), ["src", "app-src", "Source", "resources"])
        XCTAssertEqual(filterProjectFolderEntries(entries, query: ".g").map(\.name), [".git"])
        XCTAssertEqual(filterProjectFolderEntries(entries, query: "zzz").map(\.name), [])
    }

    func testFilterMatchesDecomposedNames() {
        let decomposed = "cafe\u{0301}"
        let entries = [ProjectFolderBrowseEntry(name: decomposed, fullPath: "/r/" + decomposed)]
        XCTAssertEqual(filterProjectFolderEntries(entries, query: "caf\u{00E9}").count, 1)
    }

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

