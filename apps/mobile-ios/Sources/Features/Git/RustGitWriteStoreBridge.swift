import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Swift projection of Rust `FfiGitWriteAction` (`crates/goat2-client-ffi/src/domains_parity_ffi/git_write.rs`).
public enum GitWriteActionKind: String, Sendable, Equatable, Hashable {
    case stage, unstage, commit, checkoutBranch, createBranch, discardChanges, stash, createWorktree, switchWorktree
}

/// Swift projection of Rust `FfiRpcRequestSpec` built by `GitWriteStoreHandle`.
public struct GitWriteRequestSpec: Sendable, Equatable, Hashable {
    public let environmentID: String
    public let method: String
    public let paramsJSON: String
    public let timeoutMs: UInt64?

    public init(environmentID: String, method: String, paramsJSON: String, timeoutMs: UInt64? = nil) {
        self.environmentID = environmentID; self.method = method; self.paramsJSON = paramsJSON; self.timeoutMs = timeoutMs
    }
}

/// Swift projection of Rust `FfiGitConfirmationChallenge` minted by `GitWriteStoreHandle`.
public struct GitWriteConfirmationChallenge: Sendable, Equatable, Hashable {
    public let token: String
    public let action: GitWriteActionKind
    public let targetSummary: String
    public let issuedAtMs: UInt64
    public let expiresAtMs: UInt64

    public init(token: String, action: GitWriteActionKind, targetSummary: String, issuedAtMs: UInt64, expiresAtMs: UInt64) {
        self.token = token; self.action = action; self.targetSummary = targetSummary; self.issuedAtMs = issuedAtMs; self.expiresAtMs = expiresAtMs
    }
}

/// Authoritative bridge over Rust `GitWriteStoreHandle`
/// (`crates/goat2-client-ffi/src/domains_parity_ffi/git_write.rs`).
public final class RustGitWriteStoreBridge: @unchecked Sendable {
    private let lock = NSLock()
    private let environmentID: String
    private var repoPath: String

    #if canImport(GoatClientCore)
    private let handle: GitWriteStoreHandle
    #else
    private var filesByPath: Set<String> = []
    private var branches: Set<String> = []
    private var confirmationSeq: UInt64 = 0
    private var pendingConfirmations: [String: (action: GitWriteActionKind, fp: String, issuedAt: UInt64, expiresAt: UInt64)] = [:]
    #endif

    public init(environmentID: String, repoPath: String = ".") {
        self.environmentID = environmentID
        let trimmed = repoPath.trimmingCharacters(in: .whitespacesAndNewlines)
        let effective = trimmed.isEmpty ? "." : trimmed
        self.repoPath = effective
        #if canImport(GoatClientCore)
        self.handle = GitWriteStoreHandle(environmentId: environmentID, repoPath: effective)
        #endif
    }

