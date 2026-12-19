package si.goat.mobile.features.cloudprojects

import kotlinx.coroutines.CancellationException

/**
 * Environment entry surfaced in the Settings Project Overview scope filter.
 *
 * RN truth:
 * - `apps/mobile/src/features/settings/settings-environment-filter.tsx:20-39`
 * - `apps/mobile/src/features/settings/components/SettingsEnvironmentFilterHeader.tsx:163-172`
 */
data class OverviewEnvironment(
    val environmentId: String,
    val label: String,
    val displayUrl: String? = null,
    val connected: Boolean = true,
)

/**
 * One project group scoped to the environments selected in the Settings filter.
 * Pin and archive stay attached to [fullGroup], while checkouts, actions, and danger use [scopedGroup].
 *
 * RN truth: `apps/mobile/src/features/settings/SettingsProjectOverviewRouteScreen.tsx:85-90,117-123,140`.
 */
data class ScopedProjectOverview(
    val fullGroup: ProjectGroup,
    val visibleMembers: List<ProjectCheckout>,
    val hasOtherMembers: Boolean,
) {
    val scopedGroup: ProjectGroup
        get() = fullGroup.copy(members = visibleMembers, hasOtherMembers = hasOtherMembers)
}

/**
 * Body state of `SettingsProjectOverview`.
 *
 * RN truth: `apps/mobile/src/features/settings/SettingsProjectOverviewRouteScreen.tsx:106-131`.
 */
sealed interface ProjectOverviewBodyState {
    /** Loading projects failed or the core client is not attached (`SettingsStates.tsx:114-154`). */
    data class LoadFailed(val message: String) : ProjectOverviewBodyState

    /** `selectedProjectKey === null`. */
    data object ChooseProject : ProjectOverviewBodyState

    /** `selectedProjectKey !== null` and `!group || members.length === 0`. */
    data object NoCheckoutInScope : ProjectOverviewBodyState

    data class Selected(val overview: ScopedProjectOverview) : ProjectOverviewBodyState
}

/**
 * Settings environment & project filter selection for `SettingsProjectOverview`.
 * `selectedEnvironmentIds == null` selects every connected environment (including future reconnects);
 * an empty set explicitly selects none.
 *
 * RN truth:
 * - `apps/mobile/src/features/settings/settings-environment-filter.tsx:58-95`
 * - `apps/mobile/src/features/settings/settings-environment-filter.logic.ts:3-19`
 */
data class ProjectOverviewFilterState(
    val explicitEnvironments: List<OverviewEnvironment> = emptyList(),
    val selectedEnvironmentIds: Set<String>? = null,
    val selectedProjectKey: String? = null,
    val projectSelectionExplicit: Boolean = false,
)

/**
 * Pure filter derivation, toggle semantics, and exact RN English copy for `SettingsProjectOverview`.
 *
 * RN truth:
 * - `apps/mobile/src/features/settings/SettingsProjectOverviewRouteScreen.tsx:85-134`
 * - `apps/mobile/src/features/settings/components/SettingsEnvironmentFilterHeader.tsx:128-229`
 * - `apps/mobile/src/features/settings/settings-environment-filter.tsx:29-39,123-159`
 * - `apps/mobile/src/features/settings/settings-environment-filter.logic.ts:3-19`
 */
object ProjectOverviewFilterLogic {
    /** `SettingsProjectOverviewRouteScreen.tsx:96`. */
    const val SCREEN_TITLE = "Project overview"

    /** `SettingsScreen.tsx:65` (consistent with `DecisionHistoryScreen.kt:83`). */
    const val BACK_LABEL = "Back"

    /** `SettingsEnvironmentFilterHeader.tsx:217`. */
    const val FILTER_ACCESSIBILITY_LABEL = "Filter settings environments and projects"

    /** `SettingsEnvironmentFilterHeader.tsx:195`. */
    const val SCOPE_TITLE = "Settings scope"

    /** `SettingsEnvironmentFilterHeader.tsx:149`. */
    const val ALL_ENVIRONMENTS_SUMMARY = "All environments"

    /** `SettingsEnvironmentFilterHeader.tsx:160`. */
    const val ALL_CONNECTED_ENVIRONMENTS_LABEL = "All connected environments"

    /** `SettingsEnvironmentFilterHeader.tsx:146,181`. */
    const val ALL_PROJECTS_LABEL = "All projects"

