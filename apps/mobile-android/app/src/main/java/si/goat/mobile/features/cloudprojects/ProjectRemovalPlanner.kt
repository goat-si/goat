package si.goat.mobile.features.cloudprojects

/** packages/client-runtime/src/state/projectRemoval.ts:53-59. Project ids are local to a machine. */
data class CheckoutKey(val environmentId: String, val projectId: String)

/**
 * Source of a checkout's effective setup actions.
 * RN truth: apps/mobile/src/features/settings/ProjectActionsSettings.tsx:136-144.
 */
enum class ProjectActionSource { PROJECT_FILE, INHERITED, PROJECT }

/**
 * Empty-state notice for a checkout's repository action file.
 * RN truth: apps/mobile/src/features/settings/ProjectActionsSettings.tsx:187-206.
 */
enum class ProjectActionNoticeKind { NONE, UNREADABLE, LOADING, MISSING, INVALID, NO_SETUP_ACTION }

data class ProjectActionScript(
    val id: String,
    val label: String,
    val command: String,
)

/**
 * Effective action configuration for one project checkout.
 * RN truth: apps/mobile/src/features/settings/ProjectActionsSettings.tsx:119-285.
 */
data class ProjectCheckoutActions(
    val scripts: List<ProjectActionScript> = emptyList(),
    val source: ProjectActionSource = ProjectActionSource.PROJECT,
    val projectFilePath: String = "goat.json",
    val optedOut: Boolean = false,
    val noticeKind: ProjectActionNoticeKind = ProjectActionNoticeKind.NONE,
    val supportsOverrides: Boolean = true,
    val canWriteSettings: Boolean = true,
) {
    val canTurnOff: Boolean
        get() = !optedOut && scripts.isNotEmpty() &&
            (source == ProjectActionSource.PROJECT_FILE || source == ProjectActionSource.INHERITED)

    /** ProjectActionsSettings.tsx:149-153. */
    val refusal: String?
        get() = when {
            !supportsOverrides -> "Update this environment's server to change project actions."
            !canWriteSettings -> "This connection cannot change environment settings."
            else -> null
        }

    /** ProjectActionsSettings.tsx:136-141. */
    val sourceLabel: String
        get() = when (source) {
            ProjectActionSource.PROJECT_FILE -> "Repository setup from $projectFilePath"
            ProjectActionSource.INHERITED -> "Inherited from environment defaults"
            ProjectActionSource.PROJECT -> "Project"
        }

    /** ProjectActionsSettings.tsx:187-206. */
    val emptyNotice: String
        get() = when (noticeKind) {
            ProjectActionNoticeKind.UNREADABLE ->
                "This connection cannot read this checkout's repository actions."
            ProjectActionNoticeKind.LOADING -> "Loading repository actions\u2026"
            ProjectActionNoticeKind.MISSING ->
                "No actions. This checkout has no goat.json or t3.json."
            ProjectActionNoticeKind.INVALID ->
                "$projectFilePath is invalid, so its actions are ignored. Check the JSON syntax and icon values."
            ProjectActionNoticeKind.NO_SETUP_ACTION ->
                "No actions. $projectFilePath declares no worktree setup action."
            ProjectActionNoticeKind.NONE -> "No actions."
        }
}

/**
 * Hook for lane A9 (`features/newtask/NewTaskFlowStore`) to clear new-task drafts referencing a
 * removed project checkout.
 *
 * Lane A9 hook: `NewTaskFlowStore` must index drafts by environment and project and expose
 * `removeDraftsFor(environmentId, projectId)`.
 *
 * RN truth: apps/mobile/src/features/settings/SettingsProjectOverviewRouteScreen.tsx:284-298.
 */
fun interface RemovedProjectDraftCleaner {
    suspend fun clearDraftsForProject(environmentId: String, projectId: String)
}

data class ProjectCheckout(
    val projectId: String,
    val title: String,
    val environmentId: String,
    val environmentLabel: String?,
    val workspaceRoot: String,
    val canOperate: Boolean = true,
    val displayUrl: String? = null,
    val online: Boolean = true,
    val supportsOrganization: Boolean = true,
    val actions: ProjectCheckoutActions? = null,
) {
    val key get() = CheckoutKey(environmentId, projectId)
}

