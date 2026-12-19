package si.goat.mobile.core

/**
 * Source control host provider kind matching RN `SourceControlProviderKind`
 * (`packages/goat2-client/runtime/sourceControlClients.ts`).
 */
enum class GitSourceControlProviderKind {
    GITHUB,
    GITLAB,
    BITBUCKET,
    FORGEJO,
    AZURE_DEVOPS,
    GITCAFE,
    CURSOR_ORIGIN,
    UNKNOWN,
    DEFAULT,
}

/** A changed file in the working tree (`VcsStatusResult.workingTree.files`). */
data class GitChangedFile(
    val path: String,
    val insertions: Int,
    val deletions: Int,
)

/** Open/merged/closed change request on the checked-out branch (`VcsStatusResult.pr`). */
data class GitBranchPrInfo(
    val number: Int,
    val state: String,
    val url: String? = null,
)

/** Capabilities and scopes governing what Git UI controls are active for a thread. */
data class GitThreadCapabilities(
    val canWriteSourceControl: Boolean = true,
    val canChangeThreadBranch: Boolean = true,
    val canManageBranchRefs: Boolean = true,
    val canCreateWorktree: Boolean = true,
    val gitPullSupported: Boolean = true,
    val gitTextGenerationSupported: Boolean = true,
    val canLinkPullRequests: Boolean = false,
    val canWatchPullRequests: Boolean = false,
    val canStartWatchPullRequests: Boolean = false,
)

/** A thread-linked pull/merge request row shown in `GitOverviewSheet` (`LinkedPullRequestList.tsx`). */
data class GitLinkedPullRequest(
    val host: String,
    val repository: String,
    val number: Int,
    val url: String,
    val title: String? = null,
    val state: String? = null,
    val isDraft: Boolean = false,
    val hasConflict: Boolean = false,
    val checksState: String? = null,
    val reviewDecision: String? = null,
    val additions: Int = 0,
    val deletions: Int = 0,
    val updatedRelativeLabel: String? = null,
    val isWatching: Boolean = false,
    val source: String = "manual",
    val depth: Int = 0,
    val stackSize: Int? = null,
)

/**
 * Thread Git status snapshot combining RN `vcsEnvironment.status`, `useSelectedThreadWorktree`,
 * `useSelectedThreadGitActions` permissions, `useGitPullCapability`, and `deriveCloudTaskState`.
 */
data class GitThreadStatusSnapshot(
    val isRepo: Boolean = true,
    val refName: String? = null,
    val threadBranch: String? = null,
    val isDefaultRef: Boolean = false,
    val hasPrimaryRemote: Boolean = true,
    val hasUpstream: Boolean = true,
    val aheadCount: Int = 0,
    val behindCount: Int = 0,
    val aheadOfDefaultCount: Int? = null,
    val hasWorkingTreeChanges: Boolean = false,
    val workingTreeFiles: List<GitChangedFile> = emptyList(),
    val pr: GitBranchPrInfo? = null,
    val sourceControlProviderKind: GitSourceControlProviderKind = GitSourceControlProviderKind.GITHUB,
    val showLocalWorkspace: Boolean = true,
    val cwd: String? = null,
    val worktreePath: String? = null,
    val hasRunningTurn: Boolean = false,
    val capabilities: GitThreadCapabilities = GitThreadCapabilities(),
    val linkedPullRequests: List<GitLinkedPullRequest> = emptyList(),
    val repositoryHost: String? = null,
    val repositoryName: String? = null,
)

/** Branch ref filter matching RN `VcsListRefsInput.refKind`. */
enum class GitRefKind {
    LOCAL,
    REMOTE,
    ALL,
}

/** A Git branch ref matching RN `VcsRef` (`packages/contracts/src/vcs.ts`). */
data class GitBranchRef(
    val name: String,
    val current: Boolean = false,
    val isDefault: Boolean = false,
    val isRemote: Boolean = false,
    val remoteName: String? = null,
    val worktreePath: String? = null,
)

/** Paginated branch response matching RN `VcsListRefsResult` (`state/queries.ts:usePaginatedBranches`). */
data class GitBranchPage(
    val refs: List<GitBranchRef>,
    val isRepo: Boolean = true,
    val hasPrimaryRemote: Boolean = true,
    val nextCursor: Int? = null,
    val totalCount: Int = refs.size,
)

/** Stacked Git action matching RN `GitStackedAction` (`packages/contracts/src/git.ts`). */
enum class GitStackedAction(val wireValue: String) {
    COMMIT("commit"),
    PUSH("push"),
    CREATE_PR("create_pr"),
    COMMIT_PUSH("commit_push"),
    COMMIT_PUSH_PR("commit_push_pr"),
    ;

    companion object {
        fun fromWireValue(value: String?): GitStackedAction? =
            entries.firstOrNull { it.wireValue == value }
    }
}

/** Request payload matching RN `GitActionRequestInput`. */
data class GitStackedActionRequest(
    val action: GitStackedAction,
    val commitMessage: String? = null,
    val featureBranch: Boolean = false,
    val filePaths: List<String>? = null,
)

/** Outcome of `vcsActionManager.runStackedAction` (`GitRunStackedActionResult`). */
data class GitStackedActionOutcome(
    val toastTitle: String,
    val toastDescription: String? = null,
    val createdBranchName: String? = null,
    val prUrl: String? = null,
    val updatedStatus: GitThreadStatusSnapshot? = null,
)

enum class GitPullOutcomeStatus {
    PULLED,
    SKIPPED_UP_TO_DATE,
}

/** Outcome of `vcsEnvironment.pull`. */
data class GitPullOutcome(
    val status: GitPullOutcomeStatus,
    val refName: String,
    val updatedStatus: GitThreadStatusSnapshot? = null,
)

/** Outcome of `vcsEnvironment.switchRef` or `vcsEnvironment.createRef`. */
data class GitBranchMutationOutcome(
    val refName: String,
    val updatedStatus: GitThreadStatusSnapshot? = null,
)

/** Outcome of `vcsEnvironment.createWorktree`. */
data class GitWorktreeMutationOutcome(
    val branchName: String,
    val worktreePath: String,
    val updatedStatus: GitThreadStatusSnapshot? = null,
)
