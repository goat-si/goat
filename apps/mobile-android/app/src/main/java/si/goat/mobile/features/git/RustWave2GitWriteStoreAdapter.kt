package si.goat.mobile.features.git

import java.util.TreeMap
import java.util.TreeSet
import si.goat.mobile.core.ffi.Wave2DirectGitAndPrUniFfi

/** Exact UniFFI mirrors for `crates/goat2-client-ffi/src/domains_parity_ffi/git_write.rs` + `rpc_ffi/types.rs`. */
enum class FfiGitWriteAction {
    STAGE, UNSTAGE, COMMIT, CHECKOUT_BRANCH, CREATE_BRANCH, DISCARD_CHANGES, STASH, CREATE_WORKTREE, SWITCH_WORKTREE;
    fun requiresConfirmation(): Boolean = this == DISCARD_CHANGES || this == STASH
}

enum class FfiGitFileStatus { MODIFIED, ADDED, DELETED, RENAMED, UNTRACKED, CONFLICTED }

data class FfiGitWorkingFile(val path: String, val status: FfiGitFileStatus, val staged: Boolean, val unstaged: Boolean, val untracked: Boolean, val conflicted: Boolean)
data class FfiGitWorktreeSummary(val path: String, val branch: String, val headSha: String, val isCurrent: Boolean)
data class FfiGitRepoSnapshot(
    val environmentId: String, val repoPath: String, val currentBranch: String, val hasMergeConflicts: Boolean,
    val files: List<FfiGitWorkingFile>, val branches: List<String>, val worktrees: List<FfiGitWorktreeSummary>,
)
data class FfiGitCommitDraft(val subject: String = "", val body: String = "", val amend: Boolean = false)
data class FfiGitConfirmationChallenge(val token: String, val action: FfiGitWriteAction, val targetSummary: String, val issuedAtMs: Long, val expiresAtMs: Long)
data class FfiGitRpcRequestSpec(val environmentId: String, val method: String, val paramsJson: String, val timeoutMs: Long? = null)
data class FfiGitWriteChangeBatch(val fromRevision: Long, val revision: Long, val changes: List<FfiGitWriteChange>, val hasMore: Boolean)

sealed interface FfiGitWriteChange {
    data class SnapshotHydrated(val currentBranch: String, val fileCount: Long, val hasMergeConflicts: Boolean) : FfiGitWriteChange
    data class SelectionUpdated(val stageCount: Long, val unstageCount: Long) : FfiGitWriteChange
    data class CommitDraftUpdated(val hasSubject: Boolean, val amend: Boolean) : FfiGitWriteChange
    data class ConfirmationIssued(val action: FfiGitWriteAction, val targetSummary: String, val expiresAtMs: Long) : FfiGitWriteChange
    data class ConfirmationConsumed(val action: FfiGitWriteAction) : FfiGitWriteChange
    data class RequestBuilt(val action: FfiGitWriteAction, val method: String) : FfiGitWriteChange
}

/** R8-safe, zero-reflection contract matching `expo.modules.goatpenrs.core.GitWriteStoreHandle`. */
interface RustGitWriteStoreBinding {
    fun applySnapshot(snapshot: FfiGitRepoSnapshot): Result<Unit>
    fun selectForStage(paths: List<String>): Result<Unit>
    fun selectForUnstage(paths: List<String>): Result<Unit>
    fun toggleStageSelection(path: String): Result<Boolean>
    fun clearSelections(): Result<Unit>
    fun setCommitDraft(subject: String, body: String, amend: Boolean): Result<Unit>
    fun commitDraft(): Result<FfiGitCommitDraft>
    fun buildStageRequest(): Result<FfiGitRpcRequestSpec>
    fun buildUnstageRequest(): Result<FfiGitRpcRequestSpec>
    fun buildCommitRequest(): Result<FfiGitRpcRequestSpec>
    fun buildCreateBranchRequest(branch: String, baseRef: String?, checkout: Boolean): Result<FfiGitRpcRequestSpec>
    fun buildCheckoutBranchRequest(branch: String): Result<FfiGitRpcRequestSpec>
    fun buildCreateWorktreeRequest(branch: String, worktreePath: String, baseRef: String?): Result<FfiGitRpcRequestSpec>
    fun buildSwitchWorktreeRequest(worktreePath: String): Result<FfiGitRpcRequestSpec>
    fun requestConfirmation(action: FfiGitWriteAction, targets: List<String>, nowMs: Long): Result<FfiGitConfirmationChallenge>
    fun buildDiscardRequest(paths: List<String>, confirmationToken: String?, nowMs: Long): Result<FfiGitRpcRequestSpec>
    fun buildStashRequest(message: String?, includeUntracked: Boolean, confirmationToken: String?, nowMs: Long): Result<FfiGitRpcRequestSpec>
    fun drainChanges(byteBudget: Long): Result<FfiGitWriteChangeBatch>
}

