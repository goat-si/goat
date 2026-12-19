package si.goat.mobile.features.git

import androidx.annotation.StringRes
import java.text.Normalizer
import java.text.NumberFormat
import java.util.Locale
import si.goat.mobile.R
import si.goat.mobile.core.GitBranchRef
import si.goat.mobile.core.GitSourceControlProviderKind
import si.goat.mobile.core.GitStackedAction
import si.goat.mobile.core.GitThreadStatusSnapshot

/** Verbatim RN `GIT_PULL_UNAVAILABLE_HINT` (`features/threads/git/gitPullAvailability.ts:9`). */
val GIT_PULL_UNAVAILABLE_HINT: GitText = GitText.Res(R.string.a8_git_pull_unavailable_hint)

/** Verbatim RN `worktreeMoveBusy` (`state/use-selected-thread-git-actions.ts:59-60`). */
val WORKTREE_MOVE_BUSY_MESSAGE: GitText = GitText.Res(R.string.a8_git_worktree_move_busy)

/** Verbatim RN `ChangeRequestTerminology` (`packages/goat2-client/runtime/sourceControlClients.ts`). */
data class ChangeRequestTerminology(
    @StringRes val shortLabelRes: Int,
    @StringRes val shortLabelWithArticleRes: Int,
    @StringRes val singularRes: Int,
    @StringRes val pluralRes: Int,
) {
    val shortLabel: GitText get() = GitText.Res(shortLabelRes)
    val shortLabelWithArticle: GitText get() = GitText.Res(shortLabelWithArticleRes)
    val singular: GitText get() = GitText.Res(singularRes)
    val plural: GitText get() = GitText.Res(pluralRes)
}

fun changeRequestTerminologyFor(kind: GitSourceControlProviderKind?): ChangeRequestTerminology =
    when (kind) {
        GitSourceControlProviderKind.GITLAB -> ChangeRequestTerminology(
            shortLabelRes = R.string.a8_git_term_mr_short,
            shortLabelWithArticleRes = R.string.a8_git_term_mr_short_article,
            singularRes = R.string.a8_git_term_mr_singular,
            pluralRes = R.string.a8_git_term_mr_plural,
        )
        GitSourceControlProviderKind.UNKNOWN -> ChangeRequestTerminology(
            shortLabelRes = R.string.a8_git_term_cr_short,
            shortLabelWithArticleRes = R.string.a8_git_term_cr_short_article,
            singularRes = R.string.a8_git_term_cr_singular,
            pluralRes = R.string.a8_git_term_cr_plural,
        )
        else -> ChangeRequestTerminology(
            shortLabelRes = R.string.a8_git_term_pr_short,
            shortLabelWithArticleRes = R.string.a8_git_term_pr_short_article,
            singularRes = R.string.a8_git_term_pr_singular,
            pluralRes = R.string.a8_git_term_pr_plural,
        )
    }

fun capitalizeTerm(term: String): String =
    if (term.isEmpty()) term else term.replaceFirstChar { it.uppercaseChar() }

fun canCreateChangeRequest(gitStatus: GitThreadStatusSnapshot?): Boolean =
    gitStatus?.sourceControlProviderKind != GitSourceControlProviderKind.UNKNOWN

enum class GitMenuItemId { COMMIT, PUSH, PR }
enum class GitMenuItemIcon { COMMIT, PUSH, PR }
enum class GitMenuItemKind { OPEN_DIALOG, OPEN_PR }
enum class GitDialogAction { COMMIT, PUSH, CREATE_PR }

/** Mirrors RN `GitActionMenuItem` (`packages/goat2-client/runtime/state/gitActions.ts:8-15`). */
data class GitActionMenuItem(
    val id: GitMenuItemId,
    val label: GitText,
    val disabled: Boolean,
    val icon: GitMenuItemIcon,
    val kind: GitMenuItemKind,
    val dialogAction: GitDialogAction? = null,
)

