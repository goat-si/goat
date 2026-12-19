package si.goat.mobile.core

import java.util.concurrent.atomic.AtomicInteger

/**
 * Preview/Demo implementation of [Wave12GAddProjectCoreCalls].
 * Uses deterministic in-memory sample environments and folders. Never used in live production builds.
 */
internal class PreviewWave12GAddProject : Wave12GAddProjectCoreCalls {
    private val sequence = AtomicInteger(1)

    private val environments = listOf(
        AddProjectEnvironmentOption(
            environmentId = "env-mbp",
            label = "MacBook Pro",
            platform = "MacIntel",
            machineKind = "laptop",
            baseDirectory = "/src",
            newProjectsRoot = "/src",
            connectionPhase = NewTaskConnectionPhase.CONNECTED,
            supportsCloneTracking = true,
            ghqCloneLayout = false,
            offeredSourceControlProviders = emptyMap(),
        ),
        AddProjectEnvironmentOption(
            environmentId = "env-mini",
            label = "Mac mini",
            platform = "MacIntel",
            machineKind = "desktop",
            baseDirectory = "/src",
            newProjectsRoot = "/src",
            connectionPhase = NewTaskConnectionPhase.CONNECTED,
            supportsCloneTracking = false,
            ghqCloneLayout = false,
            offeredSourceControlProviders = emptyMap(),
        ),
    )

    private val directories = LinkedHashMap<String, MutableList<AddProjectBrowseEntry>>().apply {
        put(
            "/",
            mutableListOf(
                AddProjectBrowseEntry(name = "src", fullPath = "/src"),
                AddProjectBrowseEntry(name = "Users", fullPath = "/Users"),
            ),
        )
        put(
            "/src",
            mutableListOf(
                AddProjectBrowseEntry(name = "goat", fullPath = "/src/goat"),
                AddProjectBrowseEntry(name = "docs", fullPath = "/src/docs"),
            ),
        )
        put("/src/goat", mutableListOf())
        put("/src/docs", mutableListOf())
        put(
            "/Users/dev",
            mutableListOf(
                AddProjectBrowseEntry(name = "src", fullPath = "/Users/dev/src"),
            ),
        )
        put("/Users/dev/src", mutableListOf())
    }

    private val projects = mutableListOf(
        AddProjectExistingProject(
            environmentId = "env-mbp",
            projectId = "proj-goat-mbp",
            title = "goat",
            workspaceRoot = "/src/goat",
            canonicalRepositoryKey = "github.com/goat-si/goat",
            archived = false,
        ),
    )

    override suspend fun loadAddProjectEnvironments(): CoreValueResult<List<AddProjectEnvironmentOption>> =
        CoreValueResult.Success(environments)

    override suspend fun loadAddProjectRemoteSources(
        environmentId: String,
    ): CoreValueResult<List<AddProjectRemoteSourceStatus>> {
        if (environments.none { it.environmentId == environmentId }) {
            return CoreValueResult.Failure("Environment unavailable.")
        }
        return CoreValueResult.Success(
            listOf(
                AddProjectRemoteSourceStatus(
                    source = "url",
                    label = "Git URL",
                    ready = true,
                    hint = "https://example.com/org/repo.git",
                ),
                AddProjectRemoteSourceStatus(
                    source = "github",
                    label = "GitHub",
                    ready = true,
                    hint = "owner/repo",
                    owner = "goat-si",
                    canPublishPrivate = true,
                ),
                AddProjectRemoteSourceStatus(
                    source = "gitlab",
                    label = "GitLab",
                    ready = false,
                    hint = "GitLab is not authenticated. Open Source Control settings for setup guidance.",
                ),
            ),
        )
    }

