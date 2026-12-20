package si.goat.mobile.preview

import si.goat.mobile.core.models.PaletteProject
import si.goat.mobile.core.models.ThreadMessageSearchMatch
import si.goat.mobile.core.models.WorkspaceSnapshot

/**
 * Preview (demo) answers for the command palette host calls, derived from the preview workspace: one project per
 * project name the demo threads carry, and message matches from the demo threads' last message previews.
 */
internal object PreviewPaletteData {
    fun projects(snapshot: WorkspaceSnapshot): List<PaletteProject> =
        snapshot.threads
            .filter { it.projectName.isNotBlank() }
            .distinctBy { it.environmentId to it.projectName }
            .map { thread ->
                PaletteProject(
                    environmentId = thread.environmentId,
                    id = "project-" + thread.projectName,
                    title = thread.projectName,
                    workspaceRoot = "~/Developer/" + thread.projectName,
                )
            }

    fun searchMessages(snapshot: WorkspaceSnapshot, environmentIds: List<String>, query: String): List<ThreadMessageSearchMatch> {
        val needle = query.trim()
        if (needle.isEmpty()) return emptyList()
        return snapshot.threads
            .filter { it.environmentId in environmentIds || environmentIds.isEmpty() }
            .filter { it.lastMessagePreview.contains(needle, ignoreCase = true) }
            .map { thread ->
                ThreadMessageSearchMatch(
                    environmentId = thread.environmentId,
                    threadId = thread.id,
                    messageId = thread.id + "-last",
                    source = "assistant",
                    snippet = thread.lastMessagePreview,
                    hits = 1,
                )
            }
    }
}
