package si.goat.mobile.features.prs.thread

import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.navigation.GoatThreadRef

/**
 * The thread a split-pane PRs pill opens ThreadPullRequests for. The pane knows only the thread id, so the machine
 * is resolved as the thread screen does (ThreadDetailScreen): the thread's own machine from the workspace list, else
 * the connected machine (a thread opened from Inbox may be missing from the list). Null, and so no pill, while no
 * machine is known.
 */
internal fun threadPullRequestsRef(threadId: String, snapshot: WorkspaceSnapshot): GoatThreadRef? {
    val environmentId = snapshot.threads.firstOrNull { it.id == threadId }?.environmentId?.takeIf { it.isNotBlank() }
        ?: (snapshot.connectionState as? CoreConnectionState.Connected)?.environmentId?.takeIf { it.isNotBlank() }
        ?: return null
    return GoatThreadRef(environmentId = environmentId, threadId = threadId)
}
