package si.goat.mobile.features.devtools.terminal

import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces
import si.goat.mobile.features.devtools.TerminalSessionItem

private const val BRACKETED_PASTE_START = "\u001B[200~"
private const val BRACKETED_PASTE_END = "\u001B[201~"
private val UNSAFE_TERMINAL_PASTE_BYTES = Regex("[\\u0000-\\u0008\\u000B\\u000C\\u000E-\\u001F\\u007F]")
private val EMBEDDED_BRACKETED_PASTE_MARKERS = Regex("\\u001B\\[20[01]~")

/**
 * Plain clipboard paste encoding (RN `terminalInput.ts:75-78`, iOS `TerminalControls.swift:112`):
 * strips unsafe control bytes while preserving tabs and Unicode/Korean text, and normalizes newlines to CR.
 */
fun encodeTerminalPlainPaste(text: String): String =
    text.replace(UNSAFE_TERMINAL_PASTE_BYTES, " ").replace("\r\n", "\r").replace('\n', '\r')

/**
 * Bracketed paste encoding for multi-line compose commands (RN `terminalInput.ts:85-97`,
 * iOS `TerminalControls.swift:124-212`): strips embedded bracketed-paste markers and unsafe control
 * bytes so untrusted text cannot break out of bracketed paste mode.
 */
fun encodeTerminalBracketedPaste(text: String, sendEnter: Boolean): String {
    if (text.isEmpty()) return ""
    val sanitized = text
        .replace(EMBEDDED_BRACKETED_PASTE_MARKERS, "")
        .replace(UNSAFE_TERMINAL_PASTE_BYTES, " ")
        .replace("\r\n", "\r")
        .replace('\n', '\r')
    val wrapped = "$BRACKETED_PASTE_START$sanitized$BRACKETED_PASTE_END"
    return if (sendEnter) "$wrapped\r" else wrapped
}

/** Sends a terminal paste payload in UTF-16-safe <= 65,536-unit chunks (RN `ThreadTerminalRouteScreen.tsx:517-530`). */
suspend fun sendTerminalChunkedPayload(
    coreClient: GoatCoreClient,
    sessionId: String,
    payload: String,
): CoreValueResult<TerminalSessionItem> {
    val chunks = LiveGoatCoreClientDevSurfaces.chunkTerminalInputUtf16(payload).filter { it.isNotEmpty() }
    if (chunks.isEmpty()) return CoreValueResult.Failure("Paste payload is empty.")
    var latest: TerminalSessionItem? = null
    for (chunk in chunks) {
        when (val res = coreClient.sendTerminalInput(sessionId, chunk)) {
            is CoreValueResult.Failure -> return res
            is CoreValueResult.Success -> latest = res.value
        }
    }
    return latest?.let { CoreValueResult.Success(it) } ?: CoreValueResult.Failure("Paste send produced no response.")
}
