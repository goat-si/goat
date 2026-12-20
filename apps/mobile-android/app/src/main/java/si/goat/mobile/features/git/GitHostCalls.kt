package si.goat.mobile.features.git

import si.goat.mobile.core.rpc.hostCallNotAttached
import si.goat.mobile.features.devtools.CoreValueResult

/** Host calls behind lane A8's Git screens; every call defaults to [hostCallNotAttached]. */
interface GitHostCalls {
    suspend fun loadGitStatus(environmentId: String, threadId: String, refresh: Boolean = false): CoreValueResult<GitThreadStatusSnapshot> =
        hostCallNotAttached()

    suspend fun listGitBranches(
        environmentId: String,
        threadId: String,
        cursor: Int? = null,
        limit: Int = 100,
        refKind: GitRefKind = GitRefKind.LOCAL,
        refresh: Boolean = false,
    ): CoreValueResult<GitBranchPage> = hostCallNotAttached()

    suspend fun runGitStackedAction(
        environmentId: String,
        threadId: String,
        request: GitStackedActionRequest,
    ): CoreValueResult<GitStackedActionOutcome> = hostCallNotAttached()

    suspend fun pullGitBranch(environmentId: String, threadId: String): CoreValueResult<GitPullOutcome> =
        hostCallNotAttached()

    suspend fun switchGitBranch(
        environmentId: String,
        threadId: String,
        branchName: String,
    ): CoreValueResult<GitBranchMutationOutcome> = hostCallNotAttached()

    suspend fun createGitBranch(
        environmentId: String,
        threadId: String,
        branchName: String,
        switchRef: Boolean = true,
    ): CoreValueResult<GitBranchMutationOutcome> = hostCallNotAttached()

    suspend fun createGitWorktree(
        environmentId: String,
        threadId: String,
        baseBranch: String,
        newBranch: String,
    ): CoreValueResult<GitWorktreeMutationOutcome> = hostCallNotAttached()

    /** Deletes a local branch (`git_delete_branch`, PAR-13). */
    suspend fun deleteGitBranch(
        environmentId: String,
        threadId: String,
        branchName: String,
        force: Boolean = false,
    ): CoreValueResult<GitDeleteBranchOutcome> = hostCallNotAttached()

    /** Prepares a local checkout or worktree for a pull request reference (`git_prepare_pull_request_thread`, PAR-13). */
    suspend fun preparePullRequestThread(
        environmentId: String,
        threadId: String,
        reference: String,
        mode: GitPreparePullRequestThreadMode = GitPreparePullRequestThreadMode.WORKTREE,
    ): CoreValueResult<GitPreparePullRequestThreadOutcome> = hostCallNotAttached()

    /** Refreshes upstream tracking status (`vcs_refresh_upstream`, PAR-13). */
    suspend fun refreshVcsUpstream(
        environmentId: String,
        threadId: String,
        includePr: Boolean = false,
        includeBranchChanges: Boolean = true,
    ): CoreValueResult<GitThreadStatusSnapshot> = hostCallNotAttached()

    /** Lists modified/untracked files in workspace (`workspace_git_status`, PAR-13). */
    suspend fun loadWorkspaceGitStatus(environmentId: String, threadId: String): CoreValueResult<WorkspaceGitStatusResult> =
        hostCallNotAttached()

    /** Searches file contents across a workspace (`workspace_search_contents`, PAR-13). */
    suspend fun searchWorkspaceContents(
        environmentId: String,
        threadId: String,
        query: String,
        limit: Int = 100,
        caseSensitive: Boolean = false,
        wholeWord: Boolean = false,
        useRegex: Boolean = false,
    ): CoreValueResult<WorkspaceSearchContentsResult> = hostCallNotAttached()
}

/** Canonical mode for `git_prepare_pull_request_thread` (`client_frame/git_prepare_pull_request_thread.json`). */
enum class GitPreparePullRequestThreadMode(val wireValue: String) {
    LOCAL("local"),
    WORKTREE("worktree"),
}

