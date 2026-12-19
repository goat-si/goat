package si.goat.mobile.features.gitwrite

import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

/** Maximum allowed Unicode scalar characters in a commit subject line (mirrors Rust `MAX_COMMIT_SUBJECT_CHARS`). */
const val MAX_COMMIT_SUBJECT_CHARS: Int = 500

/** Maximum allowed UTF-8 bytes in a commit body (mirrors Rust `MAX_COMMIT_BODY_BYTES`). */
const val MAX_COMMIT_BODY_BYTES: Int = 65_536

/** Validity window in milliseconds for a single-use destructive confirmation challenge (mirrors Rust `CONFIRMATION_TTL_MS`). */
const val CONFIRMATION_TTL_MS: Long = 60_000L

private const val MAX_PENDING_CONFIRMATIONS: Int = 32

/** Mutating Git command category mirroring Rust `M1-H2` `FfiGitWriteAction`. */
enum class GitWriteAction(val rawValue: String, val displayTitle: String) {
    STAGE("stage", "Stage files"),
    UNSTAGE("unstage", "Unstage files"),
    COMMIT("commit", "Commit"),
    CHECKOUT_BRANCH("checkoutBranch", "Checkout branch"),
    CREATE_BRANCH("createBranch", "Create branch"),
    DISCARD_CHANGES("discardChanges", "Discard changes"),
    STASH("stash", "Stash working tree"),
    CREATE_WORKTREE("createWorktree", "Create worktree"),
    SWITCH_WORKTREE("switchWorktree", "Switch worktree"),
    ;

    /** Whether this action is destructive and requires a single-use confirmation fence. */
    val requiresConfirmation: Boolean get() = this == DISCARD_CHANGES || this == STASH
}

/** Working-tree file status classification mirroring Rust `GitFileStatus`. */
enum class GitFileStatus(val rawValue: String, val shortBadge: String, val accessibilityTitle: String) {
    MODIFIED("modified", "M", "Modified"),
    ADDED("added", "A", "Added"),
    DELETED("deleted", "D", "Deleted"),
    RENAMED("renamed", "R", "Renamed"),
    UNTRACKED("untracked", "U", "Untracked"),
    CONFLICTED("conflicted", "!", "Conflicted"),
}

/** One file tracked in the working tree snapshot. */
data class GitWorkingFile(
    val path: String,
    val status: GitFileStatus,
    val staged: Boolean,
    val unstaged: Boolean,
    val untracked: Boolean,
    val conflicted: Boolean,
) {
    val id: String get() = path
}

/** Summary of an attached git worktree. */
data class GitWorktreeSummary(
    val path: String,
    val branch: String,
    val headSha: String,
    val isCurrent: Boolean,
) {
    val id: String get() = path
}

/** Point-in-time working tree snapshot hydrated from host RPC. */
data class GitRepoSnapshot(
    val environmentId: String,
    val repoPath: String,
    val currentBranch: String,
    val hasMergeConflicts: Boolean,
    val files: List<GitWorkingFile>,
    val branches: List<String>,
    val worktrees: List<GitWorktreeSummary>,
) {
    val effectiveHasMergeConflicts: Boolean
        get() = hasMergeConflicts || files.any { it.conflicted || it.status == GitFileStatus.CONFLICTED }

    val stagedFiles: List<GitWorkingFile>
        get() = files.filter { it.staged }.sortedBy { it.path }

    val unstagedFiles: List<GitWorkingFile>
        get() = files.filter { it.unstaged || it.untracked }.sortedBy { it.path }

    companion object {
        val previewDefault: GitRepoSnapshot = GitRepoSnapshot(
            environmentId = "env-mac-studio",
            repoPath = "/Users/dev/goat",
            currentBranch = "feat/m4b-git-write",
            hasMergeConflicts = false,
            files = listOf(
                GitWorkingFile(
                    path = "apps/mobile-android/app/src/main/java/si/goat/mobile/features/gitwrite/GitWriteScreen.kt",
                    status = GitFileStatus.MODIFIED, staged = true, unstaged = false, untracked = false, conflicted = false,
                ),
                GitWorkingFile(
                    path = "crates/goat2-client-core/src/domains/git_write/store.rs",
                    status = GitFileStatus.MODIFIED, staged = false, unstaged = true, untracked = false, conflicted = false,
                ),
                GitWorkingFile(
                    path = "apps/mobile-android/app/src/test/java/si/goat/mobile/features/M4BGitWriteTests.kt",
                    status = GitFileStatus.UNTRACKED, staged = false, unstaged = false, untracked = true, conflicted = false,
                ),
            ),
            branches = listOf("feat/m4b-git-write", "goat2", "main"),
            worktrees = listOf(
                GitWorktreeSummary("/Users/dev/goat", "feat/m4b-git-write", "a1b2c3d", isCurrent = true),
                GitWorktreeSummary("/Users/dev/goat-review", "goat2", "e4f5a6b", isCurrent = false),
            ),
        )
    }
}

