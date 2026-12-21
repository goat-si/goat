package si.goat.mobile.features.devtools

import org.json.JSONObject
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.transport.FleetHubClient
import si.goat.mobile.features.library.GoatRemoteMachinesSource
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadsListClient

/**
 * Location identity of a terminal session (`cwd` paired with `worktreePath`; `null` identifies the
 * project checkout). 1:1 mirror of RN `TerminalLocationLike`
 * (`apps/mobile/src/features/terminal/terminalLaunchContext.ts:4-7`).
 */
data class TerminalLocationLike(
    val cwd: String,
    val worktreePath: String? = null,
)

/**
 * Resolved `cwd` and optional `worktreePath` for a `terminal_open` request.
 * 1:1 mirror of RN `resolveTerminalOpenLocation` return shape.
 */
data class TerminalOpenLocation(
    val cwd: String,
    val worktreePath: String? = null,
)

internal fun String?.normalizedTerminalPathOrNull(): String? =
    this?.trim()?.takeIf { it.isNotEmpty() }

internal fun String?.normalizedWorkspaceRootOrNull(): String? =
    this?.trim()?.takeIf { it.isNotEmpty() && it != "." }

internal fun TerminalLocationLike?.normalizedOrNull(): TerminalLocationLike? {
    val cleanCwd = this?.cwd.normalizedTerminalPathOrNull() ?: return null
    return TerminalLocationLike(
        cwd = cleanCwd,
        worktreePath = this?.worktreePath.normalizedTerminalPathOrNull(),
    )
}

internal fun TerminalSessionItem.toTerminalLocationOrNull(): TerminalLocationLike? {
    val cleanCwd = cwd.normalizedTerminalPathOrNull() ?: return null
    return TerminalLocationLike(
        cwd = cleanCwd,
        worktreePath = worktreePath.normalizedTerminalPathOrNull(),
    )
}

internal fun TerminalSessionItem.toActiveSessionLocationOrNull(): TerminalLocationLike? {
    if (!status.isInteractive) return null
    val loc = toTerminalLocationOrNull() ?: return null
    return loc.takeIf { it.cwd != "~" }
}

/**
 * 1:1 port of RN `resolvePreferredThreadWorktreePath`
 * (`apps/mobile/src/features/terminal/terminalLaunchContext.ts:65-70`).
 */
fun resolvePreferredThreadWorktreePath(
    threadShellWorktreePath: String?,
    threadDetailWorktreePath: String?,
): String? =
    threadDetailWorktreePath.normalizedTerminalPathOrNull()
        ?: threadShellWorktreePath.normalizedTerminalPathOrNull()

/**
 * 1:1 port of RN `resolveTerminalOpenLocation`
 * (`apps/mobile/src/features/terminal/terminalLaunchContext.ts:72-97`).
 *
 * Resolution order:
 * 1. [terminalLocation] (if `cwd` is non-blank), else [activeSessionLocation] (if `cwd` is non-blank).
 *    Keeps `cwd` paired with its `worktreePath` identity (`null` identifies the project checkout).
 * 2. `preferredThreadWorktreePath = threadDetailWorktreePath ?: threadShellWorktreePath`.
 *    - `cwd = preferredThreadWorktreePath ?: workspaceRoot`
 *    - `worktreePath = preferredThreadWorktreePath`
 */
fun resolveTerminalOpenLocation(
    terminalLocation: TerminalLocationLike? = null,
    activeSessionLocation: TerminalLocationLike? = null,
    workspaceRoot: String = "",
    threadShellWorktreePath: String? = null,
    threadDetailWorktreePath: String? = null,
): TerminalOpenLocation {
    val sessionLocation = terminalLocation.normalizedOrNull() ?: activeSessionLocation.normalizedOrNull()
    if (sessionLocation != null) {
        return TerminalOpenLocation(
            cwd = sessionLocation.cwd,
            worktreePath = sessionLocation.worktreePath,
        )
    }
    val preferredThreadWorktreePath = resolvePreferredThreadWorktreePath(
        threadShellWorktreePath = threadShellWorktreePath,
        threadDetailWorktreePath = threadDetailWorktreePath,
    )
    return TerminalOpenLocation(
        cwd = preferredThreadWorktreePath ?: workspaceRoot.trim(),
        worktreePath = preferredThreadWorktreePath,
    )
}

