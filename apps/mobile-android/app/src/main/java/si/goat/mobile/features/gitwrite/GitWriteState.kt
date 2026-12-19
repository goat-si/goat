package si.goat.mobile.features.gitwrite

/** Load lifecycle for the Git Write surface. */
sealed interface GitWriteLoadState {
    data object Idle : GitWriteLoadState
    data object Loading : GitWriteLoadState
    data class Loaded(val snapshot: GitRepoSnapshot) : GitWriteLoadState
    data class Offline(val message: String) : GitWriteLoadState
    data class Failed(val message: String) : GitWriteLoadState
}

/** Transient action feedback shown in the status banner. */
sealed interface GitWriteFeedback {
    val message: String
    val isError: Boolean

    data class Success(override val message: String) : GitWriteFeedback {
        override val isError: Boolean = false
    }

    data class Error(override val message: String) : GitWriteFeedback {
        override val isError: Boolean = true
    }
}

/** Destructive intent paired with an issued single-use [GitConfirmationChallenge]. */
sealed interface PendingConfirmationIntent {
    data class Discard(val paths: List<String>) : PendingConfirmationIntent
    data class Stash(val message: String?, val includeUntracked: Boolean) : PendingConfirmationIntent
}

/** Active destructive confirmation dialog state including explicit affected targets and arming. */
data class ActiveConfirmationDialogState(
    val challenge: GitConfirmationChallenge,
    val intent: PendingConfirmationIntent,
    val isArmed: Boolean = false,
    val affectedPaths: List<String> = emptyList(),
    val branchName: String = "",
    val repoPath: String = "",
    val environmentId: String = "",
    val dialogErrorMessage: String? = null,
)

/** Picker sheet section between Branches and Worktrees. */
enum class GitWriteSheetTab(
    val label: String,
) {
    BRANCHES("Branches"),
    WORKTREES("Worktrees"),
}

/** Interactive form and presentation state for the branch & worktree sheet. */
data class BranchWorktreePickerState(
    val isPresented: Boolean = false,
    val selectedTab: GitWriteSheetTab = GitWriteSheetTab.BRANCHES,
    val newBranchName: String = "",
    val newBranchBaseRef: String = "",
    val checkoutNewBranch: Boolean = true,
    val newWorktreeBranch: String = "",
    val newWorktreePath: String = "",
    val newWorktreeBaseRef: String = "",
    val sheetErrorMessage: String? = null,
)

/** Immutable UI state snapshot emitted by [GitWriteViewModel]. */
data class GitWriteUiState(
    val loadState: GitWriteLoadState = GitWriteLoadState.Idle,
    val lastLoadedRepoPath: String? = null,
    val lastLoadedEnvironmentId: String? = null,
    val selectedStagePaths: Set<String> = emptySet(),
    val selectedUnstagePaths: Set<String> = emptySet(),
    val commitDraft: GitCommitDraft = GitCommitDraft(),
    val pickerState: BranchWorktreePickerState = BranchWorktreePickerState(),
    val stashMessage: String = "",
    val stashIncludeUntracked: Boolean = false,
    val activeConfirmation: ActiveConfirmationDialogState? = null,
    val isBusy: Boolean = false,
    val feedback: GitWriteFeedback? = null,
    val lastError: GitWriteDomainError? = null,
) {
    val snapshot: GitRepoSnapshot?
        get() = (loadState as? GitWriteLoadState.Loaded)?.snapshot

    val stagedFiles: List<GitWorkingFile>
        get() = snapshot?.stagedFiles.orEmpty()

    val unstagedFiles: List<GitWorkingFile>
        get() = snapshot?.unstagedFiles.orEmpty()

    val hasMergeConflicts: Boolean
        get() = snapshot?.effectiveHasMergeConflicts ?: false

    val commitSubjectCharCount: Int
        get() = commitDraft.subject.trim().let { it.codePointCount(0, it.length) }

    val commitValidationError: GitWriteDomainError?
        get() {
            val currentSnapshot = snapshot ?: return null
            return try {
                GitWriteValidation.validateCommitDraft(commitDraft, currentSnapshot)
                null
            } catch (error: GitWriteDomainError) {
                error
            } catch (error: Exception) {
                GitWriteDomainError.Domain(error.message ?: "Commit validation failed.")
            }
        }

    val commitValidationMessage: String?
        get() = commitValidationError?.message

    val canCommit: Boolean
        get() = !isBusy && snapshot != null && commitValidationError == null

    val isConfirmationArmed: Boolean
        get() = activeConfirmation?.isArmed ?: false
}

/** Pure deterministic validation and FNV-1a helpers mirroring Rust `git_write::validation`. */
object GitWriteValidation {
    private val forbiddenRefCodePoints: Set<Int> = setOf(
        '~'.code,
        '^'.code,
        ':'.code,
        '?'.code,
        '*'.code,
        '['.code,
        '\\'.code,
    )

