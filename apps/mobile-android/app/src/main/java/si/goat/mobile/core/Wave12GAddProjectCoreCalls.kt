package si.goat.mobile.core

/**
 * Paired environment metadata needed by the Add Project flow.
 * RN truth: apps/mobile/src/features/projects/AddProjectScreen.tsx:129-166,
 * apps/mobile/src/features/projects/use-create-project.ts:39-52.
 */
data class AddProjectEnvironmentOption(
    val environmentId: String,
    val label: String,
    val platform: String,
    val machineKind: String = "desktop",
    val baseDirectory: String? = null,
    val newProjectsRoot: String? = null,
    val connectionPhase: NewTaskConnectionPhase = NewTaskConnectionPhase.CONNECTED,
    val connectionError: String? = null,
    val supportsCloneTracking: Boolean = false,
    val ghqCloneLayout: Boolean = false,
    val canCreateProject: Boolean = true,
    val canCloneProject: Boolean = true,
    val canReadFiles: Boolean = true,
    val canWriteFiles: Boolean = true,
    val isGoat2Pen: Boolean = false,
    val canWriteSourceControl: Boolean = true,
    /**
     * `null` before the environment's server settings are known (RN offers zero providers while loading);
     * empty or absent key means offered by default; `kind -> false` means hidden by user settings.
     * RN: packages/client-runtime/src/operations/projects.ts:159-164.
     */
    val offeredSourceControlProviders: Map<String, Boolean>? = emptyMap(),
    val isRelayManaged: Boolean = false,
    val connectionUnreachable: Boolean = false,
)

/**
 * Remote repository source readiness for an environment (Git URL, GitHub, GitLab, etc.).
 * RN truth: apps/mobile/src/features/projects/AddProjectScreen.tsx:289-297,395-418,701-712,
 * packages/client-runtime/src/operations/projects.ts:193-214.
 */
data class AddProjectRemoteSourceStatus(
    val source: String,
    val label: String,
    val ready: Boolean,
    val hint: String? = null,
    val owner: String? = null,
    val canPublishPrivate: Boolean = false,
)

/**
 * Resolved remote repository lookup result.
 * RN truth: apps/mobile/src/features/projects/AddProjectScreen.tsx:484-511,
 * packages/client-runtime/src/operations/projects.ts:140-146.
 */
data class AddProjectRepositoryInfo(
    val nameWithOwner: String,
    val defaultCloneUrl: String,
    val directoryName: String,
    val provider: String? = null,
    val url: String? = null,
    val sshUrl: String? = null,
)

/**
 * One directory entry returned by host folder browsing or folder creation.
 * RN truth: apps/mobile/src/features/projects/AddProjectScreen.tsx:572-588,
 * apps/mobile/src/features/projects/use-browse-new-folder.tsx:57-66.
 */
data class AddProjectBrowseEntry(
    val name: String,
    val fullPath: String,
)

/**
 * Directory listing returned by `filesystemEnvironment.browse`.
 * RN truth: apps/mobile/src/features/projects/AddProjectScreen.tsx:558-598.
 */
data class AddProjectBrowseListing(
    val directoryPath: String,
    val parentPath: String?,
    val entries: List<AddProjectBrowseEntry>,
)

/**
 * Structured outcome for host folder browsing, carrying `pathMissing` so clone destinations
 * show RN's "This folder does not exist yet. Cloning creates it." hint instead of an error banner.
 * RN truth: apps/mobile/src/features/projects/AddProjectScreen.logic.ts:11-22,
 * apps/mobile/src/features/projects/AddProjectScreen.tsx:604-613.
 */
sealed interface AddProjectBrowseOutcome {
    data class Success(val listing: AddProjectBrowseListing) : AddProjectBrowseOutcome
    data class Failure(
        val message: String,
        val isUnavailable: Boolean = false,
        val pathMissing: Boolean = false,
    ) : AddProjectBrowseOutcome
}

/**
 * Structured outcome for host folder creation, carrying the host refusal `reason` code mapped by
 * RN's `newFolderErrorMessage`.
 * RN truth: apps/mobile/src/lib/newFolder.ts:5-43,
 * apps/mobile/src/features/projects/use-browse-new-folder.tsx:57-66.
 */
