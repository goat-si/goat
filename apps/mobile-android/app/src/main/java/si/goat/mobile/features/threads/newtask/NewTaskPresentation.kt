package si.goat.mobile.features.threads.newtask

import si.goat.mobile.core.models.NewTaskBranch
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.core.models.NewTaskWorkspaceMode

/** RN `draftContextPlacement` (new-task-context-presentation.ts:7-9): short windows show the compact row. */
fun draftContextIsCompact(viewportHeightDp: Float): Boolean = viewportHeightDp < 380f

/** RN `resolveNewTaskWorkspaceLabel` (new-task-context-presentation.ts:22-30). */
fun newTaskWorkspaceLabel(mode: NewTaskWorkspaceMode, worktreePath: String?): String = when {
    mode == NewTaskWorkspaceMode.WORKTREE -> "New worktree"
    worktreePath != null -> "Worktree"
    else -> "Local"
}

/** RN `resolveNewTaskBranchLabel` (new-task-context-presentation.ts:83-102); GitHub's short label is "PR". */
fun newTaskBranchLabel(
    branchName: String?,
    startFromOrigin: Boolean,
    mode: NewTaskWorkspaceMode,
    pullRequestReference: String? = null,
): String = when {
    mode == NewTaskWorkspaceMode.WORKTREE && pullRequestNumber(pullRequestReference) != null ->
        "From PR #${pullRequestNumber(pullRequestReference)}"
    branchName == null -> "Choose branch"
    mode == NewTaskWorkspaceMode.LOCAL -> branchName
    startFromOrigin -> "From $branchName (remote)"
    else -> "From $branchName"
}

private fun pullRequestNumber(reference: String?): Int? =
    reference?.let { Regex("""/pull/(\d+)""").find(it)?.groupValues?.get(1)?.toIntOrNull() }

/** RN `resolveNewTaskBranchWorktreePath` (new-task-context-presentation.ts:32-45). */
fun newTaskBranchWorktreePath(mode: NewTaskWorkspaceMode, projectCwd: String, branchWorktreePath: String?): String? =
    if (mode == NewTaskWorkspaceMode.WORKTREE || branchWorktreePath.isNullOrEmpty() || branchWorktreePath == projectCwd) {
        null
    } else {
        branchWorktreePath
    }

/** RN `shouldCheckoutNewTaskBranch` (new-task-context-presentation.ts:104-110). */
fun shouldCheckoutNewTaskBranch(branch: NewTaskBranch, mode: NewTaskWorkspaceMode): Boolean =
    mode == NewTaskWorkspaceMode.LOCAL && !branch.current && branch.worktreePath.isNullOrEmpty()

/** RN `branchBadgeLabel` (new-task-branch-badge.ts), upper-cased as the picker shows it. */
fun newTaskBranchBadge(branch: NewTaskBranch, projectRoot: String?): String? = when {
    branch.current -> "CURRENT"
    !branch.worktreePath.isNullOrEmpty() && branch.worktreePath != projectRoot -> "WORKTREE"
    branch.isRemote -> "REMOTE"
    branch.isDefault -> "DEFAULT"
    else -> null
}

/** RN `sanitizeNewRefName` as the branch search uses it: trimmed, spaces become dashes. */
fun branchSearchQuery(raw: String): String = raw.trim().replace(Regex("""\s+"""), "-")

/** RN `filterNewTaskBranches` with `sanitizeNewRefName`'s whitespace handling (new-task-context-presentation.ts:112-121). */
fun filterNewTaskBranches(branches: List<NewTaskBranch>, rawQuery: String): List<NewTaskBranch> {
    val query = branchSearchQuery(rawQuery).lowercase()
    return if (query.isEmpty()) branches else branches.filter { query in it.name.lowercase() }
}

/**
 * The branch a draft shows and sends (RN `fillNewTaskWorkspaceBranch`, new-task-context-presentation.ts:129-160):
 * the chosen one, else the default branch for a new worktree, else the current checkout for Local.
 */
