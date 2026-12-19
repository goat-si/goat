package si.goat.mobile.features.cloudprojects

import kotlinx.coroutines.CancellationException
import si.goat.mobile.core.ProjectMetadataUpdate

/** Outcome of running a project overview mutation (removal, rename, organize, or actions). */
internal data class ProjectMutationOutcome(
    val projects: List<ProjectGroup>? = null,
    val alert: ProjectAlert? = null,
)

/**
 * Project overview command runner: removal with A9 draft cleanup and partial-failure refresh,
 * rename across group members, sequential organize (pin/archive), and project actions toggle.
 *
 * RN truth: `apps/mobile/src/features/settings/SettingsProjectOverviewRouteScreen.tsx:194-322`
 * and `ProjectActionsSettings.tsx:166-185`.
 */
internal class ProjectManagementCoordinator(
    private val repository: CloudProjectsRepository,
    private val draftCleaner: RemovedProjectDraftCleaner?,
) {
    fun refuseOperateAlert(members: List<ProjectCheckout>): ProjectAlert? {
        val denied = members.firstOrNull { !it.canOperate } ?: return null
        val environment = denied.environmentLabel?.takeIf { it.isNotBlank() } ?: "this environment"
        return ProjectAlert(
            title = "Failed to remove project",
            message = "This connection cannot change projects in $environment.",
        )
    }

    suspend fun removeMembers(members: List<ProjectCheckout>): ProjectMutationOutcome {
        refuseOperateAlert(members)?.let { return ProjectMutationOutcome(alert = it) }
        var anyDeleted = false
        for (member in members) {
            val refused = refuseOperateAlert(listOf(member))
            if (refused != null) {
                val refreshed = if (anyDeleted) repository.projects().getOrNull() else null
                return ProjectMutationOutcome(projects = refreshed, alert = refused)
            }
            val deleted = repository.deleteProject(member.environmentId, member.projectId, force = true)
            if (deleted.isFailure) {
                val refreshed = if (anyDeleted) repository.projects().getOrNull() else null
                return ProjectMutationOutcome(
                    projects = refreshed,
                    alert = ProjectAlert(
                        title = "Failed to remove \"${member.title}\"",
                        message = messageOf(deleted.exceptionOrNull() ?: IllegalStateException()),
                    ),
                )
            }
            anyDeleted = true
            if (draftCleaner != null) {
                try {
                    draftCleaner.clearDraftsForProject(member.environmentId, member.projectId)
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (_: Exception) {
                    // SettingsProjectOverviewRouteScreen.tsx:296-298: draft cleanup failure never aborts removal.
                }
            }
        }
        return ProjectMutationOutcome(projects = repository.projects().getOrNull())
    }

    /** SettingsProjectOverviewRouteScreen.tsx:307-322. */
    suspend fun renameGroup(group: ProjectGroup, rawName: String): ProjectMutationOutcome? {
        val nextName = rawName.trim()
        if (nextName.isEmpty() || nextName == group.name) return null
        var anySucceeded = false
        var firstFailure: Pair<ProjectCheckout, Throwable>? = null
        for (member in group.members) {
            val result = repository.updateProject(
                member.environmentId,
                member.projectId,
                ProjectMetadataUpdate(title = nextName),
            )
            if (result.isSuccess) {
                anySucceeded = true
            } else if (firstFailure == null) {
                firstFailure = member to (result.exceptionOrNull() ?: IllegalStateException())
            }
        }
        val refreshed = if (anySucceeded) repository.projects().getOrNull() else null
        val alert = firstFailure?.let { (member, err) ->
            ProjectAlert("Failed to update \"${member.title}\"", messageOf(err))
        }
        return ProjectMutationOutcome(projects = refreshed, alert = alert)
    }

    /** SettingsProjectOverviewRouteScreen.tsx:194-221: sequential, stopping at first failure. */
    suspend fun organizeGroup(
        group: ProjectGroup,
        pinned: Boolean? = null,
        archived: Boolean? = null,
    ): ProjectMutationOutcome {
        var anySucceeded = false
        var alert: ProjectAlert? = null
        for (member in group.members) {
            if (!member.canOperate) {
                alert = ProjectAlert(
                    "Failed to update project",
                    "This connection can no longer change it.",
                )
                break
            }
            val result = repository.updateProject(
                member.environmentId,
                member.projectId,
                ProjectMetadataUpdate(pinned = pinned, archived = archived),
            )
            if (result.isFailure) {
                alert = ProjectAlert(
                    "Failed to update \"${member.title}\"",
                    messageOf(result.exceptionOrNull() ?: IllegalStateException()),
                )
                break
            }
            anySucceeded = true
        }
        val refreshed = if (anySucceeded) repository.projects().getOrNull() else null
        return ProjectMutationOutcome(projects = refreshed, alert = alert)
    }

    suspend fun setActionsEnabled(
        environmentId: String,
        projectId: String,
        enabled: Boolean,
    ): ProjectMutationOutcome {
        val result = repository.setProjectActionsEnabled(environmentId, projectId, enabled)
        return result.fold(
            onSuccess = { ProjectMutationOutcome(projects = repository.projects().getOrNull()) },
            onFailure = { error ->
                ProjectMutationOutcome(
                    alert = ProjectAlert("Failed to update project", messageOf(error)),
                )
            },
        )
    }

    private fun messageOf(error: Throwable): String =
        error.message?.takeIf { it.isNotBlank() } ?: "An error occurred."
}
