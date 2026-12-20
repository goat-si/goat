import XCTest
@testable import GoatMobileiOSCore

final class S8cNewTaskBranchRulesTests: XCTestCase {
    func testCheckoutOnlyForUnattachedNonCurrentLocalBranch() {
        XCTAssertTrue(shouldCheckoutNewTaskBranch(branchIsCurrent: false, branchWorktreePath: nil, workspaceMode: .local))
        XCTAssertFalse(shouldCheckoutNewTaskBranch(branchIsCurrent: true, branchWorktreePath: nil, workspaceMode: .local))
        XCTAssertFalse(shouldCheckoutNewTaskBranch(branchIsCurrent: false, branchWorktreePath: "/other", workspaceMode: .local))
        XCTAssertFalse(shouldCheckoutNewTaskBranch(branchIsCurrent: false, branchWorktreePath: nil, workspaceMode: .worktree))
    }

    func testRemoteNameUsesAuthoritativePrefixThenSharedFallback() {
        XCTAssertEqual(newTaskLocalBranchName(name: "team/origin/topic/a", isRemote: true, remoteName: "team/origin"), "topic/a")
        XCTAssertEqual(newTaskLocalBranchName(name: "origin/topic/a", isRemote: true, remoteName: nil), "topic/a")
        XCTAssertEqual(newTaskLocalBranchName(name: "origin/", isRemote: true, remoteName: nil), "origin/")
        XCTAssertEqual(newTaskLocalBranchName(name: "feature/a", isRemote: false, remoteName: nil), "feature/a")
    }
}
