import Foundation

/// Maximum allowed Unicode scalar characters in a commit subject line (mirrors Rust `MAX_COMMIT_SUBJECT_CHARS`).
public let MAX_COMMIT_SUBJECT_CHARS: Int = 500
/// Maximum allowed UTF-8 bytes in a commit body (mirrors Rust `MAX_COMMIT_BODY_BYTES`).
public let MAX_COMMIT_BODY_BYTES: Int = 65_536
/// Validity window in milliseconds for a single-use destructive confirmation challenge (mirrors Rust `CONFIRMATION_TTL_MS`).
public let CONFIRMATION_TTL_MS: UInt64 = 60_000

private let maxPendingConfirmations: Int = 32

/// Mutating Git command category mirroring Rust `M1-H2` `FfiGitWriteAction`.
public enum GitWriteAction: String, Sendable, Equatable, Hashable, CaseIterable, Codable {
    case stage, unstage, commit, checkoutBranch, createBranch
    case discardChanges, stash, createWorktree, switchWorktree

    /// Whether this action is destructive and requires a single-use confirmation fence.
    public var requiresConfirmation: Bool {
        self == .discardChanges || self == .stash
    }

    public var displayTitle: String {
        switch self {
        case .stage: return "Stage files"
        case .unstage: return "Unstage files"
        case .commit: return "Commit"
        case .checkoutBranch: return "Checkout branch"
        case .createBranch: return "Create branch"
        case .discardChanges: return "Discard changes"
        case .stash: return "Stash working tree"
        case .createWorktree: return "Create worktree"
        case .switchWorktree: return "Switch worktree"
        }
    }
}

/// Working-tree file status classification mirroring Rust `GitFileStatus`.
public enum GitFileStatus: String, Sendable, Equatable, Hashable, CaseIterable, Codable {
    case modified, added, deleted, renamed, untracked, conflicted

    public var shortBadge: String {
        switch self {
        case .modified: return "M"
        case .added: return "A"
        case .deleted: return "D"
        case .renamed: return "R"
        case .untracked: return "U"
        case .conflicted: return "!"
        }
    }

    public var accessibilityTitle: String {
        switch self {
        case .modified: return "Modified"
        case .added: return "Added"
        case .deleted: return "Deleted"
        case .renamed: return "Renamed"
        case .untracked: return "Untracked"
        case .conflicted: return "Conflicted"
        }
    }
}

/// One file tracked in the working tree snapshot.
public struct GitWorkingFile: Identifiable, Sendable, Equatable, Hashable, Codable {
    public var id: String { path }
    public let path: String
    public let status: GitFileStatus
    public let staged: Bool
    public let unstaged: Bool
    public let untracked: Bool
    public let conflicted: Bool

    public init(path: String, status: GitFileStatus, staged: Bool, unstaged: Bool, untracked: Bool, conflicted: Bool) {
        self.path = path
        self.status = status
        self.staged = staged
        self.unstaged = unstaged
        self.untracked = untracked
        self.conflicted = conflicted
    }
}

/// Summary of an attached git worktree.
public struct GitWorktreeSummary: Identifiable, Sendable, Equatable, Hashable, Codable {
    public var id: String { path }
    public let path: String
    public let branch: String
    public let headSha: String
    public let isCurrent: Bool

    public init(path: String, branch: String, headSha: String, isCurrent: Bool) {
        self.path = path
        self.branch = branch
        self.headSha = headSha
        self.isCurrent = isCurrent
    }
}

/// Point-in-time working tree snapshot hydrated from host RPC.
public struct GitRepoSnapshot: Sendable, Equatable, Codable {
    public let environmentId: String
    public let repoPath: String
    public let currentBranch: String
    public let hasMergeConflicts: Bool
    public let files: [GitWorkingFile]
    public let branches: [String]
    public let worktrees: [GitWorktreeSummary]

    public init(
        environmentId: String,
        repoPath: String,
        currentBranch: String,
        hasMergeConflicts: Bool,
        files: [GitWorkingFile],
        branches: [String],
        worktrees: [GitWorktreeSummary]
    ) {
        self.environmentId = environmentId
        self.repoPath = repoPath
        self.currentBranch = currentBranch
        self.hasMergeConflicts = hasMergeConflicts
        self.files = files
        self.branches = branches
        self.worktrees = worktrees
    }

