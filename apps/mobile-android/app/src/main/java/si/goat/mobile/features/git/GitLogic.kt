package si.goat.mobile.features.git

import java.text.Normalizer
import java.text.NumberFormat
import java.util.Locale
import si.goat.mobile.core.GitBranchRef
import si.goat.mobile.core.GitSourceControlProviderKind
import si.goat.mobile.core.GitStackedAction
import si.goat.mobile.core.GitThreadStatusSnapshot

/** Verbatim RN `GIT_PULL_UNAVAILABLE_HINT` (`features/threads/git/gitPullAvailability.ts:9`). */
const val GIT_PULL_UNAVAILABLE_HINT =
    "Branch is behind upstream. Pull or rebase in a terminal first."

/** Verbatim RN `worktreeMoveBusy` (`state/use-selected-thread-git-actions.ts:59-60`). */
const val WORKTREE_MOVE_BUSY_MESSAGE =
    "This thread has a turn running, and moving it to another worktree would end it. Wait for the turn to finish, or press Stop, then try again."

/** Verbatim RN `ChangeRequestTerminology` (`packages/goat2-client/runtime/sourceControlClients.ts`). */
data class ChangeRequestTerminology(
    val shortLabel: String,
    val shortLabelWithArticle: String,
    val singular: String,
    val plural: String,
)