    override suspend fun lookupAddProjectRepository(
        environmentId: String,
        provider: String,
        repository: String,
    ): CoreValueResult<AddProjectRepositoryInfo> {
        val trimmed = repository.trim().trim('/')
        if (trimmed.isEmpty()) return CoreValueResult.Failure("Enter a repository name.")
        val normalized = if ('/' in trimmed) trimmed else "goat-si/$trimmed"
        val dirName = normalized.substringAfterLast('/')
        val host = if (provider.equals("gitlab", ignoreCase = true)) "gitlab.com" else "github.com"
        val httpsUrl = "https://$host/$normalized.git"
        val sshUrl = "git@$host:$normalized.git"
        return CoreValueResult.Success(
            AddProjectRepositoryInfo(
                nameWithOwner = normalized,
                defaultCloneUrl = if (provider.equals("gitlab", ignoreCase = true)) sshUrl else httpsUrl,
                directoryName = dirName,
                provider = provider,
                url = httpsUrl,
                sshUrl = sshUrl,
            ),
        )
    }

    override suspend fun browseAddProjectFolder(
        environmentId: String,
        partialPath: String,
    ): CoreValueResult<AddProjectBrowseListing> = when (val outcome = browseAddProjectFolderWithOutcome(environmentId, partialPath)) {
        is AddProjectBrowseOutcome.Success -> CoreValueResult.Success(outcome.listing)
        is AddProjectBrowseOutcome.Failure -> CoreValueResult.Failure(outcome.message, isUnavailable = outcome.isUnavailable)
    }

    override suspend fun browseAddProjectFolderWithOutcome(
        environmentId: String,
        partialPath: String,
    ): AddProjectBrowseOutcome {
        val trimmed = partialPath.trim()
        if (trimmed == "~" || trimmed == "~/") {
            val homeEntries = directories["/Users/dev"]?.toList().orEmpty()
            return AddProjectBrowseOutcome.Success(
                AddProjectBrowseListing(
                    directoryPath = "/Users/dev",
                    parentPath = "/Users/dev",
                    entries = homeEntries,
                ),
            )
        }
        val expanded = if (trimmed.startsWith("~/")) "/Users/dev/${trimmed.removePrefix("~/")}" else trimmed
        val normalized = expanded.trimEnd('/').ifEmpty { "/" }
        val entries = directories[normalized]
            ?: return AddProjectBrowseOutcome.Failure(
                message = "Folder not found: $normalized",
                pathMissing = true,
            )
        val parent = normalized.substringBeforeLast('/', missingDelimiterValue = "").ifEmpty {
            if (normalized == "/") null else "/"
        }
        return AddProjectBrowseOutcome.Success(
            AddProjectBrowseListing(
                directoryPath = normalized,
                parentPath = parent,
                entries = entries.toList(),
            ),
        )
    }

    override suspend fun createAddProjectFolder(
        environmentId: String,
        parentPath: String,
        name: String,
    ): CoreValueResult<AddProjectBrowseEntry> = when (val outcome = createAddProjectFolderWithOutcome(environmentId, parentPath, name)) {
        is AddProjectCreateFolderOutcome.Success -> CoreValueResult.Success(outcome.entry)
        is AddProjectCreateFolderOutcome.Failure -> CoreValueResult.Failure(outcome.message, isUnavailable = outcome.isUnavailable)
    }

    override suspend fun createAddProjectFolderWithOutcome(
        environmentId: String,
        parentPath: String,
        name: String,
    ): AddProjectCreateFolderOutcome {
        val trimmed = name.trim()
        if (trimmed.isEmpty() || '/' in trimmed || '\\' in trimmed || trimmed == "." || trimmed == "..") {
            return AddProjectCreateFolderOutcome.Failure(
                message = "Enter a valid folder name.",
                reason = "invalid_name",
            )
        }
        val expandedParent = if (parentPath.trim().startsWith("~")) {
            "/Users/dev" + parentPath.trim().removePrefix("~")
        } else {
            parentPath.trim()
        }
        val parent = expandedParent.trimEnd('/').ifEmpty { "/" }
        val siblings = directories[parent]
            ?: return AddProjectCreateFolderOutcome.Failure(
                message = "Parent missing",
                reason = "parent_missing",
            )
        if (siblings.any { it.name == trimmed }) {
            return AddProjectCreateFolderOutcome.Failure(
                message = "Already exists",
                reason = "already_exists",
            )
        }
        val fullPath = if (parent == "/") "/$trimmed" else "$parent/$trimmed"
        val entry = AddProjectBrowseEntry(name = trimmed, fullPath = fullPath)
        siblings += entry
        directories.putIfAbsent(fullPath, mutableListOf())
        return AddProjectCreateFolderOutcome.Success(entry)
    }