/** Draft commit inputs validated before building or dispatching a `git.commit` operation. */
data class GitCommitDraft(
    val subject: String = "",
    val body: String = "",
    val amend: Boolean = false,
)

/** Single-use confirmation challenge issued for destructive operations (`DISCARD_CHANGES`, `STASH`). */
data class GitConfirmationChallenge(
    val token: String,
    val action: GitWriteAction,
    val targetSummary: String,
    val issuedAtMs: Long,
    val expiresAtMs: Long,
) {
    val tokenPrefix: String get() = token.take(16)

    fun remainingSeconds(atNowMs: Long): Int {
        if (atNowMs < issuedAtMs || atNowMs > expiresAtMs) return 0
        val remainingMs = expiresAtMs - atNowMs
        return if (remainingMs > Long.MAX_VALUE - 999L) (remainingMs / 1000L).toInt() else ((remainingMs + 999L) / 1000L).toInt()
    }
}

/** Typed error surface mirroring Rust `GitWriteDomainError` plus `Offline`. */
sealed class GitWriteDomainError(override val message: String) : Exception(message) {
    data object MergeConflict : GitWriteDomainError("Git write rejected: working tree has unresolved conflicts.")
    data object EmptyCommitMessage : GitWriteDomainError("Git commit message cannot be empty.")
    data class CommitMessageTooLong(val actual: Int, val limit: Int) :
        GitWriteDomainError("Git commit message exceeds limit ($actual > $limit).")
    data object NoStagedFiles : GitWriteDomainError("Git commit rejected: no staged files.")
    data class EmptySelection(val action: GitWriteAction) :
        GitWriteDomainError("Git selection is empty for action ${action.rawValue}.")
    data class ConfirmationRequired(val action: GitWriteAction, val target: String) :
        GitWriteDomainError("Destructive git action ${action.rawValue} requires explicit confirmation for $target.")
    data object InvalidConfirmationToken : GitWriteDomainError("Invalid or mismatched confirmation token.")
    data object ConfirmationExpired : GitWriteDomainError("Confirmation token expired.")
    data class InvalidBranchName(val reason: String) : GitWriteDomainError("Invalid git branch name: $reason.")
    data class BranchAlreadyExists(val branch: String) : GitWriteDomainError("Branch '$branch' already exists.")
    data class InvalidPath(val path: String, val reason: String) :
        GitWriteDomainError("Invalid repository path '$path': $reason.")
    data class WorktreePathInvalid(val reason: String) : GitWriteDomainError("Invalid worktree path: $reason.")
    data class EnvironmentMismatch(val expected: String, val actual: String) :
        GitWriteDomainError("Snapshot environment '$actual' does not match store environment '$expected'.")
    data class Domain(val detail: String) : GitWriteDomainError(detail)
    data class Offline(val detail: String) : GitWriteDomainError(detail)
}

/** Strictly typed async client seam for the Git Write domain. */
interface GitWriteClient {
    suspend fun loadSnapshot(): GitRepoSnapshot
    suspend fun stage(paths: List<String>): GitRepoSnapshot
    suspend fun unstage(paths: List<String>): GitRepoSnapshot
    suspend fun commit(draft: GitCommitDraft): GitRepoSnapshot
    suspend fun checkoutBranch(name: String): GitRepoSnapshot
    suspend fun createBranch(name: String, baseRef: String? = null, checkout: Boolean): GitRepoSnapshot
    suspend fun switchWorktree(path: String): GitRepoSnapshot
    suspend fun createWorktree(branch: String, worktreePath: String, baseRef: String? = null): GitRepoSnapshot
    suspend fun requestConfirmation(action: GitWriteAction, targets: List<String>, nowMs: Long): GitConfirmationChallenge
    suspend fun discardChanges(paths: List<String>, confirmationToken: String?, nowMs: Long): GitRepoSnapshot
    suspend fun stash(message: String?, includeUntracked: Boolean, confirmationToken: String?, nowMs: Long): GitRepoSnapshot
}