    /** `SettingsEnvironmentFilterHeader.tsx:146`. */
    const val UNAVAILABLE_PROJECT_LABEL = "Unavailable project"

    /** `SettingsProjectOverviewRouteScreen.tsx:108`. */
    const val EMPTY_CHOOSE_PROJECT =
        "Choose a project with the filter above to manage its name, checkouts and removal."

    /** `SettingsProjectOverviewRouteScreen.tsx:113`. */
    const val EMPTY_NO_CHECKOUT =
        "This project has no checkout on the selected connected environments. Change the filter above."

    /** `SettingsProjectOverviewRouteScreen.tsx:214,279`. */
    const val LOAD_ERROR_FALLBACK = "An error occurred."

    /** `SettingsStates.tsx:114-154`, `SettingsAccountRouteScreen.tsx:300`. */
    const val RETRY_LABEL = "Retry"

    private val rawTechnicalDumpPattern = Regex(
        """(?:^|\b)(?:TypeError|ReferenceError|SyntaxError|RangeError|URIError|AbortError|FetchError):|(?:JSON\s+Parse\s+error|Unexpected\s+token\s+.+\s+in\s+JSON|Unexpected\s+end\s+of\s+JSON|ECONNREFUSED|ECONNRESET|ENOTFOUND|ETIMEDOUT|EAI_AGAIN|Network\s+request\s+failed|Failed\s+to\s+fetch|Load\s+failed|Malformed\s+[\w\s-]+\s+response\s+from\s+host)|<!doctype\s+html|<html[\s>]""",
        RegexOption.IGNORE_CASE,
    )
    private val stackFrameLinePattern = Regex("""^\s*at\s+\S+\s+\(.+:\d+:\d+\)""", RegexOption.MULTILINE)
    private val rawObjectStringPattern = Regex("""^\[object\s+\w+]$""")

    /**
     * Exact port of RN `formatSettingsError` (`apps/mobile/src/features/settings/components/settingsErrorCopy.ts:16-39`):
     * preserves clean actionable host/domain messages and falls back to [fallback] for blank messages,
     * stack traces, `[object ...]`, or raw transport/JS dumps.
     */
    fun formatSettingsError(error: Throwable?, fallback: String = LOAD_ERROR_FALLBACK): String =
        formatSettingsError(error?.message, fallback)

    fun formatSettingsError(raw: String?, fallback: String = LOAD_ERROR_FALLBACK): String {
        val trimmed = raw?.trim().orEmpty()
        if (trimmed.isEmpty()) return fallback
        if (rawObjectStringPattern.matches(trimmed)) return fallback
        val candidate = if (stackFrameLinePattern.containsMatchIn(trimmed)) {
            trimmed.split(Regex("\r?\n")).firstOrNull()?.trim().orEmpty()
        } else {
            trimmed
        }
        if (candidate.isEmpty()) return fallback
        if (stackFrameLinePattern.containsMatchIn(candidate)) return fallback
        if (rawTechnicalDumpPattern.containsMatchIn(candidate)) return fallback
        return candidate
    }

    fun knownEnvironments(
        projects: List<ProjectGroup>,
        explicitEnvironments: List<OverviewEnvironment> = emptyList(),
    ): List<OverviewEnvironment> {
        val byId = LinkedHashMap<String, OverviewEnvironment>()
        explicitEnvironments.forEach { env ->
            byId[env.environmentId] = env.copy(
                label = env.label.takeIf { it.isNotBlank() } ?: "Environment",
                displayUrl = env.displayUrl?.takeIf { it.isNotBlank() },
            )
        }
        val explicitIds = byId.keys.toSet()
        for (group in projects) {
            for (member in group.members) {
                val existing = byId[member.environmentId]
                val memberLabel = member.environmentLabel?.takeIf { it.isNotBlank() }
                val memberUrl = member.displayUrl?.takeIf { it.isNotBlank() }
                if (existing == null) {
                    byId[member.environmentId] = OverviewEnvironment(
                        environmentId = member.environmentId,
                        label = memberLabel ?: "Environment",
                        displayUrl = memberUrl,
                        connected = member.online,
                    )
                } else {
                    val label = if (existing.label == "Environment" && memberLabel != null) memberLabel else existing.label
                    val url = existing.displayUrl ?: memberUrl
                    val connected = if (member.environmentId in explicitIds) existing.connected else existing.connected || member.online
                    if (label != existing.label || url != existing.displayUrl || connected != existing.connected) {
                        byId[member.environmentId] = existing.copy(label = label, displayUrl = url, connected = connected)
                    }
                }
            }
        }
        return byId.values.toList()
    }

