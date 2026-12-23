package si.goat.mobile.features.devtools.terminal

import java.net.URLDecoder
import java.util.UUID
import org.json.JSONObject
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.rpc.unwrapLiveCoreClient
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevParsers.parseTerminalSession
import si.goat.mobile.features.devtools.TerminalSessionItem

internal const val METHOD_TERMINAL_OPEN_TUI = "terminal_open_tui"
internal const val DEFAULT_TUI_COLS = 100
internal const val DEFAULT_TUI_ROWS = 32
private const val REMOTE_THREAD_PREFIX = "goat2-remote:"

/**
 * Hand an idle thread's engine session to its interactive CLI in a terminal (`terminal_open_tui`).
 * Conforms strictly to `ClientFrame::TerminalOpenTui` (`threadId`, `cols`, `rows`, `machine?`).
 */
internal suspend fun openTerminalTuiOnRuntime(
    runtime: LiveGoatCoreClientRuntime,
    threadId: String,
    environmentId: String? = null,
    cols: Int = DEFAULT_TUI_COLS,
    rows: Int = DEFAULT_TUI_ROWS,
): CoreValueResult<TerminalSessionItem> {
    val parsed = HostScopedThreadId.parse(threadId.trim(), environmentId.orEmpty())
    var targetEnv = parsed.environmentId.ifBlank { environmentId?.trim().orEmpty() }
    var remoteNodeId: String? = null
    var rawTid = parsed.threadId.trim()
    if (rawTid.startsWith(REMOTE_THREAD_PREFIX)) {
        val rest = rawTid.removePrefix(REMOTE_THREAD_PREFIX)
        val sep = rest.indexOf(':')
        if (sep in 1 until rest.lastIndex) {
            val decoded = runCatching { URLDecoder.decode(rest.substring(0, sep), "UTF-8") }
                .getOrDefault(rest.substring(0, sep)).trim()
            val inner = rest.substring(sep + 1)
            if (decoded.isNotEmpty() && inner.isNotEmpty()) {
                remoteNodeId = decoded
                rawTid = inner
                if (targetEnv.isBlank()) targetEnv = decoded
            }
        }
    }
    if (rawTid.isEmpty()) {
        return CoreValueResult.Failure("Thread ID is required for terminal_open_tui.", isUnavailable = false)
    }
    val (transportEnv, machineRef) = runtime.resolveTransportAndMachine(
        targetEnvironmentId = targetEnv.ifBlank { null },
        remoteMachineNodeId = remoteNodeId,
    )
    val clampedCols = cols.coerceIn(20, 500)
    val clampedRows = rows.coerceIn(5, 200)
    val params = JSONObject().apply {
        put("threadId", rawTid)
        put("cols", clampedCols)
        put("rows", clampedRows)
        machineRef?.let { put("machine", it) }
    }
    val cid = "crq-${UUID.randomUUID()}"
    return when (val res = runtime.performCanonicalRpc(transportEnv ?: targetEnv.ifBlank { null }, METHOD_TERMINAL_OPEN_TUI, params, cid)) {
        is CoreValueResult.Failure -> res
        is CoreValueResult.Success -> {
            val lookupEnv = targetEnv.ifBlank { runtime.activeEnvironmentId.orEmpty() }
            val session = parseTerminalSession(
                rawJson = res.value,
                fallbackCwd = "~",
                fallbackTitle = "CLI TUI",
                fallbackWorktreePath = null,
            ).let { item ->
                item.copy(
                    environmentId = item.environmentId.ifBlank { lookupEnv },
                    threadId = item.threadId.ifBlank { rawTid },
                )
            }
            val seeded = runtime.frames.terminalState.seedSession(lookupEnv, session)
            CoreValueResult.Success(seeded)
        }
    }
}

/** Dispatches `terminal_open_tui` when [client] is live or wraps the live client; fails closed otherwise. */
internal suspend fun openTerminalTuiForClient(
    client: GoatCoreClient,
    threadId: String,
    environmentId: String? = null,
    cols: Int = DEFAULT_TUI_COLS,
    rows: Int = DEFAULT_TUI_ROWS,
): CoreValueResult<TerminalSessionItem> {
    val live = client.unwrapLiveCoreClient()
        ?: return CoreValueResult.Failure(TerminalStrings.tuiUnavailable, isUnavailable = true)
    return openTerminalTuiOnRuntime(live.runtime, threadId, environmentId, cols, rows)
}

internal suspend fun openTerminalTuiAndMerge(
    client: GoatCoreClient,
    threadKey: String,
    targetEnvId: String?,
    cols: Int,
    rows: Int,
    currentSnapshotProvider: () -> si.goat.mobile.features.devtools.TerminalSnapshot?,
    onPrepareItem: (TerminalSessionItem) -> TerminalSessionItem,
): CoreValueResult<Pair<TerminalSessionItem, si.goat.mobile.features.devtools.TerminalSnapshot>> {
    val res = openTerminalTuiForClient(client, threadKey, targetEnvId, cols, rows)
    if (res is CoreValueResult.Failure) return res
    val item = onPrepareItem((res as CoreValueResult.Success).value)
    val snap = si.goat.mobile.features.devtools.mergeCreatedSessionIntoSnapshot(
        client.loadTerminalSnapshot(threadKey),
        currentSnapshotProvider(),
        item,
    )
    return CoreValueResult.Success(item to snap)
}
