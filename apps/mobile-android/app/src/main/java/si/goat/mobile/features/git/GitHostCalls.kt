package si.goat.mobile.features.git

import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.rpc.hostCallNotAttached

/**
 * Host calls behind lane A8's Git screens. Every call defaults to [hostCallNotAttached]; the live client
 * (M3-INT) overrides them.
 *
 * RN call sites:
 * - [loadGitStatus]: `vcsEnvironment.status` / `vcsEnvironment.refreshStatus`
 *   (`GitOverviewSheet.tsx:135`, `GitCommitSheet.tsx:46`, `GitBranchesSheet.tsx:37`, `GitConfirmSheet.tsx:50`,
 *   `use-selected-thread-git-actions.ts:154`)
 * - [listGitBranches]: `vcsEnvironment.listRefs` / `vcsEnvironment.readRefs`
 *   (`GitBranchesSheet.tsx:48`, `state/queries.ts:usePaginatedBranches`, `use-selected-thread-git-actions.ts:242`)
 * - [runGitStackedAction]: `vcsActionManager.runStackedAction` (`use-selected-thread-git-actions.ts:442`)
 * - [pullGitBranch]: `vcsEnvironment.pull` (`use-selected-thread-git-actions.ts:413`)
 * - [switchGitBranch]: `vcsEnvironment.switchRef` (`use-selected-thread-git-actions.ts:300`)
 * - [createGitBranch]: `vcsEnvironment.createRef` (`use-selected-thread-git-actions.ts:337`)
 * - [createGitWorktree]: `vcsEnvironment.createWorktree` (`use-selected-thread-git-actions.ts:378`)
 *
 * Linking, unlinking and watching a thread's pull requests (`threadEnvironment.linkPullRequest`,
 * `unlinkPullRequest`, `watchPullRequest`) use lane A7's `PullRequestCoreCalls`: one host call per RN call.
 */
interface GitHostCalls {
    suspend fun loadGitStatus(
        environmentId: String,
        threadId: String,
        refresh: Boolean = false,
    ): CoreValueResult<GitThreadStatusSnapshot> = hostCallNotAttached()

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

    suspend fun pullGitBranch(
        environmentId: String,
        threadId: String,
    ): CoreValueResult<GitPullOutcome> = hostCallNotAttached()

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
    suspend fun loadWorkspaceGitStatus(
        environmentId: String,
        threadId: String,
    ): CoreValueResult<WorkspaceGitStatusResult> = hostCallNotAttached()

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

data class GitDeleteBranchOutcome(
    val branch: String,
    val deleted: Boolean = true,
    val updatedStatus: GitThreadStatusSnapshot? = null,
)

data class GitPreparePullRequestThreadOutcome(
    val branch: String,
    val worktreePath: String?,
    val mode: GitPreparePullRequestThreadMode,
    val cwd: String? = null,
)

data class WorkspaceGitStatusEntry(
    val path: String,
    val status: String,
)

data class WorkspaceGitStatusResult(
    val entries: List<WorkspaceGitStatusEntry>,
    val truncated: Boolean = false,
)

data class WorkspaceSearchMatchRange(
    val start: Int,
    val end: Int,
)

data class WorkspaceSearchMatch(
    val path: String,
    val lineNumber: Int,
    val lineContent: String,
    val matchRanges: List<WorkspaceSearchMatchRange> = emptyList(),
)

data class WorkspaceSearchContentsResult(
    val matches: List<WorkspaceSearchMatch>,
    val truncated: Boolean = false,
    val regexFallbackError: String? = null,
)

/** Deterministic in-memory demo data for the preview and demo launch only. */
class PreviewGitHostCalls : GitHostCalls {
    private val statuses = mutableMapOf<String, GitThreadStatusSnapshot>()
    private val branchesByKey = mutableMapOf<String, MutableList<GitBranchRef>>()

