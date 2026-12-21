import XCTest
@testable import GoatMobileiOSCore

/// L8-02: the row and the project filter show RN's project folder label and never a project id
/// (`thread-list-v2-row-meta.tsx:113-126`, `folderPlacement.ts:55-71`).
@MainActor
final class ThreadsProjectLabelTests: XCTestCase {
    private let uuid = "0b9a3f1e-7c2d-4e8a-9f10-2b3c4d5e6f70"

    private func thread(_ id: String, projectID: String = "", projectName: String = "", title: String? = nil,
                        root: String? = nil) -> ThreadSummary {
        ThreadSummary(id: id, title: "T \(id)", projectName: projectName, machineName: "mac-studio", previewText: "",
                      runState: .idle, unreadCount: 0, isPinned: false,
                      machineID: "mac-studio", projectID: projectID, projectTitle: title, projectWorkspaceRoot: root)
    }

    func testFolderLabelFollowsRN() {
        let label = ThreadProjectLabel.folderLabel
        XCTAssertEqual(label("/Users/j/dev/goat", nil), "goat")
        XCTAssertEqual(label("/Users/j/dev/goat/", nil), "goat")
        XCTAssertEqual(label("C:\\code\\goat", nil), "goat")
        XCTAssertEqual(label("/Users/j/dev/goat", "GOAT app"), "GOAT app", "a renamed project shows its title")
        XCTAssertEqual(label("/Users/j/dev/goat", "goat"), "goat")
        XCTAssertNil(label("/Users/j/\(uuid)", nil), "a UUID folder is never shown")
        XCTAssertNil(label(nil, uuid), "a UUID title is never shown")
        XCTAssertEqual(label("/Users/j/dev/goat", uuid), "goat")
        XCTAssertNil(label("C:", nil))
        XCTAssertNil(label(nil, nil))
        XCTAssertEqual(label("/Users/j/.goat2/worktrees/goat/lane-0123456789abcdef", nil), "goat",
                       "a managed checkout shows its repository")
        XCTAssertEqual(label("/srv/worktrees/goat/\(uuid)", nil), "goat")
        XCTAssertEqual(label("/srv/worktrees/goat/feature", nil), "feature", "an ordinary worktrees folder is kept")
    }

    func testFolderLabelStripsManagedBareRepoCacheSuffix() {
        let label = ThreadProjectLabel.folderLabel
        XCTAssertEqual(label("/home/ubuntu/.goat2/repos/github.com/goat-si/goat--daba010135ed.git", nil), "goat")
        XCTAssertEqual(label("/home/ubuntu/.goat2/repos/github.com/goat-si/goat--daba010135ed.git", "goat--daba010135ed.git"), "goat")
        XCTAssertEqual(label("/home/ubuntu/.goat2/worktrees/goat--daba010135ed.git/lane-135dd0628862eb6b", nil), "goat")
        XCTAssertEqual(label("/home/ubuntu/.goat2/worktrees/goat--daba010135ed/fix-bare-repo-bootstrap-135dd0628862eb6b", nil), "goat")
        XCTAssertEqual(label("/home/ubuntu/.goat2/worktrees/my--repo--0123456789ab.git/lane-135dd0628862eb6b", nil), "my--repo")
        XCTAssertEqual(label(nil, "goat--daba010135ed.git"), "goat")
        XCTAssertEqual(label("/home/ubuntu/.goat2/repos/github.com/goat-si/goat--daba010135ed.git", "Custom GOAT"), "Custom GOAT")
        // Non-matching normal folder names must never be altered.
        XCTAssertEqual(label("/Users/j/dev/my--project", nil), "my--project")
        XCTAssertEqual(label("/Users/j/dev/foo--1234567890a.git", nil), "foo--1234567890a.git")
        XCTAssertEqual(label("/Users/j/dev/foo--1234567890abc.git", nil), "foo--1234567890abc.git")
        XCTAssertEqual(label("/Users/j/dev/foo-daba010135ed.git", nil), "foo-daba010135ed.git")
        XCTAssertEqual(label("/Users/j/dev/--daba010135ed.git", nil), "--daba010135ed.git")
        XCTAssertEqual(managedWorktreeSourceFolder("/home/ubuntu/.goat2/worktrees/goat--daba010135ed.git/lane-135dd0628862eb6b"), "goat")
        XCTAssertEqual(managedWorktreeSourceFolder("/home/ubuntu/.goat2/worktrees/goat--daba010135ed/lane-135dd0628862eb6b"), "goat")
    }

    func testTheRowNeverPrintsAProjectID() {
        let live = thread("live", projectID: uuid, projectName: uuid)
        XCTAssertNil(live.projectLabel)
        XCTAssertFalse(ThreadRowOrigin.text(for: live, remoteMachineName: nil).contains(uuid))
        XCTAssertEqual(ThreadRowOrigin.text(for: live, remoteMachineName: nil), "mac-studio")
        let joined = thread("joined", projectID: uuid, projectName: uuid, title: "GOAT", root: "/Users/j/dev/goat")
        XCTAssertEqual(ThreadRowOrigin.text(for: joined, remoteMachineName: nil), "goat · mac-studio",
                       "RN prints the folder before the title (thread-list-v2-row-meta.tsx:119)")
    }

    func testTheProjectFilterKeysOnTheIDAndShowsTheLabel() {
        let vm = ThreadListFixtures.viewModel()
        let threads = [
            thread("a", projectID: "p-goat", projectName: "p-goat", root: "/Users/j/dev/goat"),
            thread("b", projectID: "p-goat", projectName: "p-goat", root: "/Users/j/dev/goat"),
            thread("c", projectID: uuid, projectName: uuid),
            thread("d", projectName: "pen-node"),
        ]
        let options = vm.projectOptions(from: threads)
        XCTAssertEqual(options.map(\.key), ["mac-studio:p-goat", "pen-node"])
        XCTAssertEqual(options.map(\.label), ["goat", "pen-node"])
        vm.selectProject("mac-studio:p-goat")
        XCTAssertEqual(vm.selectedProjectLabel(in: options), "goat")
        let layout = vm.layout(threads: threads, selectedThreadID: nil)
        XCTAssertEqual(Set(layout.rows.map(\.thread.id)), ["a", "b"])
    }
}
