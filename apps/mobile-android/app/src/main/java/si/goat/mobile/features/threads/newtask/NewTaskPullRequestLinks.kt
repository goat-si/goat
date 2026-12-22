package si.goat.mobile.features.threads.newtask

import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.core.models.NewTaskPullRequestHead
import si.goat.mobile.core.models.NewTaskWorkspaceMode
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.features.threads.detail.ThreadDraftStore

/** What a resolved prompt link opens once the host has been asked about its pull request. */
sealed interface PullRequestLinkPlan {
    /** RN openThread: the pull request already has a thread; the prompt goes into that thread's draft. */
    data class OpenThread(val thread: GoatThreadRef, val prompt: LinkedPrompt?) : PullRequestLinkPlan

    /** RN openProjectDraft: a new draft, from the pull request's head when the host found it. */
    data class OpenDraft(
        val project: NewTaskProject,
        val title: String,
        val text: String,
        val notice: PendingPromptNotice?,
        val head: NewTaskPullRequestHead?,
    ) : PullRequestLinkPlan {
        /** Writes the draft before it opens (RN createNewTaskDraft + updateComposerDraftSettings + setComposerDraftText). */
        fun prefill(store: NewTaskFlowStore, requestId: String) {
            store.update(requestId) { state ->
                val withText = state.copy(project = project.ref, text = text, pendingNotice = notice)
                if (head == null) {
                    withText
                } else {
                    withText.copy(
                        workspaceMode = NewTaskWorkspaceMode.WORKTREE,
                        selectedBranch = head.headBranch,
                        worktreePath = null,
                        startFromOrigin = false,
                        pullRequestReference = head.url,
                    )
                }
            }
        }
    }
}

/**
 * RN usePromptLinkResolver for a resolved link (usePromptLinkResolver.ts:116-185, 293-323): a pull request's
 * linked thread is asked of every connected machine holding the repository, most recent project first, and opens
 * if found. Otherwise the draft starts from the pull request's head; only when that lookup fails does the notice
 * say the pull request could not be loaded.
 */
suspend fun planPullRequestLink(
    client: GoatCoreClient,
    catalog: NewTaskCatalog,
    resolution: PromptLinkResolution.OpenDraft,
): PullRequestLinkPlan {
    val request = resolution.request
    val number = request.pullRequestNumber
    val repository = resolution.repository
    var head: NewTaskPullRequestHead? = null
    if (number != null && repository != null) {
        val connected = catalog.connectedEnvironments.mapTo(HashSet()) { it.environmentId }
        for (project in resolution.candidates.filter { it.environmentId in connected }) {
            val linked = client.findPullRequestThread(project.environmentId, project.id, repository.fullName, number)
            val threadId = (linked as? CoreValueResult.Success)?.value
            if (threadId != null) return PullRequestLinkPlan.OpenThread(GoatThreadRef(project.environmentId, threadId), request.prompt)
        }
        val project = resolution.project
        head = (client.loadPullRequestHead(project.environmentId, project.id, repository.fullName, number) as? CoreValueResult.Success)?.value
    }
    val pullRequestUnavailable = number?.takeIf { head == null }
    val notice = if (request.prompt != null || pullRequestUnavailable != null) {
        PendingPromptNotice(
            hiddenCharacters = request.prompt?.hiddenCharacters ?: 0,
            provider = request.provider,
            model = request.model,
            pullRequestUnavailable = pullRequestUnavailable,
        )
    } else {
        null
    }
    return PullRequestLinkPlan.OpenDraft(resolution.project, resolution.title, request.prompt?.text.orEmpty(), notice, head)
}

/** RN linkedThreadDraftAction (prompt-link-model.ts:44-47). */
enum class LinkedThreadDraftAction { FILL, KEEP, ASK }

fun linkedThreadDraftAction(currentText: String, prompt: String): LinkedThreadDraftAction = when {
    currentText.isBlank() -> LinkedThreadDraftAction.FILL
    currentText == prompt -> LinkedThreadDraftAction.KEEP
    else -> LinkedThreadDraftAction.ASK
}

/** RN setComposerDraftText on an existing thread's draft (lane A3's draft store). */
/** The key the opened thread's composer reads its draft from. */
internal fun linkedThreadDraftKey(coreClient: GoatCoreClient, thread: GoatThreadRef): String =
    coreClient.threadKey(thread.environmentId, thread.threadId)

fun fillThreadDraft(drafts: ThreadDraftStore, threadId: String, text: String) {
    drafts.mutate(threadId) { it.copy(draftText = text, draftRevision = it.draftRevision + 1) }
}