/**
 * Domain-local R8-safe adapter for Rust `GitWriteStoreHandle` via direct compile-time UniFFI
 * bindings (`Wave2DirectGitAndPrUniFfi`) with JVM-only `LinkageError` fallback.
 */
class RustWave2GitWriteStoreAdapter private constructor(
    private val binding: RustGitWriteStoreBinding,
) : RustGitWriteStoreBinding by binding {

    companion object {
        const val CONFIRMATION_TTL_MS: Long = 60_000L
        const val MAX_COMMIT_SUBJECT_CHARS: Int = 200
        const val MAX_COMMIT_BODY_BYTES: Int = 65_536

        private val defaultBindingFactory: (String, String) -> RustGitWriteStoreBinding = { envId, repoPath ->
            Wave2DirectGitAndPrUniFfi.createGitWriteStore(envId, repoPath)
                ?: LocalGitWriteStoreBinding(envId, repoPath)
        }

        @Volatile
        private var bindingFactory: (String, String) -> RustGitWriteStoreBinding = defaultBindingFactory

        fun create(environmentId: String, repoPath: String): RustWave2GitWriteStoreAdapter =
            RustWave2GitWriteStoreAdapter(bindingFactory(environmentId, repoPath))
        fun installDirectFactory(factory: (String, String) -> RustGitWriteStoreBinding) { bindingFactory = factory }
        internal fun resetBindingFactoryForTests() { bindingFactory = defaultBindingFactory }

        fun validateRepoRelativePath(path: String): Result<Unit> = runCatching {
            require(path.isNotEmpty() && '\u0000' !in path) { "path is empty or contains NUL" }
            require(!path.startsWith('/') && !path.startsWith('\\')) { "path must be repository-relative" }
            require(!(path.length >= 2 && path[0].isLetter() && path[1] == ':')) { "drive-prefixed paths are forbidden" }
            require(!path.startsWith(':') && path != "." && !path.startsWith("./") && !path.startsWith(".\\") && path.none { it in "*?[" }) {
                "pathspec magic, glob wildcards, and current-dir paths are forbidden"
            }
            require(path.split('/', '\\').none { it.isEmpty() || it == "." || it == ".." }) { "path contains invalid traversal segments" }
        }

        fun validateGitBranchName(name: String): Result<Unit> = runCatching {
            require(name.isNotEmpty() && name.toByteArray(Charsets.UTF_8).size <= 255) { "branch name must be 1..=255 bytes" }
            require(!name.startsWith('-') && !name.startsWith('/') && !name.endsWith('/')) { "branch name has forbidden edge character" }
            require(!name.endsWith('.') && !name.endsWith(".lock") && name != "@") { "branch name has forbidden suffix or '@'" }
            require(".." !in name && "//" !in name && "@{" !in name) { "branch name contains forbidden sequence" }
            require(name.none { it.isISOControl() || it.isWhitespace() || it in "~^:?*[\\" }) { "branch name contains invalid git ref characters" }
            require(name.split('/').none { it.isEmpty() || it.startsWith('.') || it.endsWith(".lock") }) { "branch path component is invalid" }
        }

        fun validateWorktreePath(path: String): Result<Unit> = runCatching {
            val trimmed = path.trim()
            require(trimmed.isNotEmpty() && '\u0000' !in trimmed) { "worktree path cannot be empty or contain NUL" }
            require(trimmed.split('/', '\\').none { it == ".." }) { "worktree path cannot contain parent traversal ('..')" }
        }
    }
}

private class LocalGitWriteStoreBinding(private val environmentId: String, private var repoPath: String) : RustGitWriteStoreBinding {
    private data class PendingConf(val envId: String, val repo: String, val action: FfiGitWriteAction, val fp: String, val issuedAt: Long, val expiresAt: Long)

    private val lock = Any()
    private val files = TreeMap<String, FfiGitWorkingFile>()
    private val branches = TreeSet<String>()
    private val stageSel = TreeSet<String>()
    private val unstageSel = TreeSet<String>()
    private val confirmations = TreeMap<String, PendingConf>()
    private val pendingChanges = ArrayDeque<Pair<Long, FfiGitWriteChange>>()
    private var draft = FfiGitCommitDraft()
    private var hasMergeConflicts = false
    private var confirmSeq = 0L; private var rev = 0L; private var deliveredRev = 0L