/** Mirrors RN `buildMenuItems` (`packages/goat2-client/runtime/state/gitActions.ts:47-105`). */
fun buildGitMenuItems(
    gitStatus: GitThreadStatusSnapshot?,
    isBusy: Boolean,
    hasOriginRemote: Boolean = true,
): List<GitActionMenuItem> {
    if (gitStatus == null) return emptyList()
    val terminology = changeRequestTerminologyFor(gitStatus.sourceControlProviderKind)
    val hasBranch = gitStatus.refName != null
    val hasChanges = gitStatus.hasWorkingTreeChanges
    val hasOpenPr = gitStatus.pr?.state == "open"
    val isBehind = gitStatus.behindCount > 0
    val canPushWithoutUpstream = hasOriginRemote && !gitStatus.hasUpstream
    val canCommit = !isBusy && hasChanges
    val canPush = !isBusy &&
        hasBranch &&
        !hasChanges &&
        !isBehind &&
        gitStatus.aheadCount > 0 &&
        (gitStatus.hasUpstream || canPushWithoutUpstream)
    val canCreatePr = canCreateChangeRequest(gitStatus) &&
        !isBusy &&
        hasBranch &&
        !hasOpenPr &&
        (gitStatus.aheadOfDefaultCount ?: gitStatus.aheadCount) > 0 &&
        !isBehind &&
        (gitStatus.hasUpstream || canPushWithoutUpstream)
    val canOpenPr = !isBusy && hasOpenPr

    return listOf(
        GitActionMenuItem(
            id = GitMenuItemId.COMMIT,
            label = GitText.Res(R.string.a8_git_action_commit),
            disabled = !canCommit,
            icon = GitMenuItemIcon.COMMIT,
            kind = GitMenuItemKind.OPEN_DIALOG,
            dialogAction = GitDialogAction.COMMIT,
        ),
        GitActionMenuItem(
            id = GitMenuItemId.PUSH,
            label = GitText.Res(R.string.a8_git_action_push),
            disabled = !canPush,
            icon = GitMenuItemIcon.PUSH,
            kind = GitMenuItemKind.OPEN_DIALOG,
            dialogAction = GitDialogAction.PUSH,
        ),
        if (hasOpenPr) {
            GitActionMenuItem(
                id = GitMenuItemId.PR,
                label = GitText.Res(R.string.a8_git_action_view_cr, terminology.shortLabel),
                disabled = !canOpenPr,
                icon = GitMenuItemIcon.PR,
                kind = GitMenuItemKind.OPEN_PR,
            )
        } else {
            GitActionMenuItem(
                id = GitMenuItemId.PR,
                label = GitText.Res(R.string.a8_git_action_create_cr, terminology.shortLabel),
                disabled = !canCreatePr,
                icon = GitMenuItemIcon.PR,
                kind = GitMenuItemKind.OPEN_DIALOG,
                dialogAction = GitDialogAction.CREATE_PR,
            )
        },
    )
}

/** Mirrors RN `getGitActionDisabledReason` (`packages/goat2-client/runtime/state/gitActions.ts:227-285`). */
fun getGitActionDisabledReason(
    item: GitActionMenuItem,
    gitStatus: GitThreadStatusSnapshot?,
    isBusy: Boolean,
    hasOriginRemote: Boolean,
): GitText? {
    if (!item.disabled) return null
    if (isBusy) return GitText.Res(R.string.a8_git_disabled_in_progress)
    if (gitStatus == null) return GitText.Res(R.string.a8_git_disabled_status_unavailable)

    val hasBranch = gitStatus.refName != null
    val hasChanges = gitStatus.hasWorkingTreeChanges
    val hasOpenPr = gitStatus.pr?.state == "open"
    val isAhead = gitStatus.aheadCount > 0
    val isBehind = gitStatus.behindCount > 0
    val terminology = changeRequestTerminologyFor(gitStatus.sourceControlProviderKind)

    if (item.id == GitMenuItemId.COMMIT) {
        return if (!hasChanges) {
            GitText.Res(R.string.a8_git_disabled_worktree_clean)
        } else {
            GitText.Res(R.string.a8_git_disabled_commit_unavailable)
        }
    }

    if (item.id == GitMenuItemId.PUSH) {
        return when {
            !hasBranch -> GitText.Res(R.string.a8_git_disabled_detached_head_push)
            hasChanges -> GitText.Res(R.string.a8_git_disabled_changes_before_push)
            isBehind -> GitText.Res(R.string.a8_git_disabled_behind_push)
            !gitStatus.hasUpstream && !hasOriginRemote -> GitText.Res(R.string.a8_git_disabled_no_origin_push)
            !isAhead -> GitText.Res(R.string.a8_git_disabled_no_commits_push)
            else -> GitText.Res(R.string.a8_git_disabled_push_unavailable)
        }
    }

    return when {
        hasOpenPr -> GitText.Res(R.string.a8_git_disabled_view_cr_unavailable, terminology.shortLabel)
        !hasBranch -> GitText.Res(R.string.a8_git_disabled_detached_head_create_cr, terminology.shortLabelWithArticle)
        !gitStatus.hasUpstream && !hasOriginRemote ->
            GitText.Res(R.string.a8_git_disabled_no_origin_create_cr, terminology.shortLabelWithArticle)
        (gitStatus.aheadOfDefaultCount ?: gitStatus.aheadCount) <= 0 ->
            GitText.Res(R.string.a8_git_disabled_no_commits_create_cr, terminology.shortLabelWithArticle)
        isBehind -> GitText.Res(R.string.a8_git_disabled_behind_create_cr, terminology.shortLabelWithArticle)
        else -> GitText.Res(R.string.a8_git_disabled_create_cr_unavailable, terminology.shortLabel)
    }
}

