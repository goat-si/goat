package si.goat.mobile.features.cloudprojects.addproject

import java.util.UUID
import si.goat.mobile.core.AddProjectCreated
import si.goat.mobile.core.AddProjectEnvironmentOption
import si.goat.mobile.core.CoreActionResult
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.Wave12GAddProjectCoreCalls
import si.goat.mobile.features.newtask.NewTaskFlowStore
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatStackEntry
import si.goat.mobile.navigation.GoatThreadDraft
import si.goat.mobile.navigation.GoatThreadTarget

/**
 * Coordinates Add Project completion behavior 1:1 with RN:
 * - apps/mobile/src/features/projects/use-create-project.ts:54-254
 * - apps/mobile/src/features/projects/AddProjectScreen.logic.ts:56-74
 */
data class AddProjectCloneMatchContext(
    val remoteUrl: String,
    val prompt: String? = null,
)

class AddProjectCreationCoordinator(
    private val coreClient: Wave12GAddProjectCoreCalls,
    private val navigator: GoatNavigator,
    private val flowStore: NewTaskFlowStore,
    private val showAlert: (title: String, message: String) -> Unit,
) {
    /**
     * RN `isActiveRoute` (use-create-project.ts:61-73): guards against stale async replies
     * replacing a reopened flow or warm-linked route whose params changed.
     */
    fun isActiveRoute(origin: GoatStackEntry?): Boolean {
        if (origin == null) return false
        val active = navigator.stack.lastOrNull() ?: return false
        return active.key == origin.key && active.route == origin.route
    }

    /**
     * RN `useOpenNewTaskDraft` (use-create-project.ts:85-118).
     * Carries over a saved draft if Add Project opened from `NewTaskProject`, or prefills a
     * prompt draft if [prompt] is supplied, then selects the `Thread` draft detail.
     */
    fun openNewTaskDraft(
        environmentId: String,
        projectId: String,
        title: String,
        origin: GoatStackEntry?,
        cloning: Boolean = false,
        prompt: String? = null,
    ): Boolean {
        if (!isActiveRoute(origin)) return false
        val carriedDraftId = if (prompt == null) {
            chooserDraftKey(navigator.stack) { flowKey ->
                if (flowStore.all.value.containsKey(flowKey)) flowKey else null
            }
        } else {
            null
        }
        val requestId = when {
            prompt != null -> {
                val id = UUID.randomUUID().toString()
                flowStore.prefill(id, prompt, notice = null)
                id
            }
            carriedDraftId != null -> {
                flowStore.resetWorkspace(carriedDraftId)
                carriedDraftId
            }
            else -> UUID.randomUUID().toString()
        }
        val extras = buildMap {
            put("title", title)
            if (cloning) put("cloning", "1")
            if (carriedDraftId != null || prompt != null) put("draftId", requestId)
        }
        val targetRoute = GoatRoute.Thread(
            GoatThreadTarget.Draft(
                GoatThreadDraft(
                    requestId = requestId,
                    environmentId = environmentId,
                    projectId = projectId,
                    defaultMachine = false,
                    extras = extras,
                ),
            ),
        )
        if (!isActiveRoute(origin)) return false
        if (!navigator.canDraw(targetRoute)) return false
        return navigator.selectDetail(targetRoute)
    }

    /**
     * RN `useOpenExistingProject` (use-create-project.ts:131-188).
     * If a project already exists at [lookupPath] on [environment] (and matches the remote
     * repository canonical key when cloning), unarchives it if needed, alerts
     * `"Project already exists"`, and opens a new-task draft for it.
     */
    suspend fun openExistingProject(
        environment: AddProjectEnvironmentOption?,
        lookupPath: String,
        origin: GoatStackEntry?,
        clone: AddProjectCloneMatchContext? = null,
    ): Boolean {
        if (environment == null) return false
        val existingList = when (val result = coreClient.loadAddProjectExistingProjects(environment.environmentId)) {
            is CoreValueResult.Success -> result.value
            is CoreValueResult.Failure -> emptyList()
        }
        val existing = findExistingAddProject(existingList, environment.environmentId, lookupPath)
            ?: return false
        if (clone != null) {
            val expectedKey = repositoryKeyFromRemote(clone.remoteUrl)
            if (existing.canonicalRepositoryKey != expectedKey) {
                return false
            }
        }
        val unarchived = if (!existing.archived) {
            true
        } else {
            coreClient.unarchiveAddProject(existing.environmentId, existing.projectId) is CoreActionResult.Accepted
        }
        showAlert(
            "Project already exists",
            if (unarchived) existing.title else "${existing.title} is still archived. Try again later.",
        )
        openNewTaskDraft(
            environmentId = existing.environmentId,
            projectId = existing.projectId,
            title = existing.title,
            origin = origin,
            prompt = clone?.prompt,
        )
        return true
    }

    /**
     * RN `useCreateProject` (use-create-project.ts:190-254).
     * Returns an error message string if `addLocalProject` failed, or `null` otherwise.
     */
    suspend fun createLocalProject(
        environment: AddProjectEnvironmentOption?,
        workspaceRoot: String,
        origin: GoatStackEntry?,
        lookupPath: String = workspaceRoot,
    ): String? {
        if (
            environment == null ||
            !canCreateProjectInEnvironment(environment.connectionPhase) ||
            !environment.canCreateProject
        ) {
            showAlert(
                "Project not added",
                "This connection cannot add projects right now. Any existing files remain at $workspaceRoot.",
            )
            return null
        }
        if (openExistingProject(environment, lookupPath, origin)) {
            return null
        }
        val created: AddProjectCreated = when (val result = coreClient.addLocalProject(environment.environmentId, workspaceRoot)) {
            is CoreValueResult.Success -> result.value
            is CoreValueResult.Failure -> return result.message.ifBlank { "An error occurred." }
        }
        val projected = when (val waitResult = coreClient.waitForAddProjectProjected(environment.environmentId, created.projectId)) {
            is CoreValueResult.Success -> waitResult.value
            is CoreValueResult.Failure -> null
        }
        if (projected == null) {
            showAlert(
                "Project added",
                PROJECTION_TIMEOUT_MESSAGE,
            )
            return null
        }
        val title = projected.title.ifBlank { created.title }.ifBlank { inferProjectTitleFromPath(workspaceRoot) }
        openNewTaskDraft(
            environmentId = environment.environmentId,
            projectId = created.projectId,
            title = title,
            origin = origin,
        )
        return null
    }

    companion object {
        const val PROJECTION_TIMEOUT_MESSAGE =
            "The project was created but has not reached this device yet. It will appear in the project list once the connection catches up."
    }
}
