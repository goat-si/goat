package si.goat.mobile.features.threads.newtask

import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskBranch
import si.goat.mobile.core.models.NewTaskEnvironment
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.core.models.NewTaskWorkspaceMode

/**
 * RN matchCarriedFleetProject (new-task-project-selection.ts:86-115): the one project on another machine that
 * carries the draft's project there, or null for the person's choice. The same repository when one project there
 * has it (several: the one in a folder of the same name), else a unique folder-name match among projects that name
 * no other repository. Never by title, and never the first of several.
 */
fun matchCarriedFleetProject(projectsOnTarget: List<NewTaskProject>, selected: NewTaskProject?): NewTaskProject? {
    if (selected == null) return null
    val carriedKey = selected.repositoryKey
    val folder = workspaceFolderName(selected.workspaceRoot)
    fun sameFolder(project: NewTaskProject) = folder != null && workspaceFolderName(project.workspaceRoot) == folder
    if (carriedKey != null) {
        val byKey = projectsOnTarget.filter { it.repositoryKey == carriedKey }
        if (byKey.size == 1) return byKey.single()
        if (byKey.size > 1) return byKey.filter(::sameFolder).singleOrNull()
    }
    return projectsOnTarget.filter { sameFolder(it) && (carriedKey == null || it.repositoryKey == null) }.singleOrNull()
}

/** What picking a fleet machine does to the draft (RN NewTaskFleetSwitchOutcome). */
sealed interface FleetSwitch {
    data class Switched(val project: NewTaskProject) : FleetSwitch
    data object ChooseProject : FleetSwitch
}

/**
 * RN switchToFleetMachine (new-task-flow-provider.tsx): a No project draft moves to No project there; another draft
 * moves to its carried project, or the person picks one of that machine's projects.
 */
fun fleetSwitch(catalog: NewTaskCatalog, selected: NewTaskProject, fleetEnvironmentId: String): FleetSwitch {
    if (selected.isScratch) return FleetSwitch.Switched(noProjectStartLocation(fleetEnvironmentId))
    val onTarget = catalog.projects.filter { it.environmentId == fleetEnvironmentId && !it.isArchived && !it.isScratch }
    return matchCarriedFleetProject(onTarget, selected)?.let { FleetSwitch.Switched(it) } ?: FleetSwitch.ChooseProject
}

/** RN FleetEnvironmentPickerRow detail: "{status} · via {machine}" (NewTaskContextPickerScreens.tsx:96-99). */
fun fleetStatusLine(catalog: NewTaskCatalog, environment: NewTaskEnvironment): String {
    val fleet = environment.fleet ?: return environment.statusText
    val via = catalog.environment(fleet.transportEnvironmentId)?.label
    return if (via == null) fleet.status.label else "${fleet.status.label} · via $via"
}

/** The environment whose connection and permissions a draft's machine uses: a fleet machine's relaying host. */
fun NewTaskCatalog.connectionOf(environment: NewTaskEnvironment?): NewTaskEnvironment? =
    environment?.fleet?.let { environment(it.transportEnvironmentId) } ?: environment

/** What tapping a branch in the Branch picker does (RN NewTaskBranchPickerRouteScreen.selectBranch). */
sealed interface BranchPick {
    /** No checkout needed: the branch becomes the draft's as it is. */
    data object Select : BranchPick
    data object Checkout : BranchPick

    /** RN "{machine} stays on its branch": without a thread there, nothing checks out a branch on a fleet machine. */
    data class FleetStaysOnBranch(val machineLabel: String) : BranchPick

    /** A paired checkout this device may not write (RN AuthSourceControlWriteScope): the row cannot be picked. */
    data object NotAllowed : BranchPick
}

fun planNewTaskBranchPick(catalog: NewTaskCatalog, project: NewTaskProject, branch: NewTaskBranch, mode: NewTaskWorkspaceMode): BranchPick {
    val environment = catalog.environment(project.environmentId)
    val needsCheckout = shouldCheckoutNewTaskBranch(branch, mode)
    return when {
        !needsCheckout -> BranchPick.Select
        environment?.fleet != null -> BranchPick.FleetStaysOnBranch(environment.label)
        environment?.canWriteSourceControl == false -> BranchPick.NotAllowed
        else -> BranchPick.Checkout
    }
}

/**
 * RN buildNewTaskFleetThreadStart (use-new-task-fleet.ts:227-229): the machine keeps its own checkout, so a Local
 * start names a branch only when it runs in an existing worktree; a new worktree starts from the chosen base.
 */
fun fleetStartBranch(mode: NewTaskWorkspaceMode, localWorktreePath: String?, branch: String?): String? =
    if (mode == NewTaskWorkspaceMode.WORKTREE || localWorktreePath != null) branch else null