/** Mirrors RN `statusSummary` (`features/threads/git/gitSheetComponents.tsx:62-101`). */
fun gitStatusSummary(gitStatus: GitThreadStatusSnapshot?): GitText {
    if (gitStatus == null) return GitText.Res(R.string.a8_git_status_loading)
    if (!gitStatus.isRepo) return GitText.Res(R.string.a8_git_status_not_a_repo)

    val parts = mutableListOf<GitText>()
    if (gitStatus.hasWorkingTreeChanges) {
        val fileCount = gitStatus.workingTreeFiles.size
        parts += GitText.Res(
            if (fileCount == 1) R.string.a8_git_status_file_changed_one else R.string.a8_git_status_file_changed_other,
            fileCount,
        )
    } else {
        parts += GitText.Res(R.string.a8_git_status_clean)
    }
    if (gitStatus.aheadCount > 0) parts += GitText.Res(R.string.a8_git_status_ahead, gitStatus.aheadCount)
    if (gitStatus.behindCount > 0) parts += GitText.Res(R.string.a8_git_status_behind, gitStatus.behindCount)
    val pr = gitStatus.pr
    if (pr != null && pr.state == "open") {
        val shortLabel = changeRequestTerminologyFor(gitStatus.sourceControlProviderKind).shortLabel
        parts += GitText.Res(R.string.a8_git_status_pr_open, shortLabel, pr.number)
    }
    return if (parts.size == 1) parts.first() else GitText.Joined(" \u00b7 ", parts)
}

/** Mirrors RN `rowStatusDetail` (`features/threads/git/GitOverviewSheet.tsx:224-243`). */
fun gitOverviewRowStatusDetail(
    item: GitActionMenuItem,
    status: GitThreadStatusSnapshot?,
): GitText? {
    if (status == null) return null
    val shortLabel = changeRequestTerminologyFor(status.sourceControlProviderKind).shortLabel
    return when {
        item.dialogAction == GitDialogAction.COMMIT && status.hasWorkingTreeChanges -> {
            val fileCount = status.workingTreeFiles.size
            GitText.Res(
                if (fileCount == 1) R.string.a8_git_status_file_changed_one else R.string.a8_git_status_file_changed_other,
                fileCount,
            )
        }
        item.dialogAction == GitDialogAction.PUSH && status.aheadCount > 0 -> {
            val ahead = status.aheadCount
            GitText.Res(
                if (ahead == 1) R.string.a8_git_status_commit_ahead_one else R.string.a8_git_status_commit_ahead_other,
                ahead,
            )
        }
        item.kind == GitMenuItemKind.OPEN_PR && status.pr != null -> {
            GitText.Res(R.string.a8_git_status_pr_state, shortLabel, status.pr.number, status.pr.state)
        }
        else -> null
    }
}

/** Mirrors RN `PullLatestRow` (`features/threads/git/gitPullAvailability.ts:11-33`). */
data class PullLatestRowState(
    val description: GitText,
    val disabled: Boolean,
)

fun pullLatestRow(
    behindCount: Int,
    canWriteSourceControl: Boolean,
    busy: Boolean,
    isRepo: Boolean,
    gitPullSupported: Boolean,
): PullLatestRowState = when {
    !canWriteSourceControl -> PullLatestRowState(
        description = GitText.Res(R.string.a8_git_cannot_change_source_control),
        disabled = true,
    )
    !gitPullSupported -> PullLatestRowState(
        description = GIT_PULL_UNAVAILABLE_HINT,
        disabled = true,
    )
    else -> PullLatestRowState(
        description = GitText.Res(
            if (behindCount == 1) R.string.a8_git_pull_behind_one else R.string.a8_git_pull_behind_other,
            behindCount,
        ),
        disabled = busy || !isRepo,
    )
}