    /** `settings-environment-filter.tsx:29-39`. Only connected environments are available targets. */
    fun availableEnvironments(
        projects: List<ProjectGroup>,
        explicitEnvironments: List<OverviewEnvironment> = emptyList(),
    ): List<OverviewEnvironment> =
        knownEnvironments(projects, explicitEnvironments).filter { it.connected }

    /** `settings-environment-filter.tsx:124-130`. */
    fun selectedEnvironments(
        projects: List<ProjectGroup>,
        state: ProjectOverviewFilterState,
    ): List<OverviewEnvironment> = availableEnvironments(projects, state.explicitEnvironments).filter { env ->
        state.selectedEnvironmentIds == null || env.environmentId in state.selectedEnvironmentIds
    }

    /** `settings-environment-filter.tsx:131-139`. */
    fun selectableProjectGroups(
        projects: List<ProjectGroup>,
        state: ProjectOverviewFilterState,
    ): List<ProjectGroup> {
        val selectedIds = selectedEnvironments(projects, state).mapTo(HashSet()) { it.environmentId }
        return projects.filter { group ->
            group.members.any { member -> member.online && member.environmentId in selectedIds }
        }
    }

    /** `SettingsEnvironmentFilterHeader.tsx:140-143`. */
    fun hasActiveFilter(state: ProjectOverviewFilterState): Boolean =
        state.selectedEnvironmentIds != null || state.selectedProjectKey != null

    /** `SettingsEnvironmentFilterHeader.tsx:147-152`. */
    fun environmentSummary(projects: List<ProjectGroup>, state: ProjectOverviewFilterState): String {
        if (state.selectedEnvironmentIds == null) return ALL_ENVIRONMENTS_SUMMARY
        val count = selectedEnvironments(projects, state).size
        return if (count == 1) "1 environment" else "$count environments"
    }

    /** `SettingsEnvironmentFilterHeader.tsx:144-146`. */
    fun selectedProjectLabel(projects: List<ProjectGroup>, state: ProjectOverviewFilterState): String =
        selectableProjectGroups(projects, state).firstOrNull { it.id == state.selectedProjectKey }?.name
            ?: if (state.selectedProjectKey == null) ALL_PROJECTS_LABEL else UNAVAILABLE_PROJECT_LABEL

    /** `SettingsEnvironmentFilterHeader.tsx:226-229`. */
    fun projectMenuLabel(group: ProjectGroup): String =
        if (group.archived) "${group.name} \u00b7 Archived" else group.name

    /**
     * Exact port of `toggleSettingsEnvironment` (`settings-environment-filter.logic.ts:7-19`).
     * Known offline environments keep their selection state when toggling connected ones.
     */
    fun toggleEnvironment(
        projects: List<ProjectGroup>,
        state: ProjectOverviewFilterState,
        toggledId: String,
    ): ProjectOverviewFilterState {
        val known = knownEnvironments(projects, state.explicitEnvironments)
        val available = known.filter { it.connected }
        if (available.none { it.environmentId == toggledId }) return state
        val knownIds = known.map { it.environmentId }
        val next = (state.selectedEnvironmentIds ?: knownIds.toSet()).toMutableSet()
        if (toggledId in next) next.remove(toggledId) else next.add(toggledId)
        val normalized = if (knownIds.all { it in next }) null else next.toSet()
        return state.copy(selectedEnvironmentIds = normalized)
    }

    fun selectAllEnvironments(state: ProjectOverviewFilterState): ProjectOverviewFilterState =
        state.copy(selectedEnvironmentIds = null)

    fun selectProject(state: ProjectOverviewFilterState, projectKey: String?): ProjectOverviewFilterState =
        state.copy(selectedProjectKey = projectKey, projectSelectionExplicit = true)

    /**
     * In RN `SettingsRouteScreen.tsx:365-367`, the Overview row only opens with a project already
     * selected in the shared Settings scope. Until Android has a cross-screen Settings scope
     * provider, opening `SettingsProjectOverview` selects the first available project once unless
     * the user explicitly selects "All projects" (or no projects exist).
     */
    fun onProjectsLoaded(
        projects: List<ProjectGroup>,
        state: ProjectOverviewFilterState,
    ): ProjectOverviewFilterState {
        if (state.projectSelectionExplicit || state.selectedProjectKey != null) return state
        val initial = selectableProjectGroups(projects, state).firstOrNull()?.id ?: return state
        return state.copy(selectedProjectKey = initial)
    }

