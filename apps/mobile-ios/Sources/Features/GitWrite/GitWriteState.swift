import Foundation

/// Load lifecycle for the Git Write surface.
public enum GitWriteLoadState: Sendable, Equatable {
    case idle
    case loading
    case loaded(GitRepoSnapshot)
    case offline(String)
    case failed(String)
}

/// Transient action feedback shown in the status banner.
public enum GitWriteFeedback: Sendable, Equatable {
    case success(String)
    case error(String)

    public var message: String {
        switch self {
        case .success(let text), .error(let text): return text
        }
    }

    public var isError: Bool {
        if case .error = self { return true }
        return false
    }
}

/// Destructive intent paired with an issued single-use `GitConfirmationChallenge`.
public enum PendingConfirmationIntent: Sendable, Equatable {
    case discard(paths: [String])
    case stash(message: String?, includeUntracked: Bool)
}

/// Active destructive confirmation dialog state including explicit arming, branch context, and affected file paths.
public struct ActiveConfirmationDialogState: Sendable, Equatable {
    public let challenge: GitConfirmationChallenge
    public let intent: PendingConfirmationIntent
    public var isArmed: Bool
    public let branchName: String
    public let repoPath: String
    public let environmentId: String
    public let affectedPaths: [String]

    public init(
        challenge: GitConfirmationChallenge,
        intent: PendingConfirmationIntent,
        isArmed: Bool = false,
        branchName: String = "",
        repoPath: String = "",
        environmentId: String = "",
        affectedPaths: [String] = []
    ) {
        self.challenge = challenge
        self.intent = intent
        self.isArmed = isArmed
        self.branchName = branchName
        self.repoPath = repoPath
        self.environmentId = environmentId
        self.affectedPaths = affectedPaths
    }

    /// Explicit affected file paths to display in the destructive confirmation dialog (never blind).
    public var displayAffectedPaths: [String] {
        if !affectedPaths.isEmpty {
            return affectedPaths
        }
        if case .discard(let paths) = intent {
            return paths.sorted()
        }
        return []
    }
}

/// Picker sheet section between Branches and Worktrees.
public enum GitWriteSheetTab: String, CaseIterable, Identifiable, Sendable {
    case branches = "Branches"
    case worktrees = "Worktrees"

    public var id: String { rawValue }
}

/// Interactive form and presentation state for the branch & worktree sheet.
public struct BranchWorktreePickerState: Sendable, Equatable {
    public var isPresented: Bool
    public var selectedTab: GitWriteSheetTab
    public var newBranchName: String
    public var newBranchBaseRef: String
    public var checkoutNewBranch: Bool
    public var newWorktreeBranch: String
    public var newWorktreePath: String
    public var newWorktreeBaseRef: String

    public init(
        isPresented: Bool = false,
        selectedTab: GitWriteSheetTab = .branches,
        newBranchName: String = "",
        newBranchBaseRef: String = "",
        checkoutNewBranch: Bool = true,
        newWorktreeBranch: String = "",
        newWorktreePath: String = "",
        newWorktreeBaseRef: String = ""
    ) {
        self.isPresented = isPresented
        self.selectedTab = selectedTab
        self.newBranchName = newBranchName
        self.newBranchBaseRef = newBranchBaseRef
        self.checkoutNewBranch = checkoutNewBranch
        self.newWorktreeBranch = newWorktreeBranch
        self.newWorktreePath = newWorktreePath
        self.newWorktreeBaseRef = newWorktreeBaseRef
    }
}

/// Pure deterministic validation and FNV-1a helpers mirroring Rust `git_write::validation`.
public enum GitWriteValidation {
    /// Validate a repository-relative file path (no empty, NUL, leading slash, drive prefix, `.`, `..`, or git pathspec magic).
    public static func validateRepoRelativePath(_ path: String) throws {
        if path.isEmpty || path.utf8.contains(0) {
            throw GitWriteDomainError.invalidPath(path: path, reason: "path is empty or contains NUL")
        }
        if path.hasPrefix("/") || path.hasPrefix("\\") {
            throw GitWriteDomainError.invalidPath(path: path, reason: "path must be repository-relative")
        }
        if hasDrivePrefix(path) {
            throw GitWriteDomainError.invalidPath(path: path, reason: "drive-prefixed paths are forbidden")
        }
        if path.hasPrefix(":")
            || path == "."
            || path.hasPrefix("./")
            || path.hasPrefix(".\\")
            || path.unicodeScalars.contains(where: { $0 == "*" || $0 == "?" || $0 == "[" })
        {
            throw GitWriteDomainError.invalidPath(
                path: path,
                reason: "pathspec magic, glob wildcards, and current-dir paths are forbidden"
            )
        }
        let segments = path.split(omittingEmptySubsequences: false) { $0 == "/" || $0 == "\\" }
        if segments.contains(where: { $0.isEmpty || $0 == "." || $0 == ".." }) {
            throw GitWriteDomainError.invalidPath(
                path: path,
                reason: "path contains empty, '.', or '..' traversal segments"
            )
        }
    }