enum class GitOverviewPresentation { SHEET, INSPECTOR }
enum class GitOverviewReviewNavigationAction { REPLACE, NAVIGATE }

/** Mirrors RN `resolveGitOverviewReviewNavigationAction` (`git-overview-navigation.ts:1-5`). */
fun resolveGitOverviewReviewNavigationAction(
    presentation: GitOverviewPresentation,
): GitOverviewReviewNavigationAction = when (presentation) {
    GitOverviewPresentation.SHEET -> GitOverviewReviewNavigationAction.REPLACE
    GitOverviewPresentation.INSPECTOR -> GitOverviewReviewNavigationAction.NAVIGATE
}

private val CONFIRMABLE_ACTIONS = setOf(
    GitStackedAction.PUSH,
    GitStackedAction.CREATE_PR,
    GitStackedAction.COMMIT_PUSH,
    GitStackedAction.COMMIT_PUSH_PR,
)

/** Mirrors RN `CONFIRMABLE_ACTIONS.find(...)` (`GitConfirmSheet.tsx:34-39, 64`). */
fun parseConfirmableAction(raw: String?): GitStackedAction? =
    GitStackedAction.fromWireValue(raw)?.takeIf { it in CONFIRMABLE_ACTIONS }

/** Mirrors RN `requiresDefaultBranchConfirmation` (`gitActions.ts:287-297`). */
fun requiresDefaultBranchConfirmation(
    action: GitStackedAction,
    isDefaultBranch: Boolean,
): Boolean = isDefaultBranch && action in CONFIRMABLE_ACTIONS

/** Mirrors RN `DefaultBranchActionDialogCopy` (`gitActions.ts:24-28, 299-335`). */
data class DefaultBranchActionDialogCopy(
    val title: GitText,
    val description: GitText,
    val continueLabel: GitText,
)

fun resolveDefaultBranchActionDialogCopy(
    action: GitStackedAction,
    branchName: String,
    includesCommit: Boolean,
    terminology: ChangeRequestTerminology,
): DefaultBranchActionDialogCopy {
    val shortLabel = terminology.shortLabel
    val shortLabelWithArticle = terminology.shortLabelWithArticle
    if (action == GitStackedAction.PUSH || action == GitStackedAction.COMMIT_PUSH) {
        return if (includesCommit) {
            DefaultBranchActionDialogCopy(
                title = GitText.Res(R.string.a8_git_confirm_commit_push_title),
                description = GitText.Res(R.string.a8_git_confirm_commit_push_desc, branchName),
                continueLabel = GitText.Res(R.string.a8_git_confirm_commit_push_continue, branchName),
            )
        } else {
            DefaultBranchActionDialogCopy(
                title = GitText.Res(R.string.a8_git_confirm_push_title),
                description = GitText.Res(R.string.a8_git_confirm_push_desc, branchName),
                continueLabel = GitText.Res(R.string.a8_git_confirm_push_continue, branchName),
            )
        }
    }
    return if (includesCommit) {
        DefaultBranchActionDialogCopy(
            title = GitText.Res(R.string.a8_git_confirm_commit_push_cr_title, shortLabel),
            description = GitText.Res(R.string.a8_git_confirm_commit_push_cr_desc, shortLabelWithArticle, branchName),
            continueLabel = GitText.Res(R.string.a8_git_confirm_commit_push_cr_continue, shortLabel),
        )
    } else {
        DefaultBranchActionDialogCopy(
            title = GitText.Res(R.string.a8_git_confirm_push_cr_title, shortLabel),
            description = GitText.Res(R.string.a8_git_confirm_push_cr_desc, shortLabelWithArticle, branchName),
            continueLabel = GitText.Res(R.string.a8_git_confirm_push_cr_continue, shortLabel),
        )
    }
}

private val DIACRITICS_REGEX = Regex("\\p{Mn}+")