    /** `SettingsProjectOverviewRouteScreen.tsx:85-90,106-131` and `SettingsStates.tsx:114-154`. */
    fun resolveBodyState(
        projects: List<ProjectGroup>,
        state: ProjectOverviewFilterState,
        loadError: String? = null,
    ): ProjectOverviewBodyState {
        if (loadError != null && projects.isEmpty()) {
            return ProjectOverviewBodyState.LoadFailed(loadError)
        }
        val selectedKey = state.selectedProjectKey ?: return ProjectOverviewBodyState.ChooseProject
        val group = projects.firstOrNull { it.id == selectedKey }
            ?: return ProjectOverviewBodyState.NoCheckoutInScope
        val selectedEnvIds = selectedEnvironments(projects, state).mapTo(HashSet()) { it.environmentId }
        val visibleMembers = group.members.filter { member ->
            member.online && member.environmentId in selectedEnvIds
        }
        if (visibleMembers.isEmpty()) return ProjectOverviewBodyState.NoCheckoutInScope
        val hasOtherMembers = group.hasOtherMembers || visibleMembers.size < group.members.size
        return ProjectOverviewBodyState.Selected(
            ScopedProjectOverview(
                fullGroup = group,
                visibleMembers = visibleMembers,
                hasOtherMembers = hasOtherMembers,
            ),
        )
    }

    fun scopeGroupForRemoval(
        group: ProjectGroup,
        scopedMembers: List<ProjectCheckout>?,
    ): ProjectGroup {
        if (scopedMembers == null) return group
        val allowedKeys = scopedMembers.mapTo(HashSet()) { it.key }
        val filtered = group.members.filter { it.key in allowedKeys }
        val hasOther = group.hasOtherMembers || filtered.size < group.members.size
        return group.copy(members = filtered, hasOtherMembers = hasOther)
    }
}

/**
 * Stateful project-overview coordinator owned by [CloudAndProjectsViewModel]: loads projects,
 * updates the environment/project scope filter, runs rename/organize/actions mutations, and
 * plans/confirms removals (clearing selection & signalling navigation back when the whole
 * selected project is deleted, `SettingsProjectOverviewRouteScreen.tsx:78-84,300-301`).
 */