    override fun applySnapshot(snapshot: FfiGitRepoSnapshot) = synchronized(lock) {
        runCatching {
            require(snapshot.environmentId == environmentId) { "EnvironmentMismatch: expected $environmentId, got ${snapshot.environmentId}" }
            if (snapshot.repoPath != repoPath) {
                confirmations.clear(); stageSel.clear(); unstageSel.clear(); draft = FfiGitCommitDraft(); repoPath = snapshot.repoPath
            }
            hasMergeConflicts = snapshot.hasMergeConflicts || snapshot.files.any { it.conflicted || it.status == FfiGitFileStatus.CONFLICTED }
            files.clear(); snapshot.files.forEach { files[it.path] = it }
            branches.clear(); branches.addAll(snapshot.branches)
            stageSel.retainAll { p -> files[p]?.let { it.unstaged || it.untracked } == true }
            unstageSel.retainAll { p -> files[p]?.staged == true }
            pushChange(FfiGitWriteChange.SnapshotHydrated(snapshot.currentBranch, files.size.toLong(), hasMergeConflicts))
        }
    }

    override fun selectForStage(paths: List<String>) = synchronized(lock) {
        runCatching {
            val validated = validatePathsFor(paths, forStage = true)
            stageSel.addAll(validated); pushChange(FfiGitWriteChange.SelectionUpdated(stageSel.size.toLong(), unstageSel.size.toLong()))
        }
    }

    override fun selectForUnstage(paths: List<String>) = synchronized(lock) {
        runCatching {
            val validated = validatePathsFor(paths, forStage = false)
            unstageSel.addAll(validated); pushChange(FfiGitWriteChange.SelectionUpdated(stageSel.size.toLong(), unstageSel.size.toLong()))
        }
    }

    override fun toggleStageSelection(path: String) = synchronized(lock) {
        runCatching {
            RustWave2GitWriteStoreAdapter.validateRepoRelativePath(path).getOrThrow()
            if (stageSel.remove(path)) { pushChange(FfiGitWriteChange.SelectionUpdated(stageSel.size.toLong(), unstageSel.size.toLong())); return@runCatching false }
            val file = files[path] ?: error("path is not in working tree: $path")
            require(file.unstaged || file.untracked) { "path has no unstaged changes: $path" }
            stageSel.add(path); pushChange(FfiGitWriteChange.SelectionUpdated(stageSel.size.toLong(), unstageSel.size.toLong())); true
        }
    }

    override fun clearSelections() = synchronized(lock) {
        stageSel.clear(); unstageSel.clear(); pushChange(FfiGitWriteChange.SelectionUpdated(0L, 0L)); Result.success(Unit)
    }

    override fun setCommitDraft(subject: String, body: String, amend: Boolean) = synchronized(lock) {
        draft = FfiGitCommitDraft(subject, body, amend); pushChange(FfiGitWriteChange.CommitDraftUpdated(subject.trim().isNotEmpty(), amend)); Result.success(Unit)
    }

    override fun commitDraft() = synchronized(lock) { Result.success(draft) }

    override fun buildStageRequest() = synchronized(lock) {
        runCatching { require(stageSel.isNotEmpty()) { "EmptySelection: Stage" }; buildSpec(FfiGitWriteAction.STAGE, "git.stage", jsonObj("repoPath" to jStr(repoPath), "paths" to jArr(stageSel))) }
    }

    override fun buildUnstageRequest() = synchronized(lock) {
        runCatching { require(unstageSel.isNotEmpty()) { "EmptySelection: Unstage" }; buildSpec(FfiGitWriteAction.UNSTAGE, "git.unstage", jsonObj("repoPath" to jStr(repoPath), "paths" to jArr(unstageSel))) }
    }

    override fun buildCommitRequest() = synchronized(lock) {
        runCatching {
            require(!hasMergeConflicts) { "MergeConflict" }
            val subject = draft.subject.trim()
            require(subject.isNotEmpty()) { "EmptyCommitMessage" }
            require(subject.codePointCount(0, subject.length) <= RustWave2GitWriteStoreAdapter.MAX_COMMIT_SUBJECT_CHARS) { "CommitMessageTooLong" }
            require(draft.body.toByteArray(Charsets.UTF_8).size <= RustWave2GitWriteStoreAdapter.MAX_COMMIT_BODY_BYTES) { "CommitMessageTooLong" }
            require(files.values.any { it.staged } || draft.amend) { "NoStagedFiles" }
            val body = draft.body.trimEnd()
            val fullMsg = if (body.isEmpty()) subject else "$subject\n\n$body"
            buildSpec(FfiGitWriteAction.COMMIT, "git.commit", jsonObj("repoPath" to jStr(repoPath), "message" to jStr(fullMsg), "amend" to draft.amend.toString()))
        }
    }

