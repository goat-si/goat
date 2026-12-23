package si.goat.mobile.features.threads.detail

import android.content.res.Resources
import androidx.annotation.StringRes
import si.goat.mobile.R
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.threads.agents.SubagentEntry
import si.goat.mobile.features.threads.agents.canStopAgentSheetEntry

/** Work beside the thread's own turn: the agents of the turn, and what goes on in the background. */
internal data class ThreadRunningWork(
    val agents: List<SubagentEntry> = emptyList(),
    /** Without the children that [agents] names already. */
    val background: List<ThreadBackgroundTask> = emptyList(),
) {
    val activeAgents: List<SubagentEntry> get() = agents.filter { it.status.isActive }
    val stoppableAgents: List<SubagentEntry> get() = agents.filter(::canStopAgentSheetEntry)

    /** What Stop on the line ends. The thread's own turn is never part of it: that has its Stop in the composer. */
    val stop: ThreadLineStop
        get() = when {
            stoppableAgents.isNotEmpty() && background.isNotEmpty() -> ThreadLineStop.CHOOSE
            stoppableAgents.isNotEmpty() -> ThreadLineStop.AGENTS
            background.isNotEmpty() -> ThreadLineStop.BACKGROUND
            else -> ThreadLineStop.NONE
        }

    companion object {
        fun of(parentEnvironmentId: String, agents: List<SubagentEntry>, background: List<ThreadBackgroundTask>): ThreadRunningWork {
            val named = agents.filter { it.status.isActive }.mapNotNullTo(HashSet()) { agent ->
                agent.childThreadId?.takeIf(String::isNotBlank)
                    ?.let { HostScopedThreadId.format(agent.childEnvironmentId?.ifBlank { null } ?: parentEnvironmentId, it) }
            }
            // The host counts children too whose cards it did not send. The other agents of the turn are among them.
            var counted = (named - background.mapNotNullTo(HashSet()) { it.childThreadKey }).size
            return ThreadRunningWork(agents, background.filterNot { task ->
                task.childThreadKey in named || (task.isSubagent && task.childThreadKey == null && counted-- > 0)
            })
        }
    }
}

internal enum class ThreadLineStop(@param:StringRes val description: Int) {
    NONE(0),
    AGENTS(R.string.b26_line_stop_agents),
    BACKGROUND(R.string.b26_line_stop_work),

    /** Agents and background work run both, so the sheet asks which. */
    CHOOSE(R.string.b26_line_stop_choose),
}

/** One line for the goal and the running work. Null when there is nothing to say. */
internal data class ThreadStatusLineState(
    val goal: ThreadGoal?,
    val isWorking: Boolean,
    val work: ThreadRunningWork,
    /** A finished goal shows until the next message, and after that only in the sheet. */
    val showsCompletedGoal: Boolean = true,
) {
    private enum class Part { ATTENTION, GOAL, TOKENS, TIME, AGENTS, WORK, QUIET_GOAL }

    private val needsAttention: Boolean get() = goal?.status in ATTENTION
    private val shownGoal: ThreadGoal? get() = goal?.takeIf { it.status != "complete" || showsCompletedGoal }
    val isShown: Boolean get() = shownGoal != null || work.activeAgents.isNotEmpty() || work.background.isNotEmpty()

    /**
     * The same line from the longest to the shortest form. The time goes first, then the tokens, then the name of the work. What the
     * goal does and how many agents work always stay.
     */
    fun texts(resources: Resources): List<String> {
        val full = parts(resources, namesWork = true)
        val counted = parts(resources, namesWork = false)
        return listOf(full, full - Part.TIME, full - Part.TIME - Part.TOKENS, counted - Part.TIME - Part.TOKENS)
            .map { it.values.joinToString(" · ") }.distinct()
    }

    private fun parts(resources: Resources, namesWork: Boolean): Map<Part, String> = linkedMapOf<Part, String>().apply {
        val shown = shownGoal
        val isRunning = shown?.status == "active" && isWorking
        if (shown != null && (needsAttention || isRunning)) {
            put(if (needsAttention) Part.ATTENTION else Part.GOAL, ThreadGoalCopy.title(resources, shown, isWorking))
            ThreadGoalCopy.tokens(shown, withBudget = false)?.let { put(Part.TOKENS, it) }
            ThreadGoalCopy.time(resources, shown)?.let { put(Part.TIME, it) }
        }
        val active = work.activeAgents.size
        if (active > 0) put(Part.AGENTS, resources.getString(R.string.b26_line_agents, "$active/${work.agents.size}"))
        if (work.background.isNotEmpty()) {
            val name = work.background.singleOrNull()?.label?.takeIf { namesWork }
            put(Part.WORK, if (name != null) resources.getString(R.string.b26_line_work_named, name) else resources.getString(R.string.b26_line_work_count, work.background.size))
        }
        if (shown != null && !needsAttention && !isRunning) put(Part.QUIET_GOAL, ThreadGoalCopy.title(resources, shown, isWorking))
    }

    private companion object {
        val ATTENTION = setOf("blocked", "usage_limited", "budget_limited")
    }
}

/** The words for a goal, in the language of the phone. */
internal object ThreadGoalCopy {
    fun title(resources: Resources, goal: ThreadGoal, isWorking: Boolean): String = resources.getString(
        when (goal.status) {
            "active" -> if (isWorking) R.string.b26_goal_running else R.string.b26_goal_set
            "paused" -> R.string.b26_goal_paused
            "blocked" -> R.string.b26_goal_blocked
            "usage_limited" -> R.string.b26_goal_usage_limited
            "budget_limited" -> R.string.b26_goal_budget_limited
            "complete" -> R.string.b26_goal_complete
            else -> R.string.b26_goal
        },
    )

    fun tokens(goal: ThreadGoal, withBudget: Boolean): String? = goal.tokensUsed?.takeIf { it > 0L }?.let { used ->
        listOfNotNull(used, goal.tokenBudget.takeIf { withBudget }).joinToString(" / ", transform = ::formatCompactStatusTokens)
    }

    fun time(resources: Resources, goal: ThreadGoal): String? = goal.timeUsedSeconds?.takeIf { it >= 60L }?.let { seconds ->
        val hours = (seconds / 3_600L).toInt()
        val minutes = (seconds % 3_600L / 60L).toInt()
        if (hours > 0) resources.getString(R.string.b26_time_hours, hours, minutes) else resources.getString(R.string.b26_time_minutes, minutes)
    }
}

/** Remembers which message was the newest when a goal was first seen finished, for as long as the app runs. */
internal object ThreadCompletedGoals {
    private val seen = object : LinkedHashMap<String, String>() {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, String>?) = size > 200
    }

    @Synchronized
    fun stillShows(threadKey: String, goal: ThreadGoal, newestMessageId: String): Boolean =
        seen.getOrPut("$threadKey\u0000${goal.objective}") { newestMessageId } == newestMessageId

    @Synchronized
    fun clearForTests() = seen.clear()
}