    /** Validate a repository-relative file path (no empty, NUL, leading slash, drive prefix, `.`, `..`, or git pathspec magic). */
    fun validateRepoRelativePath(path: String) {
        if (path.isEmpty() || path.indexOf('\u0000') >= 0) {
            throw GitWriteDomainError.InvalidPath(path, "path is empty or contains NUL")
        }
        if (path.startsWith("/") || path.startsWith("\\")) {
            throw GitWriteDomainError.InvalidPath(path, "path must be repository-relative")
        }
        if (hasDrivePrefix(path)) {
            throw GitWriteDomainError.InvalidPath(path, "drive-prefixed paths are forbidden")
        }
        if (path.startsWith(":") ||
            path == "." ||
            path.startsWith("./") ||
            path.startsWith(".\\") ||
            path.any { it == '*' || it == '?' || it == '[' }
        ) {
            throw GitWriteDomainError.InvalidPath(
                path,
                "pathspec magic, glob wildcards, and current-dir paths are forbidden",
            )
        }
        val segments = path.split('/', '\\')
        if (segments.any { it.isEmpty() || it == "." || it == ".." }) {
            throw GitWriteDomainError.InvalidPath(
                path,
                "path contains empty, '.', or '..' traversal segments",
            )
        }
    }

    private fun hasDrivePrefix(path: String): Boolean {
        val bytes = path.encodeToByteArray()
        if (bytes.size < 2) return false
        val first = bytes[0].toInt() and 0xFF
        val isAsciiAlpha = (first in 65..90) || (first in 97..122)
        return isAsciiAlpha && bytes[1] == 58.toByte()
    }

    /** Validate a git branch or ref name per `git-check-ref-format` rules. */
    fun validateGitBranchName(name: String) {
        if (name.isEmpty() || name.encodeToByteArray().size > 255) {
            throw GitWriteDomainError.InvalidBranchName("branch name must be 1..=255 bytes")
        }
        if (name.startsWith("-") || name.startsWith("/") || name.endsWith("/")) {
            throw GitWriteDomainError.InvalidBranchName(
                "branch name cannot start with '-' or start/end with '/'",
            )
        }
        if (name.endsWith(".") || name.endsWith(".lock") || name == "@") {
            throw GitWriteDomainError.InvalidBranchName("branch name has forbidden suffix or '@'")
        }
        if (name.contains("..") || name.contains("//") || name.contains("@{")) {
            throw GitWriteDomainError.InvalidBranchName("branch name contains forbidden sequence")
        }
        var index = 0
        while (index < name.length) {
            val codePoint = name.codePointAt(index)
            if (Character.getType(codePoint) == Character.CONTROL.toInt() ||
                Character.isWhitespace(codePoint) ||
                Character.isSpaceChar(codePoint) ||
                codePoint in forbiddenRefCodePoints
            ) {
                throw GitWriteDomainError.InvalidBranchName(
                    "branch name contains invalid git ref characters",
                )
            }
            index += Character.charCount(codePoint)
        }
        val segments = name.split('/')
        if (segments.any { it.isEmpty() || it.startsWith(".") || it.endsWith(".lock") }) {
            throw GitWriteDomainError.InvalidBranchName("branch path component is invalid")
        }
    }

    /** Validate a worktree filesystem path (non-empty, no NUL, no `..` traversal). */
    fun validateWorktreePath(path: String) {
        val trimmed = path.trim()
        if (trimmed.isEmpty() || trimmed.indexOf('\u0000') >= 0) {
            throw GitWriteDomainError.WorktreePathInvalid(
                "worktree path cannot be empty or contain NUL",
            )
        }
        val segments = trimmed.split('/', '\\')
        if (segments.any { it == ".." }) {
            throw GitWriteDomainError.WorktreePathInvalid(
                "worktree path cannot contain parent traversal ('..')",
            )
        }
    }

    /** Validate commit preconditions against the current snapshot. */
    fun validateCommitDraft(draft: GitCommitDraft, snapshot: GitRepoSnapshot) {
        if (snapshot.effectiveHasMergeConflicts) {
            throw GitWriteDomainError.MergeConflict
        }
        val subject = draft.subject.trim()
        if (subject.isEmpty()) {
            throw GitWriteDomainError.EmptyCommitMessage
        }
        val subjectChars = subject.codePointCount(0, subject.length)
        if (subjectChars > MAX_COMMIT_SUBJECT_CHARS) {
            throw GitWriteDomainError.CommitMessageTooLong(
                actual = subjectChars,
                limit = MAX_COMMIT_SUBJECT_CHARS,
            )
        }
        val bodyBytes = draft.body.encodeToByteArray().size
        if (bodyBytes > MAX_COMMIT_BODY_BYTES) {
            throw GitWriteDomainError.CommitMessageTooLong(
                actual = bodyBytes,
                limit = MAX_COMMIT_BODY_BYTES,
            )
        }
        val hasStaged = snapshot.files.any { it.staged }
        if (!hasStaged && !draft.amend) {
            throw GitWriteDomainError.NoStagedFiles
        }
    }

    /** Deterministic 64-bit unsigned FNV-1a fingerprint matching Rust `git_write::validation::fnv1a_64`. */
    fun fnv1a64(input: String): ULong {
        var hash: ULong = 0xcbf29ce484222325uL
        for (byte in input.encodeToByteArray()) {
            hash = hash xor byte.toUByte().toULong()
            hash *= 0x00000100000001b3uL
        }
        return hash
    }
}
