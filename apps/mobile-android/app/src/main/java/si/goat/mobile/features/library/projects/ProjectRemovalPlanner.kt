package si.goat.mobile.features.library.projects

/** packages/client-runtime/src/state/projectRemoval.ts:53-59. Project ids are local to a machine. */
data class CheckoutKey(val environmentId: String, val projectId: String)

data class ProjectCheckout(
    val projectId: String,
    val title: String,
    val environmentId: String,
    val environmentLabel: String?,
    val workspaceRoot: String,
    val canOperate: Boolean = true,
) {
    val key get() = CheckoutKey(environmentId, projectId)
}

data class ProjectGroup(
    val id: String,
    val name: String,
    val members: List<ProjectCheckout>,
    val hasOtherMembers: Boolean = false,
)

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