    override fun buildCreateBranchRequest(branch: String, baseRef: String?, checkout: Boolean) = synchronized(lock) {
        runCatching {
            RustWave2GitWriteStoreAdapter.validateGitBranchName(branch).getOrThrow()
            require(branch !in branches) { "BranchAlreadyExists: $branch" }
            baseRef?.let { RustWave2GitWriteStoreAdapter.validateGitBranchName(it).getOrThrow() }
            require(!(checkout && hasMergeConflicts)) { "MergeConflict" }
            buildSpec(FfiGitWriteAction.CREATE_BRANCH, "git.branch.create", jsonObj("repoPath" to jStr(repoPath), "branch" to jStr(branch), "baseRef" to jOptStr(baseRef), "checkout" to checkout.toString()))
        }
    }

    override fun buildCheckoutBranchRequest(branch: String) = synchronized(lock) {
        runCatching {
            require(!hasMergeConflicts) { "MergeConflict" }
            RustWave2GitWriteStoreAdapter.validateGitBranchName(branch).getOrThrow()
            buildSpec(FfiGitWriteAction.CHECKOUT_BRANCH, "git.branch.checkout", jsonObj("repoPath" to jStr(repoPath), "branch" to jStr(branch)))
        }
    }

    override fun buildCreateWorktreeRequest(branch: String, worktreePath: String, baseRef: String?) = synchronized(lock) {
        runCatching {
            RustWave2GitWriteStoreAdapter.validateGitBranchName(branch).getOrThrow()
            RustWave2GitWriteStoreAdapter.validateWorktreePath(worktreePath).getOrThrow()
            baseRef?.let { RustWave2GitWriteStoreAdapter.validateGitBranchName(it).getOrThrow() }
            buildSpec(FfiGitWriteAction.CREATE_WORKTREE, "git.worktree.create", jsonObj("repoPath" to jStr(repoPath), "branch" to jStr(branch), "worktreePath" to jStr(worktreePath), "baseRef" to jOptStr(baseRef)))
        }
    }

    override fun buildSwitchWorktreeRequest(worktreePath: String) = synchronized(lock) {
        runCatching {
            RustWave2GitWriteStoreAdapter.validateWorktreePath(worktreePath).getOrThrow()
            buildSpec(FfiGitWriteAction.SWITCH_WORKTREE, "git.worktree.switch", jsonObj("repoPath" to jStr(repoPath), "worktreePath" to jStr(worktreePath)))
        }
    }

    override fun requestConfirmation(action: FfiGitWriteAction, targets: List<String>, nowMs: Long) = synchronized(lock) {
        runCatching {
            require(action.requiresConfirmation()) { "InvalidConfirmationToken" }
            val (fp, summary) = when (action) {
                FfiGitWriteAction.DISCARD_CHANGES -> {
                    require(targets.isNotEmpty()) { "EmptySelection: DiscardChanges" }
                    val sorted = TreeSet<String>().apply { targets.forEach { RustWave2GitWriteStoreAdapter.validateRepoRelativePath(it).getOrThrow(); add(it) } }
                    "discard:${sorted.joinToString("\u0000")}" to "discard ${sorted.size} file(s)"
                }
                FfiGitWriteAction.STASH -> {
                    val u = "include_untracked" in targets
                    "stash:untracked=$u" to if (u) "stash working tree + untracked files" else "stash working tree changes"
                }
                else -> error("InvalidConfirmationToken")
            }
            confirmations.entries.removeIf { (_, p) -> nowMs < p.issuedAt || nowMs > p.expiresAt }
            if (confirmations.size >= 32) confirmations.pollFirstEntry()
            confirmSeq += 1L
            val token = "gitc_${confirmSeq}_${fnv1a64("$environmentId:$repoPath:$confirmSeq:$nowMs:$fp").toULong().toString(16).padStart(16, '0')}"
            val expiresAt = nowMs + RustWave2GitWriteStoreAdapter.CONFIRMATION_TTL_MS
            confirmations[token] = PendingConf(environmentId, repoPath, action, fp, nowMs, expiresAt)
            pushChange(FfiGitWriteChange.ConfirmationIssued(action, summary, expiresAt))
            FfiGitConfirmationChallenge(token, action, summary, nowMs, expiresAt)
        }
    }