data class GitDeleteBranchOutcome(val branch: String, val deleted: Boolean = true, val updatedStatus: GitThreadStatusSnapshot? = null)
data class GitPreparePullRequestThreadOutcome(val branch: String, val worktreePath: String?, val mode: GitPreparePullRequestThreadMode, val cwd: String? = null)
data class WorkspaceGitStatusEntry(val path: String, val status: String)
data class WorkspaceGitStatusResult(val entries: List<WorkspaceGitStatusEntry>, val truncated: Boolean = false)
data class WorkspaceSearchMatchRange(val start: Int, val end: Int)
data class WorkspaceSearchMatch(val path: String, val lineNumber: Int, val lineContent: String, val matchRanges: List<WorkspaceSearchMatchRange> = emptyList())
data class WorkspaceSearchContentsResult(val matches: List<WorkspaceSearchMatch>, val truncated: Boolean = false, val regexFallbackError: String? = null)

/** Deterministic in-memory demo data for the preview and demo launch only. */
class PreviewGitHostCalls : GitHostCalls {
    private val statuses = mutableMapOf<String, GitThreadStatusSnapshot>()
    private val branchesByKey = mutableMapOf<String, MutableList<GitBranchRef>>()

    private fun key(environmentId: String, threadId: String) = "$environmentId::$threadId"

    private inline fun <T> guardPreview(threadId: String, failureMessage: String, block: () -> CoreValueResult<T>): CoreValueResult<T> =
        if (threadId == PREVIEW_THREAD_FAILURE) CoreValueResult.Failure(failureMessage) else block()

    private fun statusFor(environmentId: String, threadId: String): GitThreadStatusSnapshot =
        statuses.getOrPut(key(environmentId, threadId)) {
            when (threadId) {
                PREVIEW_THREAD_CLEAN -> cleanSnapshot()
                PREVIEW_THREAD_AHEAD_BEHIND -> aheadBehindSnapshot()
                PREVIEW_THREAD_DEFAULT_BRANCH -> defaultBranchSnapshot()
                PREVIEW_THREAD_NO_PULL -> noPullSupportSnapshot()
                else -> dirtyFeatureSnapshot()
            }
        }

    private fun branchesFor(environmentId: String, threadId: String): MutableList<GitBranchRef> =
        branchesByKey.getOrPut(key(environmentId, threadId)) {
            val status = statusFor(environmentId, threadId)
            val currentName = status.refName ?: "feat/android-git-sheets"
            val currentCwd = status.cwd ?: "/Users/demo/Developer/goat"
            mutableListOf(
                GitBranchRef(currentName, current = true, isDefault = status.isDefaultRef, worktreePath = currentCwd),
                GitBranchRef(if (currentName == "main") "feat/android-git-sheets" else "main", isDefault = currentName != "main", worktreePath = if (status.worktreePath != null) "/Users/demo/Developer/goat" else null),
                GitBranchRef("fix/reconnect-backoff", worktreePath = "/Users/demo/.goat2/worktrees/goat/fix-reconnect"),
                GitBranchRef("feat/notes-sync"),
                GitBranchRef("chore/release-1.4"),
                GitBranchRef("origin/main", isRemote = true, remoteName = "origin"),
            )
        }

    override suspend fun loadGitStatus(environmentId: String, threadId: String, refresh: Boolean) =
        guardPreview(threadId, "Host unreachable while refreshing git status.") {
            CoreValueResult.Success(statusFor(environmentId, threadId))
        }

    override suspend fun listGitBranches(
        environmentId: String,
        threadId: String,
        cursor: Int?,
        limit: Int,
        refKind: GitRefKind,
        refresh: Boolean,
    ) = guardPreview(threadId, "Could not read branches from host.") {
        val all = branchesFor(environmentId, threadId).filter { ref ->
            when (refKind) {
                GitRefKind.LOCAL -> !ref.isRemote
                GitRefKind.REMOTE -> ref.isRemote
                GitRefKind.ALL -> true
            }
        }
        val pageSize = if (threadId == PREVIEW_THREAD_PAGINATED) 3 else limit.coerceAtLeast(1)
        val start = (cursor ?: 0).coerceAtLeast(0)
        val end = (start + pageSize).coerceAtMost(all.size)
        val status = statusFor(environmentId, threadId)
        CoreValueResult.Success(
            GitBranchPage(
                refs = if (start < all.size) all.subList(start, end).toList() else emptyList(),
                isRepo = status.isRepo,
                hasPrimaryRemote = status.hasPrimaryRemote,
                nextCursor = if (end < all.size) end else null,
                totalCount = all.size,
            ),
        )
    }