/** Mirrors RN `sanitizeBranchFragment` (`packages/shared/src/git.ts:29-43`). */
fun sanitizeBranchFragment(raw: String): String {
    val folded = Normalizer.normalize(raw, Normalizer.Form.NFD).replace(DIACRITICS_REGEX, "")
    val normalized = folded
        .trim()
        .lowercase(Locale.US)
        .replace(Regex("['\"`]"), "")
        .replace(Regex("^[./\\s_-]+|[./\\s_-]+$"), "")
    val fragment = normalized
        .replace(Regex("[^a-z0-9/_-]+"), "-")
        .replace(Regex("/+"), "/")
        .replace(Regex("-+"), "-")
        .replace(Regex("^[./_-]+|[./_-]+$"), "")
        .take(64)
        .replace(Regex("[./_-]+$"), "")
    return fragment.ifEmpty { "update" }
}

/** Mirrors RN `sanitizeFeatureBranchName` (`packages/shared/src/git.ts:62-65`). */
fun sanitizeFeatureBranchName(raw: String): String {
    val sanitized = sanitizeBranchFragment(raw)
    return if ('/' in sanitized) sanitized else "feature/$sanitized"
}

private const val AUTO_FEATURE_BRANCH_FALLBACK = "feature/update"

/** Mirrors RN `resolveAutoFeatureBranchName` (`packages/shared/src/git.ts:69-97`). */
fun resolveAutoFeatureBranchName(
    existingBranchNames: List<String>,
    preferredBranch: String? = null,
): String {
    val preferred = preferredBranch?.trim()
    val resolvedBase = sanitizeFeatureBranchName(
        if (!preferred.isNullOrEmpty()) preferred else AUTO_FEATURE_BRANCH_FALLBACK,
    )
    val existingNames = existingBranchNames.map { it.lowercase(Locale.US) }
    val existingRefs = existingNames.toHashSet()
    val parts = resolvedBase.split('/')
    var resolved = ""
    parts.forEachIndexed { index, part ->
        val base = if (resolved.isNotEmpty()) "$resolved/$part" else part
        var candidate = base
        var suffix = 2
        while (candidate in existingRefs ||
            (index == parts.lastIndex && existingNames.any { it.startsWith("$candidate/") })
        ) {
            candidate = "$base-$suffix"
            suffix += 1
        }
        resolved = candidate
    }
    return resolved
}

fun deriveLocalBranchNameFromRemoteRef(branchName: String): String {
    val idx = branchName.indexOf('/')
    return if (idx <= 0 || idx == branchName.lastIndex) branchName else branchName.substring(idx + 1)
}

/** Mirrors RN `dedupeRemoteBranchesWithLocalMatches` (`packages/shared/src/git.ts:313-331`). */
fun dedupeRemoteBranchesWithLocalMatches(refs: List<GitBranchRef>): List<GitBranchRef> {
    val localNames = refs.asSequence().filterNot { it.isRemote }.map { it.name }.toHashSet()
    return refs.filter { ref ->
        if (!ref.isRemote || ref.remoteName != "origin") return@filter true
        val local = deriveLocalBranchNameFromRemoteRef(ref.name)
        local.isEmpty() || local !in localNames
    }
}

/** Mirrors RN `useSelectedThreadWorktree` (`state/use-selected-thread-worktree.ts:16-57`). */
fun resolveSelectedThreadWorktreeCwd(
    isRemoteMachineThread: Boolean,
    workspaceMode: String?,
    worktreePath: String?,
    effectiveCwd: String?,
    projectRoot: String?,
): String? {
    if (isRemoteMachineThread) return null
    fun nonBlank(v: String?) = v?.trim()?.takeIf { it.isNotEmpty() }
    fun samePath(a: String, b: String?): Boolean {
        if (b == null) return false
        return a.trim().trimEnd('/') == b.trim().trimEnd('/')
    }
    return if (workspaceMode == "worktree") {
        val wt = nonBlank(worktreePath)
        val eff = nonBlank(effectiveCwd)
        val candidate = if (wt == null) null else (eff ?: wt)
        if (candidate != null && !samePath(candidate, projectRoot)) candidate else null
    } else {
        nonBlank(worktreePath) ?: nonBlank(projectRoot)
    }
}

/** Mirrors RN `formatDiffCount` (`packages/goat2-client/src/shared/diffCount.ts:1-5`). */
fun formatDiffCount(count: Int): String = NumberFormat.getIntegerInstance(Locale.US).format(count)