sealed interface AddProjectCreateFolderOutcome {
    data class Success(val entry: AddProjectBrowseEntry) : AddProjectCreateFolderOutcome
    data class Failure(
        val message: String,
        val reason: String? = null,
        val isUnavailable: Boolean = false,
    ) : AddProjectCreateFolderOutcome
}

/**
 * Existing project registered on a paired environment, used to open an existing project instead of
 * creating or cloning a duplicate.
 * RN truth: apps/mobile/src/features/projects/use-create-project.ts:131-188.
 */
data class AddProjectExistingProject(
    val environmentId: String,
    val projectId: String,
    val title: String,
    val workspaceRoot: String,
    val canonicalRepositoryKey: String? = null,
    val archived: Boolean = false,
)

/**
 * Request to create a new project directory + Git repository and optionally publish it privately.
 * RN truth: apps/mobile/src/features/projects/AddProjectScreen.tsx:762-801.
 */
data class CreateNewProjectRequest(
    val environmentId: String,
    val name: String,
    val publishProvider: String? = null,
    val publishRepository: String? = null,
)

/**
 * Request to publish a newly created project's workspace as a private remote repository.
 * RN truth: apps/mobile/src/features/projects/AddProjectScreen.tsx:782-801.
 */
data class PublishNewProjectRepositoryRequest(
    val environmentId: String,
    val cwd: String,
    val provider: String,
    val repository: String,
    val visibility: String = "private",
)

/**
 * Request to clone a remote repository into a host destination folder.
 * RN truth: apps/mobile/src/features/projects/AddProjectScreen.tsx:1100-1163.
 */
data class CloneProjectRequest(
    val environmentId: String,
    val remoteUrl: String,
    val destinationPath: String,
    val title: String? = null,
    val tracked: Boolean = false,
)

/**
 * Project created or cloned on a paired environment.
 * RN truth: apps/mobile/src/features/projects/AddProjectScreen.tsx:778-826,1115-1162,
 * apps/mobile/src/features/projects/use-create-project.ts:222-252.
 */
data class AddProjectCreated(
    val environmentId: String,
    val projectId: String,
    val title: String,
    val workspaceRoot: String,
    val commitError: String? = null,
    val cloning: Boolean = false,
)

/**
 * Projected project observed in the client store after create/clone.
 * RN truth: apps/mobile/src/features/projects/AddProjectScreen.tsx:804-818,1117-1127,
 * apps/mobile/src/features/projects/use-create-project.ts:233-243.
 */
data class AddProjectProjected(
    val environmentId: String,
    val projectId: String,
    val title: String,
    val workspaceRoot: String,
)

/**
 * Wave 12G Add Project host calls (`AddProject`, `AddProjectRepository`, `AddProjectDestination`,
 * `AddProjectLocal`, `AddProjectNew`). Defaults fail closed as not attached until the live client
 * (`M3-INT`) overrides them.
 */
interface Wave12GAddProjectCoreCalls {
    /** RN: apps/mobile/src/features/projects/AddProjectScreen.tsx:129-166. */
    suspend fun loadAddProjectEnvironments(): CoreValueResult<List<AddProjectEnvironmentOption>> =
        addProjectNotAttached()

    /** RN: apps/mobile/src/features/projects/AddProjectScreen.tsx:289-297,701-712. */
    suspend fun loadAddProjectRemoteSources(
        environmentId: String,
    ): CoreValueResult<List<AddProjectRemoteSourceStatus>> = addProjectNotAttached()

    /** RN: apps/mobile/src/features/projects/AddProjectScreen.tsx:484-511. */
    suspend fun lookupAddProjectRepository(
        environmentId: String,
        provider: String,
        repository: String,
    ): CoreValueResult<AddProjectRepositoryInfo> = addProjectNotAttached()

    /** RN: apps/mobile/src/features/projects/AddProjectScreen.tsx:572-588 (`filesystemEnvironment.browse`). */
    suspend fun browseAddProjectFolder(
        environmentId: String,
        partialPath: String,
    ): CoreValueResult<AddProjectBrowseListing> = addProjectNotAttached()

