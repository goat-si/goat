package si.goat.mobile.features.threads.newtask

import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.core.models.ThreadSummary

/**
 * RN waitingForShells (usePromptLinkResolver.ts:71-79): a cold link waits until the saved machines are known and
 * every connected one reported its projects, or a repository it holds would be offered for cloning. A machine still
 * connecting holds the link; one that keeps failing does not.
 */
fun promptLinkWaitsForMachines(catalog: NewTaskCatalog): Boolean =
    catalog.isLoadingConnections ||
        catalog.pendingProjectEnvironmentIds.isNotEmpty() ||
        catalog.environments.any {
            it.phase == NewTaskConnectionPhase.CONNECTING ||
                (it.phase == NewTaskConnectionPhase.RECONNECTING && it.connectionError == null)
        }

/** What a linked prompt asks for (RN LinkedDraftRequest, usePromptLinkResolver.ts:48-53). */
data class LinkedDraftRequest(
    val prompt: LinkedPrompt?,
    val provider: String?,
    val model: String?,
    val pullRequestNumber: Int?,
)

sealed interface PromptLinkResolution {
    /** RN "Could not open link". */
    data class Refused(val message: String) : PromptLinkResolution

    /**
     * A draft in [project] with the linked prompt. [candidates] are every copy of the linked [repository], most
     * recently used first: a pull request's linked thread is looked up on each (planPullRequestLink).
     */
    data class OpenDraft(
        val project: NewTaskProject,
        val request: LinkedDraftRequest,
        val title: String,
        val repository: PromptLinkRepository? = null,
        val candidates: List<NewTaskProject> = emptyList(),
    ) : PromptLinkResolution

    /** RN "Could not start without a project": no connected machine. */
    data object NoProjectUnavailable : PromptLinkResolution

    /** RN "You don't have {repository}": Cancel, Use without project (with a prompt) and Clone. */
    data class MissingRepository(val repository: PromptLinkRepository, val request: LinkedDraftRequest) : PromptLinkResolution

    /** RN findPromptLinkPullRequestThread: a thread this device already lists is linked to the pull request. */
    data class OpenCachedThread(val thread: si.goat.mobile.navigation.GoatThreadRef, val prompt: LinkedPrompt?) : PromptLinkResolution
}

private fun pullRequestKey(url: String): String =
    url.trim().lowercase().removePrefix("https://").removePrefix("http://").removePrefix("www.")
        .substringBefore('?').substringBefore('#').trimEnd('/')

/**
 * RN findPromptLinkPullRequestThread (client-runtime promptLinks.ts:39-60): the most recently updated listed thread
 * whose pull request is the linked one, checked before any host lookup (usePromptLinkResolver.ts:292-298).
 */
fun findCachedPullRequestThread(threads: List<ThreadSummary>, repository: PromptLinkRepository, number: Int): ThreadSummary? {
    val wanted = "github.com/${repository.owner}/${repository.name}/pull/$number".lowercase()
    return threads
        .filter { !it.isArchived && it.environmentId.isNotEmpty() && it.pullRequestUrl?.let(::pullRequestKey) == wanted }
        .maxByOrNull { it.updatedEpochMs }
}

/**
 * RN cloneRepository's notice (usePromptLinkResolver.ts:266-277), after Clone opens Add project: a plain link's
 * prompt rides along; a pull request's does not.
 */
fun promptLinkCloneNotice(request: LinkedDraftRequest): String? {
    val prompt = request.prompt ?: return null
    val carried = request.pullRequestNumber == null
    return listOf(
        promptLinkNotice(prompt.hiddenCharacters, modelUnavailable = carried && request.provider != null),
        if (carried) "The prompt opens in a new task once the clone starts." else "Open the link again after the clone to get the prompt.",
    ).joinToString("\n\n")
}

/**
 * RN `promptLinkScratchEnvironmentId` with `latestThreadEnvironmentIds` (prompt-link-model.ts:48-75): the
 * connected machine of the most recent thread, else the first connected machine.
 */
fun promptLinkNoProjectEnvironment(catalog: NewTaskCatalog, threads: List<ThreadSummary>): String? {
    val connected = catalog.connectedEnvironments.map { it.environmentId }
    val recent = threads.filter { it.environmentId.isNotEmpty() }
        .sortedByDescending { it.updatedEpochMs }
        .map { it.environmentId }
        .distinct()
    return recent.firstOrNull { it in connected } ?: connected.firstOrNull()
}

/** A draft with no project on the best machine, or the refusal RN shows. */
fun noProjectPromptDraft(catalog: NewTaskCatalog, threads: List<ThreadSummary>, request: LinkedDraftRequest): PromptLinkResolution {
    val environment = promptLinkNoProjectEnvironment(catalog, threads) ?: return PromptLinkResolution.NoProjectUnavailable
    val project = noProjectStartLocation(environment)
    return PromptLinkResolution.OpenDraft(project, request.copy(pullRequestNumber = null), project.title)
}

/** RN `resolveLink` (usePromptLinkResolver.ts:258-314) over the native catalog. */
fun resolvePromptLink(
    params: Map<String, String>,
    catalog: NewTaskCatalog,
    threads: List<ThreadSummary>,
): PromptLinkResolution {
    val link = when (val parsed = parseNewThreadLink(params)) {
        is PromptLinkResult.Error -> return PromptLinkResolution.Refused(parsed.message)
        is PromptLinkResult.Ok -> parsed.link
    }
    val request = when (link) {
        is NewThreadLink.New -> LinkedDraftRequest(link.prompt, link.provider, link.model, pullRequestNumber = null)
        is NewThreadLink.PullRequest -> LinkedDraftRequest(link.prompt, null, null, link.number)
    }
    if (link is NewThreadLink.PullRequest) {
        findCachedPullRequestThread(threads, link.repository, link.number)?.let { thread ->
            return PromptLinkResolution.OpenCachedThread(si.goat.mobile.navigation.GoatThreadRef(thread.environmentId, thread.id), link.prompt)
        }
    }
    val repository = when (link) {
        is NewThreadLink.New -> link.repository
        is NewThreadLink.PullRequest -> link.repository
    } ?: return noProjectPromptDraft(catalog, threads, request)
    // The project of the most recent thread wins (RN sorts the candidates by last activity).
    val lastActivity = HashMap<String, Long>()
    threads.forEach { thread ->
        catalog.threadProjects[thread.id]?.let { ref ->
            val key = ref.environmentId + "/" + ref.projectId
            lastActivity[key] = maxOf(lastActivity[key] ?: 0L, thread.updatedEpochMs)
        }
    }
    val candidates = findPromptLinkProjects(catalog.projects.filter { !it.isArchived }, repository)
        .sortedByDescending { lastActivity[it.environmentId + "/" + it.id] ?: 0L }
    val project = candidates.firstOrNull() ?: return PromptLinkResolution.MissingRepository(repository, request)
    val title = request.pullRequestNumber?.let { "PR #$it" } ?: project.title
    return PromptLinkResolution.OpenDraft(project, request, title, repository, candidates)
}
