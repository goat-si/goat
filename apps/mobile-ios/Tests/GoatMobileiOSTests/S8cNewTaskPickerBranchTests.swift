import XCTest
@testable import GoatMobileiOSCore

final class S8cNewTaskPickerBranchTests: XCTestCase {
    func testBadgePriorityAndProjectRoot() {
        let branch = NewTaskBranchRef(name: "main", isRemote: true, current: true, worktreePath: "/other", isDefault: true)
        XCTAssertEqual(newTaskBranchBadge(branch, projectRoot: "/repo"), "current")
        var other = branch
        other.current = false
        XCTAssertEqual(newTaskBranchBadge(other, projectRoot: "/repo"), "worktree")
        XCTAssertEqual(newTaskBranchBadge(other, projectRoot: "/other"), "remote")
        other.isRemote = false
        XCTAssertEqual(newTaskBranchBadge(other, projectRoot: "/other"), "default")
        other.isDefault = false
        XCTAssertNil(newTaskBranchBadge(other, projectRoot: "/other"))
    }
}