internal class ProjectOverviewController(
    private val repository: CloudProjectsRepository,
    private val projectOps: ProjectManagementCoordinator,
    private val readState: () -> CloudProjectsUiState,
    private val update: (CloudProjectsUiState.() -> CloudProjectsUiState) -> Unit,
) {
    private var loadGeneration = 0L
    private var removalGeneration = 0L
    private var pendingRemovalGroupId: String? = null

    suspend fun loadProjects() {
        val generation = ++loadGeneration
        update { copy(projectsLoading = true, projectsLoadError = null) }
        val result = try {
            repository.projects()
        } catch (cancelled: CancellationException) {
            if (generation == loadGeneration) update { copy(projectsLoading = false) }
            throw cancelled
        } catch (error: Exception) {
            Result.failure(error)
        }
        if (generation != loadGeneration) return
        result.fold(
            onSuccess = { groups ->
                update {
                    copy(
                        projects = groups,
                        projectsLoading = false,
                        projectsLoadError = null,
                        overviewFilter = ProjectOverviewFilterLogic.onProjectsLoaded(groups, overviewFilter),
                    )
                }
            },
            onFailure = { cause ->
                update {
                    copy(
                        projectsLoading = false,
                        projectsLoadError = ProjectOverviewFilterLogic.formatSettingsError(cause),
                    )
                }
            },
        )
    }

    fun setEnvironments(environments: List<OverviewEnvironment>) =
        update { copy(overviewFilter = overviewFilter.copy(explicitEnvironments = environments)) }

    fun selectAllEnvironments() =
        update { copy(overviewFilter = ProjectOverviewFilterLogic.selectAllEnvironments(overviewFilter)) }

    fun toggleEnvironment(environmentId: String) =
        update { copy(overviewFilter = ProjectOverviewFilterLogic.toggleEnvironment(projects, overviewFilter, environmentId)) }

    fun selectProject(projectKey: String?) =
        update { copy(overviewFilter = ProjectOverviewFilterLogic.selectProject(overviewFilter, projectKey)) }

    fun nextRemovalGeneration(): Long = ++removalGeneration

    suspend fun requestRemoval(
        generation: Long,
        groupId: String,
        checkout: CheckoutKey?,
        scopedMembers: List<ProjectCheckout>?,
    ) {
        if (generation != removalGeneration || readState().removing) return
        val group = readState().projects.firstOrNull { it.id == groupId } ?: return
        val scopedGroup = ProjectOverviewFilterLogic.scopeGroupForRemoval(group, scopedMembers)
        val members = if (checkout == null) scopedGroup.members else scopedGroup.members.filter { it.key == checkout }
        if (members.isEmpty()) return
        projectOps.refuseOperateAlert(members)?.let { refused ->
            pendingRemovalGroupId = null
            update { copy(pendingRemoval = null, removing = false, alert = refused) }
            return
        }
        pendingRemovalGroupId = null
        update { copy(pendingRemoval = null) }
        val threads = repository.projectThreads(group.id, members.map { it.key }.toSet())
        if (generation != removalGeneration || readState().removing) return
        val loaded = threads.getOrElse { error ->
            val msg = error.message?.takeIf { it.isNotBlank() } ?: "An error occurred."
            update { copy(pendingRemoval = null, alert = ProjectAlert("Failed to remove project", msg)) }
            return
        }
        val plan = ProjectRemovalPlanner.plan(scopedGroup, members, loaded.first, loaded.second)
        pendingRemovalGroupId = group.id
        update { copy(pendingRemoval = plan, alert = null) }
    }

    suspend fun confirmRemoval() {
        val state = readState()
        val plan = state.pendingRemoval ?: return
        if (state.removing) return
        val groupId = pendingRemovalGroupId
        update { copy(removing = true) }
        val outcome = projectOps.removeMembers(plan.members)
        val leaveOverview = outcome.alert == null &&
            plan.target == ProjectRemovalTarget.PROJECT &&
            groupId != null &&
            readState().overviewFilter.selectedProjectKey == groupId
        pendingRemovalGroupId = null
        applyOutcome(outcome, clearRemoval = true, clearSelectedProject = leaveOverview)
    }

    fun cancelRemoval() {
        if (readState().removing) return
        removalGeneration++
        pendingRemovalGroupId = null
        update { copy(pendingRemoval = null) }
    }

    suspend fun renameProject(groupId: String, newName: String) {
        if (readState().savingProjectGroupId != null) return
        val group = readState().projects.firstOrNull { it.id == groupId } ?: return
        update { copy(savingProjectGroupId = groupId) }
        try {
            projectOps.renameGroup(group, newName)?.let { applyOutcome(it) }
        } finally {
            update { copy(savingProjectGroupId = null) }
        }
    }

    suspend fun organizeProject(groupId: String, pinned: Boolean?, archived: Boolean?) {
        if (readState().organizingProjectGroupId != null) return
        val group = readState().projects.firstOrNull { it.id == groupId } ?: return
        update { copy(organizingProjectGroupId = groupId) }
        try {
            applyOutcome(projectOps.organizeGroup(group, pinned = pinned, archived = archived))
        } finally {
            update { copy(organizingProjectGroupId = null) }
        }
    }

    suspend fun setActionsEnabled(environmentId: String, projectId: String, enabled: Boolean) {
        if (readState().updatingActionsCheckout != null) return
        update { copy(updatingActionsCheckout = CheckoutKey(environmentId, projectId)) }
        try {
            applyOutcome(projectOps.setActionsEnabled(environmentId, projectId, enabled))
        } finally {
            update { copy(updatingActionsCheckout = null) }
        }
    }

    private fun applyOutcome(
        outcome: ProjectMutationOutcome,
        clearRemoval: Boolean = false,
        clearSelectedProject: Boolean = false,
    ) {
        update {
            copy(
                removing = if (clearRemoval) false else removing,
                pendingRemoval = if (clearRemoval) null else pendingRemoval,
                projects = outcome.projects ?: projects,
                alert = outcome.alert ?: alert,
                overviewFilter = if (clearSelectedProject) {
                    ProjectOverviewFilterLogic.selectProject(overviewFilter, null)
                } else {
                    overviewFilter
                },
                projectRemovedSignal = if (clearSelectedProject) projectRemovedSignal + 1L else projectRemovedSignal,
            )
        }
    }
}