    override fun buildDiscardRequest(paths: List<String>, confirmationToken: String?, nowMs: Long) = synchronized(lock) {
        runCatching {
            require(paths.isNotEmpty()) { "EmptySelection: DiscardChanges" }
            val sorted = TreeSet<String>().apply { paths.forEach { RustWave2GitWriteStoreAdapter.validateRepoRelativePath(it).getOrThrow(); add(it) } }
            consumeConf(FfiGitWriteAction.DISCARD_CHANGES, "discard:${sorted.joinToString("\u0000")}", confirmationToken, nowMs)
            buildSpec(FfiGitWriteAction.DISCARD_CHANGES, "git.discard", jsonObj("repoPath" to jStr(repoPath), "paths" to jArr(sorted), "literalPathspec" to "true"))
        }
    }

    override fun buildStashRequest(message: String?, includeUntracked: Boolean, confirmationToken: String?, nowMs: Long) = synchronized(lock) {
        runCatching {
            require(!hasMergeConflicts) { "MergeConflict" }
            consumeConf(FfiGitWriteAction.STASH, "stash:untracked=$includeUntracked", confirmationToken, nowMs)
            val trimmed = message?.trim()?.takeIf { it.isNotEmpty() }
            buildSpec(FfiGitWriteAction.STASH, "git.stash.push", jsonObj("repoPath" to jStr(repoPath), "message" to jOptStr(trimmed), "includeUntracked" to includeUntracked.toString()))
        }
    }

    override fun drainChanges(byteBudget: Long) = synchronized(lock) {
        val from = deliveredRev; val out = mutableListOf<FfiGitWriteChange>(); var used = 0L; var last = from
        val budget = if (byteBudget == 0L) 65_536L else byteBudget
        while (pendingChanges.isNotEmpty() && (out.isEmpty() || used + 64L <= budget)) {
            val (r, c) = pendingChanges.removeFirst(); used += 64L; last = r; out += c
        }
        deliveredRev = if (pendingChanges.isEmpty()) rev else last
        Result.success(FfiGitWriteChangeBatch(from, deliveredRev, out, pendingChanges.isNotEmpty()))
    }

    private fun validatePathsFor(paths: List<String>, forStage: Boolean): List<String> = paths.map { p ->
        RustWave2GitWriteStoreAdapter.validateRepoRelativePath(p).getOrThrow()
        val f = files[p] ?: error("path is not in working tree: $p")
        if (forStage) require(f.unstaged || f.untracked) { "path has no unstaged changes: $p" }
        else require(f.staged) { "path is not staged: $p" }
        p
    }

    private fun consumeConf(action: FfiGitWriteAction, expectedFp: String, token: String?, nowMs: Long) {
        val tok = token?.trim()?.takeIf { it.isNotEmpty() } ?: error("ConfirmationRequired: $action")
        val p = confirmations[tok] ?: error("InvalidConfirmationToken")
        if (nowMs < p.issuedAt || nowMs > p.expiresAt) { confirmations.remove(tok); error("ConfirmationExpired") }
        require(p.envId == environmentId && p.repo == repoPath && p.action == action && p.fp == expectedFp) { "InvalidConfirmationToken" }
        confirmations.remove(tok); pushChange(FfiGitWriteChange.ConfirmationConsumed(action))
    }

    private fun buildSpec(action: FfiGitWriteAction, method: String, paramsJson: String): FfiGitRpcRequestSpec {
        pushChange(FfiGitWriteChange.RequestBuilt(action, method))
        return FfiGitRpcRequestSpec(environmentId, method, paramsJson, timeoutMs = null)
    }

    private fun pushChange(c: FfiGitWriteChange) { rev += 1L; if (pendingChanges.size >= 2_048) pendingChanges.removeFirst(); pendingChanges.addLast(rev to c) }

    private fun fnv1a64(input: String): Long {
        var h = -0x340d631b7bdddcdbL
        for (b in input.toByteArray(Charsets.UTF_8)) { h = h xor (b.toLong() and 0xffL); h *= 0x00000100000001b3L }
        return h
    }

    private fun jOptStr(s: String?): String = s?.let(::jStr) ?: "null"
    private fun jStr(s: String): String = buildString(s.length + 2) {
        append('"')
        for (ch in s) when (ch) { '"' -> append("\\\""); '\\' -> append("\\\\"); '\n' -> append("\\n"); '\r' -> append("\\r"); '\t' -> append("\\t"); else -> append(ch) }
        append('"')
    }
    private fun jArr(items: Collection<String>): String = items.joinToString(",", "[", "]") { jStr(it) }
    private fun jsonObj(vararg pairs: Pair<String, String>): String = pairs.joinToString(",", "{", "}") { (k, v) -> "${jStr(k)}:$v" }
}