internal fun findThreadMetadata(
    metadataByThreadId: Map<String, ThreadListItemMetadata>,
    targetEnvironmentId: String?,
    rawThreadId: String,
): ThreadListItemMetadata? {
    val env = targetEnvironmentId?.trim().orEmpty()
    if (env.isNotEmpty()) {
        metadataByThreadId[HostScopedThreadId.format(env, rawThreadId)]?.let { return it }
    }
    metadataByThreadId[rawThreadId]
        ?.takeIf { env.isEmpty() || it.environmentId.isBlank() || it.environmentId == env }
        ?.let { return it }
    return metadataByThreadId.values.firstOrNull { meta ->
        val parsed = HostScopedThreadId.parse(meta.threadId, meta.environmentId)
        val envMatches = env.isEmpty() || meta.environmentId == env || parsed.environmentId == env
        envMatches && parsed.threadId == rawThreadId
    }
}

internal fun findThreadSummary(
    threads: List<ThreadSummary>,
    targetEnvironmentId: String?,
    rawThreadId: String,
): ThreadSummary? {
    val env = targetEnvironmentId?.trim().orEmpty()
    if (env.isNotEmpty()) {
        val scoped = HostScopedThreadId.format(env, rawThreadId)
        threads.firstOrNull { it.id == scoped }?.let { return it }
    }
    return threads.firstOrNull { row ->
        val parsed = HostScopedThreadId.parse(row.id, row.environmentId)
        val envMatches = env.isEmpty() || row.environmentId == env || parsed.environmentId == env
        envMatches && parsed.threadId == rawThreadId
    }
}

internal fun resolveThreadWorkspaceRoot(
    meta: ThreadListItemMetadata?,
    thread: ThreadSummary?,
    projects: List<NewTaskProject>,
    targetEnvironmentId: String?,
): String {
    meta?.projectWorkspaceRoot.normalizedWorkspaceRootOrNull()?.let { return it }
    thread?.workspaceRoot.normalizedWorkspaceRootOrNull()?.let { return it }
    val env = targetEnvironmentId?.trim().orEmpty()
    val projectId = meta?.projectId?.trim().orEmpty()
    if (projectId.isNotEmpty()) {
        projects.firstOrNull { proj ->
            proj.id == projectId && (env.isEmpty() || proj.environmentId == env)
        }?.workspaceRoot.normalizedWorkspaceRootOrNull()?.let { return it }
    }
    thread?.threadCwd.normalizedWorkspaceRootOrNull()?.let { return it }
    if (env.isNotEmpty()) {
        val envProjects = projects.filter { it.environmentId == env && it.workspaceRoot.normalizedWorkspaceRootOrNull() != null }
        if (envProjects.size == 1) return envProjects.first().workspaceRoot.trim()
    }
    return ""
}

internal fun resolveTerminalOpenLocationForThread(
    explicitCwd: String?,
    explicitWorktreePath: String?,
    terminalLocation: TerminalLocationLike?,
    activeSessionLocation: TerminalLocationLike?,
    meta: ThreadListItemMetadata?,
    thread: ThreadSummary?,
    projects: List<NewTaskProject>,
    targetEnvironmentId: String?,
    threadDetailWorktreePath: String? = null,
    knownSessionsForThread: List<TerminalSessionItem> = emptyList(),
): TerminalOpenLocation {
    val cleanExplicitCwd = explicitCwd.normalizedTerminalPathOrNull()
    val cleanExplicitWorktree = explicitWorktreePath.normalizedTerminalPathOrNull()
    val preferredThreadWorktreePath = resolvePreferredThreadWorktreePath(
        threadShellWorktreePath = meta?.worktreePath,
        threadDetailWorktreePath = threadDetailWorktreePath,
    )
    if (cleanExplicitCwd != null) {
        if (cleanExplicitWorktree != null) {
            return TerminalOpenLocation(cwd = cleanExplicitCwd, worktreePath = cleanExplicitWorktree)
        }
        val matchingSession = knownSessionsForThread.firstOrNull {
            it.cwd.normalizedTerminalPathOrNull() == cleanExplicitCwd
        }
        if (matchingSession != null) {
            return TerminalOpenLocation(
                cwd = cleanExplicitCwd,
                worktreePath = matchingSession.worktreePath.normalizedTerminalPathOrNull(),
            )
        }
        return TerminalOpenLocation(
            cwd = cleanExplicitCwd,
            worktreePath = preferredThreadWorktreePath?.takeIf { it == cleanExplicitCwd },
        )
    }
    val workspaceRoot = resolveThreadWorkspaceRoot(meta, thread, projects, targetEnvironmentId)
    return resolveTerminalOpenLocation(
        terminalLocation = terminalLocation,
        activeSessionLocation = activeSessionLocation,
        workspaceRoot = workspaceRoot,
        threadShellWorktreePath = meta?.worktreePath,
        threadDetailWorktreePath = threadDetailWorktreePath ?: cleanExplicitWorktree,
    )
}

