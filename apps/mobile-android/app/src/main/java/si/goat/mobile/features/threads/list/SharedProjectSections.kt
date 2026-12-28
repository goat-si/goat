package si.goat.mobile.features.threads.list

import si.goat.mobile.core.ffi.DirectThreadListUniFfi
import si.goat.mobile.core.ffi.RustProjectSectionKind
import si.goat.mobile.core.ffi.RustSectionMachine
import si.goat.mobile.core.ffi.RustSectionProject
import si.goat.mobile.core.ffi.RustSectionThread
import si.goat.mobile.core.ffi.RustThreadOrder
import si.goat.mobile.core.ffi.ThreadListFfi
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.PaletteProject
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.threads.ThreadListItemMetadata

/** What the projects of the project view are made from. */
class ProjectSectionsInput(
    val projects: List<PaletteProject>,
    /** The threads that get a row in a project. */
    val threads: List<ThreadSummary>,
    /** They have their own shelf, and still count for the place of their project. */
    val snoozed: List<ThreadSummary>,
    val metadata: Map<String, ThreadListItemMetadata>,
    /** The order inside each project. The projects go by their newest activity. */
    val order: RustThreadOrder,
    /** The computer that counts as this machine does for the web: a folder on it needs no machine name. */
    val homeId: String?,
    val machineNames: Map<String, String>,
)

fun interface ProjectSectionsSource {
    /** Null while nothing is known of the projects, as before the first connection. */
    fun sections(input: ProjectSectionsInput): List<ProjectSection>?
}

/** The rule of the web sidebar, from the shared core. */
internal class SharedProjectSections(private val rules: ThreadListFfi = DirectThreadListUniFfi) : ProjectSectionsSource {
    override fun sections(input: ProjectSectionsInput): List<ProjectSection>? {
        if (input.projects.isEmpty() && input.threads.none { input.metadata[it.id]?.place != null }) return null
        fun nodeOf(environmentId: String) = environmentId.takeIf { it != input.homeId }
        val projects = input.projects.filterNot { it.archived }.map {
            val card = it.card
            RustSectionProject(
                nodeOf(it.environmentId), it.id, card?.title ?: it.title, card?.hasCustomTitle == true, it.workspaceRoot, card?.repository, card?.createdMs, card?.updatedMs,
            )
        }
        val byName = input.projects.groupBy { it.environmentId to it.title }
        fun thread(of: ThreadSummary, isSnoozed: Boolean): RustSectionThread {
            val meta = input.metadata[of.id]
            val place = meta?.place
            // A saved thread knows only the name of its project until its computer sends it.
            val projectId = if (meta != null) meta.projectId?.let { HostScopedThreadId.parse(it).threadId } else byName[of.environmentId to of.projectName]?.singleOrNull()?.id
            return RustSectionThread(
                id = of.id, nodeId = nodeOf(of.environmentId), projectId = projectId?.takeIf { it.isNotBlank() }, workspaceRoot = place?.workspaceRoot, cwd = place?.cwd.orEmpty(),
                worktreePath = meta?.worktreePath, hasCheckout = place?.hasCheckout == true, mainRoot = place?.mainRoot, repositoryKey = place?.repositoryKey,
                rootCommitSha = place?.rootCommitSha, isSnoozed = isSnoozed, createdMs = meta?.createdAtEpochMs,
                updatedMs = of.cardUpdatedAtMs ?: of.updatedEpochMs.takeIf { it > 0L }, latestUserMessageMs = place?.latestUserMessageMs,
            )
        }
        return rules.projectSections(
            projects, input.threads.map { thread(it, false) } + input.snoozed.map { thread(it, true) },
            input.machineNames.map { (id, name) -> RustSectionMachine(id, name) }, input.order,
        ).map { section ->
            ProjectSection(
                key = section.key,
                label = section.label.takeIf { section.kind != RustProjectSectionKind.NO_PROJECT },
                members = section.projects.mapTo(LinkedHashSet()) { ProjectOnMachine(it.nodeId ?: input.homeId.orEmpty(), it.projectId) },
                threadIds = section.threadIds,
                note = listOfNotNull(section.machineName, section.pathHint).filter { it.isNotBlank() }.joinToString(" · ").ifEmpty { null },
            )
        }
    }
}
