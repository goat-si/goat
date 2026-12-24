package si.goat.mobile.features.threads

import kotlinx.coroutines.flow.StateFlow
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.TerminalSnapshot
import si.goat.mobile.preview.PreviewDevSurfaceStore
import si.goat.mobile.features.devtools.TerminalStatus
import si.goat.mobile.core.models.WorkspaceSnapshot

/**
 * Across-environment terminal summary for the Threads tab's Terminals chip count and roster
 * (RN features/workspace/ThreadsTerminalsView.tsx:31-56, threadsTerminalsModel.ts:8-15,
 * useTerminalSummariesAcross).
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
    val hasRunningSubprocess: Boolean = false,
    val programStateTitle: String? = null,
    val programStateMessage: String? = null,
)

/**
 * Optional client seam providing terminal summaries across connected environments.
 * Implemented by [PreviewGoatCoreClient], [LiveGoatCoreClient], and [CutoverGatedGoatCoreClient].
 */
interface ThreadsTerminalClient {
    /** Optional reactive terminal roster updated live on host terminal open/close/status frames. */
    val threadsTerminals: StateFlow<List<ThreadsTerminalSummary>>?
        get() = null

    suspend fun loadThreadsTerminals(): CoreValueResult<List<ThreadsTerminalSummary>>

    /**
     * Ends one terminal and clears its history. All three parts come from the listed row, because every computer has its own
     * t1. Nothing is sent when the computer cannot be reached.
     */
    suspend fun closeTerminal(environmentId: String, threadId: String, terminalId: String): CoreValueResult<TerminalSnapshot> =
        CoreValueResult.Failure("Terminals unavailable.", isUnavailable = true)
}

internal const val PREVIEW_LISTED_SAMPLE_ID = "term-docs-3"

internal fun previewThreadsTerminals(
    devSurfaceStore: PreviewDevSurfaceStore,
    snapshot: WorkspaceSnapshot,
): CoreValueResult<List<ThreadsTerminalSummary>> = when (val result = devSurfaceStore.loadTerminalSnapshot()) {
    is CoreValueResult.Failure -> result
    is CoreValueResult.Success -> {
        val hostIds = snapshot.hosts.mapTo(HashSet()) { it.id }
        val envByThreadId = snapshot.threads.associate { it.id to it.environmentId }
        val base = result.value.sessions.map { session ->
            val resolvedEnvId = if (session.environmentId in hostIds) {
                session.environmentId
            } else {
                envByThreadId[session.threadId]?.takeIf { it.isNotBlank() } ?: session.environmentId
            }
            val needsAttention = session.metadata.bellCount > 0L
            ThreadsTerminalSummary(
                sessionId = session.sessionId,
                environmentId = resolvedEnvId,
                threadId = session.threadId,
                title = session.metadata.title,
                cwd = session.cwd,
                status = session.status,
                needsYou = needsAttention,
                programState = if (needsAttention) "blocked" else null,
                hasRunningSubprocess = session.status == TerminalStatus.RUNNING,
                programStateMessage = if (needsAttention) "Waiting for reconnect confirmation" else null,
            )
        }
        val exitedFixture = snapshot.hosts
            .firstOrNull { it.id == "host-cloud-pen" && !devSurfaceStore.listedSampleClosed }
            ?.let { host ->
                ThreadsTerminalSummary(
                    sessionId = PREVIEW_LISTED_SAMPLE_ID,
                    environmentId = host.id,
                    threadId = "thread-fleet-sync",
                    title = "zsh · release-notes",
                    cwd = "/srv/goat/goat-docs",
                    status = TerminalStatus.EXITED,
                    needsYou = false,
                )
            }
        CoreValueResult.Success(if (exitedFixture != null) base + exitedFixture else base)
    }
}