    override suspend fun loadAddProjectExistingProjects(
        environmentId: String,
    ): CoreValueResult<List<AddProjectExistingProject>> =
        CoreValueResult.Success(projects.filter { it.environmentId == environmentId })

    override suspend fun unarchiveAddProject(
        environmentId: String,
        projectId: String,
    ): CoreActionResult {
        val index = projects.indexOfFirst { it.environmentId == environmentId && it.projectId == projectId }
        if (index < 0) return CoreActionResult.Rejected("Project not found.")
        projects[index] = projects[index].copy(archived = false)
        return CoreActionResult.Accepted
    }

    override suspend fun addLocalProject(
        environmentId: String,
        workspaceRoot: String,
    ): CoreValueResult<AddProjectCreated> {
        val normalized = workspaceRoot.trim().trimEnd('/')
        if (normalized.isEmpty()) return CoreValueResult.Failure("Enter a folder path.")
        val title = normalized.substringAfterLast('/').ifEmpty { normalized }
        val created = AddProjectCreated(
            environmentId = environmentId,
            projectId = "proj-local-${sequence.getAndIncrement()}",
            title = title,
            workspaceRoot = normalized,
        )
        projects += AddProjectExistingProject(
            environmentId = created.environmentId,
            projectId = created.projectId,
            title = created.title,
            workspaceRoot = created.workspaceRoot,
        )
        return CoreValueResult.Success(created)
    }

    override suspend fun createNewProject(
        request: CreateNewProjectRequest,
    ): CoreValueResult<AddProjectCreated> {
        val trimmed = request.name.trim()
        if (trimmed.isEmpty()) return CoreValueResult.Failure("Enter a project name.")
        val env = environments.firstOrNull { it.environmentId == request.environmentId }
            ?: return CoreValueResult.Failure("Environment unavailable.")
        val root = (env.newProjectsRoot ?: "/src").trimEnd('/')
        val fullPath = "$root/$trimmed"
        createAddProjectFolder(request.environmentId, root, trimmed)
        val created = AddProjectCreated(
            environmentId = request.environmentId,
            projectId = "proj-new-${sequence.getAndIncrement()}",
            title = trimmed,
            workspaceRoot = fullPath,
        )
        projects += AddProjectExistingProject(
            environmentId = created.environmentId,
            projectId = created.projectId,
            title = created.title,
            workspaceRoot = created.workspaceRoot,
        )
        return CoreValueResult.Success(created)
    }

    override suspend fun publishAddProjectRepository(
        request: PublishNewProjectRepositoryRequest,
    ): CoreActionResult = CoreActionResult.Accepted

    override suspend fun cloneProjectRepository(
        request: CloneProjectRequest,
    ): CoreValueResult<AddProjectCreated> {
        val destination = request.destinationPath.trim().trimEnd('/')
        if (destination.isEmpty() || request.remoteUrl.isBlank()) {
            return CoreValueResult.Failure("Enter a repository URL and destination path.")
        }
        val title = request.title?.trim()?.takeIf { it.isNotEmpty() }
            ?: destination.substringAfterLast('/').ifEmpty { destination }
        val created = AddProjectCreated(
            environmentId = request.environmentId,
            projectId = "proj-clone-${sequence.getAndIncrement()}",
            title = title,
            workspaceRoot = destination,
            cloning = request.tracked,
        )
        projects += AddProjectExistingProject(
            environmentId = created.environmentId,
            projectId = created.projectId,
            title = created.title,
            workspaceRoot = created.workspaceRoot,
        )
        return CoreValueResult.Success(created)
    }

    override suspend fun waitForAddProjectProjected(
        environmentId: String,
        projectId: String,
        timeoutMs: Long,
    ): CoreValueResult<AddProjectProjected?> {
        val found = projects.firstOrNull { it.environmentId == environmentId && it.projectId == projectId }
            ?: return CoreValueResult.Success(null)
        return CoreValueResult.Success(
            AddProjectProjected(
                environmentId = found.environmentId,
                projectId = found.projectId,
                title = found.title,
                workspaceRoot = found.workspaceRoot,
            ),
        )
    }
}
