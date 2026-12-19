package si.goat.mobile.navigation

import java.util.UUID

/**
 * Route parameters RN passes in memory (snapshots, filters) that have no typed form yet. The lane that owns
 * a route may replace its bag with typed fields; the route name stays.
 */
data class GoatRouteParams(val values: Map<String, String> = emptyMap()) {
    operator fun get(key: String): String? = values[key]

    companion object {
        val None = GoatRouteParams()
    }
}

/** A thread on a machine. RN calls the machine `environmentId` (`Stack.tsx:615`, `THREAD_LINKING_PREFIX`). */
data class GoatThreadRef(val environmentId: String, val threadId: String)

/** What a pushed ThreadTerminal opens (`Stack.tsx:893-896`). */
sealed interface GoatTerminalTarget {
    data object New : GoatTerminalTarget
    data class Existing(val terminalId: String) : GoatTerminalTarget
    data class ProjectScript(val scriptId: String) : GoatTerminalTarget
}

/** RN `Thread` params: an existing thread or a new-thread draft (`AdaptiveWorkspaceLayout.tsx:547-566`). */
sealed interface GoatThreadTarget {
    data class Existing(val ref: GoatThreadRef) : GoatThreadTarget
    data class Draft(val draft: GoatThreadDraft) : GoatThreadTarget
}

/**
 * RN draft params (`newTaskDestination` / `noProjectStartLocation`). Unset fields let the draft screen choose
 * its defaults. `extras` keeps the other draft params a link carries, as RN keeps the whole draft object.
 */
data class GoatThreadDraft(
    val requestId: String = UUID.randomUUID().toString(),
    val environmentId: String? = null,
    val projectId: String? = null,
    val defaultMachine: Boolean = true,
    val extras: Map<String, String> = emptyMap(),
)

/**
 * Where a files screen reads from: RN `ThreadFiles` / `ThreadFile` params (ThreadFilesRouteScreen.tsx:256-274).
 * Without a thread it is a project's files (`ProjectFiles` and the draft file routes use the same screen).
 */
data class GoatFilesScope(
    val environmentId: String,
    val threadId: String? = null,
    val projectId: String? = null,
    val cwd: String? = null,
    val projectName: String? = null,
    val machineId: String? = null,
) {
    val threadRef: GoatThreadRef? get() = threadId?.let { GoatThreadRef(environmentId, it) }
}