    public var effectiveHasMergeConflicts: Bool {
        hasMergeConflicts || files.contains { $0.conflicted || $0.status == .conflicted }
    }

    public var stagedFiles: [GitWorkingFile] {
        files.filter(\.staged).sorted { $0.path < $1.path }
    }

    public var unstagedFiles: [GitWorkingFile] {
        files.filter { $0.unstaged || $0.untracked }.sorted { $0.path < $1.path }
    }

    public static let previewDefault = GitRepoSnapshot(
        environmentId: "env-mac-studio",
        repoPath: "/Users/dev/goat",
        currentBranch: "feat/m4b-git-write",
        hasMergeConflicts: false,
        files: [
            GitWorkingFile(
                path: "apps/mobile-ios/Sources/Features/GitWrite/GitWriteScreen.swift",
                status: .modified, staged: true, unstaged: false, untracked: false, conflicted: false
            ),
            GitWorkingFile(
                path: "crates/goat2-client-core/src/domains/git_write/store.rs",
                status: .modified, staged: false, unstaged: true, untracked: false, conflicted: false
            ),
            GitWorkingFile(
                path: "apps/mobile-ios/Tests/GoatMobileiOSTests/M4BGitWriteTests.swift",
                status: .untracked, staged: false, unstaged: false, untracked: true, conflicted: false
            ),
        ],
        branches: ["feat/m4b-git-write", "goat2", "main"],
        worktrees: [
            GitWorktreeSummary(path: "/Users/dev/goat", branch: "feat/m4b-git-write", headSha: "a1b2c3d", isCurrent: true),
            GitWorktreeSummary(path: "/Users/dev/goat-review", branch: "goat2", headSha: "e4f5a6b", isCurrent: false),
        ]
    )
}

/// Draft commit inputs validated before building or dispatching a `git.commit` operation.
public struct GitCommitDraft: Sendable, Equatable, Codable {
    public var subject: String
    public var body: String
    public var amend: Bool

    public init(subject: String = "", body: String = "", amend: Bool = false) {
        self.subject = subject
        self.body = body
        self.amend = amend
    }
}

/// Single-use confirmation challenge issued for destructive operations (`discardChanges`, `stash`).
public struct GitConfirmationChallenge: Sendable, Equatable, Codable {
    public let token: String
    public let action: GitWriteAction
    public let targetSummary: String
    public let issuedAtMs: UInt64
    public let expiresAtMs: UInt64

    public init(token: String, action: GitWriteAction, targetSummary: String, issuedAtMs: UInt64, expiresAtMs: UInt64) {
        self.token = token
        self.action = action
        self.targetSummary = targetSummary
        self.issuedAtMs = issuedAtMs
        self.expiresAtMs = expiresAtMs
    }

    public var tokenPrefix: String {
        String(token.prefix(16))
    }

    public func remainingSeconds(at nowMs: UInt64) -> Int {
        guard nowMs >= issuedAtMs, nowMs <= expiresAtMs else { return 0 }
        return Int((expiresAtMs - nowMs + 999) / 1000)
    }
}

/// Typed error surface mirroring Rust `GitWriteDomainError` plus `.offline(String)`.
public enum GitWriteDomainError: Error, LocalizedError, Sendable, Equatable {
    case mergeConflict
    case emptyCommitMessage
    case commitMessageTooLong(actual: Int, limit: Int)
    case noStagedFiles
    case emptySelection(action: GitWriteAction)
    case confirmationRequired(action: GitWriteAction, target: String)
    case invalidConfirmationToken
    case confirmationExpired
    case invalidBranchName(reason: String)
    case branchAlreadyExists(branch: String)
    case invalidPath(path: String, reason: String)
    case worktreePathInvalid(reason: String)
    case environmentMismatch(expected: String, actual: String)
    case domain(String)
    case offline(String)