    override suspend fun runGitStackedAction(environmentId: String, threadId: String, request: GitStackedActionRequest) =
        guardPreview(threadId, "Pre-commit hook failed with exit code 1.") {
            val k = key(environmentId, threadId)
            val current = statusFor(environmentId, threadId)
            val newBranch = if (request.featureBranch) "feature/git-update" else current.refName
            val includesCommit = request.action == GitStackedAction.COMMIT ||
                request.action == GitStackedAction.COMMIT_PUSH ||
                request.action == GitStackedAction.COMMIT_PUSH_PR
            val remainingFiles = if (includesCommit) {
                val committed = request.filePaths?.toSet()
                if (committed == null) emptyList() else current.workingTreeFiles.filterNot { it.path in committed }
            } else {
                current.workingTreeFiles
            }
            val pushed = request.action != GitStackedAction.COMMIT
            val openedPr = if (request.action == GitStackedAction.CREATE_PR || request.action == GitStackedAction.COMMIT_PUSH_PR) {
                GitBranchPrInfo(6550, "open", "https://github.com/goat-si/goat/pull/6550")
            } else {
                current.pr
            }
            val updated = current.copy(
                refName = newBranch,
                isDefaultRef = if (request.featureBranch) false else current.isDefaultRef,
                hasWorkingTreeChanges = remainingFiles.isNotEmpty(),
                workingTreeFiles = remainingFiles,
                aheadCount = if (pushed) 0 else current.aheadCount + 1,
                aheadOfDefaultCount = (current.aheadOfDefaultCount ?: current.aheadCount) + if (request.action == GitStackedAction.COMMIT) 1 else 0,
                hasUpstream = pushed || current.hasUpstream,
                pr = openedPr,
            )
            statuses[k] = updated
            val title = when (request.action) {
                GitStackedAction.COMMIT -> "Committed changes"
                GitStackedAction.PUSH -> "Pushed to ${newBranch ?: "origin"}"
                GitStackedAction.CREATE_PR -> "Created PR #${openedPr?.number ?: 6550}"
                GitStackedAction.COMMIT_PUSH -> "Committed & pushed"
                GitStackedAction.COMMIT_PUSH_PR -> "Committed, pushed & created PR"
            }
            CoreValueResult.Success(
                GitStackedActionOutcome(title, createdBranchName = if (request.featureBranch) newBranch else null, prUrl = openedPr?.url, updatedStatus = updated),
            )
        }

    override suspend fun pullGitBranch(environmentId: String, threadId: String) =
        guardPreview(threadId, "Fast-forward pull failed: branch has diverged.") {
            val k = key(environmentId, threadId)
            val current = statusFor(environmentId, threadId)
            val outcomeStatus = if (current.behindCount == 0) GitPullOutcomeStatus.SKIPPED_UP_TO_DATE else GitPullOutcomeStatus.PULLED
            val updated = current.copy(behindCount = 0)
            statuses[k] = updated
            CoreValueResult.Success(GitPullOutcome(outcomeStatus, current.refName ?: "main", updated))
        }

    override suspend fun switchGitBranch(environmentId: String, threadId: String, branchName: String) =
        guardPreview(threadId, "Cannot switch branch while uncommitted changes conflict.") {
            val k = key(environmentId, threadId)
            val current = statusFor(environmentId, threadId)
            val list = branchesFor(environmentId, threadId)
            val cwd = current.cwd ?: "/Users/demo/Developer/goat"
            val updatedList = list.map { ref ->
                when {
                    ref.name == branchName -> ref.copy(current = true, worktreePath = cwd)
                    ref.current -> ref.copy(current = false, worktreePath = null)
                    else -> ref
                }
            }
            list.apply { clear(); addAll(updatedList) }
            val isDefault = updatedList.firstOrNull { it.name == branchName }?.isDefault ?: (branchName == "main")
            val updated = current.copy(refName = branchName, threadBranch = branchName, isDefaultRef = isDefault)
            statuses[k] = updated
            CoreValueResult.Success(GitBranchMutationOutcome(branchName, updated))
        }