    public func applySnapshot(status: ThreadGitStatusSnapshot?, branches branchEntries: [ThreadGitBranchEntry] = []) {
        guard let status else { return }
        let resolvedRepo = (status.worktreePath?.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap { $0.isEmpty ? nil : $0 } ?? repoPath
        let localNames = branchEntries.filter { !$0.isRemote }.map(\.name)
        lock.withLock {
            repoPath = resolvedRepo
            #if canImport(GoatClientCore)
            let files = status.workingTreeFiles.map {
                FfiGitWorkingFile(path: $0.path, status: .modified, staged: true, unstaged: true, untracked: false, conflicted: false)
            }
            let worktrees: [FfiGitWorktreeSummary] = branchEntries.compactMap { entry in
                guard let wt = entry.worktreePath, !wt.isEmpty else { return nil }
                return FfiGitWorktreeSummary(path: wt, branch: entry.name, headSha: "", isCurrent: wt == status.worktreePath)
            }
            let snap = FfiGitRepoSnapshot(
                environmentId: environmentID, repoPath: resolvedRepo, currentBranch: status.refName ?? "",
                hasMergeConflicts: false, files: files, branches: localNames, worktrees: worktrees
            )
            try? handle.applySnapshot(snapshot: snap)
            #else
            filesByPath = Set(status.workingTreeFiles.map(\.path))
            branches = Set(localNames)
            #endif
        }
    }

    @discardableResult
    public func validateStagePaths(_ paths: [String]) throws -> GitWriteRequestSpec {
        try lock.withLock {
            #if canImport(GoatClientCore)
            try handle.clearSelections()
            try handle.selectForStage(paths: paths)
            return Self.fromFfiSpec(try handle.buildStageRequest())
            #else
            guard !paths.isEmpty else { throw GoatCoreError.rpcFailure(message: "Select at least one file to stage.") }
            for path in paths {
                try Self.validateFallbackPath(path)
                guard filesByPath.contains(path) else { throw GoatCoreError.rpcFailure(message: "Path `\(path)` is not in the working tree.") }
            }
            return GitWriteRequestSpec(environmentID: environmentID, method: "git.stage", paramsJSON: "{}")
            #endif
        }
    }

    @discardableResult
    public func validateCommitDraft(subject: String, body: String, amend: Bool) throws -> GitWriteRequestSpec {
        try lock.withLock {
            #if canImport(GoatClientCore)
            try handle.setCommitDraft(subject: subject, body: body, amend: amend)
            return Self.fromFfiSpec(try handle.buildCommitRequest())
            #else
            let trimmed = subject.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty else { throw GoatCoreError.rpcFailure(message: "Commit message cannot be empty.") }
            guard trimmed.count <= 500, body.utf8.count <= 65_536 else { throw GoatCoreError.rpcFailure(message: "Commit message exceeds length limit.") }
            guard !filesByPath.isEmpty || amend else { throw GoatCoreError.rpcFailure(message: "No staged files to commit.") }
            return GitWriteRequestSpec(environmentID: environmentID, method: "git.commit", paramsJSON: "{}")
            #endif
        }
    }

    @discardableResult
    public func validateCreateBranch(name: String, baseRef: String?, checkout: Bool) throws -> GitWriteRequestSpec {
        try lock.withLock {
            #if canImport(GoatClientCore)
            return Self.fromFfiSpec(try handle.buildCreateBranchRequest(branch: name, baseRef: baseRef, checkout: checkout))
            #else
            try Self.validateFallbackBranch(name)
            if branches.contains(name) { throw GoatCoreError.rpcFailure(message: "Branch `\(name)` already exists.") }
            if let baseRef { try Self.validateFallbackBranch(baseRef) }
            return GitWriteRequestSpec(environmentID: environmentID, method: "git.branch.create", paramsJSON: "{}")
            #endif
        }
    }

    @discardableResult
    public func validateCheckoutBranch(name: String) throws -> GitWriteRequestSpec {
        try lock.withLock {
            #if canImport(GoatClientCore)
            return Self.fromFfiSpec(try handle.buildCheckoutBranchRequest(branch: name))
            #else
            try Self.validateFallbackBranch(name)
            return GitWriteRequestSpec(environmentID: environmentID, method: "git.branch.checkout", paramsJSON: "{}")
            #endif
        }
    }

    @discardableResult
    public func validateCreateWorktree(branch: String, worktreePath: String, baseRef: String?) throws -> GitWriteRequestSpec {
        try lock.withLock {
            #if canImport(GoatClientCore)
            return Self.fromFfiSpec(try handle.buildCreateWorktreeRequest(branch: branch, worktreePath: worktreePath, baseRef: baseRef))
            #else
            try Self.validateFallbackBranch(branch)
            let trimmedPath = worktreePath.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmedPath.isEmpty, !trimmedPath.contains("\0"),
                  !trimmedPath.split(whereSeparator: { $0 == "/" || $0 == "\\" }).contains("..") else {
                throw GoatCoreError.rpcFailure(message: "Invalid worktree path.")
            }
            if let baseRef { try Self.validateFallbackBranch(baseRef) }
            return GitWriteRequestSpec(environmentID: environmentID, method: "git.worktree.create", paramsJSON: "{}")
            #endif
        }
    }

    public func requestConfirmation(action: GitWriteActionKind, targets: [String], nowMs: UInt64) throws -> GitWriteConfirmationChallenge {
        try lock.withLock {
            #if canImport(GoatClientCore)
            let c = try handle.requestConfirmation(action: Self.toFfiAction(action), targets: targets, nowMs: nowMs)
            return GitWriteConfirmationChallenge(token: c.token, action: Self.fromFfiAction(c.action), targetSummary: c.targetSummary, issuedAtMs: c.issuedAtMs, expiresAtMs: c.expiresAtMs)
            #else
            guard action == .discardChanges || action == .stash else { throw GoatCoreError.rpcFailure(message: "Action does not support confirmation tokens.") }
            if action == .discardChanges {
                guard !targets.isEmpty else { throw GoatCoreError.rpcFailure(message: "No files selected to discard.") }
                for t in targets { try Self.validateFallbackPath(t) }
            }
            confirmationSeq &+= 1
            let fp = action == .discardChanges ? "discard:" + Set(targets).sorted().joined(separator: "\0") : "stash:untracked=\(targets.contains("include_untracked"))"
            let token = "gitc_\(confirmationSeq)_\(abs(fp.hashValue))"
            pendingConfirmations[token] = (action, fp, nowMs, nowMs &+ 60_000)
            return GitWriteConfirmationChallenge(token: token, action: action, targetSummary: action == .discardChanges ? "discard \(Set(targets).count) file(s)" : "stash changes", issuedAtMs: nowMs, expiresAtMs: nowMs &+ 60_000)
            #endif
        }
    }

    public func buildDiscardRequest(paths: [String], confirmationToken: String?, nowMs: UInt64) throws -> GitWriteRequestSpec {
        try lock.withLock {
            #if canImport(GoatClientCore)
            return Self.fromFfiSpec(try handle.buildDiscardRequest(paths: paths, confirmationToken: confirmationToken, nowMs: nowMs))
            #else
            guard !paths.isEmpty else { throw GoatCoreError.rpcFailure(message: "No paths selected to discard.") }
            for p in paths { try Self.validateFallbackPath(p) }
            try consumeFallbackConfirmation(action: .discardChanges, fp: "discard:" + Set(paths).sorted().joined(separator: "\0"), token: confirmationToken, nowMs: nowMs)
            return GitWriteRequestSpec(environmentID: environmentID, method: "git.discard", paramsJSON: "{}")
            #endif
        }
    }

    public func buildStashRequest(message: String?, includeUntracked: Bool, confirmationToken: String?, nowMs: UInt64) throws -> GitWriteRequestSpec {
        try lock.withLock {
            #if canImport(GoatClientCore)
            return Self.fromFfiSpec(try handle.buildStashRequest(message: message, includeUntracked: includeUntracked, confirmationToken: confirmationToken, nowMs: nowMs))
            #else
            try consumeFallbackConfirmation(action: .stash, fp: "stash:untracked=\(includeUntracked)", token: confirmationToken, nowMs: nowMs)
            return GitWriteRequestSpec(environmentID: environmentID, method: "git.stash", paramsJSON: "{}")
            #endif
        }
    }

    #if canImport(GoatClientCore)
    private static func fromFfiSpec(_ spec: FfiRpcRequestSpec) -> GitWriteRequestSpec {
        GitWriteRequestSpec(environmentID: spec.environmentId, method: spec.method, paramsJSON: spec.paramsJson, timeoutMs: spec.timeoutMs)
    }

    private static func toFfiAction(_ action: GitWriteActionKind) -> FfiGitWriteAction {
        switch action {
        case .stage: .stage; case .unstage: .unstage; case .commit: .commit
        case .checkoutBranch: .checkoutBranch; case .createBranch: .createBranch; case .discardChanges: .discardChanges
        case .stash: .stash; case .createWorktree: .createWorktree; case .switchWorktree: .switchWorktree
        }
    }

    private static func fromFfiAction(_ action: FfiGitWriteAction) -> GitWriteActionKind {
        switch action {
        case .stage: .stage; case .unstage: .unstage; case .commit: .commit
        case .checkoutBranch: .checkoutBranch; case .createBranch: .createBranch; case .discardChanges: .discardChanges
        case .stash: .stash; case .createWorktree: .createWorktree; case .switchWorktree: .switchWorktree
        }
    }
    #else
    private static func validateFallbackPath(_ path: String) throws {
        let bad = path.isEmpty || path.contains("\0") || path.hasPrefix("/") || path.hasPrefix("\\")
            || path.hasPrefix(":") || path == "." || path.hasPrefix("./") || path.hasPrefix(".\\")
            || path.contains(where: { "*?[".contains($0) })
            || path.split(whereSeparator: { $0 == "/" || $0 == "\\" }).contains(where: { $0 == "." || $0 == ".." })
        if bad { throw GoatCoreError.rpcFailure(message: "Invalid repository-relative path `\(path)`.") }
    }

    private static func validateFallbackBranch(_ name: String) throws {
        let bad = name.isEmpty || name.utf8.count > 255 || name.hasPrefix("-") || name.hasPrefix("/")
            || name.hasSuffix("/") || name.hasSuffix(".") || name.hasSuffix(".lock") || name == "@"
            || name.contains("..") || name.contains("//") || name.contains("@{")
            || name.contains(where: { $0.isWhitespace || "~^:?*[\\".contains($0) })
            || name.split(separator: "/", omittingEmptySubsequences: false).contains(where: { $0.isEmpty || $0.hasPrefix(".") || $0.hasSuffix(".lock") })
        if bad { throw GoatCoreError.rpcFailure(message: "Invalid git branch name `\(name)`.") }
    }

    private func consumeFallbackConfirmation(action: GitWriteActionKind, fp: String, token: String?, nowMs: UInt64) throws {
        guard let tok = token?.trimmingCharacters(in: .whitespacesAndNewlines), !tok.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Confirmation required.")
        }
        guard let entry = pendingConfirmations.removeValue(forKey: tok),
              entry.action == action, entry.fp == fp, nowMs >= entry.issuedAt, nowMs <= entry.expiresAt else {
            throw GoatCoreError.rpcFailure(message: "Invalid or expired confirmation token.")
        }
    }
    #endif
}
