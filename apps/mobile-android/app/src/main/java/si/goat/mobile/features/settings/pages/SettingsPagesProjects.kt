package si.goat.mobile.features.settings.pages

import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.settings.SettingsArchivedThread
import si.goat.mobile.features.settings.SettingsConfirmation
import si.goat.mobile.features.settings.SettingsProjectGroup
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.SettingsScope
import si.goat.mobile.features.settings.SettingsSearch
import si.goat.mobile.features.settings.SettingsSuiteSnapshot

/**
 * Project overview and archived threads page models, pure logic, and preview mutation handler.
 * RN sources:
 * - features/archive/ArchivedThreadsScreen.tsx:54-420
 * - features/settings/SettingsProjectOverviewRouteScreen.tsx:95-474
 */

data class SettingsProjectCheckout(
    val id: String,
    val environmentId: String,
    val environmentLabel: String,
    val workspaceRoot: String,
    val displayUrl: String? = null,
    val connected: Boolean = true,
    val canRemove: Boolean = true,
)

/** Resolved state for Settings › Project overview (RN SettingsProjectOverviewRouteScreen.tsx:85-193). */
sealed interface ProjectOverviewState {
    data object NoProjectSelected : ProjectOverviewState
    data object NoCheckoutsInScope : ProjectOverviewState
    data class Ready(
        val group: SettingsProjectGroup,
        val displayName: String,
        val visibleCheckouts: List<SettingsProjectCheckout>,
        val hasOtherMembers: Boolean,
        val anyMemberOffline: Boolean,
        val canOrganize: Boolean,
        val canRemove: Boolean,
    ) : ProjectOverviewState
}

/** Pure helpers for Archived threads (RN features/archive/ArchivedThreadsScreen.tsx:54-420). */
object SettingsArchiveLogic {
    const val SEARCH_PLACEHOLDER = "Search archived threads"
    const val OPTIONS_A11Y = "Archived thread options"
    const val EMPTY_TITLE = "No archived threads"
    const val EMPTY_DETAIL = "Threads you archive will appear here."
    const val NO_MATCH_TITLE = "No matching threads"
    const val NO_MATCH_DETAIL = "Try another search or environment."

    fun isFiltered(ui: SettingsPageUi): Boolean =
        ui.archivedQuery.trim().isNotEmpty() || ui.archivedEnvironmentId != null

    fun emptyTitle(filtered: Boolean): String = if (filtered) NO_MATCH_TITLE else EMPTY_TITLE

    fun emptyDetail(filtered: Boolean): String = if (filtered) NO_MATCH_DETAIL else EMPTY_DETAIL

    fun unarchiveAccessibility(title: String): String = "Unarchive $title"

    /** RN thread-swipe-actions.tsx:104. */
    fun deleteAccessibility(title: String): String = "Delete $title"

    /** Builds the RN deletion confirmation (useThreadListActions.ts:255-313). */
    fun deleteConfirmation(
        thread: SettingsArchivedThread,
        softDeleteReceipts: Boolean? = null,
    ): SettingsConfirmation.DeleteArchivedThread = SettingsConfirmation.DeleteArchivedThread(
        threadId = thread.id,
        environmentId = thread.environmentId,
        threadTitle = thread.title,
        softDeleteReceipts = softDeleteReceipts,
        isRemoteMachine = thread.isRemoteMachine,
        machine = thread.machine,
    )

    fun filterAndSort(snapshot: SettingsSuiteSnapshot, ui: SettingsPageUi): List<SettingsArchivedThread> {
        val query = SettingsSearch.fold(ui.archivedQuery)
        val envId = ui.archivedEnvironmentId
        val envLabel = envId?.let { id -> snapshot.environments.firstOrNull { it.id == id }?.label }
        return snapshot.archived
            .filter { thread ->
                val envMatches = envId == null ||
                    thread.environmentId == envId ||
                    (envLabel != null && thread.machine == envLabel)
                val queryMatches = query.isEmpty() ||
                    SettingsSearch.fold(thread.title).contains(query) ||
                    SettingsSearch.fold(thread.machine).contains(query) ||
                    SettingsSearch.fold(thread.projectTitle).contains(query) ||
                    (thread.branch != null && SettingsSearch.fold(thread.branch).contains(query))
                envMatches && queryMatches
            }
            .sortedBy { if (ui.archivedNewestFirst) -it.archivedAtMillis else it.archivedAtMillis }
    }
}

