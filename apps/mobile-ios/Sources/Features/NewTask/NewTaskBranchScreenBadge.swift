import Foundation

/// Matches the badge order used by the React Native branch picker.
public func newTaskBranchBadge(_ branch: NewTaskBranchRef, projectRoot: String?) -> String? {
    if branch.current { return "current" }
    if let path = branch.worktreePath, path != projectRoot { return "worktree" }
    if branch.isRemote { return "remote" }
    if branch.isDefault { return "default" }
    return nil
}