data class ProjectGroup(
    val id: String,
    val name: String,
    val members: List<ProjectCheckout>,
    val hasOtherMembers: Boolean = false,
    val pinned: Boolean = false,
    val archived: Boolean = false,
) {
    /** SettingsProjectOverviewRouteScreen.tsx:181. */
    val hasOfflineMember: Boolean get() = members.any { !it.online }

    /** SettingsProjectOverviewRouteScreen.tsx:184-193. */
    val canOrganize: Boolean
        get() = members.isNotEmpty() &&
            members.all { !it.online || (it.canOperate && it.supportsOrganization) }
}

data class ProjectThreadRef(
    val id: String,
    val projectId: String,
    val environmentId: String,
    val isSubagent: Boolean = false,
    val sideChatOf: String? = null,
) {
    val key get() = CheckoutKey(environmentId, projectId)
}

enum class ProjectRemovalTarget { PROJECT, CHECKOUT }

data class ProjectRemovalPlan(
    val target: ProjectRemovalTarget,
    val members: List<ProjectCheckout>,
    val threadCount: Int?,
    val title: String,
    val confirmLabel: String,
    val message: String,
)

data class ProjectDangerRow(
    val label: String,
    val description: String,
)

/**
 * English removal copy from packages/client-runtime/src/state/projectRemoval.ts:33-84.
 * Danger rows and the per-checkout control: SettingsProjectOverviewRouteScreen.tsx:457-502.
 */
object ProjectRemovalPlanner {
    fun showsPerCheckoutRemove(group: ProjectGroup): Boolean =
        group.members.size > 1 || group.hasOtherMembers

    fun plan(
        group: ProjectGroup,
        members: List<ProjectCheckout>,
        loadedThreads: List<ProjectThreadRef>,
        unloadedThreadCount: Int?,
    ): ProjectRemovalPlan {
        val selectedIds = members.map { it.key }.toSet()
        val loadedCount = loadedThreads.count { thread ->
            thread.key in selectedIds && !thread.isSubagent && thread.sideChatOf == null
        }
        val threadCount = if (unloadedThreadCount == null) null else loadedCount + unloadedThreadCount
        val wholeGroup = members.size == group.members.size
        val target = if (group.hasOtherMembers || !wholeGroup) {
            ProjectRemovalTarget.CHECKOUT
        } else {
            ProjectRemovalTarget.PROJECT
        }
        val single = if (members.size == 1) members[0] else null
        val kindWord = if (target == ProjectRemovalTarget.CHECKOUT) "checkout" else "project"
        val name = single?.title ?: group.name
        val lines = mutableListOf<String>()
        lines += question(kindWord, name, threadCount)
        if (single != null) {
            lines += "Path: " + single.workspaceRoot
            val environment = single.environmentLabel
            if (!environment.isNullOrEmpty()) lines += "Environment: " + environment
        } else {
            lines += "This removes " + members.size + " grouped project entries."
        }
        lines += if (threadCount == null || threadCount > 0) {
            "Those threads and any archived threads are deleted from GOAT. Provider sessions are kept."
        } else {
            "Any archived threads are deleted from GOAT. Provider sessions are kept."
        }
        lines += if (wholeGroup && !group.hasOtherMembers) {
            "This removes only the project entries, not the files on disk."
        } else {
            "Other entries in this grouped project are unaffected."
        }
        lines += "This action cannot be undone."
        val label = if (target == ProjectRemovalTarget.CHECKOUT) "Remove checkout" else "Remove project"
        return ProjectRemovalPlan(
            target = target,
            members = members,
            threadCount = threadCount,
            title = label,
            confirmLabel = label,
            message = lines.joinToString("\n"),
        )
    }

    fun dangerRow(group: ProjectGroup): ProjectDangerRow = when {
        group.hasOtherMembers -> ProjectDangerRow(
            label = "Remove checkout",
            description = "Deletes the selected machine's checkout entries and their threads. Other machines and files on disk are not touched.",
        )
        group.members.size > 1 -> ProjectDangerRow(
            label = "Remove this project everywhere",
            description = "Deletes all " + group.members.size + " checkout entries and their threads on every machine. Files on disk are not touched.",
        )
        else -> ProjectDangerRow(
            label = "Remove project",
            description = "Deletes the project entry and its threads. Files on disk are not touched.",
        )
    }

    private fun question(kind: String, name: String, count: Int?): String {
        val quoted = "\"" + name + "\""
        return when (count) {
            null -> "Remove " + kind + " " + quoted + " and delete its threads?"
            0 -> "Remove " + kind + " " + quoted + "?"
            1 -> "Remove " + kind + " " + quoted + " and delete its 1 thread?"
            else -> "Remove " + kind + " " + quoted + " and delete its " + count + " threads?"
        }
    }
}