    override suspend fun createGitBranch(environmentId: String, threadId: String, branchName: String, switchRef: Boolean) =
        guardPreview(threadId, "Branch '$branchName' already exists.") {
            val k = key(environmentId, threadId)
            val current = statusFor(environmentId, threadId)
            val cwd = current.cwd ?: "/Users/demo/Developer/goat"
            val list = branchesFor(environmentId, threadId)
            if (switchRef) {
                val demoted = list.map { if (it.current) it.copy(current = false, worktreePath = null) else it }
                list.apply { clear(); add(GitBranchRef(branchName, current = true, worktreePath = cwd)); addAll(demoted) }
            } else {
                list.add(GitBranchRef(branchName))
            }
            val updated = if (switchRef) current.copy(refName = branchName, threadBranch = branchName, isDefaultRef = false) else current
            statuses[k] = updated
            CoreValueResult.Success(GitBranchMutationOutcome(branchName, updated))
        }

    override suspend fun createGitWorktree(environmentId: String, threadId: String, baseBranch: String, newBranch: String) =
        guardPreview(threadId, "Could not create worktree from '$baseBranch'.") {
            val k = key(environmentId, threadId)
            val current = statusFor(environmentId, threadId)
            val path = "/Users/demo/.goat2/worktrees/goat/${newBranch.replace('/', '-')}"
            val list = branchesFor(environmentId, threadId)
            val demoted = list.map { if (it.current) it.copy(current = false) else it }
            list.apply { clear(); add(GitBranchRef(newBranch, current = true, worktreePath = path)); addAll(demoted) }
            val updated = current.copy(refName = newBranch, threadBranch = newBranch, isDefaultRef = false, cwd = path, worktreePath = path)
            statuses[k] = updated
            CoreValueResult.Success(GitWorktreeMutationOutcome(newBranch, path, updated))
        }

    override suspend fun deleteGitBranch(environmentId: String, threadId: String, branchName: String, force: Boolean) =
        guardPreview(threadId, "Could not delete branch '$branchName'.") {
            val current = statusFor(environmentId, threadId)
            if (current.refName == branchName) {
                CoreValueResult.Failure("Cannot delete the currently checked out branch '$branchName'.")
            } else if (!branchesFor(environmentId, threadId).removeAll { !it.isRemote && it.name == branchName }) {
                CoreValueResult.Failure("Branch '$branchName' was not found.")
            } else {
                CoreValueResult.Success(GitDeleteBranchOutcome(branch = branchName, deleted = true, updatedStatus = current))
            }
        }

    override suspend fun preparePullRequestThread(
        environmentId: String,
        threadId: String,
        reference: String,
        mode: GitPreparePullRequestThreadMode,
    ) = guardPreview(threadId, "Could not prepare pull request '$reference'.") {
        val refClean = reference.trim().removePrefix("#").ifEmpty { "1" }
        val worktreePath = if (mode == GitPreparePullRequestThreadMode.WORKTREE) "/Users/demo/.goat2/worktrees/goat/pr-$refClean" else null
        CoreValueResult.Success(
            GitPreparePullRequestThreadOutcome("pr/$refClean", worktreePath, mode, worktreePath ?: statusFor(environmentId, threadId).cwd),
        )
    }

    override suspend fun refreshVcsUpstream(
        environmentId: String,
        threadId: String,
        includePr: Boolean,
        includeBranchChanges: Boolean,
    ) = loadGitStatus(environmentId, threadId, refresh = true)

    override suspend fun loadWorkspaceGitStatus(environmentId: String, threadId: String) =
        guardPreview(threadId, "Could not load workspace git status.") {
            CoreValueResult.Success(
                WorkspaceGitStatusResult(statusFor(environmentId, threadId).workingTreeFiles.map { WorkspaceGitStatusEntry(it.path, "modified") }),
            )
        }