    private static func hasDrivePrefix(_ path: String) -> Bool {
        let bytes = Array(path.utf8)
        guard bytes.count >= 2 else { return false }
        let isAsciiAlpha = (bytes[0] >= 65 && bytes[0] <= 90) || (bytes[0] >= 97 && bytes[0] <= 122)
        return isAsciiAlpha && bytes[1] == 58
    }

    /// Validate a git branch or ref name per `git-check-ref-format` rules.
    public static func validateGitBranchName(_ name: String) throws {
        if name.isEmpty || name.utf8.count > 255 {
            throw GitWriteDomainError.invalidBranchName(reason: "branch name must be 1..=255 bytes")
        }
        if name.hasPrefix("-") || name.hasPrefix("/") || name.hasSuffix("/") {
            throw GitWriteDomainError.invalidBranchName(
                reason: "branch name cannot start with '-' or start/end with '/'"
            )
        }
        if name.hasSuffix(".") || name.hasSuffix(".lock") || name == "@" {
            throw GitWriteDomainError.invalidBranchName(reason: "branch name has forbidden suffix or '@'")
        }
        if name.contains("..") || name.contains("//") || name.contains("@{") {
            throw GitWriteDomainError.invalidBranchName(reason: "branch name contains forbidden sequence")
        }
        let forbidden: Set<Unicode.Scalar> = ["~", "^", ":", "?", "*", "[", "\\"]
        if name.unicodeScalars.contains(where: { scalar in
            scalar.properties.generalCategory == .control
                || scalar.properties.isWhitespace
                || forbidden.contains(scalar)
        }) {
            throw GitWriteDomainError.invalidBranchName(
                reason: "branch name contains invalid git ref characters"
            )
        }
        let segments = name.split(separator: "/", omittingEmptySubsequences: false)
        if segments.contains(where: { $0.isEmpty || $0.hasPrefix(".") || $0.hasSuffix(".lock") }) {
            throw GitWriteDomainError.invalidBranchName(reason: "branch path component is invalid")
        }
    }

    /// Validate a worktree filesystem path (non-empty, no NUL, no `..` traversal).
    public static func validateWorktreePath(_ path: String) throws {
        let trimmed = path.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty || trimmed.utf8.contains(0) {
            throw GitWriteDomainError.worktreePathInvalid(
                reason: "worktree path cannot be empty or contain NUL"
            )
        }
        let segments = trimmed.split(omittingEmptySubsequences: false) { $0 == "/" || $0 == "\\" }
        if segments.contains(where: { $0 == ".." }) {
            throw GitWriteDomainError.worktreePathInvalid(
                reason: "worktree path cannot contain parent traversal ('..')"
            )
        }
    }

    /// Validate commit preconditions against the current snapshot.
    public static func validateCommitDraft(_ draft: GitCommitDraft, snapshot: GitRepoSnapshot) throws {
        if snapshot.effectiveHasMergeConflicts {
            throw GitWriteDomainError.mergeConflict
        }
        let subject = draft.subject.trimmingCharacters(in: .whitespacesAndNewlines)
        if subject.isEmpty {
            throw GitWriteDomainError.emptyCommitMessage
        }
        let subjectChars = subject.unicodeScalars.count
        if subjectChars > MAX_COMMIT_SUBJECT_CHARS {
            throw GitWriteDomainError.commitMessageTooLong(actual: subjectChars, limit: MAX_COMMIT_SUBJECT_CHARS)
        }
        let bodyBytes = draft.body.utf8.count
        if bodyBytes > MAX_COMMIT_BODY_BYTES {
            throw GitWriteDomainError.commitMessageTooLong(actual: bodyBytes, limit: MAX_COMMIT_BODY_BYTES)
        }
        let hasStaged = snapshot.files.contains(where: \.staged)
        if !hasStaged && !draft.amend {
            throw GitWriteDomainError.noStagedFiles
        }
    }

    /// Deterministic 64-bit FNV-1a fingerprint matching Rust `git_write::validation::fnv1a_64`.
    public static func fnv1a64(_ input: String) -> UInt64 {
        var hash: UInt64 = 0xcbf2_9ce4_8422_2325
        for byte in input.utf8 {
            hash ^= UInt64(byte)
            hash = hash &* 0x0000_0100_0000_01b3
        }
        return hash
    }
}
