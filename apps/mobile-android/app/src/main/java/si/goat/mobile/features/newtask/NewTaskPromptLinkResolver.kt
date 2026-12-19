package si.goat.mobile.features.newtask

import si.goat.mobile.core.NewTaskCatalog
import si.goat.mobile.core.NewTaskProject
import si.goat.mobile.core.ThreadSummary

/** What a linked prompt asks for (RN LinkedDraftRequest, usePromptLinkResolver.ts:48-53). */
data class LinkedDraftRequest(
    val prompt: LinkedPrompt?,
    val provider: String?,
    val model: String?,
    val pullRequestNumber: Int?,
) {
    /**
     * The notice the draft shows. A pull request's head branch needs a host lookup the native client does not
     * have yet, so a pull-request link starts from the default branch and says so, as RN does when that lookup fails.
     */
    fun notice(): PendingPromptNotice = PendingPromptNotice(
        hiddenCharacters = prompt?.hiddenCharacters ?: 0,
        provider = provider,
        model = model,
        pullRequestUnavailable = pullRequestNumber,
    )
}

sealed interface PromptLinkResolution {
    /** RN "Could not open link". */
    data class Refused(val message: String) : PromptLinkResolution

    /** A draft in [project] with the linked prompt. */
    data class OpenDraft(val project: NewTaskProject, val request: LinkedDraftRequest, val title: String) : PromptLinkResolution

    /** RN "Could not start without a project": no connected machine. */
    data object NoProjectUnavailable : PromptLinkResolution

    /** RN "You don't have {repository}": Cancel, Use without project (with a prompt) and Clone. */
    data class MissingRepository(val repository: PromptLinkRepository, val request: LinkedDraftRequest) : PromptLinkResolution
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
    return PromptLinkResolution.OpenDraft(project, request, title)
}