    public var errorDescription: String? {
        switch self {
        case .mergeConflict: return "Git write rejected: working tree has unresolved conflicts."
        case .emptyCommitMessage: return "Git commit message cannot be empty."
        case .commitMessageTooLong(let actual, let limit): return "Git commit message exceeds limit (\(actual) > \(limit))."
        case .noStagedFiles: return "Git commit rejected: no staged files."
        case .emptySelection(let action): return "Git selection is empty for action \(action.rawValue)."
        case .confirmationRequired(let action, let target):
            return "Destructive git action \(action.rawValue) requires explicit confirmation for \(target)."
        case .invalidConfirmationToken: return "Invalid or mismatched confirmation token."
        case .confirmationExpired: return "Confirmation token expired."
        case .invalidBranchName(let reason): return "Invalid git branch name: \(reason)."
        case .branchAlreadyExists(let branch): return "Branch '\(branch)' already exists."
        case .invalidPath(let path, let reason): return "Invalid repository path '\(path)': \(reason)."
        case .worktreePathInvalid(let reason): return "Invalid worktree path: \(reason)."
        case .environmentMismatch(let expected, let actual):
            return "Snapshot environment '\(actual)' does not match store environment '\(expected)'."
        case .domain(let message): return message
        case .offline(let message): return message
        }
    }
}

/// Strictly typed async client seam for the Git Write domain.
public protocol GitWriteClientProtocol: Sendable {
    func loadSnapshot() async throws -> GitRepoSnapshot
    func stage(paths: [String]) async throws -> GitRepoSnapshot
    func unstage(paths: [String]) async throws -> GitRepoSnapshot
    func commit(draft: GitCommitDraft) async throws -> GitRepoSnapshot
    func checkoutBranch(name: String) async throws -> GitRepoSnapshot
    func createBranch(name: String, baseRef: String?, checkout: Bool) async throws -> GitRepoSnapshot
    func switchWorktree(path: String) async throws -> GitRepoSnapshot
    func createWorktree(branch: String, worktreePath: String, baseRef: String?) async throws -> GitRepoSnapshot
    func requestConfirmation(action: GitWriteAction, targets: [String], nowMs: UInt64) async throws -> GitConfirmationChallenge
    func discardChanges(paths: [String], confirmationToken: String?, nowMs: UInt64) async throws -> GitRepoSnapshot
    func stash(message: String?, includeUntracked: Bool, confirmationToken: String?, nowMs: UInt64) async throws -> GitRepoSnapshot
}

