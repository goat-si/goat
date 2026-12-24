import Foundation

public enum NewTaskWorkspaceMode: String, Codable, Sendable, Equatable {
    case local
    case worktree
}

/// Mirrors RN's decision before attempting a source-control write.
public func shouldCheckoutNewTaskBranch(
    branchIsCurrent: Bool,
    branchWorktreePath: String?,
    workspaceMode: NewTaskWorkspaceMode
) -> Bool {
    workspaceMode == .local && !branchIsCurrent && (branchWorktreePath?.isEmpty ?? true)
}

/// Uses the remote's authoritative name, falling back to the shared Git rule.
public func newTaskLocalBranchName(name: String, isRemote: Bool, remoteName: String?) -> String {
    guard isRemote else { return name }
    if let remoteName, !remoteName.isEmpty {
        let prefix = remoteName + "/"
        if name.hasPrefix(prefix) { return String(name.dropFirst(prefix.count)) }
    }
    guard let separator = name.firstIndex(of: "/"), separator != name.startIndex else { return name }
    let suffix = name.index(after: separator)
    return suffix == name.endIndex ? name : String(name[suffix...])
}

public enum NewTaskCheckoutError: LocalizedError {
    case projectUnavailable, rootUnknown, repositorySubdirectory

    public var errorDescription: String? {
        switch self {
        case .projectUnavailable: return GoatL10n.sourceText("The selected project is unavailable. Reconnect and try again.")
        case .rootUnknown: return GoatL10n.sourceText("The server did not report whether this project is at the repository root, so this worktree cannot be reused safely. Update the server or choose another branch.")
        case .repositorySubdirectory: return GoatL10n.sourceText("This project is a repository subdirectory. Choose another branch or add the repository root as a project to reuse this worktree.")
        }
    }
}

public func checkoutNewTaskBranch(
    branch: NewTaskBranchRef, project: NewTaskProjectOption?, workspaceMode: NewTaskWorkspaceMode,
    canWriteSourceControl: @escaping @Sendable () async -> Bool, client: any GoatCoreClientProtocol
) async throws -> NewTaskBranchRef? {
    guard let project else { throw NewTaskCheckoutError.projectUnavailable }
    if workspaceMode == .worktree { return branch }
    let needsWrite = shouldCheckoutNewTaskBranch(branchIsCurrent: branch.current, branchWorktreePath: branch.worktreePath, workspaceMode: workspaceMode)
    if needsWrite {
        guard await canWriteSourceControl() else { return nil }
    }
    let name = newTaskLocalBranchName(name: branch.name, isRemote: branch.isRemote, remoteName: branch.remoteName)
    var cursor: Int?
    while true {
        let page = try await client.loadNewTaskBranches(environmentId: project.environmentId, cwd: project.workspaceRoot, query: String(name.prefix(256)), refKind: .local, cursor: cursor, refresh: cursor == nil)
        let local = page.refs.first { $0.name == name }
        if var local, (!branch.isRemote || local.upstreamRef == "refs/remotes/\(branch.name)"), (local.current || !(local.worktreePath?.isEmpty ?? true)) {
            if local.current { local.worktreePath = nil; return local }
            guard let root = page.isAtRepositoryRoot else { throw NewTaskCheckoutError.rootUnknown }
            guard root else { throw NewTaskCheckoutError.repositorySubdirectory }
            return local
        }
        if local != nil || page.nextCursor == nil { break }
        cursor = page.nextCursor
    }
    guard await canWriteSourceControl() else { return nil }
    let refName = try await client.switchNewTaskBranch(environmentId: project.environmentId, cwd: project.workspaceRoot, refName: branch.name)
    var result = branch
    result.name = refName ?? branch.name
    result.current = true
    result.isRemote = false
    result.worktreePath = nil
    return result
}