    /**
     * Structured browse call preserving `pathMissing` for clone destination folders.
     * RN: apps/mobile/src/features/projects/AddProjectScreen.logic.ts:11-22.
     */
    suspend fun browseAddProjectFolderWithOutcome(
        environmentId: String,
        partialPath: String,
    ): AddProjectBrowseOutcome = when (val result = browseAddProjectFolder(environmentId, partialPath)) {
        is CoreValueResult.Success -> AddProjectBrowseOutcome.Success(result.value)
        is CoreValueResult.Failure -> AddProjectBrowseOutcome.Failure(
            message = result.message,
            isUnavailable = result.isUnavailable,
            pathMissing = false,
        )
    }

    /** RN: apps/mobile/src/features/projects/use-browse-new-folder.tsx:58 (`create_directory`). */
    suspend fun createAddProjectFolder(
        environmentId: String,
        parentPath: String,
        name: String,
    ): CoreValueResult<AddProjectBrowseEntry> = addProjectNotAttached()

    /**
     * Structured folder creation preserving refusal reason codes for `newFolderErrorMessage`.
     * RN: apps/mobile/src/lib/newFolder.ts:5-43.
     */
    suspend fun createAddProjectFolderWithOutcome(
        environmentId: String,
        parentPath: String,
        name: String,
    ): AddProjectCreateFolderOutcome = when (val result = createAddProjectFolder(environmentId, parentPath, name)) {
        is CoreValueResult.Success -> AddProjectCreateFolderOutcome.Success(result.value)
        is CoreValueResult.Failure -> AddProjectCreateFolderOutcome.Failure(
            message = result.message,
            reason = null,
            isUnavailable = result.isUnavailable,
        )
    }

    /** RN: apps/mobile/src/features/projects/use-create-project.ts:136,144-149 (`useProjects`). */
    suspend fun loadAddProjectExistingProjects(
        environmentId: String,
    ): CoreValueResult<List<AddProjectExistingProject>> = addProjectNotAttached()

    /** RN: apps/mobile/src/features/projects/use-create-project.ts:160-167 (`projectEnvironment.update`). */
    suspend fun unarchiveAddProject(
        environmentId: String,
        projectId: String,
    ): CoreActionResult = addProjectActionNotAttached()

    /** RN: apps/mobile/src/features/projects/use-create-project.ts:222-230 (`projectEnvironment.create`). */
    suspend fun addLocalProject(
        environmentId: String,
        workspaceRoot: String,
    ): CoreValueResult<AddProjectCreated> = addProjectNotAttached()

    /** RN: apps/mobile/src/features/projects/AddProjectScreen.tsx:768-801 (`projectEnvironment.createNew`). */
    suspend fun createNewProject(
        request: CreateNewProjectRequest,
    ): CoreValueResult<AddProjectCreated> = addProjectNotAttached()

    /** RN: apps/mobile/src/features/projects/AddProjectScreen.tsx:782-801 (`sourceControlEnvironment.publishRepository`). */
    suspend fun publishAddProjectRepository(
        request: PublishNewProjectRepositoryRequest,
    ): CoreActionResult = addProjectActionNotAttached()

    /** RN: apps/mobile/src/features/projects/AddProjectScreen.tsx:1100-1163 (`startProjectClone` / `cloneRepository`). */
    suspend fun cloneProjectRepository(
        request: CloneProjectRequest,
    ): CoreValueResult<AddProjectCreated> = addProjectNotAttached()

    /**
     * Waits for the newly created/cloned project to arrive in the client projection store.
     * Returns `CoreValueResult.Success(null)` on timeout.
     * RN: apps/mobile/src/features/projects/AddProjectScreen.tsx:804-818,1117-1127,
     * apps/mobile/src/features/projects/use-create-project.ts:233-243.
     */
    suspend fun waitForAddProjectProjected(
        environmentId: String,
        projectId: String,
        timeoutMs: Long = 15_000L,
    ): CoreValueResult<AddProjectProjected?> = addProjectNotAttached()
}

private fun addProjectNotAttached(): CoreValueResult<Nothing> =
    CoreValueResult.Failure(UnboundGoatCoreClient.DEFAULT_UNBOUND_REASON, isUnavailable = true)

private fun addProjectActionNotAttached(): CoreActionResult =
    CoreActionResult.Unavailable(UnboundGoatCoreClient.DEFAULT_UNBOUND_REASON)