/// Deterministic in-memory actor enforcing every Rust `M1-H2` validation and single-use confirmation rule.
public actor PreviewGitWriteClient: GitWriteClientProtocol {
    private struct PendingConfirmation {
        let environmentId: String
        let repoPath: String
        let currentBranch: String
        let action: GitWriteAction
        let targetFingerprint: String
        let issuedAtMs: UInt64
        let expiresAtMs: UInt64
    }

    private var snapshot: GitRepoSnapshot
    private var isOffline: Bool
    private var pendingConfirmations: [String: PendingConfirmation] = [:]
    private var nextSeq: UInt64 = 0

    public init(snapshot: GitRepoSnapshot = .previewDefault, isOffline: Bool = false) {
        self.snapshot = snapshot
        self.isOffline = isOffline
    }

    public func setOffline(_ offline: Bool) {
        self.isOffline = offline
    }

    public func loadSnapshot() async throws -> GitRepoSnapshot {
        try ensureOnline()
        return snapshot
    }

    public func stage(paths: [String]) async throws -> GitRepoSnapshot {
        try ensureOnline()
        guard !paths.isEmpty else { throw GitWriteDomainError.emptySelection(action: .stage) }
        let byPath = Dictionary(uniqueKeysWithValues: snapshot.files.map { ($0.path, $0) })
        for path in paths {
            try GitWriteValidation.validateRepoRelativePath(path)
            guard let file = byPath[path] else {
                throw GitWriteDomainError.invalidPath(path: path, reason: "path is not in working tree")
            }
            guard file.unstaged || file.untracked else {
                throw GitWriteDomainError.invalidPath(path: path, reason: "path has no unstaged changes")
            }
        }
        let targets = Set(paths)
        let updated = snapshot.files.map { file in
            targets.contains(file.path)
                ? GitWorkingFile(
                    path: file.path,
                    status: file.status == .untracked ? .added : file.status,
                    staged: true, unstaged: false, untracked: false, conflicted: file.conflicted
                )
                : file
        }
        snapshot = rebuildingSnapshot(files: updated)
        return snapshot
    }

    public func unstage(paths: [String]) async throws -> GitRepoSnapshot {
        try ensureOnline()
        guard !paths.isEmpty else { throw GitWriteDomainError.emptySelection(action: .unstage) }
        let byPath = Dictionary(uniqueKeysWithValues: snapshot.files.map { ($0.path, $0) })
        for path in paths {
            try GitWriteValidation.validateRepoRelativePath(path)
            guard let file = byPath[path] else {
                throw GitWriteDomainError.invalidPath(path: path, reason: "path is not in working tree")
            }
            guard file.staged else {
                throw GitWriteDomainError.invalidPath(path: path, reason: "path is not staged")
            }
        }
        let targets = Set(paths)
        let updated = snapshot.files.map { file -> GitWorkingFile in
            guard targets.contains(file.path) else { return file }
            if file.status == .added {
                return GitWorkingFile(
                    path: file.path, status: .untracked,
                    staged: false, unstaged: false, untracked: true, conflicted: file.conflicted
                )
            }
            return GitWorkingFile(
                path: file.path, status: file.status,
                staged: false, unstaged: true, untracked: file.untracked, conflicted: file.conflicted
            )
        }
        snapshot = rebuildingSnapshot(files: updated)
        return snapshot
    }

    public func commit(draft: GitCommitDraft) async throws -> GitRepoSnapshot {
        try ensureOnline()
        try GitWriteValidation.validateCommitDraft(draft, snapshot: snapshot)
        let remaining = snapshot.files.compactMap { file -> GitWorkingFile? in
            guard file.staged else { return file }
            guard file.unstaged || file.untracked else { return nil }
            return GitWorkingFile(
                path: file.path, status: file.status,
                staged: false, unstaged: file.unstaged, untracked: file.untracked, conflicted: file.conflicted
            )
        }
        snapshot = rebuildingSnapshot(files: remaining)
        return snapshot
    }

    public func checkoutBranch(name: String) async throws -> GitRepoSnapshot {
        try ensureOnline()
        if snapshot.effectiveHasMergeConflicts { throw GitWriteDomainError.mergeConflict }
        try GitWriteValidation.validateGitBranchName(name)
        var branches = Set(snapshot.branches)
        branches.insert(name)
        let worktrees = snapshot.worktrees.map { wt in
            wt.isCurrent ? GitWorktreeSummary(path: wt.path, branch: name, headSha: wt.headSha, isCurrent: true) : wt
        }
        snapshot = rebuildingSnapshot(currentBranch: name, branches: branches.sorted(), worktrees: worktrees)
        return snapshot
    }

    public func createBranch(name: String, baseRef: String?, checkout: Bool) async throws -> GitRepoSnapshot {
        try ensureOnline()
        try GitWriteValidation.validateGitBranchName(name)
        if snapshot.branches.contains(name) { throw GitWriteDomainError.branchAlreadyExists(branch: name) }
        if let baseRef { try GitWriteValidation.validateGitBranchName(baseRef) }
        if checkout && snapshot.effectiveHasMergeConflicts { throw GitWriteDomainError.mergeConflict }
        var branches = Set(snapshot.branches)
        branches.insert(name)
        let nextBranch = checkout ? name : snapshot.currentBranch
        let worktrees = snapshot.worktrees.map { wt in
            (checkout && wt.isCurrent)
                ? GitWorktreeSummary(path: wt.path, branch: name, headSha: wt.headSha, isCurrent: true)
                : wt
        }
        snapshot = rebuildingSnapshot(currentBranch: nextBranch, branches: branches.sorted(), worktrees: worktrees)
        return snapshot
    }

    public func switchWorktree(path: String) async throws -> GitRepoSnapshot {
        try ensureOnline()
        try GitWriteValidation.validateWorktreePath(path)
        if path != snapshot.repoPath { pendingConfirmations.removeAll() }
        var targetBranch = snapshot.currentBranch
        var found = false
        var updatedWorktrees = snapshot.worktrees.map { wt -> GitWorktreeSummary in
            if wt.path == path {
                found = true
                targetBranch = wt.branch
                return GitWorktreeSummary(path: wt.path, branch: wt.branch, headSha: wt.headSha, isCurrent: true)
            }
            return GitWorktreeSummary(path: wt.path, branch: wt.branch, headSha: wt.headSha, isCurrent: false)
        }
        if !found {
            updatedWorktrees.append(GitWorktreeSummary(path: path, branch: targetBranch, headSha: "0000000", isCurrent: true))
        }
        snapshot = rebuildingSnapshot(repoPath: path, currentBranch: targetBranch, worktrees: updatedWorktrees)
        return snapshot
    }

    public func createWorktree(branch: String, worktreePath: String, baseRef: String?) async throws -> GitRepoSnapshot {
        try ensureOnline()
        try GitWriteValidation.validateGitBranchName(branch)
        try GitWriteValidation.validateWorktreePath(worktreePath)
        if let baseRef { try GitWriteValidation.validateGitBranchName(baseRef) }
        var branches = Set(snapshot.branches)
        branches.insert(branch)
        var worktrees = snapshot.worktrees
        if !worktrees.contains(where: { $0.path == worktreePath }) {
            worktrees.append(GitWorktreeSummary(path: worktreePath, branch: branch, headSha: "9f3c1b2", isCurrent: false))
        }
        snapshot = rebuildingSnapshot(branches: branches.sorted(), worktrees: worktrees)
        return snapshot
    }

    public func requestConfirmation(action: GitWriteAction, targets: [String], nowMs: UInt64) async throws -> GitConfirmationChallenge {
        try ensureOnline()
        guard action.requiresConfirmation else { throw GitWriteDomainError.invalidConfirmationToken }
        let canonicalFp: String
        let summary: String
        switch action {
        case .discardChanges:
            guard !targets.isEmpty else { throw GitWriteDomainError.emptySelection(action: action) }
            for path in targets { try GitWriteValidation.validateRepoRelativePath(path) }
            let canonical = Array(Set(targets)).sorted()
            canonicalFp = "discard:\(canonical.joined(separator: "\0"))"
            summary = "discard \(canonical.count) file(s)"
        case .stash:
            let includeUntracked = targets.contains("include_untracked")
            let affectedStashPaths = currentStashAffectedPaths(includeUntracked: includeUntracked)
            canonicalFp = "stash:untracked=\(includeUntracked):\(affectedStashPaths.joined(separator: "\0"))"
            summary = includeUntracked ? "stash working tree + untracked files" : "stash working tree changes"
        default:
            throw GitWriteDomainError.invalidConfirmationToken
        }

        pruneExpiredConfirmations(nowMs: nowMs)
        if pendingConfirmations.count >= maxPendingConfirmations, let oldest = pendingConfirmations.keys.min() {
            pendingConfirmations.removeValue(forKey: oldest)
        }
        nextSeq = nextSeq == UInt64.max ? UInt64.max : nextSeq + 1
        let digest = GitWriteValidation.fnv1a64("\(snapshot.environmentId):\(snapshot.repoPath):\(snapshot.currentBranch):\(nextSeq):\(nowMs):\(canonicalFp)")
        let rawHex = String(digest, radix: 16, uppercase: false)
        let token = "gitc_\(nextSeq)_\(String(repeating: "0", count: max(0, 16 - rawHex.count)))\(rawHex)"
        let expiresAtMs = nowMs > UInt64.max - CONFIRMATION_TTL_MS ? UInt64.max : nowMs + CONFIRMATION_TTL_MS
        pendingConfirmations[token] = PendingConfirmation(
            environmentId: snapshot.environmentId,
            repoPath: snapshot.repoPath,
            currentBranch: snapshot.currentBranch,
            action: action,
            targetFingerprint: canonicalFp,
            issuedAtMs: nowMs,
            expiresAtMs: expiresAtMs
        )
        return GitConfirmationChallenge(
            token: token, action: action, targetSummary: summary, issuedAtMs: nowMs, expiresAtMs: expiresAtMs
        )
    }

    public func discardChanges(paths: [String], confirmationToken: String?, nowMs: UInt64) async throws -> GitRepoSnapshot {
        try ensureOnline()
        guard !paths.isEmpty else { throw GitWriteDomainError.emptySelection(action: .discardChanges) }
        for path in paths { try GitWriteValidation.validateRepoRelativePath(path) }
        let canonical = Array(Set(paths)).sorted()
        try consumeConfirmation(
            action: .discardChanges,
            expectedFp: "discard:\(canonical.joined(separator: "\0"))",
            targetSummary: "discard \(canonical.count) file(s)",
            token: confirmationToken,
            nowMs: nowMs
        )
        let targetSet = Set(canonical)
        let remaining = snapshot.files.compactMap { file -> GitWorkingFile? in
            guard targetSet.contains(file.path) else { return file }
            guard file.staged else { return nil }
            return GitWorkingFile(
                path: file.path, status: file.status, staged: true, unstaged: false, untracked: false, conflicted: false
            )
        }
        snapshot = rebuildingSnapshot(files: remaining)
        return snapshot
    }

    public func stash(message: String?, includeUntracked: Bool, confirmationToken: String?, nowMs: UInt64) async throws -> GitRepoSnapshot {
        try ensureOnline()
        if snapshot.effectiveHasMergeConflicts { throw GitWriteDomainError.mergeConflict }
        let summary = includeUntracked ? "stash working tree + untracked files" : "stash working tree changes"
        let affectedStashPaths = currentStashAffectedPaths(includeUntracked: includeUntracked)
        try consumeConfirmation(
            action: .stash,
            expectedFp: "stash:untracked=\(includeUntracked):\(affectedStashPaths.joined(separator: "\0"))",
            targetSummary: summary,
            token: confirmationToken,
            nowMs: nowMs
        )
        let remaining = snapshot.files.filter { !includeUntracked && $0.untracked && !$0.staged && !$0.unstaged }
        snapshot = rebuildingSnapshot(files: remaining)
        return snapshot
    }

    private func currentStashAffectedPaths(includeUntracked: Bool) -> [String] {
        snapshot.files
            .filter { includeUntracked || $0.staged || $0.unstaged || !$0.untracked }
            .map(\.path)
            .sorted()
    }

    private func ensureOnline() throws {
        if isOffline {
            throw GitWriteDomainError.offline("Host is offline. Reconnect to run Git write actions.")
        }
    }

    private func consumeConfirmation(
        action: GitWriteAction, expectedFp: String, targetSummary: String, token: String?, nowMs: UInt64
    ) throws {
        let trimmed = token?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        guard !trimmed.isEmpty else {
            throw GitWriteDomainError.confirmationRequired(action: action, target: targetSummary)
        }
        guard let pending = pendingConfirmations[trimmed] else {
            throw GitWriteDomainError.invalidConfirmationToken
        }
        if nowMs < pending.issuedAtMs || nowMs > pending.expiresAtMs {
            pendingConfirmations.removeValue(forKey: trimmed)
            throw GitWriteDomainError.confirmationExpired
        }
        guard pending.environmentId == snapshot.environmentId,
              pending.repoPath == snapshot.repoPath,
              pending.currentBranch == snapshot.currentBranch,
              pending.action == action,
              pending.targetFingerprint == expectedFp
        else {
            throw GitWriteDomainError.invalidConfirmationToken
        }
        pendingConfirmations.removeValue(forKey: trimmed)
    }

    private func pruneExpiredConfirmations(nowMs: UInt64) {
        pendingConfirmations = pendingConfirmations.filter { _, p in nowMs >= p.issuedAtMs && nowMs <= p.expiresAtMs }
    }

    private func rebuildingSnapshot(
        repoPath: String? = nil,
        currentBranch: String? = nil,
        files: [GitWorkingFile]? = nil,
        branches: [String]? = nil,
        worktrees: [GitWorktreeSummary]? = nil
    ) -> GitRepoSnapshot {
        let resolvedFiles = files ?? snapshot.files
        let hasConflicts = snapshot.hasMergeConflicts || resolvedFiles.contains { $0.conflicted || $0.status == .conflicted }
        return GitRepoSnapshot(
            environmentId: snapshot.environmentId,
            repoPath: repoPath ?? snapshot.repoPath,
            currentBranch: currentBranch ?? snapshot.currentBranch,
            hasMergeConflicts: hasConflicts,
            files: resolvedFiles,
            branches: branches ?? snapshot.branches,
            worktrees: worktrees ?? snapshot.worktrees
        )
    }
}