internal fun resolveTerminalOpenLocationForClient(
    client: GoatCoreClient,
    targetEnvironmentId: String?,
    rawThreadId: String,
    explicitCwd: String?,
    explicitWorktreePath: String?,
    requestedTerminalId: String?,
    sessions: List<TerminalSessionItem>,
    activeSession: TerminalSessionItem?,
    threadDetailWorktreePath: String? = null,
): TerminalOpenLocation {
    val metadataMap = (client as? ThreadsListClient)?.threadsListMetadata?.value.orEmpty()
    val meta = findThreadMetadata(metadataMap, targetEnvironmentId, rawThreadId)
    val thread = findThreadSummary(client.workspace.value.threads, targetEnvironmentId, rawThreadId)
    val projects = client.newTaskCatalog.value.projects
    val cleanTerminalId = requestedTerminalId.normalizedTerminalPathOrNull()
    val terminalLocation = cleanTerminalId?.let { id ->
        sessions.firstOrNull { it.sessionId == id }?.toTerminalLocationOrNull()
    }
    val activeSessionLocation = if (cleanTerminalId == null) {
        activeSession?.toActiveSessionLocationOrNull()
    } else {
        null
    }
    val orderedKnown = buildList(sessions.size + 1) {
        activeSession?.let(::add)
        for (s in sessions) {
            if (s.sessionId != activeSession?.sessionId) add(s)
        }
    }
    return resolveTerminalOpenLocationForThread(
        explicitCwd = explicitCwd,
        explicitWorktreePath = explicitWorktreePath,
        terminalLocation = terminalLocation,
        activeSessionLocation = activeSessionLocation,
        meta = meta,
        thread = thread,
        projects = projects,
        targetEnvironmentId = targetEnvironmentId,
        threadDetailWorktreePath = threadDetailWorktreePath,
        knownSessionsForThread = orderedKnown,
    )
}

internal fun resolveTerminalTransportAndMachine(
    client: GoatCoreClient,
    targetEnv: String?,
): Pair<String?, JSONObject?> {
    val target = targetEnv?.trim().orEmpty()
    if (target.isEmpty()) return null to null
    val catalogEnv = client.newTaskCatalog.value.environments.firstOrNull { it.environmentId == target }
    val fleet = catalogEnv?.fleet
    if (fleet != null && fleet.transportEnvironmentId.isNotBlank() && fleet.transportEnvironmentId != target) {
        return fleet.transportEnvironmentId to JSONObject().put("nodeId", target).put("name", catalogEnv.label.ifBlank { target })
    }
    val remoteMachinesMap = (client as? GoatRemoteMachinesSource)?.remoteMachines?.value.orEmpty()
    val peerDisplayName = remoteMachinesMap[target]
    if (!peerDisplayName.isNullOrBlank()) {
        val transportHub = (client as? FleetHubClient)?.fleetHubId?.value
            ?.takeIf { it.isNotBlank() && it != target && it !in remoteMachinesMap }
            ?: client.workspace.value.hosts.firstOrNull { it.isActive && it.id != target && !remoteMachinesMap.containsKey(it.id) }?.id
            ?: client.workspace.value.hosts.firstOrNull { it.isOnline && it.id != target && !remoteMachinesMap.containsKey(it.id) }?.id
        return transportHub to JSONObject().put("nodeId", target).put("name", peerDisplayName)
    }
    return target to null
}

internal fun applyResolvedWorktreePath(
    item: TerminalSessionItem,
    resolvedLocation: TerminalOpenLocation,
): TerminalSessionItem =
    if (item.worktreePath == null && resolvedLocation.worktreePath != null && item.cwd == resolvedLocation.cwd) {
        item.copy(worktreePath = resolvedLocation.worktreePath)
    } else {
        item
    }

internal fun mergeCreatedSessionIntoSnapshot(
    fetched: CoreValueResult<TerminalSnapshot>,
    currentSnapshot: TerminalSnapshot?,
    createdSession: TerminalSessionItem,
): TerminalSnapshot = when (fetched) {
    is CoreValueResult.Failure -> {
        val existing = currentSnapshot?.sessions.orEmpty()
        val merged = if (existing.any { it.sessionId == createdSession.sessionId }) existing else existing + createdSession
        TerminalSnapshot((currentSnapshot?.revision ?: 0L) + 1L, createdSession.sessionId, sessions = merged)
    }
    is CoreValueResult.Success -> {
        val normalized = fetched.value.sessions.map { item ->
            if (item.sessionId == createdSession.sessionId && item.worktreePath == null && createdSession.worktreePath != null) {
                item.copy(worktreePath = createdSession.worktreePath)
            } else {
                item
            }
        }
        val list = if (normalized.any { it.sessionId == createdSession.sessionId }) normalized else normalized + createdSession
        fetched.value.copy(activeSessionId = createdSession.sessionId, sessions = list)
    }
}