/** Pure helpers for Project overview (RN SettingsProjectOverviewRouteScreen.tsx:95-474). */
object SettingsProjectOverviewLogic {
    const val HINT_NO_PROJECT = "Choose a project with the filter above to manage its name, checkouts and removal."
    const val HINT_NO_CHECKOUTS = "This project has no checkout on the selected connected environments. Change the filter above."

    fun checkoutCountLabel(count: Int): String = if (count == 1) "1 checkout" else "$count checkouts"

    fun pinSubtitle(offline: Boolean): String =
        if (offline) "Connect every machine with this project to change this."
        else "Pinned projects come first in project pickers."

    fun archiveLabel(archived: Boolean): String = if (archived) "Unarchive project" else "Archive project"

    fun archiveDescription(archived: Boolean): String =
        if (archived) "Hidden from project pickers. Threads and files are kept."
        else "Hides the project from project pickers. Threads and files are kept."

    fun removeLabel(hasOtherMembers: Boolean, visibleCount: Int): String = when {
        hasOtherMembers -> "Remove checkout"
        visibleCount > 1 -> "Remove this project everywhere"
        else -> "Remove project"
    }

    fun removeDescription(hasOtherMembers: Boolean, visibleCount: Int): String = when {
        hasOtherMembers ->
            "Deletes the selected machine's checkout entries and their threads. Other machines and files on disk are not touched."
        visibleCount > 1 ->
            "Deletes all $visibleCount checkout entries and their threads on every machine. Files on disk are not touched."
        else -> "Deletes the project entry and its threads. Files on disk are not touched."
    }

    fun removeCheckoutAccessibility(path: String): String = "Remove checkout $path"

    fun resolve(snapshot: SettingsSuiteSnapshot, scope: SettingsScope): ProjectOverviewState {
        val selectedKey = scope.selectedProjectKey
        val fallbackLabel = snapshot.hubInputs.selectedProjectLabel
        if (selectedKey == null && fallbackLabel.isNullOrBlank()) {
            return ProjectOverviewState.NoProjectSelected
        }
        val group = when {
            selectedKey != null -> snapshot.projectGroups.firstOrNull { it.key == selectedKey }
            else -> snapshot.projectGroups.firstOrNull { it.label == fallbackLabel }
                ?: fallbackLabel?.let { label ->
                    SettingsProjectGroup(key = label, label = label)
                }
        } ?: return ProjectOverviewState.NoCheckoutsInScope

        val selectedEnvIds = scope.selectedEnvironmentIds
        val connectedEnvs = snapshot.environments.filter { it.connected }
        val selectedConnectedIds = connectedEnvs
            .filter { selectedEnvIds == null || it.id in selectedEnvIds }
            .map { it.id }
            .toSet()

        val allCheckouts = if (group.checkouts.isNotEmpty()) {
            group.checkouts
        } else {
            val env = connectedEnvs.firstOrNull { selectedEnvIds == null || it.id in selectedEnvIds }
            if (env != null) {
                listOf(
                    SettingsProjectCheckout(
                        id = "chk-${group.key}",
                        environmentId = env.id,
                        environmentLabel = env.label,
                        workspaceRoot = "~/${group.label}",
                        displayUrl = env.displayUrl,
                        connected = env.connected,
                    ),
                )
            } else {
                emptyList()
            }
        }

        val visibleCheckouts = if (selectedConnectedIds.isEmpty() && snapshot.environments.isNotEmpty()) {
            emptyList()
        } else if (selectedConnectedIds.isEmpty()) {
            allCheckouts
        } else {
            allCheckouts.filter { it.environmentId in selectedConnectedIds }
        }
        if (visibleCheckouts.isEmpty()) return ProjectOverviewState.NoCheckoutsInScope

        val envById = snapshot.environments.associateBy { it.id }
        val anyOffline = allCheckouts.any { checkout ->
            val env = envById[checkout.environmentId]
            if (env != null) !env.connected else !checkout.connected
        }
        return ProjectOverviewState.Ready(
            group = group,
            displayName = group.label,
            visibleCheckouts = visibleCheckouts,
            hasOtherMembers = visibleCheckouts.size < allCheckouts.size,
            anyMemberOffline = anyOffline,
            canOrganize = group.canOrganize,
            canRemove = group.canRemove && visibleCheckouts.all { it.canRemove },
        )
    }
}