fun changeRequestTerminologyFor(kind: GitSourceControlProviderKind?): ChangeRequestTerminology =
    when (kind) {
        GitSourceControlProviderKind.GITLAB -> ChangeRequestTerminology(
            shortLabel = "MR",
            shortLabelWithArticle = "an MR",
            singular = "merge request",
            plural = "merge requests",
        )
        GitSourceControlProviderKind.UNKNOWN -> ChangeRequestTerminology(
            shortLabel = "change request",
            shortLabelWithArticle = "a change request",
            singular = "change request",
            plural = "change requests",
        )
        else -> ChangeRequestTerminology(
            shortLabel = "PR",
            shortLabelWithArticle = "a PR",
            singular = "pull request",
            plural = "pull requests",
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
    val label: String,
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
            label = "Commit",
            disabled = !canCommit,
            icon = GitMenuItemIcon.COMMIT,
            kind = GitMenuItemKind.OPEN_DIALOG,
            dialogAction = GitDialogAction.COMMIT,
        ),
        GitActionMenuItem(
            id = GitMenuItemId.PUSH,
            label = "Push",
            disabled = !canPush,
            icon = GitMenuItemIcon.PUSH,
            kind = GitMenuItemKind.OPEN_DIALOG,
            dialogAction = GitDialogAction.PUSH,
        ),
        if (hasOpenPr) {
            GitActionMenuItem(
                id = GitMenuItemId.PR,
                label = "View ${terminology.shortLabel}",
                disabled = !canOpenPr,
                icon = GitMenuItemIcon.PR,
                kind = GitMenuItemKind.OPEN_PR,
            )
        } else {
            GitActionMenuItem(
                id = GitMenuItemId.PR,
                label = "Create ${terminology.shortLabel}",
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
): String? {
    if (!item.disabled) return null
    if (isBusy) return "Git action in progress."
    if (gitStatus == null) return "Git status is unavailable."

    val hasBranch = gitStatus.refName != null
    val hasChanges = gitStatus.hasWorkingTreeChanges
    val hasOpenPr = gitStatus.pr?.state == "open"
    val isAhead = gitStatus.aheadCount > 0
    val isBehind = gitStatus.behindCount > 0
    val terminology = changeRequestTerminologyFor(gitStatus.sourceControlProviderKind)

    if (item.id == GitMenuItemId.COMMIT) {
        return if (!hasChanges) {
            "Worktree is clean. Make changes before committing."
        } else {
            "Commit is currently unavailable."
        }
    }

    if (item.id == GitMenuItemId.PUSH) {
        return when {
            !hasBranch -> "Detached HEAD: checkout a branch before pushing."
            hasChanges -> "Commit or stash local changes before pushing."
            isBehind -> "Branch is behind upstream. Pull/rebase before pushing."
            !gitStatus.hasUpstream && !hasOriginRemote -> "Add an \"origin\" remote before pushing."
            !isAhead -> "No local commits to push."
            else -> "Push is currently unavailable."
        }
    }

    return when {
        hasOpenPr -> "View ${terminology.shortLabel} is currently unavailable."
        !hasBranch -> "Detached HEAD: checkout a branch before creating ${terminology.shortLabelWithArticle}."
        !gitStatus.hasUpstream && !hasOriginRemote ->
            "Add an \"origin\" remote before creating ${terminology.shortLabelWithArticle}."
        (gitStatus.aheadOfDefaultCount ?: gitStatus.aheadCount) <= 0 ->
            "No local commits to include in ${terminology.shortLabelWithArticle}."
        isBehind -> "Branch is behind upstream. Pull/rebase before creating ${terminology.shortLabelWithArticle}."
        else -> "Create ${terminology.shortLabel} is currently unavailable."
    }
}

/** Mirrors RN `statusSummary` (`features/threads/git/gitSheetComponents.tsx:62-101`). */
fun gitStatusSummary(gitStatus: GitThreadStatusSnapshot?): String {
    if (gitStatus == null) return "Loading branch status\u2026"
    if (!gitStatus.isRepo) return "Not a git repository"

    val parts = mutableListOf<String>()
    if (gitStatus.hasWorkingTreeChanges) {
        val fileCount = gitStatus.workingTreeFiles.size
        parts += "$fileCount file${if (fileCount == 1) "" else "s"} changed"
    } else {
        parts += "Clean"
    }
    if (gitStatus.aheadCount > 0) parts += "${gitStatus.aheadCount} ahead"
    if (gitStatus.behindCount > 0) parts += "${gitStatus.behindCount} behind"
    val pr = gitStatus.pr
    if (pr != null && pr.state == "open") {
        val shortLabel = changeRequestTerminologyFor(gitStatus.sourceControlProviderKind).shortLabel
        parts += "$shortLabel #${pr.number} open"
    }
    return parts.joinToString(" \u00b7 ")
}

/** Mirrors RN `rowStatusDetail` (`features/threads/git/GitOverviewSheet.tsx:224-243`). */
fun gitOverviewRowStatusDetail(
    item: GitActionMenuItem,
    status: GitThreadStatusSnapshot?,
): String? {
    if (status == null) return null
    val shortLabel = changeRequestTerminologyFor(status.sourceControlProviderKind).shortLabel
    return when {
        item.dialogAction == GitDialogAction.COMMIT && status.hasWorkingTreeChanges -> {
            val fileCount = status.workingTreeFiles.size
            "$fileCount file${if (fileCount == 1) "" else "s"} changed"
        }
        item.dialogAction == GitDialogAction.PUSH && status.aheadCount > 0 -> {
            val ahead = status.aheadCount
            "$ahead commit${if (ahead == 1) "" else "s"} ahead"
        }
        item.kind == GitMenuItemKind.OPEN_PR && status.pr != null -> {
            "$shortLabel #${status.pr.number} ${status.pr.state}"
        }
        else -> null
    }
}

/** Mirrors RN `PullLatestRow` (`features/threads/git/gitPullAvailability.ts:11-33`). */
data class PullLatestRowState(
    val description: String,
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
        description = "This connection cannot change source control.",
        disabled = true,
    )
    !gitPullSupported -> PullLatestRowState(
        description = GIT_PULL_UNAVAILABLE_HINT,
        disabled = true,
    )
    else -> PullLatestRowState(
        description = "$behindCount commit${if (behindCount == 1) "" else "s"} behind upstream",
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
    val title: String,
    val description: String,
    val continueLabel: String,
)

fun resolveDefaultBranchActionDialogCopy(
    action: GitStackedAction,
    branchName: String,
    includesCommit: Boolean,
    terminology: ChangeRequestTerminology,
): DefaultBranchActionDialogCopy {
    val suffix = " on \"$branchName\". You can continue on this branch or create a feature branch and run the same action there."
    val shortLabel = terminology.shortLabel
    val shortLabelWithArticle = terminology.shortLabelWithArticle
    if (action == GitStackedAction.PUSH || action == GitStackedAction.COMMIT_PUSH) {
        return if (includesCommit) {
            DefaultBranchActionDialogCopy(
                title = "Commit & push to default branch?",
                description = "This action will commit and push changes$suffix",
                continueLabel = "Commit & push to $branchName",
            )
        } else {
            DefaultBranchActionDialogCopy(
                title = "Push to default branch?",
                description = "This action will push local commits$suffix",
                continueLabel = "Push to $branchName",
            )
        }
    }
    return if (includesCommit) {
        DefaultBranchActionDialogCopy(
            title = "Commit, push & create $shortLabel from default branch?",
            description = "This action will commit, push, and create $shortLabelWithArticle$suffix",
            continueLabel = "Commit, push & create $shortLabel",
        )
    } else {
        DefaultBranchActionDialogCopy(
            title = "Push & create $shortLabel from default branch?",
            description = "This action will push local commits and create $shortLabelWithArticle$suffix",
            continueLabel = "Push & create $shortLabel",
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
