package si.goat.mobile.core

/**
 * Across-environment terminal summary for the Threads tab's Terminals chip count and roster
 * (RN features/workspace/ThreadsTerminalsView.tsx:31-56, useTerminalSummariesAcross).
 */
data class ThreadsTerminalSummary(
    val sessionId: String,
    val environmentId: String,
    val threadId: String,
    val title: String,
    val cwd: String,
    val status: TerminalStatus,
    val needsYou: Boolean = false,
    val programState: String? = null,
)

/**
 * Optional client seam providing terminal summaries across connected environments.
 * Implemented by [PreviewGoatCoreClient]; absent on [UnboundGoatCoreClient] until live bindings land.
 */
interface ThreadsTerminalClient {
    suspend fun loadThreadsTerminals(): CoreValueResult<List<ThreadsTerminalSummary>>
}

internal fun previewThreadsTerminals(
    devSurfaceStore: PreviewDevSurfaceStore,
    snapshot: WorkspaceSnapshot,
): CoreValueResult<List<ThreadsTerminalSummary>> = when (val result = devSurfaceStore.loadTerminalSnapshot()) {
    is CoreValueResult.Failure -> result
    is CoreValueResult.Success -> {
        val hostIds = snapshot.hosts.mapTo(HashSet()) { it.id }
        val envByThreadId = snapshot.threads.associate { it.id to it.environmentId }
        CoreValueResult.Success(
            result.value.sessions.map { session ->
                val resolvedEnvId = if (session.environmentId in hostIds) {
                    session.environmentId
                } else {
                    envByThreadId[session.threadId]?.takeIf { it.isNotBlank() } ?: session.environmentId
                }
                ThreadsTerminalSummary(
                    sessionId = session.sessionId,
                    environmentId = resolvedEnvId,
                    threadId = session.threadId,
                    title = session.metadata.title,
                    cwd = session.cwd,
                    status = session.status,
                    needsYou = session.metadata.bellCount > 0L,
                )
            },
        )
    }
}
