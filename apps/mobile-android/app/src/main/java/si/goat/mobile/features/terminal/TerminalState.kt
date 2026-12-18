package si.goat.mobile.features.terminal

import si.goat.mobile.core.TerminalSessionItem
import si.goat.mobile.core.TerminalSnapshot
import si.goat.mobile.core.TerminalStatus

sealed interface TerminalLoadState {
    data object Idle : TerminalLoadState
    data object Loading : TerminalLoadState
    data class Loaded(val snapshot: TerminalSnapshot) : TerminalLoadState
    data class Failed(val message: String) : TerminalLoadState
}

enum class TerminalQuickKey(val label: String, val sequence: String) {
    CTRL_C("Ctrl+C", "\u0003"),
    TAB("Tab", "\t"),
    ESCAPE("Esc", "\u001B"),
    ARROW_UP("↑", "\u001B[A"),
    ARROW_DOWN("↓", "\u001B[B"),
    ARROW_LEFT("←", "\u001B[D"),
    ARROW_RIGHT("→", "\u001B[C"),
}

enum class TerminalAnsiColor {
    STANDARD,
    MUTED,
    RED,
    GREEN,
    YELLOW,
    BLUE,
    MAGENTA,
    CYAN,
}

data class TerminalStyledSpan(
    val text: String,
    val color: TerminalAnsiColor = TerminalAnsiColor.STANDARD,
    val isBold: Boolean = false,
)

/**
 * Parses ANSI/VT100 escape sequences (CSI SGR/non-SGR, OSC, DCS/PM/APC, charset designations, and bare ESC)
 * into styled monospace spans so raw `\u001B` bytes never leak to the Compose viewport
 * (1:1 mirror of iOS `TerminalAnsiParser`).
 */
object TerminalAnsiParser {
    fun parse(raw: String): List<TerminalStyledSpan> {
        if (!raw.contains('\u001B')) return listOf(TerminalStyledSpan(raw))
        val spans = mutableListOf<TerminalStyledSpan>()
        var currentColor = TerminalAnsiColor.STANDARD
        var isBold = false
        val buffer = StringBuilder()
        var i = 0

        while (i < raw.length) {
            if (raw[i] == '\u001B') {
                if (buffer.isNotEmpty()) {
                    spans.add(TerminalStyledSpan(buffer.toString(), currentColor, isBold))
                    buffer.clear()
                }
                i += 1
                if (i >= raw.length) break
                val next = raw[i].code
                when {
                    next == 0x5B -> { // CSI: ESC [
                        i += 1
                        val params = StringBuilder()
                        while (i < raw.length && raw[i].code in 0x30..0x3F) {
                            params.append(raw[i])
                            i += 1
                        }
                        while (i < raw.length && raw[i].code in 0x20..0x2F) {
                            i += 1
                        }
                        if (i < raw.length && raw[i].code in 0x40..0x7E) {
                            if (raw[i] == 'm') {
                                val codes = if (params.isEmpty()) {
                                    listOf(0)
                                } else {
                                    params.toString().split(";").mapNotNull { it.toIntOrNull() }
                                }
                                for (code in codes) {
                                    when (code) {
                                        0 -> {
                                            currentColor = TerminalAnsiColor.STANDARD
                                            isBold = false
                                        }
                                        1 -> isBold = true
                                        2, 90 -> currentColor = TerminalAnsiColor.MUTED
                                        31, 91 -> currentColor = TerminalAnsiColor.RED
                                        32, 92 -> currentColor = TerminalAnsiColor.GREEN
                                        33, 93 -> currentColor = TerminalAnsiColor.YELLOW
                                        34, 94 -> currentColor = TerminalAnsiColor.BLUE
                                        35, 95 -> currentColor = TerminalAnsiColor.MAGENTA
                                        36, 96 -> currentColor = TerminalAnsiColor.CYAN
                                        39 -> currentColor = TerminalAnsiColor.STANDARD
                                    }
                                }
                            }
                            i += 1
                        }
                    }
                    next == 0x5D -> { // OSC: ESC ] ... BEL or ESC \
                        i += 1
                        while (i < raw.length) {
                            if (raw[i].code == 0x07) {
                                i += 1
                                break
                            }
                            if (raw[i] == '\u001B' && i + 1 < raw.length && raw[i + 1] == '\\') {
                                i += 2
                                break
                            }
                            i += 1
                        }
                    }
                    next == 0x50 || next == 0x5E || next == 0x5F -> { // DCS / PM / APC ... ESC \
                        i += 1
                        while (i < raw.length) {
                            if (raw[i] == '\u001B' && i + 1 < raw.length && raw[i + 1] == '\\') {
                                i += 2
                                break
                            }
                            i += 1
                        }
                    }
                    next == 0x28 || next == 0x29 || next == 0x2A || next == 0x2B -> { // Charset ESC ( B
                        i += 2
                    }
                    next in 0x30..0x7E -> { // 2-byte escape
                        i += 1
                    }
                }
            } else {
                buffer.append(raw[i])
                i += 1
            }
        }
        if (buffer.isNotEmpty()) {
            spans.add(TerminalStyledSpan(buffer.toString(), currentColor, isBold))
        }
        return if (spans.isEmpty()) listOf(TerminalStyledSpan("")) else spans
    }
}

data class TerminalUiState(
    val commandInput: String = "",
    val pendingKillSessionId: String? = null,
    val loadState: TerminalLoadState = TerminalLoadState.Idle,
    val isSendingInput: Boolean = false,
    val isReconnecting: Boolean = false,
    val bannerMessage: String? = null,
) {
    val snapshot: TerminalSnapshot?
        get() = (loadState as? TerminalLoadState.Loaded)?.snapshot

    val sessions: List<TerminalSessionItem>
        get() = snapshot?.sessions ?: emptyList()

    val activeSession: TerminalSessionItem?
        get() {
            val snap = snapshot ?: return null
            val activeId = snap.activeSessionId
            return snap.sessions.firstOrNull { it.sessionId == activeId } ?: snap.sessions.firstOrNull()
        }

    val showsDisconnectedBanner: Boolean
        get() = when (activeSession?.status) {
            TerminalStatus.RECONNECTING,
            TerminalStatus.ERROR,
            TerminalStatus.EXITED,
            TerminalStatus.CLOSED,
            -> true
            else -> false
        }
}
