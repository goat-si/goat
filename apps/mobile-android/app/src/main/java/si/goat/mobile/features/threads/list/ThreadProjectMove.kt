package si.goat.mobile.features.threads.list

import org.json.JSONObject
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus

/** What a host names in its hello when a phone may move threads between projects there (#7315). */
internal const val SET_PROJECT_CAPABILITY = "ui_thread_control.set_project/1"

/** Moving a thread to a project of its computer, or out of its project (web `projectMove.tsx`). The host checks every move again. */
internal object ThreadProjectMove {
    const val BLOCKED_RUNNING = "Stop this thread before moving it."
    const val BLOCKED_WORKTREE = "This thread works in a worktree of its project. Switch it to the project folder first."

    /** The paired hosts that move this thread for the phone: its own, and those that relay its computer. */
    fun hostsFor(thread: ThreadSummary, access: ThreadHostAccessSnapshot): Set<String> =
        (listOf(thread.environmentId) + access.routesTo(thread.environmentId).map { it.transportEnvironmentId }).filterTo(LinkedHashSet()) { host ->
            access.byEnvironment[host]?.let { it.movesToProject && it.canOperate == true } == true
        }

    /** Bots, subagents, side chats and archived threads keep their place. */
    fun isOffered(thread: ThreadSummary, metadata: ThreadListItemMetadata?, access: ThreadHostAccessSnapshot): Boolean =
        canHaveDisplayParent(thread, metadata) && thread.botId == null && metadata?.isBotSession != true && hostsFor(thread, access).isNotEmpty()

    /** Why the host would refuse to move the thread now. Null when it would not. */
    fun blockedReason(thread: ThreadSummary, metadata: ThreadListItemMetadata?): String? = when {
        metadata?.worksInWorktree == true -> BLOCKED_WORKTREE
        thread.isRunning || thread.needsAttention -> BLOCKED_RUNNING
        else -> when (thread.threadStatus) {
            ThreadListStatus.APPROVAL, ThreadListStatus.INPUT, ThreadListStatus.REQUEST, ThreadListStatus.WORKING -> BLOCKED_RUNNING
            else -> null
        }
    }

    /** The live projects whose name or folder holds the search text, by name. */
    fun targets(projects: List<NewTaskProject>, query: String): List<NewTaskProject> {
        val term = query.trim()
        return projects
            .filter { !it.isArchived && !it.isScratch }
            .filter { term.isEmpty() || it.title.contains(term, ignoreCase = true) || it.workspaceRoot.contains(term, ignoreCase = true) }
            .sortedWith(compareBy(String.CASE_INSENSITIVE_ORDER, NewTaskProject::title).thenBy { it.id })
    }

    /** Asks for the projects of a computer behind a paired host. A paired host sends its own. Null when they are in the catalog. */
    suspend fun loadProjects(client: GoatCoreClient, thread: ThreadSummary, access: ThreadHostAccessSnapshot): String? {
        if (thread.environmentId in access.byEnvironment) return null
        var refusal: String? = null
        for (host in hostsFor(thread, access)) {
            when (val answer = client.openNewTaskFleetMachine(host, thread.environmentId)) {
                is CoreValueResult.Success -> return null
                is CoreValueResult.Failure -> refusal = answer.message
            }
        }
        return refusal
    }

    /** Sends `set_thread_project`. A null [projectId] takes the thread out of its project. */
    suspend fun send(rpc: LiveViewHostRpc, thread: ThreadSummary, projectId: String?, access: ThreadHostAccessSnapshot): CoreActionResult {
        val hosts = hostsFor(thread, access)
        return sendToOwningMachine(
            rpc, thread, "set_thread_project",
            JSONObject().put("threadId", rawThreadIdOf(thread.id)).put("projectId", projectId ?: JSONObject.NULL),
            access.copy(
                byEnvironment = access.byEnvironment.filterKeys { it in hosts },
                routes = access.routes.mapValues { (_, routes) -> routes.filter { it.transportEnvironmentId in hosts } },
            ),
        )
    }
}
