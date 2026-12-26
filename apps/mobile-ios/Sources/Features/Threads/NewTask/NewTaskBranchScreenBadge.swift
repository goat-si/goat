import Foundation

/// Matches the badge order used by the React Native branch picker.
public func newTaskBranchBadge(_ branch: NewTaskBranchRef, projectRoot: String?) -> String? {
    if branch.current { return GoatL10n.sourceTextInContext("branch", "current") }
    if let path = branch.worktreePath, path != projectRoot { return GoatL10n.sourceTextInContext("branch", "worktree") }
    if branch.isRemote { return GoatL10n.sourceTextInContext("branch", "remote") }
    if branch.isDefault { return GoatL10n.sourceTextInContext("branch", "default") }
    return nil
}
