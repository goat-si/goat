package si.goat.mobile.features.devtools.terminal

import java.net.URLDecoder
import java.util.Locale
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

/** EN/KO strings for `terminal_open_tui` interactive CLI handoff in [TerminalScreen]. */
object TerminalTuiStrings {
    fun isKorean(locale: Locale = Locale.getDefault()): Boolean =
        locale.language.lowercase(Locale.US) == "ko"

    fun openTuiTitle(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "CLI TUI 열기" else "Open CLI TUI"

    fun openTuiSubtitle(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "유휴 스레드 세션을 대화형 CLI 터미널로 전환"
        else "Hand idle thread session to interactive CLI"

    fun openedBanner(title: String, locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "$title TUI 세션을 열었어요." else "Opened $title TUI session."

    fun unavailableError(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "실시간 호스트에 연결된 상태에서만 CLI TUI를 열 수 있어요."
        else "Opening CLI TUI requires a live connected host."

    fun noThreadError(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "CLI TUI를 열려면 스레드를 열어 주세요."
        else "Open a thread to launch CLI TUI."
}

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
        ?: return CoreValueResult.Failure(TerminalTuiStrings.unavailableError(), isUnavailable = true)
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