    override suspend fun searchWorkspaceContents(
        environmentId: String,
        threadId: String,
        query: String,
        limit: Int,
        caseSensitive: Boolean,
        wholeWord: Boolean,
        useRegex: Boolean,
    ) = guardPreview(threadId, "Workspace content search failed.") {
        val needle = query.trim()
        if (needle.isEmpty()) return@guardPreview CoreValueResult.Success(WorkspaceSearchContentsResult(emptyList()))
        val matches = statusFor(environmentId, threadId).workingTreeFiles.mapIndexedNotNull { idx, file ->
            val start = file.path.indexOf(needle, ignoreCase = !caseSensitive)
            if (start >= 0) WorkspaceSearchMatch(file.path, idx + 1, file.path, listOf(WorkspaceSearchMatchRange(start, start + needle.length))) else null
        }.take(limit.coerceIn(1, 500))
        CoreValueResult.Success(WorkspaceSearchContentsResult(matches))
    }

    companion object {
        const val PREVIEW_THREAD_CLEAN = "preview-git-clean"
        const val PREVIEW_THREAD_AHEAD_BEHIND = "preview-git-ahead-behind"
        const val PREVIEW_THREAD_DEFAULT_BRANCH = "preview-git-default-branch"
        const val PREVIEW_THREAD_NO_PULL = "preview-git-no-pull"
        const val PREVIEW_THREAD_PAGINATED = "preview-git-paginated"
        const val PREVIEW_THREAD_FAILURE = "preview-git-failure"

        private fun dirtyFeatureSnapshot() = GitThreadStatusSnapshot(
            isRepo = true,
            refName = "feat/android-git-sheets",
            threadBranch = "feat/android-git-sheets",
            isDefaultRef = false,
            hasPrimaryRemote = true,
            hasUpstream = true,
            aheadCount = 1,
            behindCount = 0,
            aheadOfDefaultCount = 2,
            hasWorkingTreeChanges = true,
            workingTreeFiles = listOf(
                GitChangedFile("apps/mobile-android/app/src/main/java/si/goat/mobile/features/git/GitOverviewScreen.kt", 142, 18),
                GitChangedFile("apps/mobile-android/app/src/main/java/si/goat/mobile/features/git/GitCommitScreen.kt", 98, 4),
                GitChangedFile("README.md", 6, 2),
            ),
            cwd = "/Users/demo/.goat2/worktrees/goat/feat-android-git-sheets",
            worktreePath = "/Users/demo/.goat2/worktrees/goat/feat-android-git-sheets",
            capabilities = GitThreadCapabilities(
                canWriteSourceControl = true, canChangeThreadBranch = true, canManageBranchRefs = true,
                canCreateWorktree = true, gitPullSupported = true, gitTextGenerationSupported = true,
                canLinkPullRequests = true, canWatchPullRequests = true, canStartWatchPullRequests = true,
            ),
            repositoryHost = "github.com",
            repositoryName = "goat-si/goat",
        )

        private fun cleanSnapshot() = GitThreadStatusSnapshot(
            isRepo = true, refName = "main", threadBranch = "main", isDefaultRef = true,
            hasPrimaryRemote = true, hasUpstream = true, cwd = "/Users/demo/Developer/goat",
            capabilities = GitThreadCapabilities(canLinkPullRequests = false),
            repositoryHost = "github.com", repositoryName = "goat-si/goat",
        )

        private fun aheadBehindSnapshot() = GitThreadStatusSnapshot(
            isRepo = true, refName = "fix/relay-reconnect-jitter", threadBranch = "fix/relay-reconnect-jitter",
            hasPrimaryRemote = true, hasUpstream = true, aheadCount = 3, behindCount = 2, aheadOfDefaultCount = 3,
            pr = GitBranchPrInfo(6541, "open", "https://github.com/goat-si/goat/pull/6541"),
            cwd = "/Users/demo/.goat2/worktrees/goat/fix-relay-reconnect-jitter",
            worktreePath = "/Users/demo/.goat2/worktrees/goat/fix-relay-reconnect-jitter",
            capabilities = GitThreadCapabilities(gitPullSupported = true, canLinkPullRequests = false),
            repositoryHost = "github.com", repositoryName = "goat-si/goat",
        )

        private fun defaultBranchSnapshot() = dirtyFeatureSnapshot().copy(
            refName = "main", threadBranch = "main", isDefaultRef = true, aheadCount = 2, aheadOfDefaultCount = 2,
            worktreePath = null, cwd = "/Users/demo/Developer/goat",
        )

        private fun noPullSupportSnapshot() = aheadBehindSnapshot().copy(
            capabilities = GitThreadCapabilities(gitPullSupported = false),
        )
    }
}