internal fun overview(snapshot: SettingsSuiteSnapshot, ui: SettingsPageUi = SettingsPageUi()): SettingsPage {
    return when (val resolved = SettingsProjectOverviewLogic.resolve(snapshot, ui.scope)) {
        ProjectOverviewState.NoProjectSelected -> page(
            SettingsRoute.PROJECT_OVERVIEW,
            emptyList(),
            emptyTitle = SettingsProjectOverviewLogic.HINT_NO_PROJECT,
        )
        ProjectOverviewState.NoCheckoutsInScope -> page(
            SettingsRoute.PROJECT_OVERVIEW,
            emptyList(),
            emptyTitle = SettingsProjectOverviewLogic.HINT_NO_CHECKOUTS,
        )
        is ProjectOverviewState.Ready -> {
            val sections = buildList {
                add(
                    section(
                        info("project.label", "Name", resolved.displayName),
                        info("project.checkoutsCount", "Checkouts", SettingsProjectOverviewLogic.checkoutCountLabel(resolved.visibleCheckouts.size)),
                        title = "Project",
                    ),
                )
                if (resolved.canOrganize) {
                    add(
                        section(
                            SettingsControl.Toggle(
                                id = SettingsControlIds.PROJECT_PIN,
                                label = "Pin",
                                subtitle = SettingsProjectOverviewLogic.pinSubtitle(resolved.anyMemberOffline),
                                checked = resolved.group.pinned,
                                enabled = !resolved.anyMemberOffline,
                            ),
                            SettingsControl.Action(
                                id = SettingsControlIds.PROJECT_ARCHIVE_TOGGLE,
                                label = SettingsProjectOverviewLogic.archiveLabel(resolved.group.archived),
                                subtitle = SettingsProjectOverviewLogic.archiveDescription(resolved.group.archived),
                                enabled = !resolved.anyMemberOffline,
                            ),
                            title = "Organize",
                        ),
                    )
                }
                add(
                    section(
                        *resolved.visibleCheckouts.map { checkout ->
                            info("project.checkout.${checkout.id}", checkout.environmentLabel, checkout.workspaceRoot)
                        }.toTypedArray(),
                        title = "Checkouts",
                    ),
                )
                add(
                    section(
                        SettingsControl.Action(
                            id = "project.remove",
                            label = SettingsProjectOverviewLogic.removeLabel(resolved.hasOtherMembers, resolved.visibleCheckouts.size),
                            subtitle = SettingsProjectOverviewLogic.removeDescription(resolved.hasOtherMembers, resolved.visibleCheckouts.size),
                            destructive = true,
                            enabled = resolved.canRemove,
                            effect = SettingsActionEffect.Confirm(SettingsConfirmation.RemoveProject(resolved.displayName)),
                        ),
                        title = "Danger",
                    ),
                )
            }
            page(SettingsRoute.PROJECT_OVERVIEW, sections)
        }
    }
}

internal fun archived(snapshot: SettingsSuiteSnapshot, ui: SettingsPageUi): SettingsPage {
    val filtered = SettingsArchiveLogic.filterAndSort(snapshot, ui)
    if (filtered.isEmpty()) {
        val isFiltered = SettingsArchiveLogic.isFiltered(ui)
        return page(
            SettingsRoute.ARCHIVED_THREADS,
            emptyList(),
            emptyTitle = SettingsArchiveLogic.emptyTitle(isFiltered),
            emptyDetail = SettingsArchiveLogic.emptyDetail(isFiltered),
        )
    }
    val controls = filtered.map { thread ->
        val subtitle = listOfNotNull(thread.machine.takeIf { it.isNotBlank() }, thread.branch?.takeIf { it.isNotBlank() })
            .joinToString(" \u00b7 ")
            .ifBlank { null }
        SettingsControl.Action(
            id = SettingsControlIds.ARCHIVED_UNARCHIVE_PREFIX + thread.id,
            label = thread.title,
            subtitle = subtitle,
            enabled = thread.canOperate && !thread.isRemoteMachine,
            labelIsName = true,
        )
    }
    return page(SettingsRoute.ARCHIVED_THREADS, listOf(section(*controls.toTypedArray())))
}

/**
 * Preview mutation handler for Project overview and Archived threads, registered in
 * [PREVIEW_AREA_MUTATIONS] in SettingsSuiteServices.kt.
 */
