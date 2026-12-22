package si.goat.mobile.features.threads.detail

import androidx.compose.runtime.Composable
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.navigation.GoatThreadRef

/** The thread that started this one, or that it was forked from. */
internal data class ThreadParentLink(val ref: GoatThreadRef, val title: String?)

/**
 * Web shows the parent, else the thread that launched this one, else the one it was forked from (ThreadHeaderBreadcrumb.tsx:25,
 * ThreadColumn.tsx:859). A side chat has its own "Back to main thread". A parent on a computer this phone does not know
 * cannot be opened, so it gets no link.
 */
internal fun resolveThreadParent(ref: GoatThreadRef, meta: ThreadListItemMetadata?, workspace: WorkspaceSnapshot): ThreadParentLink? {
    if (meta != null && (meta.isSideChat || !meta.sideChatOfThreadId.isNullOrBlank())) return null
    val own = workspace.threads.firstOrNull { it.at(ref.environmentId) == ref }
    // Each id comes with the computer it is on; a direct parent and the source of a fork are always on the same one.
    val (id, environment) = listOf(
        meta?.directParentThreadId to null,
        meta?.rawLaunchedByThreadId to meta?.rawLaunchedByEnvironmentId,
        meta?.forkedFromThreadId to null,
        // Where the person put it in the list.
        meta?.launchedByThreadId to meta?.launchedByEnvironmentId,
        own?.parentThreadId to own?.parentEnvironmentId,
    ).firstOrNull { !it.first.isNullOrBlank() } ?: return null
    val scoped = HostScopedThreadId.parse(id!!.trim(), environment?.trim()?.ifEmpty { null } ?: ref.environmentId)
    val parent = GoatThreadRef(scoped.environmentId.ifBlank { ref.environmentId }, scoped.threadId)
    if (parent == ref || parent.threadId.isBlank()) return null
    val summary = workspace.threads.firstOrNull { it.at(parent.environmentId) == parent }
    val isReachable = parent.environmentId == ref.environmentId || summary != null || workspace.hosts.any { it.id == parent.environmentId }
    return if (isReachable) ThreadParentLink(parent, summary?.title?.trim()?.ifEmpty { null }) else null
}

private fun si.goat.mobile.core.models.ThreadSummary.at(fallbackEnvironment: String): GoatThreadRef {
    val scoped = HostScopedThreadId.parse(id, environmentId.ifBlank { fallbackEnvironment })
    return GoatThreadRef(scoped.environmentId.ifBlank { fallbackEnvironment }, scoped.threadId)
}

/** Puts "Open parent thread" first in the Thread actions menu, with the parent's title under it. */
@Composable
internal fun List<ThreadActionsMenuItem>.withParentThread(link: ThreadParentLink?, onOpenThread: ((String) -> Unit)?): List<ThreadActionsMenuItem> {
    if (link == null || onOpenThread == null) return this
    val open = ThreadActionsMenuItem(
        id = "open-parent",
        title = stringResource(R.string.b24m_open_parent),
        subtitle = link.title,
        onClick = { onOpenThread(HostScopedThreadId.format(link.ref.environmentId, link.ref.threadId)) },
    )
    return listOf(open) + this
}