/** Deterministic Mutex-safe in-memory client enforcing every Rust `M1-H2` validation and single-use confirmation rule. */
class PreviewGitWriteClient(
    initialSnapshot: GitRepoSnapshot = GitRepoSnapshot.previewDefault,
    initialOffline: Boolean = false,
) : GitWriteClient {
    private data class PendingConfirmation(
        val environmentId: String,
        val repoPath: String,
        val action: GitWriteAction,
        val targetFingerprint: String,
        val issuedAtMs: Long,
        val expiresAtMs: Long,
    )

    private val mutex = Mutex()
    private var snapshot: GitRepoSnapshot = initialSnapshot
    private var isOffline: Boolean = initialOffline
    private val pendingConfirmations = mutableMapOf<String, PendingConfirmation>()
    private var nextSeq: ULong = 0uL

    suspend fun setOffline(offline: Boolean) = mutex.withLock { isOffline = offline }

    override suspend fun loadSnapshot(): GitRepoSnapshot = mutex.withLock {
        ensureOnline()
        snapshot
    }

    override suspend fun stage(paths: List<String>): GitRepoSnapshot = mutex.withLock {
        ensureOnline()
        if (paths.isEmpty()) throw GitWriteDomainError.EmptySelection(GitWriteAction.STAGE)
        val byPath = snapshot.files.associateBy { it.path }
        for (path in paths) {
            GitWriteValidation.validateRepoRelativePath(path)
            val file = byPath[path] ?: throw GitWriteDomainError.InvalidPath(path, "path is not in working tree")
            if (!file.unstaged && !file.untracked) {
                throw GitWriteDomainError.InvalidPath(path, "path has no unstaged changes")
            }
        }
        val targets = paths.toSet()
        val updated = snapshot.files.map { file ->
            if (file.path in targets) {
                file.copy(
                    status = if (file.status == GitFileStatus.UNTRACKED) GitFileStatus.ADDED else file.status,
                    staged = true, unstaged = false, untracked = false,
                )
            } else {
                file
            }
        }
        snapshot = rebuildingSnapshot(files = updated)
        snapshot
    }

    override suspend fun unstage(paths: List<String>): GitRepoSnapshot = mutex.withLock {
        ensureOnline()
        if (paths.isEmpty()) throw GitWriteDomainError.EmptySelection(GitWriteAction.UNSTAGE)
        val byPath = snapshot.files.associateBy { it.path }
        for (path in paths) {
            GitWriteValidation.validateRepoRelativePath(path)
            val file = byPath[path] ?: throw GitWriteDomainError.InvalidPath(path, "path is not in working tree")
            if (!file.staged) throw GitWriteDomainError.InvalidPath(path, "path is not staged")
        }
        val targets = paths.toSet()
        val updated = snapshot.files.map { file ->
            when {
                file.path !in targets -> file
                file.status == GitFileStatus.ADDED ->
                    file.copy(status = GitFileStatus.UNTRACKED, staged = false, unstaged = false, untracked = true)
                else -> file.copy(staged = false, unstaged = true)
            }
        }
        snapshot = rebuildingSnapshot(files = updated)
        snapshot
    }

    override suspend fun commit(draft: GitCommitDraft): GitRepoSnapshot = mutex.withLock {
        ensureOnline()
        GitWriteValidation.validateCommitDraft(draft, snapshot)
        val remaining = snapshot.files.mapNotNull { file ->
            when {
                !file.staged -> file
                !file.unstaged && !file.untracked -> null
                else -> file.copy(staged = false)
            }
        }
        snapshot = rebuildingSnapshot(files = remaining)
        snapshot
    }

    override suspend fun checkoutBranch(name: String): GitRepoSnapshot = mutex.withLock {
        ensureOnline()
        if (snapshot.effectiveHasMergeConflicts) throw GitWriteDomainError.MergeConflict
        GitWriteValidation.validateGitBranchName(name)
        val branches = (snapshot.branches + name).toSortedSet().toList()
        val worktrees = snapshot.worktrees.map { wt -> if (wt.isCurrent) wt.copy(branch = name) else wt }
        snapshot = rebuildingSnapshot(currentBranch = name, branches = branches, worktrees = worktrees)
        snapshot
    }

    override suspend fun createBranch(name: String, baseRef: String?, checkout: Boolean): GitRepoSnapshot =
        mutex.withLock {
            ensureOnline()
            GitWriteValidation.validateGitBranchName(name)
            if (name in snapshot.branches) throw GitWriteDomainError.BranchAlreadyExists(name)
            if (baseRef != null) GitWriteValidation.validateGitBranchName(baseRef)
            if (checkout && snapshot.effectiveHasMergeConflicts) throw GitWriteDomainError.MergeConflict
            val branches = (snapshot.branches + name).toSortedSet().toList()
            val nextBranch = if (checkout) name else snapshot.currentBranch
            val worktrees = snapshot.worktrees.map { wt ->
                if (checkout && wt.isCurrent) wt.copy(branch = name) else wt
            }
            snapshot = rebuildingSnapshot(currentBranch = nextBranch, branches = branches, worktrees = worktrees)
            snapshot
        }

    override suspend fun switchWorktree(path: String): GitRepoSnapshot = mutex.withLock {
        ensureOnline()
        GitWriteValidation.validateWorktreePath(path)
        if (path != snapshot.repoPath) pendingConfirmations.clear()
        var targetBranch = snapshot.currentBranch
        var found = false
        val updatedWorktrees = snapshot.worktrees.map { wt ->
            if (wt.path == path) {
                found = true
                targetBranch = wt.branch
                wt.copy(isCurrent = true)
            } else {
                wt.copy(isCurrent = false)
            }
        }.toMutableList()
        if (!found) {
            updatedWorktrees.add(GitWorktreeSummary(path, targetBranch, "0000000", isCurrent = true))
        }
        snapshot = rebuildingSnapshot(repoPath = path, currentBranch = targetBranch, worktrees = updatedWorktrees)
        snapshot
    }

    override suspend fun createWorktree(branch: String, worktreePath: String, baseRef: String?): GitRepoSnapshot =
        mutex.withLock {
            ensureOnline()
            GitWriteValidation.validateGitBranchName(branch)
            GitWriteValidation.validateWorktreePath(worktreePath)
            if (baseRef != null) GitWriteValidation.validateGitBranchName(baseRef)
            val branches = (snapshot.branches + branch).toSortedSet().toList()
            val worktrees = if (snapshot.worktrees.any { it.path == worktreePath }) {
                snapshot.worktrees
            } else {
                snapshot.worktrees + GitWorktreeSummary(worktreePath, branch, "9f3c1b2", isCurrent = false)
            }
            snapshot = rebuildingSnapshot(branches = branches, worktrees = worktrees)
            snapshot
        }

    override suspend fun requestConfirmation(
        action: GitWriteAction,
        targets: List<String>,
        nowMs: Long,
    ): GitConfirmationChallenge = mutex.withLock {
        ensureOnline()
        if (!action.requiresConfirmation) throw GitWriteDomainError.InvalidConfirmationToken
        val canonicalFp: String
        val summary: String
        when (action) {
            GitWriteAction.DISCARD_CHANGES -> {
                if (targets.isEmpty()) throw GitWriteDomainError.EmptySelection(action)
                for (path in targets) GitWriteValidation.validateRepoRelativePath(path)
                val canonical = targets.toSortedSet().toList()
                canonicalFp = "discard:${canonical.joinToString("\u0000")}"
                summary = "discard ${canonical.size} file(s)"
            }
            GitWriteAction.STASH -> {
                val includeUntracked = "include_untracked" in targets
                canonicalFp = "stash:untracked=$includeUntracked"
                summary = if (includeUntracked) "stash working tree + untracked files" else "stash working tree changes"
            }
            else -> throw GitWriteDomainError.InvalidConfirmationToken
        }

        pruneExpiredConfirmations(nowMs)
        if (pendingConfirmations.size >= MAX_PENDING_CONFIRMATIONS) {
            pendingConfirmations.keys.minOrNull()?.let { pendingConfirmations.remove(it) }
        }
        nextSeq = if (nextSeq == ULong.MAX_VALUE) ULong.MAX_VALUE else nextSeq + 1uL
        val digest = GitWriteValidation.fnv1a64("${snapshot.environmentId}:${snapshot.repoPath}:$nextSeq:$nowMs:$canonicalFp")
        val token = "gitc_${nextSeq}_${digest.toString(16).padStart(16, '0')}"
        val expiresAtMs = if (nowMs > Long.MAX_VALUE - CONFIRMATION_TTL_MS) Long.MAX_VALUE else nowMs + CONFIRMATION_TTL_MS
        pendingConfirmations[token] = PendingConfirmation(
            snapshot.environmentId, snapshot.repoPath, action, canonicalFp, nowMs, expiresAtMs,
        )
        GitConfirmationChallenge(token, action, summary, nowMs, expiresAtMs)
    }

    override suspend fun discardChanges(
        paths: List<String>,
        confirmationToken: String?,
        nowMs: Long,
    ): GitRepoSnapshot = mutex.withLock {
        ensureOnline()
        if (paths.isEmpty()) throw GitWriteDomainError.EmptySelection(GitWriteAction.DISCARD_CHANGES)
        for (path in paths) GitWriteValidation.validateRepoRelativePath(path)
        val canonical = paths.toSortedSet().toList()
        consumeConfirmation(
            GitWriteAction.DISCARD_CHANGES,
            "discard:${canonical.joinToString("\u0000")}",
            "discard ${canonical.size} file(s)",
            confirmationToken,
            nowMs,
        )
        val targetSet = canonical.toSet()
        val remaining = snapshot.files.mapNotNull { file ->
            when {
                file.path !in targetSet -> file
                !file.staged -> null
                else -> file.copy(staged = true, unstaged = false, untracked = false, conflicted = false)
            }
        }
        snapshot = rebuildingSnapshot(files = remaining)
        snapshot
    }

    override suspend fun stash(
        message: String?,
        includeUntracked: Boolean,
        confirmationToken: String?,
        nowMs: Long,
    ): GitRepoSnapshot = mutex.withLock {
        ensureOnline()
        if (snapshot.effectiveHasMergeConflicts) throw GitWriteDomainError.MergeConflict
        val summary = if (includeUntracked) "stash working tree + untracked files" else "stash working tree changes"
        consumeConfirmation(
            GitWriteAction.STASH,
            "stash:untracked=$includeUntracked",
            summary,
            confirmationToken,
            nowMs,
        )
        val remaining = snapshot.files.filter { !includeUntracked && it.untracked && !it.staged && !it.unstaged }
        snapshot = rebuildingSnapshot(files = remaining)
        snapshot
    }

    private fun ensureOnline() {
        if (isOffline) throw GitWriteDomainError.Offline("Host is offline. Reconnect to run Git write actions.")
    }

    private fun consumeConfirmation(
        action: GitWriteAction,
        expectedFp: String,
        targetSummary: String,
        token: String?,
        nowMs: Long,
    ) {
        val trimmed = token?.trim().orEmpty()
        if (trimmed.isEmpty()) throw GitWriteDomainError.ConfirmationRequired(action, targetSummary)
        val pending = pendingConfirmations[trimmed] ?: throw GitWriteDomainError.InvalidConfirmationToken
        if (nowMs < pending.issuedAtMs || nowMs > pending.expiresAtMs) {
            pendingConfirmations.remove(trimmed)
            throw GitWriteDomainError.ConfirmationExpired
        }
        if (pending.environmentId != snapshot.environmentId ||
            pending.repoPath != snapshot.repoPath ||
            pending.action != action ||
            pending.targetFingerprint != expectedFp
        ) {
            throw GitWriteDomainError.InvalidConfirmationToken
        }
        pendingConfirmations.remove(trimmed)
    }

    private fun pruneExpiredConfirmations(nowMs: Long) {
        pendingConfirmations.entries.removeAll { (_, p) -> nowMs < p.issuedAtMs || nowMs > p.expiresAtMs }
    }

    private fun rebuildingSnapshot(
        repoPath: String = snapshot.repoPath,
        currentBranch: String = snapshot.currentBranch,
        files: List<GitWorkingFile> = snapshot.files,
        branches: List<String> = snapshot.branches,
        worktrees: List<GitWorktreeSummary> = snapshot.worktrees,
    ): GitRepoSnapshot {
        val hasConflicts = snapshot.hasMergeConflicts ||
            files.any { it.conflicted || it.status == GitFileStatus.CONFLICTED }
        return GitRepoSnapshot(
            snapshot.environmentId, repoPath, currentBranch, hasConflicts, files, branches, worktrees,
        )
    }
}