internal fun applyProjectAndArchivePreviewMutation(
    snapshot: SettingsSuiteSnapshot,
    mutation: SettingsMutation,
): M4CResult<SettingsSuiteSnapshot>? = when (mutation) {
    is SettingsMutation.Act -> when {
        mutation.id == SettingsControlIds.ARCHIVED_REFRESH -> M4CResult.Success(snapshot)
        mutation.id.startsWith(SettingsControlIds.ARCHIVED_UNARCHIVE_PREFIX) -> {
            val threadId = mutation.id.removePrefix(SettingsControlIds.ARCHIVED_UNARCHIVE_PREFIX)
            if (snapshot.archived.none { it.id == threadId }) {
                M4CResult.Failure(M4CServiceError.NotFound("Archived thread"))
            } else {
                M4CResult.Success(snapshot.copy(archived = snapshot.archived.filter { it.id != threadId }))
            }
        }
        mutation.id == SettingsControlIds.PROJECT_ARCHIVE_TOGGLE -> {
            val target = resolveSelectedProjectGroup(snapshot)
                ?: return M4CResult.Failure(M4CServiceError.NotFound("Project"))
            updateProjectGroup(snapshot, target.key) { it.copy(archived = !it.archived) }
        }
        else -> null
    }
    is SettingsMutation.Toggle -> if (mutation.id == SettingsControlIds.PROJECT_PIN) {
        val target = resolveSelectedProjectGroup(snapshot)
            ?: return M4CResult.Failure(M4CServiceError.NotFound("Project"))
        updateProjectGroup(snapshot, target.key) { it.copy(pinned = mutation.value) }
    } else {
        null
    }
    is SettingsMutation.RenameProject -> {
        val trimmed = mutation.name.trim()
        if (trimmed.isEmpty()) {
            M4CResult.Failure(M4CServiceError.ValidationFailed("Project name cannot be empty."))
        } else {
            val existing = snapshot.projectGroups.firstOrNull { it.key == mutation.projectKey }
                ?: return M4CResult.Failure(M4CServiceError.NotFound("Project"))
            val updatedGroups = snapshot.projectGroups.map {
                if (it.key == mutation.projectKey) it.copy(label = trimmed) else it
            }
            val updatedSelected = if (snapshot.hubInputs.selectedProjectLabel == existing.label) {
                trimmed
            } else {
                snapshot.hubInputs.selectedProjectLabel
            }
            M4CResult.Success(
                snapshot.copy(
                    projectGroups = updatedGroups,
                    hubInputs = snapshot.hubInputs.copy(selectedProjectLabel = updatedSelected),
                ),
            )
        }
    }
    is SettingsMutation.SetProjectPinned ->
        updateProjectGroup(snapshot, mutation.projectKey) { it.copy(pinned = mutation.pinned) }
    is SettingsMutation.SetProjectArchived ->
        updateProjectGroup(snapshot, mutation.projectKey) { it.copy(archived = mutation.archived) }
    is SettingsMutation.RunConfirmed -> when (val c = mutation.confirmation) {
        is SettingsConfirmation.RemoveCheckout -> {
            if (snapshot.projectGroups.none { it.key == c.projectKey }) {
                M4CResult.Failure(M4CServiceError.NotFound("Project"))
            } else {
                val updated = snapshot.projectGroups.map { group ->
                    if (group.key == c.projectKey) {
                        group.copy(checkouts = group.checkouts.filter { it.id != c.checkoutId })
                    } else {
                        group
                    }
                }
                M4CResult.Success(snapshot.copy(projectGroups = updated))
            }
        }
        is SettingsConfirmation.RemoveProject -> {
            val matches = snapshot.hubInputs.selectedProjectLabel == c.projectLabel ||
                snapshot.projectGroups.any { it.label == c.projectLabel }
            if (!matches) {
                M4CResult.Failure(M4CServiceError.NotFound("Project"))
            } else {
                M4CResult.Success(
                    snapshot.copy(
                        projectGroups = snapshot.projectGroups.filter { it.label != c.projectLabel },
                        hubInputs = snapshot.hubInputs.copy(selectedProjectLabel = null),
                    ),
                )
            }
        }
        else -> null
    }
    else -> null
}

private fun resolveSelectedProjectGroup(snapshot: SettingsSuiteSnapshot): SettingsProjectGroup? {
    val label = snapshot.hubInputs.selectedProjectLabel
    return snapshot.projectGroups.firstOrNull { label != null && it.label == label }
        ?: snapshot.projectGroups.firstOrNull()
}

private fun updateProjectGroup(
    snapshot: SettingsSuiteSnapshot,
    projectKey: String,
    transform: (SettingsProjectGroup) -> SettingsProjectGroup,
): M4CResult<SettingsSuiteSnapshot> {
    if (snapshot.projectGroups.none { it.key == projectKey }) {
        return M4CResult.Failure(M4CServiceError.NotFound("Project"))
    }
    return M4CResult.Success(
        snapshot.copy(
            projectGroups = snapshot.projectGroups.map { if (it.key == projectKey) transform(it) else it },
        ),
    )
}
