package si.goat.mobile.features.devtools

import kotlinx.coroutines.flow.StateFlow

/**
 * Optional live terminal stream & resize seam implemented by [LiveGoatCoreClient] and forwarded by
 * [CutoverGatedGoatCoreClient]. Keeps [GoatCoreClient] fakes untouched while giving
 * [si.goat.mobile.features.devtools.terminal.TerminalViewModel] live WS frames and PTY resize RPCs.
 */
interface LiveTerminalStreamClient {
    fun observeTerminalSession(sessionId: String): StateFlow<TerminalSessionItem?>

    suspend fun resizeTerminalSession(
        sessionId: String,
        cols: Int,
        rows: Int,
        threadId: String? = null,
    ): CoreValueResult<TerminalDimensions>
}