fun effectiveNewTaskBranch(selected: String?, mode: NewTaskWorkspaceMode, branches: List<NewTaskBranch>): String? =
    selected ?: when (mode) {
        NewTaskWorkspaceMode.WORKTREE ->
            (branches.firstOrNull { it.isDefault } ?: branches.firstOrNull { !it.isRemote && it.current })?.name
        NewTaskWorkspaceMode.LOCAL -> branches.firstOrNull { !it.isRemote && it.current }?.name
    }

/** RN `newTaskModelUnavailableMessage` (new-task-context-presentation.ts:172-176). */
fun newTaskModelUnavailableMessage(connected: Boolean, environmentLabel: String): String = if (connected) {
    "Your draft is saved on this device. $environmentLabel has no model available. " +
        "Install or sign in to a provider there to choose one."
} else {
    "Your draft is saved on this device. Connect to an environment to choose its first model."
}

/** RN DraftEnvironmentControl accessibility label (DraftEnvironmentControl.tsx:21-26). */
fun draftEnvironmentAccessibilityLabel(label: String, phase: NewTaskConnectionPhase?): String =
    if (phase == NewTaskConnectionPhase.CONNECTED) {
        "Choose environment, $label, connected"
    } else {
        "Choose environment, $label, offline"
    }

/** The title, detail and spinner of the project chooser's empty state (deriveProjectEmptyState, NewTaskRouteScreen.tsx:60-115). */
data class ProjectEmptyState(val title: String, val detail: String, val loading: Boolean)

fun deriveProjectEmptyState(catalog: NewTaskCatalog): ProjectEmptyState {
    if (catalog.isLoadingConnections) {
        return ProjectEmptyState("Loading environments", "Checking saved environments on this device.", loading = true)
    }
    if (!catalog.hasConnections) {
        return ProjectEmptyState("Connect your computer", "Connect your computer before creating a task.", loading = false)
    }
    val phases = catalog.environments.map { it.phase }.toSet()
    val unsupported = NewTaskConnectionPhase.UNSUPPORTED in phases && NewTaskConnectionPhase.CONNECTED !in phases
    val unavailable = NewTaskConnectionPhase.CONNECTED !in phases &&
        NewTaskConnectionPhase.CONNECTING !in phases && NewTaskConnectionPhase.RECONNECTING !in phases
    if ((unsupported || unavailable) && !catalog.hasLoadedProjects) {
        return ProjectEmptyState(
            title = if (unsupported) "Client not supported" else "Environment unavailable",
            detail = catalog.connectionError
                ?: "The saved environment is offline. Check the URL or start the environment, then retry.",
            loading = false,
        )
    }
    val connecting = NewTaskConnectionPhase.CONNECTING in phases || NewTaskConnectionPhase.RECONNECTING in phases
    val projectsOnTheirWay = catalog.projects.isEmpty() && (connecting || catalog.pendingProjectEnvironmentIds.isNotEmpty())
    if ((projectsOnTheirWay || (connecting && !catalog.hasLoadedProjects)) && catalog.connectionError == null) {
        return ProjectEmptyState("Connecting to environment", "Loading projects from the saved environment.", loading = true)
    }
    return ProjectEmptyState("No projects found", "The connected environment did not report any projects.", loading = false)
}

/**
 * Why the draft cannot be sent yet (RN setupBlockReason, NewTaskDraftScreen.tsx:1009-1017), or null.
 * A new worktree needs a base branch.
 */
fun newTaskSetupBlockReason(submitting: Boolean, mode: NewTaskWorkspaceMode, branch: String?, isGitRepo: Boolean): String? =
    when {
        submitting -> "Starting the thread…"
        mode == NewTaskWorkspaceMode.WORKTREE && (branch == null || !isGitRepo) ->
            "Choose a base branch before creating a worktree."
        else -> null
    }