    private fun key(environmentId: String, threadId: String) = "$environmentId::$threadId"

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
                GitBranchRef(
                    name = currentName,
                    current = true,
                    isDefault = status.isDefaultRef,
                    isRemote = false,
                    worktreePath = currentCwd,
                ),
                GitBranchRef(
                    name = if (currentName == "main") "feat/android-git-sheets" else "main",
                    current = false,
                    isDefault = currentName != "main",
                    isRemote = false,
                    worktreePath = if (status.worktreePath != null) "/Users/demo/Developer/goat" else null,
                ),
                GitBranchRef(
                    name = "fix/reconnect-backoff",
                    current = false,
                    isDefault = false,
                    isRemote = false,
                    worktreePath = "/Users/demo/.goat2/worktrees/goat/fix-reconnect",
                ),
                GitBranchRef(
                    name = "feat/notes-sync",
                    current = false,
                    isDefault = false,
                    isRemote = false,
                    worktreePath = null,
                ),
                GitBranchRef(
                    name = "chore/release-1.4",
                    current = false,
                    isDefault = false,
                    isRemote = false,
                    worktreePath = null,
                ),
                GitBranchRef(
                    name = "origin/main",
                    current = false,
                    isDefault = false,
                    isRemote = true,
                    remoteName = "origin",
                    worktreePath = null,
                ),
            )
        }

    override suspend fun loadGitStatus(
        environmentId: String,
        threadId: String,
        refresh: Boolean,
    ): CoreValueResult<GitThreadStatusSnapshot> {
        if (threadId == PREVIEW_THREAD_FAILURE) {
            return CoreValueResult.Failure("Host unreachable while refreshing git status.")
        }
        return CoreValueResult.Success(statusFor(environmentId, threadId))
    }

    override suspend fun listGitBranches(
        environmentId: String,
        threadId: String,
        cursor: Int?,
        limit: Int,
        refKind: GitRefKind,
        refresh: Boolean,
    ): CoreValueResult<GitBranchPage> {
        if (threadId == PREVIEW_THREAD_FAILURE) {
            return CoreValueResult.Failure("Could not read branches from host.")
        }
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
        val slice = if (start < all.size) all.subList(start, end).toList() else emptyList()
        val next = if (end < all.size) end else null
        val status = statusFor(environmentId, threadId)
        return CoreValueResult.Success(
            GitBranchPage(
                refs = slice,
                isRepo = status.isRepo,
                hasPrimaryRemote = status.hasPrimaryRemote,
                nextCursor = next,
                totalCount = all.size,
            ),
        )
    }

    override suspend fun runGitStackedAction(
        environmentId: String,
        threadId: String,
        request: GitStackedActionRequest,
    ): CoreValueResult<GitStackedActionOutcome> {
        if (threadId == PREVIEW_THREAD_FAILURE) {
            return CoreValueResult.Failure("Pre-commit hook failed with exit code 1.")
        }
        val k = key(environmentId, threadId)
        val current = statusFor(environmentId, threadId)
        val newBranch = if (request.featureBranch) {
            "feature/git-update"
        } else {
            current.refName
        }
        val remainingFiles = if (request.action == GitStackedAction.COMMIT ||
            request.action == GitStackedAction.COMMIT_PUSH ||
            request.action == GitStackedAction.COMMIT_PUSH_PR
        ) {
            val committed = request.filePaths?.toSet()
            if (committed == null) emptyList() else current.workingTreeFiles.filterNot { it.path in committed }
        } else {
            current.workingTreeFiles
        }
        val pushed = request.action != GitStackedAction.COMMIT
        val openedPr = if (request.action == GitStackedAction.CREATE_PR ||
            request.action == GitStackedAction.COMMIT_PUSH_PR
        ) {
            GitBranchPrInfo(
                number = 6550,
                state = "open",
                url = "https://github.com/goat-si/goat/pull/6550",
            )
        } else {
            current.pr
        }
        val updated = current.copy(
            refName = newBranch,
            isDefaultRef = if (request.featureBranch) false else current.isDefaultRef,
            hasWorkingTreeChanges = remainingFiles.isNotEmpty(),
            workingTreeFiles = remainingFiles,
            aheadCount = if (pushed) 0 else current.aheadCount + 1,
            aheadOfDefaultCount = (current.aheadOfDefaultCount ?: current.aheadCount) +
                if (request.action == GitStackedAction.COMMIT) 1 else 0,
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
        return CoreValueResult.Success(
            GitStackedActionOutcome(
                toastTitle = title,
                createdBranchName = if (request.featureBranch) newBranch else null,
                prUrl = openedPr?.url,
                updatedStatus = updated,
            ),
        )
    }

    override suspend fun pullGitBranch(
        environmentId: String,
        threadId: String,
    ): CoreValueResult<GitPullOutcome> {
        if (threadId == PREVIEW_THREAD_FAILURE) {
            return CoreValueResult.Failure("Fast-forward pull failed: branch has diverged.")
        }
        val k = key(environmentId, threadId)
        val current = statusFor(environmentId, threadId)
        val branch = current.refName ?: "main"
        val outcomeStatus = if (current.behindCount == 0) {
            GitPullOutcomeStatus.SKIPPED_UP_TO_DATE
        } else {
            GitPullOutcomeStatus.PULLED
        }
        val updated = current.copy(behindCount = 0)
        statuses[k] = updated
        return CoreValueResult.Success(GitPullOutcome(outcomeStatus, branch, updated))
    }

    override suspend fun switchGitBranch(
        environmentId: String,
        threadId: String,
        branchName: String,
    ): CoreValueResult<GitBranchMutationOutcome> {
        if (threadId == PREVIEW_THREAD_FAILURE) {
            return CoreValueResult.Failure("Cannot switch branch while uncommitted changes conflict.")
        }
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
        list.clear()
        list.addAll(updatedList)
        val isDefault = updatedList.firstOrNull { it.name == branchName }?.isDefault ?: (branchName == "main")
        val updated = current.copy(refName = branchName, threadBranch = branchName, isDefaultRef = isDefault)
        statuses[k] = updated
        return CoreValueResult.Success(GitBranchMutationOutcome(branchName, updated))
    }

    override suspend fun createGitBranch(
        environmentId: String,
        threadId: String,
        branchName: String,
        switchRef: Boolean,
    ): CoreValueResult<GitBranchMutationOutcome> {
        if (threadId == PREVIEW_THREAD_FAILURE) {
            return CoreValueResult.Failure("Branch '$branchName' already exists.")
        }
        val k = key(environmentId, threadId)
        val current = statusFor(environmentId, threadId)
        val cwd = current.cwd ?: "/Users/demo/Developer/goat"
        val list = branchesFor(environmentId, threadId)
        if (switchRef) {
            val demoted = list.map { if (it.current) it.copy(current = false, worktreePath = null) else it }
            list.clear()
            list.add(GitBranchRef(name = branchName, current = true, isDefault = false, worktreePath = cwd))
            list.addAll(demoted)
        } else {
            list.add(GitBranchRef(name = branchName, current = false, isDefault = false, worktreePath = null))
        }
        val updated = if (switchRef) {
            current.copy(refName = branchName, threadBranch = branchName, isDefaultRef = false)
        } else {
            current
        }
        statuses[k] = updated
        return CoreValueResult.Success(GitBranchMutationOutcome(branchName, updated))
    }

    override suspend fun createGitWorktree(
        environmentId: String,
        threadId: String,
        baseBranch: String,
        newBranch: String,
    ): CoreValueResult<GitWorktreeMutationOutcome> {
        if (threadId == PREVIEW_THREAD_FAILURE) {
            return CoreValueResult.Failure("Could not create worktree from '$baseBranch'.")
        }
        val k = key(environmentId, threadId)
        val current = statusFor(environmentId, threadId)
        val slug = newBranch.replace('/', '-')
        val path = "/Users/demo/.goat2/worktrees/goat/$slug"
        val list = branchesFor(environmentId, threadId)
        val updatedList = list.map { if (it.current) it.copy(current = false) else it }
        list.clear()
        list.add(GitBranchRef(name = newBranch, current = true, isDefault = false, worktreePath = path))
        list.addAll(updatedList)
        val updated = current.copy(
            refName = newBranch,
            threadBranch = newBranch,
            isDefaultRef = false,
            cwd = path,
            worktreePath = path,
        )
        statuses[k] = updated
        return CoreValueResult.Success(GitWorktreeMutationOutcome(newBranch, path, updated))
    }

    override suspend fun deleteGitBranch(
        environmentId: String,
        threadId: String,
        branchName: String,
        force: Boolean,
    ): CoreValueResult<GitDeleteBranchOutcome> {
        if (threadId == PREVIEW_THREAD_FAILURE) {
            return CoreValueResult.Failure("Could not delete branch '$branchName'.")
        }
        val current = statusFor(environmentId, threadId)
        if (current.refName == branchName) {
            return CoreValueResult.Failure("Cannot delete the currently checked out branch '$branchName'.")
        }
        val list = branchesFor(environmentId, threadId)
        val removed = list.removeAll { !it.isRemote && it.name == branchName }
        if (!removed) {
            return CoreValueResult.Failure("Branch '$branchName' was not found.")
        }
        return CoreValueResult.Success(GitDeleteBranchOutcome(branch = branchName, deleted = true, updatedStatus = current))
    }

    override suspend fun preparePullRequestThread(
        environmentId: String,
        threadId: String,
        reference: String,
        mode: GitPreparePullRequestThreadMode,
    ): CoreValueResult<GitPreparePullRequestThreadOutcome> {
        if (threadId == PREVIEW_THREAD_FAILURE) {
            return CoreValueResult.Failure("Could not prepare pull request '$reference'.")
        }
        val refClean = reference.trim().removePrefix("#").ifEmpty { "1" }
        val branch = "pr/$refClean"
        val current = statusFor(environmentId, threadId)
        val worktreePath = if (mode == GitPreparePullRequestThreadMode.WORKTREE) {
            "/Users/demo/.goat2/worktrees/goat/pr-$refClean"
        } else {
            null
        }
        return CoreValueResult.Success(
            GitPreparePullRequestThreadOutcome(
                branch = branch,
                worktreePath = worktreePath,
                mode = mode,
                cwd = worktreePath ?: current.cwd,
            ),
        )
    }

    override suspend fun refreshVcsUpstream(
        environmentId: String,
        threadId: String,
        includePr: Boolean,
        includeBranchChanges: Boolean,
    ): CoreValueResult<GitThreadStatusSnapshot> = loadGitStatus(environmentId, threadId, refresh = true)

    override suspend fun loadWorkspaceGitStatus(
        environmentId: String,
        threadId: String,
    ): CoreValueResult<WorkspaceGitStatusResult> {
        if (threadId == PREVIEW_THREAD_FAILURE) {
            return CoreValueResult.Failure("Could not load workspace git status.")
        }
        val status = statusFor(environmentId, threadId)
        val entries = status.workingTreeFiles.map { file ->
            WorkspaceGitStatusEntry(path = file.path, status = "modified")
        }
        return CoreValueResult.Success(WorkspaceGitStatusResult(entries = entries, truncated = false))
    }

    override suspend fun searchWorkspaceContents(
        environmentId: String,
        threadId: String,
        query: String,
        limit: Int,
        caseSensitive: Boolean,
        wholeWord: Boolean,
        useRegex: Boolean,
    ): CoreValueResult<WorkspaceSearchContentsResult> {
        if (threadId == PREVIEW_THREAD_FAILURE) {
            return CoreValueResult.Failure("Workspace content search failed.")
        }
        val needle = query.trim()
        if (needle.isEmpty()) {
            return CoreValueResult.Success(WorkspaceSearchContentsResult(matches = emptyList(), truncated = false))
        }
        val status = statusFor(environmentId, threadId)
        val matches = status.workingTreeFiles
            .mapIndexedNotNull { idx, file ->
                val start = file.path.indexOf(needle, ignoreCase = !caseSensitive)
                if (start >= 0) {
                    WorkspaceSearchMatch(
                        path = file.path,
                        lineNumber = idx + 1,
                        lineContent = file.path,
                        matchRanges = listOf(WorkspaceSearchMatchRange(start, start + needle.length)),
                    )
                } else {
                    null
                }
            }
            .take(limit.coerceIn(1, 500))
        return CoreValueResult.Success(WorkspaceSearchContentsResult(matches = matches, truncated = false))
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
            pr = null,
            cwd = "/Users/demo/.goat2/worktrees/goat/feat-android-git-sheets",
            worktreePath = "/Users/demo/.goat2/worktrees/goat/feat-android-git-sheets",
            capabilities = GitThreadCapabilities(
                canWriteSourceControl = true,
                canChangeThreadBranch = true,
                canManageBranchRefs = true,
                canCreateWorktree = true,
                gitPullSupported = true,
                gitTextGenerationSupported = true,
                canLinkPullRequests = true,
                canWatchPullRequests = true,
                canStartWatchPullRequests = true,
            ),
            repositoryHost = "github.com",
            repositoryName = "goat-si/goat",
        )

        private fun cleanSnapshot() = GitThreadStatusSnapshot(
            isRepo = true,
            refName = "main",
            threadBranch = "main",
            isDefaultRef = true,
            hasPrimaryRemote = true,
            hasUpstream = true,
            aheadCount = 0,
            behindCount = 0,
            aheadOfDefaultCount = 0,
            hasWorkingTreeChanges = false,
            workingTreeFiles = emptyList(),
            pr = null,
            cwd = "/Users/demo/Developer/goat",
            worktreePath = null,
            capabilities = GitThreadCapabilities(canLinkPullRequests = false),
            repositoryHost = "github.com",
            repositoryName = "goat-si/goat",
        )

        private fun aheadBehindSnapshot() = GitThreadStatusSnapshot(
            isRepo = true,
            refName = "fix/relay-reconnect-jitter",
            threadBranch = "fix/relay-reconnect-jitter",
            isDefaultRef = false,
            hasPrimaryRemote = true,
            hasUpstream = true,
            aheadCount = 3,
            behindCount = 2,
            aheadOfDefaultCount = 3,
            hasWorkingTreeChanges = false,
            workingTreeFiles = emptyList(),
            pr = GitBranchPrInfo(
                number = 6541,
                state = "open",
                url = "https://github.com/goat-si/goat/pull/6541",
            ),
            cwd = "/Users/demo/.goat2/worktrees/goat/fix-relay-reconnect-jitter",
            worktreePath = "/Users/demo/.goat2/worktrees/goat/fix-relay-reconnect-jitter",
            capabilities = GitThreadCapabilities(gitPullSupported = true, canLinkPullRequests = false),
            repositoryHost = "github.com",
            repositoryName = "goat-si/goat",
        )

        private fun defaultBranchSnapshot() = dirtyFeatureSnapshot().copy(
            refName = "main",
            threadBranch = "main",
            isDefaultRef = true,
            aheadCount = 2,
            aheadOfDefaultCount = 2,
            worktreePath = null,
            cwd = "/Users/demo/Developer/goat",
        )

        private fun noPullSupportSnapshot() = aheadBehindSnapshot().copy(
            capabilities = GitThreadCapabilities(gitPullSupported = false),
        )
    }
}
